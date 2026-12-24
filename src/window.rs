//! Окно программы: своё (Qt или WebKitGTK), отдельное окно браузера или обычная вкладка — что есть в системе.
//!
//! Своё окно живёт в отдельном процессе `jarvis window`: закрыли его — память вернулась системе,
//! а сбой видеодрайвера не заденет ассистента. Библиотеки окна подключаются на ходу.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::desk::windows;
use crate::dl::Library;
use crate::sys::{desktop, distro, env, has, install_line, package_manager, spawn, thread, wayland, x11};

pub const APP_ID: &str = "jarvis-linux";
/// Так процесс окна сообщает, что открыть его нечем.
const NO_LIBRARY: i32 = 3;

const CHROMIUM: &[&str] = &[
    "chromium", "chromium-browser", "google-chrome-stable", "google-chrome", "brave", "brave-browser", "microsoft-edge-stable", "vivaldi-stable",
    "vivaldi", "yandex-browser-stable", "yandex-browser",
];

// --- со стороны ассистента --------------------------------------------------

#[derive(Default)]
pub struct Window {
    child: Arc<Mutex<Option<Child>>>,
    /// Окно Qt и GTK не открылось: дальше сразу браузер.
    broken: Arc<Mutex<bool>>,
}

impl Window {
    /// Открывает окно или поднимает открытое. `link` вызывается, когда понадобится адрес: он одноразовый.
    pub fn show(&self, link: impl Fn() -> String + Send + 'static) {
        if self.is_open() {
            if windows::by_app(APP_ID, false).unwrap_or(false) {
                return;
            }
            self.close(); // окружение не даёт поднять окно: откроем его заново
        }
        if *self.broken.lock().unwrap() || env("JARVIS_BROWSER").is_some() || !(wayland() || x11()) {
            open_browser(&link());
            return;
        }
        let (slot, broken) = (self.child.clone(), self.broken.clone());
        thread("window", move || {
            for kind in kinds() {
                match run_child(&slot, kind, &link()) {
                    Ended::Closed => return,
                    Ended::Failed(why) => debug!("окно {kind}: {why}"),
                }
            }
            *broken.lock().unwrap() = true;
            log!("своё окно не открылось, открываю в браузере. Чтобы было своё: {}", install_hint());
            open_browser(&link());
        });
    }

    pub fn is_open(&self) -> bool {
        self.child.lock().unwrap().as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }

    pub fn close(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

enum Ended {
    Closed,
    Failed(String),
}

/// Чем открывать, по порядку: сначала то, что у рабочего стола и так есть. `JARVIS_WINDOW` выбирает одно.
fn kinds() -> &'static [&'static str] {
    match env("JARVIS_WINDOW").as_deref() {
        Some("qt") => &["qt"],
        Some("gtk") => &["gtk"],
        _ if matches!(desktop(), "kde" | "lxqt" | "deepin") => &["qt", "gtk"],
        _ => &["gtk", "qt"],
    }
}

fn run_child(slot: &Mutex<Option<Child>>, kind: &str, url: &str) -> Ended {
    let Ok(own) = std::env::current_exe() else { return Ended::Failed("не нашёл себя".into()) };
    let started = Instant::now();
    let mut command = Command::new(own);
    // Адрес с секретом — через окружение: список процессов виден всем пользователям
    command.args(["window", kind]).env("JARVIS_URL", url).arg0(APP_ID).stdin(Stdio::null()).stdout(Stdio::null());
    if !crate::log::debug() {
        command.stderr(Stdio::null());
    }
    // SAFETY: между fork и exec только один системный вызов: окно закроется вместе с ассистентом
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    match command.spawn() {
        Ok(child) => *slot.lock().unwrap() = Some(child),
        Err(e) => return Ended::Failed(e.to_string()),
    }
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let mut guard = slot.lock().unwrap();
        let Some(child) = guard.as_mut() else { return Ended::Closed }; // закрыли сами
        if let Ok(Some(status)) = child.try_wait() {
            *guard = None;
            return if status.success() || status.code() != Some(NO_LIBRARY) && started.elapsed() > Duration::from_secs(30) {
                Ended::Closed
            } else {
                Ended::Failed(status.to_string())
            };
        }
    }
}

