//! Буфер обмена в X11 и Wayland.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xfixes::{ConnectionExt as _, SelectionEventMask};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, WindowClass};

use super::x11::{Display, problem};
use crate::dbus::{self, Place};
use crate::sys::{Fail, Res, demo, demo_note, desktop, fail, has, need, quiet, thread, wayland, x11};

/// Так менеджеры паролей помечают скопированный пароль.
const SECRET: &str = "x-kde-passwordManagerHint";
const KLIPPER: Place = ("org.kde.klipper", "/klipper", "org.kde.klipper.klipper");
/// Свои временные записи, которым не место в истории.
static PASSING: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

pub type Stop = Box<dyn Fn() + Send + Sync>;

pub fn read() -> Res<String> {
    if wayland() && has("wl-paste") {
        return Ok(quiet(&["wl-paste", "--no-newline", "--type", "text"]));
    }
    if has("xclip") {
        return Ok(quiet(&["xclip", "-selection", "clipboard", "-o"]));
    }
    if has("xsel") {
        return Ok(quiet(&["xsel", "--clipboard", "--output"]));
    }
    match dbus::call(KLIPPER, "getClipboardContents", &[]) {
        Ok(body) => Ok(body.first().map(|t| t.str().to_string()).unwrap_or_default()),
        Err(_) => need(&[if wayland() { "wl-paste" } else { "xclip" }], "Буфер обмена").map(|_| String::new()),
    }
}

/// `passing` — запись нужна на мгновение, чтобы вставить текст, в историю она не попадёт.
pub fn write(text: &str, passing: bool) -> Res<()> {
    if passing {
        PASSING.lock().unwrap().get_or_insert_default().insert(text.into(), Instant::now() + Duration::from_secs(3));
    }
    if demo() {
        demo_note(format!("скопировать «{}»", text.chars().take(60).collect::<String>()));
        return Ok(());
    }
    let argv: &[&str] = if wayland() && has("wl-copy") {
        &["wl-copy"]
    } else if has("xclip") {
        &["xclip", "-selection", "clipboard", "-i"]
    } else if has("xsel") {
        &["xsel", "--clipboard", "--input"]
    } else {
        if dbus::call(KLIPPER, "setClipboardContents", &[text.into()]).is_ok() {
            return Ok(());
        }
        return need(&[if wayland() { "wl-copy" } else { "xclip" }], "Буфер обмена").map(drop);
    };
    // Эти программы остаются в фоне, чтобы отдавать содержимое, поэтому ждать их вывода нельзя
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| Fail(format!("{}: {e}", argv[0])))?;
    let sent = child.stdin.take().map(|mut pipe| pipe.write_all(text.as_bytes()));
    // Копия сразу уходит в фон, а сама программа завершается: ждём её, чтобы текст точно был на месте
    let until = Instant::now() + Duration::from_secs(5);
    while matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
    match sent {
        Some(Err(e)) => fail(format!("{}: {e}", argv[0])),
        _ => Ok(()),
    }
}

// --- наблюдение -------------------------------------------------------------

type OnText = Arc<dyn Fn(String) + Send + Sync>;

/// Сообщает о каждом скопированном тексте. Возвращает, откуда он берётся, и как прекратить.
pub fn watch(on_text: impl Fn(String) + Send + Sync + 'static) -> Res<(&'static str, Stop)> {
    let got: OnText = Arc::new(move |text: String| {
        let now = Instant::now();
        let mine = PASSING.lock().unwrap().as_mut().is_some_and(|passing| {
            passing.retain(|_, until| *until > now);
            passing.contains_key(&text)
        });
        if !text.is_empty() && !mine {
            on_text(text);
        }
    });
    if desktop() == "kde" && klipper_tells() {
        return Ok((KLIPPER.0, watch_klipper(got)?));
    }
    if wayland() {
        if desktop() == "gnome" {
            return fail("GNOME не показывает программам чужой буфер обмена, поэтому историю вести не получится");
        }
        need(&["wl-paste"], "История буфера")?;
        return Ok(("wl-paste", watch_wayland(got)?));
    }
    if x11() {
        return Ok(("X11", watch_x11(got)?));
    }
    fail("Нет графического сеанса")
}

/// Сообщает ли Klipper об изменениях: в Plasma 5 не сообщал. Если он ещё не запустился, то дождёмся его.
fn klipper_tells() -> bool {
    let place = (KLIPPER.0, KLIPPER.1, "org.freedesktop.DBus.Introspectable");
    dbus::call(place, "Introspect", &[]).map_or(true, |b| b.first().is_some_and(|t| t.str().contains("clipboardHistoryUpdated")))
}

