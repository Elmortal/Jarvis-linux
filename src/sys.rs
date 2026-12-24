//! Работа с системой: где мы запущены, какие программы есть, запуск чужих программ.

use std::fmt;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Ошибка, текст которой можно показать и произнести пользователю.
#[derive(Debug, Clone, PartialEq)]
pub struct Fail(pub String);

pub type Res<T> = Result<T, Fail>;

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Fail {}

pub fn fail<T>(text: impl Into<String>) -> Res<T> {
    Err(Fail(text.into()))
}

// В режиме демонстрации ничего не запускаем, только записываем, что выполнилось бы.
static DEMO: AtomicBool = AtomicBool::new(false);
static DEMO_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

pub fn demo() -> bool {
    DEMO.load(Ordering::Relaxed)
}

pub fn set_demo(on: bool) {
    DEMO.store(on, Ordering::Relaxed);
}

pub fn demo_note(text: String) {
    DEMO_LOG.lock().unwrap().push(text);
}

pub fn take_demo_log() -> Vec<String> {
    std::mem::take(&mut DEMO_LOG.lock().unwrap())
}

pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn home() -> PathBuf {
    PathBuf::from(env("HOME").unwrap_or_else(|| "/".into()))
}

pub fn has(tool: &str) -> bool {
    let runnable = |path: &Path| {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    if tool.contains('/') {
        return runnable(Path::new(tool));
    }
    env("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| runnable(&dir.join(tool))))
}

/// Чем закончилась чужая программа.
pub struct Done {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// Запускает команду и ждёт её не дольше `timeout`; что делать с кодом возврата, решает вызывающий.
pub fn finish(argv: &[&str], stdin: Option<&str>, timeout: Duration) -> Res<Done> {
    let tool = argv[0];
    let mut child = Command::new(tool)
        .args(&argv[1..])
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Fail(format!("Не найдена программа {tool}")),
            _ => Fail(format!("{tool}: {e}")),
        })?;
    // Каждый поток читаем отдельно: программа, которой некуда писать, никогда не закончит
    if let (Some(text), Some(mut pipe)) = (stdin.map(String::from), child.stdin.take()) {
        std::thread::spawn(move || pipe.write_all(text.as_bytes()));
    }
    let (sender, results) = std::sync::mpsc::channel();
    let pipes: [(bool, Box<dyn Read + Send>); 2] =
        [(true, Box::new(child.stdout.take().unwrap())), (false, Box::new(child.stderr.take().unwrap()))];
    for (is_out, mut pipe) in pipes {
        let sender = sender.clone();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            let _ = sender.send((is_out, String::from_utf8_lossy(&bytes).into_owned()));
        });
    }
    let until = Instant::now() + timeout;
    let (mut out, mut err) = (String::new(), String::new());
    for _ in 0..2 {
        match results.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((true, text)) => out = text,
            Ok((false, text)) => err = text,
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return fail(format!("Программа {tool} не ответила вовремя"));
            }
        }
    }
    // Потоки закрыты, но сама программа могла и остаться
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Done { code: status.code().unwrap_or(-1), out, err }),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(2)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return fail(format!("Программа {tool} не ответила вовремя"));
            }
        }
    }
}

/// Запускает команду, ждёт результата и возвращает её вывод. Код возврата не ноль — ошибка.
pub fn run(argv: &[&str]) -> Res<String> {
    run_with(argv, None, Duration::from_secs(8))
}

pub fn run_with(argv: &[&str], stdin: Option<&str>, timeout: Duration) -> Res<String> {
    if demo() {
        demo_note(argv.join(" "));
        return Ok(String::new());
    }
    let done = finish(argv, stdin, timeout)?;
    if done.code != 0 {
        let detail = if done.err.trim().is_empty() { &done.out } else { &done.err };
        let detail = detail.trim().lines().last().map_or(format!("код {}", done.code), String::from);
        return fail(format!("{}: {detail}", argv[0]));
    }
    Ok(done.out)
}