pub fn open_browser(url: &str) {
    if let Some(tool) = CHROMIUM.iter().find(|t| has(t)) {
        let argv = [tool.to_string(), format!("--app={url}"), format!("--class={APP_ID}"), "--window-size=1240,820".into()];
        if spawn(&argv).is_ok() {
            return;
        }
    }
    if spawn(&["xdg-open".into(), url.into()]).is_err() {
        println!("Откройте в браузере: {url}");
    }
}

/// Есть ли в системе библиотеки для своего окна.
pub fn support() -> (bool, String) {
    // Проверяем в отдельном процессе: Qt и GTK вместе в памяти ассистента не нужны
    let Ok(own) = std::env::current_exe() else { return (false, "не проверено".into()) };
    let found = kinds().iter().copied().find(|kind| Command::new(&own).args(["window", kind, "--check"]).output().is_ok_and(|o| o.status.success()));
    match found {
        Some("qt") => (true, "Qt WebEngine".into()),
        Some(_) => (true, "WebKitGTK".into()),
        None => (false, "нет библиотек, интерфейс откроется в браузере".into()),
    }
}

/// Пакет с библиотекой окна: своей для рабочего стола, чтобы не тянуть лишнего. Пусто — не знаем.
pub fn package() -> &'static str {
    let old = matches!(distro("ID").as_str(), "rhel" | "rocky" | "almalinux" | "centos" | "ol");
    match (package_manager(), kinds()[0] == "qt") {
        ("dnf", _) if old => "webkit2gtk3", // Qt WebEngine там только в стороннем репозитории
        ("pacman" | "xbps-install" | "eopkg", true) => "qt6-webengine",
        ("pacman", false) => "webkit2gtk-4.1",
        ("apt-get", true) => "qml6-module-qtwebengine qml6-module-qtquick-window qml6-module-qtqml-workerscript qt6-qpa-plugins qt6-wayland libqt6webenginecore6-bin",
        ("apt-get", false) => "libwebkit2gtk-4.1-0",
        ("dnf" | "rpm-ostree" | "apk", true) => "qt6-qtwebengine",
        ("dnf" | "rpm-ostree", false) => "webkit2gtk4.1",
        ("zypper" | "transactional-update", true) => "qt6-webengine-imports",
        ("zypper" | "transactional-update", false) => "libwebkit2gtk-4_1-0",
        ("xbps-install", false) => "libwebkit2gtk41",
        ("apk", false) => "webkit2gtk-4.1",
        ("emerge", true) => "dev-qt/qtwebengine:6",
        ("emerge", false) => "net-libs/webkit-gtk:4.1",
        _ => "",
    }
}

pub fn install_hint() -> String {
    match package() {
        "" => "поставьте Qt WebEngine 6 или WebKitGTK 4.1".into(),
        name => install_line(name),
    }
}

// --- процесс окна -----------------------------------------------------------

/// `jarvis window qt|gtk`. Возвращает код завершения.
pub fn run(kind: &str, only_check: bool) -> i32 {
    let url = env("JARVIS_URL").unwrap_or_default();
    let result = match kind {
        "qt" => qt(&url, only_check),
        "gtk" => gtk(&url, only_check),
        _ => Err("неизвестный вид окна".into()),
    };
    result.unwrap_or_else(|why| {
        debug!("{why}");
        NO_LIBRARY
    })
}

/// Адрес самой программы, а не ссылка наружу.
fn is_own(url: &str) -> bool {
    url.starts_with("http://127.0.0.1:") || url.starts_with("about:") || url.starts_with("blob:") || url.starts_with("data:")
}

// --- Qt

/// Строка или массив байт Qt 6: владелец данных, данные, длина. Без владельца Qt их не освобождает.
#[repr(C)]
struct QtData<T> {
    owner: *mut c_void,
    data: *const T,
    size: isize,
}

