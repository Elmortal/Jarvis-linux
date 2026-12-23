//! Клавиши, которые работают в любом окне, и наблюдение за тем, какое окно сейчас активно.
//!
//! KDE: kglobalaccel и скрипт KWin (одинаково в Wayland и X11). Остальные окружения в X11:
//! XGrabKey. В прочих окружениях на Wayland программа не может занять клавишу сама, и `open`
//! вернёт `None`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use indexmap::IndexMap;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt as _, CreateWindowAux, EventMask, GrabMode, ModMask, Window, WindowClass,
};

use super::x11::{Display, problem};
use super::{keys, kwin};
use crate::dbus::{self, Arg, Listener};
use crate::sys::{Res, demo, desktop, thread, x11};

pub type OnPress = Box<dyn Fn(&str) + Send + Sync>;
pub type OnWindow = Box<dyn Fn(String, String) + Send + Sync>;
/// Сочетание → зачем оно.
pub type Wanted = IndexMap<String, String>;
/// Сочетание → почему его не удалось занять.
pub type Problems = HashMap<String, String>;

pub trait Backend: Send + Sync {
    fn title(&self) -> &'static str;
    /// Оставляет занятыми ровно эти сочетания.
    fn set(&self, wanted: &Wanted) -> Res<Problems>;
    fn close(&self);
}

pub fn open(on_press: OnPress, on_window: OnWindow) -> Res<Option<Box<dyn Backend>>> {
    if demo() {
        return Ok(None);
    }
    if desktop() == "kde" {
        return Ok(Some(Box::new(Kde::open(on_press, on_window)?)));
    }
    if x11() {
        return Ok(Some(Box::new(X11::open(on_press, on_window)?)));
    }
    Ok(None)
}

// --- KDE --------------------------------------------------------------------

const MODS: [(u16, u32); 4] = [(keys::CTRL, 0x0400_0000), (keys::SHIFT, 0x0200_0000), (keys::ALT, 0x0800_0000), (keys::SUPER, 0x1000_0000)];
const KEYPAD: u32 = 0x2000_0000;
#[rustfmt::skip]
const QT: &[(&str, u32)] = &[
    ("esc", 0x0100_0000), ("tab", 0x0100_0001), ("backspace", 0x0100_0003), ("enter", 0x0100_0004), ("insert", 0x0100_0006), ("delete", 0x0100_0007),
    ("pause", 0x0100_0008), ("print", 0x0100_0009), ("home", 0x0100_0010), ("end", 0x0100_0011), ("left", 0x0100_0012), ("up", 0x0100_0013),
    ("right", 0x0100_0014), ("down", 0x0100_0015), ("pageup", 0x0100_0016), ("pagedown", 0x0100_0017), ("capslock", 0x0100_0024), ("numlock", 0x0100_0025),
    ("scrolllock", 0x0100_0026), ("menu", 0x0100_0055), ("space", 0x20), ("volumedown", 0x0100_0070), ("mute", 0x0100_0071), ("volumeup", 0x0100_0072),
    ("prev", 0x0100_0082), ("next", 0x0100_0083), ("playpause", 0x0100_0086),
];
#[rustfmt::skip]
const NUMPAD: &[(&str, u32)] = &[
    ("num.", 0x2E), ("num/", 0x2F), ("num*", 0x2A), ("numminus", 0x2D), ("numplus", 0x2B), ("numenter", 0x0100_0005),
];
// С Shift клавиша даёт другой знак, а в русской раскладке без Ctrl — другую букву. KWin сравнивает
// именно знаки, поэтому одному сочетанию отвечает несколько записей.
const SHIFTED: [(&str, &str); 2] = [("1234567890-=[];',./\\`", "!@#$%^&*()_+{}:\"<>?|~"), ("1234567890", "!\"№;%:?*()")];
const RUSSIAN: (&str, &str) = ("qwertyuiop[]asdfghjkl;'zxcvbnm,.`", "ЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮЁ");

fn across((from, to): (&str, &str), c: char) -> Option<u32> {
    to.chars().nth(from.chars().position(|f| f == c)?).map(u32::from)
}