/// Запускает программу отдельно от ассистента: она переживёт его перезапуск.
pub fn spawn(argv: &[String]) -> Res<()> {
    if demo() {
        demo_note(argv.join(" "));
        return Ok(());
    }
    let Some(tool) = argv.first() else { return fail("Пустая команда") };
    if !has(tool) {
        return fail(format!("Не найдена программа {tool}"));
    }
    // Если ассистент запущен службой systemd, без отдельного scope программы умирали бы с ним.
    let scope: &[&str] = if env("INVOCATION_ID").is_some() && has("systemd-run") {
        &["systemd-run", "--user", "--scope", "--quiet", "--collect"]
    } else {
        &[]
    };
    let line: Vec<&str> = scope.iter().copied().chain(argv.iter().map(String::as_str)).collect();
    let mut command = Command::new(line[0]);
    command.args(&line[1..]).current_dir(home()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: между fork и exec вызывается только setsid, он безопасен в этом месте
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn().map_err(|e| Fail(format!("{tool}: {e}")))?;
    std::thread::spawn(move || child.wait()); // иначе после выхода программы останется «зомби»
    Ok(())
}

/// Делит строку на аргументы по правилам оболочки. `None` — не закрыта кавычка.
pub fn split_command(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => out.extend(word.take()),
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\') => word.push(c),
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_default().push(chars.next()?),
            c => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    Some(out)
}

// --- где мы работаем --------------------------------------------------------

/// Окружение рабочего стола: gnome, kde, hyprland, sway, xfce, niri, i3, … или пустая строка.
pub fn desktop() -> &'static str {
    static NAME: LazyLock<&'static str> = LazyLock::new(|| {
        for (var, name) in
            [("HYPRLAND_INSTANCE_SIGNATURE", "hyprland"), ("NIRI_SOCKET", "niri"), ("SWAYSOCK", "sway"), ("I3SOCK", "i3")]
        {
            if env(var).is_some() {
                return name;
            }
        }
        let names = ["XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION"].map(|k| env(k).unwrap_or_default());
        desktop_by_names(&names.join(":"))
    });
    *NAME
}

pub fn desktop_by_names(names: &str) -> &'static str {
    let names = names.to_lowercase();
    let known = [
        "hyprland", "niri", "sway", "kde", "plasma", "cinnamon", "gnome", "unity", "budgie", "xfce", "mate", "lxqt", "lxde",
        "deepin", "pantheon", "cosmic", "i3", "wayfire", "river", "enlightenment", "bspwm", "awesome", "qtile",
    ];
    match known.into_iter().find(|key| names.contains(key)) {
        Some("plasma") => "kde",
        Some("unity") => "gnome",
        found => found.unwrap_or(""),
    }
}

pub fn wayland() -> bool {
    env("XDG_SESSION_TYPE").as_deref() == Some("wayland") || env("WAYLAND_DISPLAY").is_some()
}

pub fn x11() -> bool {
    env("DISPLAY").is_some() && !wayland()
}

pub fn package_manager() -> &'static str {
    static NAME: LazyLock<&'static str> = LazyLock::new(|| {
        ["rpm-ostree", "transactional-update", "apt-get", "dnf", "pacman", "zypper", "xbps-install", "apk", "emerge", "eopkg"]
            .into_iter()
            .find(|pm| has(pm))
            .unwrap_or("")
    });
    *NAME
}

/// Готовая команда установки для текущего дистрибутива.
pub fn install_hint(tool: &str) -> String {
    install_line(package(tool, package_manager()))
}

/// Как называется пакет с этой программой.
pub fn package<'a>(tool: &'a str, pm: &str) -> &'a str {
    match (tool, pm) {
        ("parec" | "paplay", "pacman") => "libpulse",
        ("parec" | "paplay", "emerge") => "media-libs/libpulse",
        ("parec" | "paplay", _) => "pulseaudio-utils",
        ("arecord", "emerge") => "media-sound/alsa-utils",
        ("arecord", _) => "alsa-utils",
        ("wl-copy" | "wl-paste", "emerge") => "gui-apps/wl-clipboard",
        ("wl-copy" | "wl-paste", _) => "wl-clipboard",
        ("wpctl", "emerge") => "media-video/wireplumber",
        ("wpctl", _) => "wireplumber",
        ("ffplay", "emerge") => "media-video/ffmpeg",
        ("ffplay", _) => "ffmpeg",
        ("xclip", "emerge") => "x11-misc/xclip",
        ("xdg-open", "emerge") => "x11-misc/xdg-utils",
        ("xdg-open", _) => "xdg-utils",
        ("nmcli", "dnf" | "rpm-ostree" | "zypper" | "transactional-update" | "xbps-install") => "NetworkManager",
        ("nmcli", "pacman") => "networkmanager",
        ("nmcli", "apk") => "networkmanager-cli",
        ("nmcli", "emerge") => "net-misc/networkmanager",
        ("nmcli", _) => "network-manager",
        ("grim", "emerge") => "gui-apps/grim",
        ("scrot", "emerge") => "media-gfx/scrot",
        (tool, _) => tool,
    }
}