const QML: &str = r##"
import QtQuick
import QtQuick.Window
import QtWebEngine

Window {
    title: "Jarvis"
    width: 1240
    height: 820
    minimumWidth: 420
    minimumHeight: 560
    color: "#0f131d"
    visible: true

    WebEngineProfile {
        id: own
        offTheRecord: true
        onDownloadRequested: function(item) { item.accept() }
    }
    WebEngineView {
        anchors.fill: parent
        profile: own
        backgroundColor: "#0f131d"
        url: ADDRESS
        onNewWindowRequested: function(request) { Qt.openUrlExternally(request.requestedUrl) }
        onNavigationRequested: function(request) {
            const to = request.url.toString()
            if (!request.isMainFrame || /^(http:\/\/127\.0\.0\.1:|about:|blob:|data:)/.test(to))
                return
            if (request.reject)
                request.reject()
            else
                request.action = 0xFF
            Qt.openUrlExternally(request.url)
        }
        onWindowCloseRequested: Qt.quit()
    }
}
"##;

fn qt(url: &str, only_check: bool) -> Result<i32, String> {
    let shared = libc::RTLD_NOW | libc::RTLD_GLOBAL;
    let core = Library::open_with(&["libQt6Core.so.6"], shared)?;
    let gui = Library::open_with(&["libQt6Gui.so.6"], shared)?;
    let qml = Library::open_with(&["libQt6Qml.so.6"], shared)?;
    let web = Library::open_with(&["libQt6WebEngineQuick.so.6"], shared)?;
    // SAFETY: имена и сигнатуры — из заголовков Qt 6, его двоичный интерфейс не меняется до Qt 7.
    // Размеры объектов взяты с запасом: настоящие — 16 байт
    unsafe {
        type Text = QtData<u16>;
        let prepare: unsafe extern "C" fn() = web.get("_ZN16QtWebEngineQuick10initializeEv")?;
        let new_app: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut *mut c_char, c_int) = gui.get("_ZN15QGuiApplicationC1ERiPPci")?;
        let set_name: unsafe extern "C" fn(*const Text) = core.get("_ZN16QCoreApplication18setApplicationNameERK7QString")?;
        let set_entry: unsafe extern "C" fn(*const Text) = gui.get("_ZN15QGuiApplication18setDesktopFileNameERK7QString")?;
        let exec: unsafe extern "C" fn() -> c_int = gui.get("_ZN15QGuiApplication4execEv")?;
        let new_url: unsafe extern "C" fn(*mut c_void) = core.get("_ZN4QUrlC1Ev")?;
        let new_engine: unsafe extern "C" fn(*mut c_void, *mut c_void) = qml.get("_ZN21QQmlApplicationEngineC1EP7QObject")?;
        let load: unsafe extern "C" fn(*mut c_void, *const QtData<u8>, *const c_void) = qml.get("_ZN21QQmlApplicationEngine8loadDataERK10QByteArrayRK4QUrl")?;
        let roots: unsafe extern "C" fn(*const c_void) -> QtData<*mut c_void> = qml.get("_ZNK21QQmlApplicationEngine11rootObjectsEv")?;
        if only_check {
            let place: unsafe extern "C" fn(c_int) -> QtData<u16> = core.get("_ZN12QLibraryInfo4pathENS_11LibraryPathE")?;
            let folder = |what| {
                let text = place(what);
                String::from_utf16_lossy(std::slice::from_raw_parts(text.data, text.size.max(0) as usize))
            };
            let screens = std::path::Path::new(&folder(PLUGINS)).join("platforms");
            let fits = |name: String| name.starts_with("libqxcb") || name.starts_with("libqwayland");
            if !std::fs::read_dir(&screens).is_ok_and(|all| all.flatten().any(|f| fits(f.file_name().to_string_lossy().into_owned()))) {
                return Err(format!("в {} нет вывода на экран", screens.display()));
            }
            let helper = std::path::Path::new(&folder(HELPERS)).join("QtWebEngineProcess");
            if !helper.exists() {
                return Err(format!("нет {}", helper.display()));
            }
            let folder = folder(QML_IMPORTS);
            // В Debian и Ubuntu каждый модуль — отдельный пакет
            let lost = ["QtWebEngine", "QtQuick/Window", "QtQml/WorkerScript"].into_iter().find(|m| !std::path::Path::new(&folder).join(m).join("qmldir").exists());
            return lost.map_or(Ok(0), |m| Err(format!("в {folder} нет {m}")));
        }
        prepare();
        let name = CString::new(APP_ID).unwrap_or_default();
        let argv: &'static mut [*mut c_char] = Box::leak(Box::new([name.into_raw(), null_mut()]));
        let argc: &'static mut c_int = Box::leak(Box::new(1));
        let app: &mut [u64; 16] = Box::leak(Box::new([0; 16]));
        new_app(app.as_mut_ptr().cast(), argc, argv.as_mut_ptr(), 0x06_00_00);
        let wide: Vec<u16> = APP_ID.encode_utf16().collect();
        let id = Text { owner: null_mut(), data: wide.as_ptr(), size: wide.len() as isize };
        set_name(&id);
        set_entry(&id);
        let page = QML.replace("ADDRESS", &serde_json::Value::from(url).to_string());
        let page = QtData { owner: null_mut(), data: page.as_ptr(), size: page.len() as isize };
        let mut address = [0u64; 4];
        new_url(address.as_mut_ptr().cast());
        let engine: &mut [u64; 16] = Box::leak(Box::new([0; 16]));
        new_engine(engine.as_mut_ptr().cast(), null_mut());
        load(engine.as_mut_ptr().cast(), &page, address.as_ptr().cast());
        if roots(engine.as_ptr().cast()).size == 0 {
            return Err("окно Qt не собралось: не хватает модуля QtWebEngine для QML".into());
        }
        let code = exec();
        // Разрушать объекты незачем: процесс завершается, а порядок разрушения WebEngine капризен
        libc::_exit(code)
    }
}