pub fn qt_codes(combo: &str) -> Res<Vec<u32>> {
    let codes = keys::parse(combo)?;
    let modifier = |key: u16| MODS.iter().find(|(c, _)| *c == key).map_or(0, |(_, bit)| *bit);
    let mods: u32 = codes.iter().map(|c| modifier(*c)).sum();
    let name = combo.rsplit('+').next().unwrap_or_default();
    let find = |table: &[(&str, u32)]| table.iter().find(|(key, _)| *key == name).map(|(_, code)| *code);
    if let Some(digit) = name.strip_prefix("num").and_then(|n| n.parse::<u32>().ok()) {
        return Ok(vec![mods | KEYPAD | (0x30 + digit)]);
    }
    if let Some(code) = find(NUMPAD) {
        return Ok(vec![mods | KEYPAD | code]);
    }
    if let Some(code) = find(QT) {
        return Ok(vec![mods | code]);
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return Ok(vec![mods | (0x0100_0030 + n - 1)]);
    }
    let c = match name {
        "minus" => '-',
        "equal" => '=',
        name => name.chars().next().unwrap_or(' '),
    };
    let mut out = vec![mods | u32::from(c.to_ascii_uppercase())];
    let mut add = |code: Option<u32>| out.extend(code.filter(|c| !out.contains(c)));
    let shift = modifier(keys::SHIFT);
    if mods & shift != 0 {
        SHIFTED.iter().for_each(|table| add(across(*table, c).map(|c| (mods & !shift) | c)));
    }
    if mods & modifier(keys::CTRL) == 0 {
        add(across(RUSSIAN, c).map(|c| mods | c));
    }
    Ok(out)
}

const COMPONENT: &str = "jarvis-linux";
const ACCEL: dbus::Place = ("org.kde.kglobalaccel", "/kglobalaccel", "org.kde.KGlobalAccel");
const OURS: dbus::Place = ("org.kde.kglobalaccel", "/component/jarvis_linux", "org.kde.kglobalaccel.Component");

struct KdeState {
    on_press: OnPress,
    on_window: OnWindow,
    keys: Mutex<Wanted>,
    address: OnceLock<String>,
}

struct Kde {
    state: Arc<KdeState>,
    listener: Listener,
}

impl Kde {
    fn open(on_press: OnPress, on_window: OnWindow) -> Res<Kde> {
        let state = Arc::new(KdeState { on_press, on_window, keys: Mutex::default(), address: OnceLock::new() });
        let rules = [
            format!("type='signal',interface='{}',member='globalShortcutPressed',path='{}'", OURS.2, OURS.1),
            dbus::owner_changed("org.kde.KWin"),
            dbus::owner_changed(ACCEL.0),
        ];
        let shared = state.clone();
        let listener = kwin::listen(&rules, move |name, body| KdeState::got(&shared, name, body))?;
        let _ = state.address.set(listener.address.clone());
        forget()?;
        state.watch()?;
        Ok(Kde { state, listener })
    }
}

/// Убирает клавиши, оставшиеся от прошлого запуска, если он закончился сбоем.
fn forget() -> Res<()> {
    let Ok(names) = dbus::call(OURS, "shortcutNames", &[]) else { return Ok(()) }; // такой записи ещё не было
    names.first().map(Arg::items).unwrap_or_default().iter().try_for_each(|name| unregister(name.str()))
}

fn unregister(name: &str) -> Res<()> {
    dbus::call(ACCEL, "unregister", &[COMPONENT.into(), name.into()]).map(drop)
}