/// Почему история может не пополняться, хотя наблюдение включено.
pub fn trouble(source: &str) -> &'static str {
    if source == KLIPPER.0 && !dbus::available(source) {
        return "Виджет «Буфер обмена» в системном лотке KDE выключен, поэтому история не пополняется. Включите его в настройках лотка.";
    }
    ""
}

/// Klipper сам пропускает пароли из менеджеров паролей.
fn watch_klipper(got: OnText) -> Res<Stop> {
    let rule = "type='signal',sender='org.kde.klipper',interface='org.kde.klipper.klipper',member='clipboardHistoryUpdated'";
    let listener = super::kwin::listen(&[rule.into()], move |name, _| {
        if name != "clipboardHistoryUpdated" {
            return;
        }
        match dbus::call(KLIPPER, "getClipboardContents", &[]) {
            // «▨ » — так Klipper подписывает картинки
            Ok(body) => body.first().map(|t| t.str()).filter(|t| !t.starts_with("▨ ")).into_iter().for_each(|t| got(t.into())),
            Err(e) => debug!("буфер не прочитан: {e}"),
        }
    })?;
    Ok(Box::new(move || listener.close()))
}

fn watch_wayland(got: OnText) -> Res<Stop> {
    let mut child = Command::new("wl-paste")
        .args(["--watch", "echo"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Fail(format!("wl-paste: {e}")))?;
    std::thread::sleep(Duration::from_millis(300));
    if !matches!(child.try_wait(), Ok(None)) {
        let done = child.wait_with_output().map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string()).unwrap_or_default();
        return fail(format!(
            "Окружение не показывает программам чужой буфер обмена: {}",
            done.lines().last().unwrap_or("wl-paste завершился")
        ));
    }
    let events = BufReader::new(child.stdout.take().unwrap());
    thread("clipboard", move || {
        for _ in events.lines().map_while(Result::ok) {
            let types = quiet(&["wl-paste", "--list-types"]);
            if types.contains("text") && !types.contains(SECRET) {
                got(quiet(&["wl-paste", "--no-newline", "--type", "text"]));
            }
        }
    });
    let child = Mutex::new(child);
    Ok(Box::new(move || {
        let mut child = child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }))
}

fn watch_x11(got: OnText) -> Res<Stop> {
    let display = Display::open()?;
    let conn = &display.conn;
    if conn.xfixes_query_version(5, 0).map_err(problem)?.reply().is_err() {
        return fail("У X-сервера нет расширения XFIXES");
    }
    let window = conn.generate_id().map_err(problem)?;
    let look = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    conn.create_window(0, window, display.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &look).map_err(problem)?;
    let [board, targets, utf8, secret, incr, place, stop] =
        ["CLIPBOARD", "TARGETS", "UTF8_STRING", SECRET, "INCR", "JARVIS_CLIPBOARD", "JARVIS_STOP"].map(|n| display.atom(n));
    let (board, targets, utf8, secret, incr, place, stop) = (board?, targets?, utf8?, secret?, incr?, place?, stop?);
    conn.xfixes_select_selection_input(window, board, SelectionEventMask::SET_SELECTION_OWNER).map_err(problem)?;
    display.sync()?;
    let display = Arc::new(display);
    let shared = display.clone();
    thread("clipboard", move || {
        let conn = &shared.conn;
        let done = (|| -> Result<(), Box<dyn std::error::Error>> {
            loop {
                match conn.wait_for_event()? {
                    Event::ClientMessage(m) if m.type_ == stop => return Ok(()),
                    Event::XfixesSelectionNotify(e) if e.owner != 0 => {
                        conn.convert_selection(window, board, targets, place, 0u32)?;
                    }
                    Event::SelectionNotify(e) if e.property != 0 => {
                        let prop = conn.get_property(true, window, e.property, AtomEnum::ANY, 0, 1 << 22)?.reply()?;
                        if e.target == targets {
                            let kinds: Vec<u32> = prop.value32().into_iter().flatten().collect();
                            if kinds.contains(&utf8) && !kinds.contains(&secret) {
                                conn.convert_selection(window, board, utf8, place, 0u32)?;
                            }
                        } else if prop.type_ != incr {
                            // INCR — очень длинный текст, такой не храним
                            got(String::from_utf8_lossy(&prop.value).into_owned());
                        }
                    }
                    _ => {}
                }
                conn.flush()?;
            }
        })();
        if let Err(e) = done {
            log!("наблюдение за буфером обмена прервалось: {e}");
        }
    });
    Ok(Box::new(move || {
        let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, window, stop, [0u32; 5]);
        let _ = display.conn.send_event(false, window, EventMask::NO_EVENT, event);
        let _ = display.conn.flush();
    }))
}