/// `QLibraryInfo::LibraryExecutablesPath`, `PluginsPath` и `QmlImportsPath`
const HELPERS: c_int = 4;
const PLUGINS: c_int = 6;
const QML_IMPORTS: c_int = 7;

// --- GTK

type Ptr = *mut c_void;

/// Функции, которые нужны обработчикам сигналов.
struct Links {
    action: unsafe extern "C" fn(Ptr) -> Ptr,
    request: unsafe extern "C" fn(Ptr) -> Ptr,
    uri: unsafe extern "C" fn(Ptr) -> *const c_char,
    ignore: unsafe extern "C" fn(Ptr),
}

/// Ссылки наружу — в обычный браузер.
unsafe extern "C" fn decide(_view: Ptr, decision: Ptr, kind: c_int, links: *const Links) -> c_int {
    // Переход и новое окно; остальное WebKit решает сам
    if !matches!(kind, 0 | 1) {
        return 0;
    }
    // SAFETY: указатели даёт WebKit на время вызова, `links` живёт до конца процесса
    let url = unsafe {
        let uri = ((*links).uri)(((*links).request)(((*links).action)(decision)));
        if uri.is_null() { return 0 } else { CStr::from_ptr(uri).to_string_lossy().into_owned() }
    };
    if is_own(&url) && kind == 0 {
        return 0;
    }
    unsafe { ((*links).ignore)(decision) };
    let _ = spawn(&["xdg-open".into(), url]);
    1
}