impl KdeState {
    fn watch(&self) -> Res<()> {
        let address = self.address.get().map(String::as_str).unwrap_or_default();
        let tell = kwin::js(address, "window", &[r#"w ? String(w.resourceClass) : """#, r#"w ? String(w.caption) : """#]);
        kwin::load_script(
            "jarvis-window",
            &format!(
                r#"
function tell(w) {{ {tell} }}
(workspace.windowActivated || workspace.clientActivated).connect(tell);
tell("activeWindow" in workspace ? workspace.activeWindow : workspace.activeClient);
"#
            ),
        )
    }

    fn got(state: &Arc<KdeState>, name: &str, body: &[Arg]) {
        let text = |i: usize| body.get(i).map(Arg::str).unwrap_or_default();
        match name {
            "window" => (state.on_window)(text(0).into(), text(1).into()),
            "globalShortcutPressed" => {
                if text(0) == COMPONENT && state.keys.lock().unwrap().contains_key(text(1)) {
                    (state.on_press)(text(1));
                }
            }
            "NameOwnerChanged" if !text(2).is_empty() && text(1).is_empty() => {
                // KWin или служба клавиш перезапустились и всё забыли
                let (state, service) = (state.clone(), text(0).to_string());
                thread("shortcuts", move || {
                    std::thread::sleep(Duration::from_millis(1500));
                    let restored = if service == "org.kde.KWin" { state.watch() } else { Ok(()) };
                    let wanted = std::mem::take(&mut *state.keys.lock().unwrap());
                    if let Err(e) = restored.and_then(|()| state.set(&wanted)) {
                        log!("клавиши не восстановлены: {e}");
                    }
                });
            }
            _ => {}
        }
    }

    fn set(&self, wanted: &Wanted) -> Res<Problems> {
        let mut problems = Problems::new();
        let mut keys = self.keys.lock().unwrap();
        for combo in keys.keys().filter(|c| !wanted.contains_key(*c)).cloned().collect::<Vec<_>>() {
            unregister(&combo)?;
            keys.shift_remove(&combo);
        }
        for (combo, title) in wanted {
            if keys.contains_key(combo) {
                continue;
            }
            let codes = qt_codes(combo)?;
            let sequence = |code: &u32| Arg::Struct(vec![Arg::Array("i".into(), [*code as i32, 0, 0, 0].map(Arg::I32).into())]);
            let sequences: Vec<Arg> = codes.iter().map(sequence).collect();
            let first = Arg::Array("(ai)".into(), vec![sequences[0].clone()]);
            if !dbus::call(ACCEL, "globalShortcutAvailable", &[first, COMPONENT.into()])?.first().is_some_and(Arg::is_true) {
                problems.insert(combo.clone(), "сочетание занято системой или другой программой".into());
                continue;
            }
            let action = Arg::strings([COMPONENT, combo, "Jarvis", if title.is_empty() { combo } else { title }]);
            dbus::call(ACCEL, "doRegister", std::slice::from_ref(&action))?;
            // 2 | 4 — сразу включить, не читая старое
            dbus::call(ACCEL, "setShortcutKeys", &[action, Arg::Array("(ai)".into(), sequences), Arg::U32(6)])?;
            keys.insert(combo.clone(), title.clone());
        }
        Ok(problems)
    }
}

impl Backend for Kde {
    fn title(&self) -> &'static str {
        "KDE Plasma"
    }

    fn set(&self, wanted: &Wanted) -> Res<Problems> {
        self.state.set(wanted)
    }

    fn close(&self) {
        if let Err(e) = self.state.set(&Wanted::new()).and_then(|_| kwin::unload_script("jarvis-window")) {
            debug!("клавиши не освобождены: {e}");
        }
        self.listener.close();
    }
}

// --- X11 --------------------------------------------------------------------

/// Caps Lock и Num Lock не должны мешать.
const LOCKS: [u16; 4] = [0, 2, 16, 18];

struct XState {
    display: Display,
    window: Window,
    stop: u32,
    /// Сочетание → код клавиши и модификаторы.
    keys: Mutex<IndexMap<String, (u8, u16)>>,
}

struct X11(Arc<XState>);

impl X11 {
    fn open(on_press: OnPress, on_window: OnWindow) -> Res<X11> {
        let display = Display::open()?;
        let conn = &display.conn;
        let look = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        conn.change_window_attributes(display.root, &look).map_err(problem)?;
        let window = conn.generate_id().map_err(problem)?;
        conn.create_window(0, window, display.root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new()).map_err(problem)?;
        let (stop, active) = (display.atom("JARVIS_STOP")?, display.atom("_NET_ACTIVE_WINDOW")?);
        display.sync()?;
        let state = Arc::new(XState { display, window, stop, keys: Mutex::default() });
        let shared = state.clone();
        thread("shortcuts", move || {
            let tell = || match shared.display.active() {
                Some(w) => on_window(shared.display.class(w), shared.display.title(w)),
                None => on_window(String::new(), String::new()),
            };
            tell();
            let mut released: HashMap<u8, u32> = HashMap::new();
            loop {
                match shared.display.conn.wait_for_event() {
                    Ok(Event::ClientMessage(m)) if m.type_ == shared.stop => break,
                    Ok(Event::PropertyNotify(e)) if e.atom == active => tell(),
                    Ok(Event::KeyRelease(e)) => drop(released.insert(e.detail, e.time)),
                    // Автоповтор приходит парами «отпущена, нажата» с одним временем
                    Ok(Event::KeyPress(e)) if e.time.wrapping_sub(released.get(&e.detail).copied().unwrap_or(0)) > 2 => {
                        let mods = u16::from(e.state) & 0b100_1101;
                        let found = shared.keys.lock().unwrap().iter().find(|(_, key)| **key == (e.detail, mods)).map(|(c, _)| c.clone());
                        if let Some(combo) = found {
                            on_press(&combo);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        log!("X-сервер закрыл соединение, клавиши не работают: {e}");
                        break;
                    }
                }
            }
        });
        Ok(X11(state))
    }
}

impl Backend for X11 {
    fn title(&self) -> &'static str {
        "X11"
    }