pub fn install_line(package: &str) -> String {
    let install = match package_manager() {
        "apt-get" => "sudo apt-get install",
        "dnf" => "sudo dnf install",
        "pacman" => "sudo pacman -S",
        "zypper" => "sudo zypper install",
        "xbps-install" => "sudo xbps-install",
        "apk" => "sudo apk add",
        "emerge" => "sudo emerge",
        "eopkg" => "sudo eopkg install",
        "rpm-ostree" => "rpm-ostree install",
        "transactional-update" => "sudo transactional-update pkg install",
        _ => "установите пакет",
    };
    format!("{install} {package}")
}

/// Первая найденная программа из списка или понятная ошибка с командой установки.
pub fn need(tools: &[&'static str], what: &str) -> Res<&'static str> {
    if demo() {
        return Ok(tools[0]);
    }
    tools.iter().copied().find(|tool| has(tool)).ok_or_else(|| {
        Fail(format!("{what}: не хватает программы. Поставьте её так: {}", install_hint(tools[0])))
    })
}

/// Команда, код возврата которой не важен. Программы нет или она зависла — пустая строка.
pub fn quiet(argv: &[&str]) -> String {
    if demo() {
        demo_note(argv.join(" "));
        return String::new();
    }
    finish(argv, None, Duration::from_secs(8)).map(|done| done.out).unwrap_or_default()
}

/// Запускает поток с именем: так его видно в журнале и отладчике.
pub fn thread(name: &str, body: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(body) {
        log!("поток {name} не запущен: {e}");
    }
}

/// Сведения о дистрибутиве из os-release: `ID`, `PRETTY_NAME` и другие.
pub fn distro(key: &str) -> String {
    static INFO: LazyLock<Vec<(String, String)>> = LazyLock::new(|| {
        let text = ["/etc/os-release", "/usr/lib/os-release"].iter().find_map(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let pairs = text.lines().filter_map(|line| line.split_once('='));
        pairs.map(|(k, v)| (k.to_string(), v.trim().trim_matches(['"', '\'']).to_string())).collect()
    });
    INFO.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or_default()
}

/// `~/папка` → полный путь.
pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix('~') {
        Some("") => home(),
        Some(rest) if rest.starts_with('/') => home().join(&rest[1..]),
        _ => PathBuf::from(path),
    }
}

/// Процентное кодирование для адресов.
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { out.push(b.into()) } else { out += &format!("%{b:02X}") }
    }
    out
}

pub fn url_decode(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())).flatten();
        out.push(code.unwrap_or(bytes[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Флажок, которого можно ждать: «остановись», «настройки сменились».
#[derive(Default)]
pub struct Flag {
    up: Mutex<bool>,
    turn: std::sync::Condvar,
}

impl Flag {
    pub fn set(&self) {
        *self.up.lock().unwrap() = true;
        self.turn.notify_all();
    }

    pub fn clear(&self) {
        *self.up.lock().unwrap() = false;
    }

    pub fn is_set(&self) -> bool {
        *self.up.lock().unwrap()
    }

    /// Ждёт не дольше указанного и говорит, поднят ли флажок.
    pub fn wait(&self, time: Duration) -> bool {
        let up = self.up.lock().unwrap();
        *self.turn.wait_timeout_while(up, time, |up| !*up).unwrap().0
    }
}

/// Аргумент для оболочки: в кавычках, если без них он значил бы что-то другое.
pub fn quote(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c);
    if !text.is_empty() && text.chars().all(plain) { text.into() } else { format!("'{}'", text.replace('\'', r#"'"'"'"#)) }
}

pub fn join(argv: &[String]) -> String {
    argv.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}