fn gtk(url: &str, only_check: bool) -> Result<i32, String> {
    let shared = libc::RTLD_NOW | libc::RTLD_GLOBAL;
    // Новый WebKit нарисован на GTK 4, прежние — на GTK 3; вместе в одном процессе они не уживаются
    let (web, four) = match Library::open_with(&["libwebkitgtk-6.0.so.4"], shared) {
        Ok(web) => (web, true),
        Err(_) => (Library::open_with(&["libwebkit2gtk-4.1.so.0", "libwebkit2gtk-4.0.so.37"], shared)?, false),
    };
    let ui = Library::open_with(&[if four { "libgtk-4.so.1" } else { "libgtk-3.so.0" }], shared)?;
    let glib = Library::open_with(&["libglib-2.0.so.0"], shared)?;
    let object = Library::open_with(&["libgobject-2.0.so.0"], shared)?;
    if only_check {
        return Ok(0);
    }
    let text = |s: &str| CString::new(s).unwrap_or_default().into_raw().cast_const();
    // SAFETY: сигнатуры — из заголовков GTK, GLib и WebKitGTK; строки живут до конца процесса
    unsafe {
        let set_name: unsafe extern "C" fn(*const c_char) = glib.get("g_set_prgname")?;
        set_name(text(APP_ID));
        let window: Ptr = if four {
            let init: unsafe extern "C" fn() -> c_int = ui.get("gtk_init_check")?;
            if init() == 0 {
                return Err("GTK не видит экран".into());
            }
            let new: unsafe extern "C" fn() -> Ptr = ui.get("gtk_window_new")?;
            new()
        } else {
            let init: unsafe extern "C" fn(*mut c_int, *mut Ptr) -> c_int = ui.get("gtk_init_check")?;
            if init(null_mut(), null_mut()) == 0 {
                return Err("GTK не видит экран".into());
            }
            let new: unsafe extern "C" fn(c_int) -> Ptr = ui.get("gtk_window_new")?;
            new(0)
        };
        let named: unsafe extern "C" fn(Ptr, *const c_char) = ui.get("gtk_window_set_title")?;
        named(window, text("Jarvis"));
        let icon: unsafe extern "C" fn(Ptr, *const c_char) = ui.get("gtk_window_set_icon_name")?;
        icon(window, text(APP_ID));
        let sized: unsafe extern "C" fn(Ptr, c_int, c_int) = ui.get("gtk_window_set_default_size")?;
        sized(window, 1240, 820);
        let new_view: unsafe extern "C" fn() -> Ptr = web.get("webkit_web_view_new")?;
        let view = new_view();
        let put: unsafe extern "C" fn(Ptr, Ptr) = ui.get(if four { "gtk_window_set_child" } else { "gtk_container_add" })?;
        put(window, view);

        let new_loop: unsafe extern "C" fn(Ptr, c_int) -> Ptr = glib.get("g_main_loop_new")?;
        let run: unsafe extern "C" fn(Ptr) = glib.get("g_main_loop_run")?;
        let quit: *const c_void = glib.get("g_main_loop_quit")?;
        let main_loop = new_loop(null_mut(), 0);
        let connect: unsafe extern "C" fn(Ptr, *const c_char, *const c_void, *const c_void, *const c_void, c_int) -> u64 = object.get("g_signal_connect_data")?;
        const SWAPPED: c_int = 2; // первым аргументом обработчик получит цикл, а не окно
        connect(window, text("destroy"), quit, main_loop, null(), SWAPPED);
        let links: &'static Links = Box::leak(Box::new(Links {
            action: web.get("webkit_navigation_policy_decision_get_navigation_action")?,
            request: web.get("webkit_navigation_action_get_request")?,
            uri: web.get("webkit_uri_request_get_uri")?,
            ignore: web.get("webkit_policy_decision_ignore")?,
        }));
        let handler = decide as unsafe extern "C" fn(Ptr, Ptr, c_int, *const Links) -> c_int;
        connect(view, text("decide-policy"), handler as *const c_void, std::ptr::from_ref(links).cast(), null(), 0);

        let open: unsafe extern "C" fn(Ptr, *const c_char) = web.get("webkit_web_view_load_uri")?;
        open(view, text(url));
        let show: unsafe extern "C" fn(Ptr) = ui.get(if four { "gtk_window_present" } else { "gtk_widget_show_all" })?;
        show(window);
        run(main_loop);
        libc::_exit(0)
    }
}