    fn set(&self, wanted: &Wanted) -> Res<Problems> {
        let XState { display, keys, .. } = &*self.0;
        let conn = &display.conn;
        let mut keys = keys.lock().unwrap();
        let mut problems = Problems::new();
        let release = |code: u8, mods: u16| -> Res<()> {
            LOCKS.iter().try_for_each(|lock| conn.ungrab_key(code, display.root, ModMask::from(mods | lock)).map(drop).map_err(problem))
        };
        for combo in keys.keys().filter(|c| !wanted.contains_key(*c)).cloned().collect::<Vec<_>>() {
            if let Some((code, mods)) = keys.shift_remove(&combo) {
                release(code, mods)?;
            }
        }
        for combo in wanted.keys() {
            if keys.contains_key(combo) {
                continue;
            }
            let codes = keys::parse(combo)?;
            let mask = |code: u16| match code {
                keys::CTRL => 4,
                keys::SHIFT => 1,
                keys::ALT => 8,
                keys::SUPER => 64,
                _ => 0,
            };
            let mods: u16 = codes.iter().map(|c| mask(*c)).sum();
            let Some(code) = codes.iter().find(|c| mask(**c) == 0).map(|c| *c as u8 + 8) else { continue };
            let mut taken = false;
            for lock in LOCKS {
                let ask = conn.grab_key(false, display.root, ModMask::from(mods | lock), code, GrabMode::ASYNC, GrabMode::ASYNC);
                taken |= ask.map_err(problem)?.check().is_err();
            }
            if taken {
                release(code, mods)?;
                problems.insert(combo.clone(), "сочетание занято другой программой".into());
            } else {
                keys.insert(combo.clone(), (code, mods));
            }
        }
        display.sync()?;
        Ok(problems)
    }

    fn close(&self) {
        let _ = self.set(&Wanted::new());
        let XState { display, window, stop, .. } = &*self.0;
        let _ = display.conn.send_event(false, *window, EventMask::NO_EVENT, ClientMessageEvent::new(32, *window, *stop, [0u32; 5]));
        let _ = display.sync();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kde_codes() {
        assert_eq!(qt_codes("ctrl+alt+k").unwrap(), [0x0C00_004B]);
        assert_eq!(qt_codes("super+z").unwrap(), [0x1000_005A, 0x1000_0000 | 'Я' as u32]);
        assert_eq!(qt_codes("shift+2").unwrap(), [0x0200_0032, '@' as u32, '"' as u32]);
        assert_eq!(qt_codes("f13").unwrap(), [0x0100_003C]);
        assert_eq!(qt_codes("num5").unwrap(), [0x2000_0035]);
        assert_eq!(qt_codes("numlock").unwrap(), [0x0100_0025]);
        assert_eq!(qt_codes("minus").unwrap(), [0x2D]);
    }
}
