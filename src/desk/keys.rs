//! Нажатия клавиш и мышь.
//!
//! Основной способ — /dev/uinput: виртуальная клавиатура на уровне ядра. Он одинаково работает
//! в X11 и в любом Wayland-окружении, но требует доступа к устройству (его выдаёт правило udev
//! из установщика). В Plasma 6.8 и новее доступ не нужен: клавиши принимает сам KWin. Если
//! доступа нет, в X11 используем расширение XTEST.

use std::fs::{File, OpenOptions};
use std::io::{Error, Result as Io, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xtest::ConnectionExt as _;

use super::clipboard;
use super::kwin_input::{self, FakeInput};
use super::x11::Display;
use crate::sys::{Fail, Res, demo, demo_note, fail, has, run_with, wayland, x11};

/// Имена клавиш и их коды в ядре. У одного кода первым идёт основное имя.
#[rustfmt::skip]
const KEYS: &[(&str, u16)] = &[
    ("esc", 1), ("1", 2), ("2", 3), ("3", 4), ("4", 5), ("5", 6), ("6", 7), ("7", 8), ("8", 9), ("9", 10), ("0", 11),
    ("minus", 12), ("equal", 13), ("plus", 13), ("backspace", 14), ("tab", 15), ("q", 16), ("w", 17), ("e", 18), ("r", 19), ("t", 20),
    ("y", 21), ("u", 22), ("i", 23), ("o", 24), ("p", 25), ("[", 26), ("]", 27), ("enter", 28), ("ctrl", 29), ("a", 30),
    ("s", 31), ("d", 32), ("f", 33), ("g", 34), ("h", 35), ("j", 36), ("k", 37), ("l", 38), (";", 39), ("'", 40), ("`", 41),
    ("shift", 42), ("\\", 43), ("z", 44), ("x", 45), ("c", 46), ("v", 47), ("b", 48), ("n", 49), ("m", 50), (",", 51),
    (".", 52), ("/", 53), ("alt", 56), ("space", 57), ("capslock", 58), ("f1", 59), ("f2", 60), ("f3", 61), ("f4", 62),
    ("f5", 63), ("f6", 64), ("f7", 65), ("f8", 66), ("f9", 67), ("f10", 68), ("f11", 87), ("f12", 88), ("home", 102),
    ("up", 103), ("pageup", 104), ("left", 105), ("right", 106), ("end", 107), ("down", 108), ("pagedown", 109),
    ("insert", 110), ("delete", 111), ("mute", 113), ("volumedown", 114), ("volumeup", 115), ("super", 125),
    ("win", 125), ("menu", 127), ("playpause", 164), ("next", 163), ("prev", 165), ("print", 99),
    ("numlock", 69), ("scrolllock", 70), ("pause", 119), ("<", 86), ("rightctrl", 97), ("rightshift", 54), ("altgr", 100), ("rightsuper", 126),
    ("num0", 82), ("num1", 79), ("num2", 80), ("num3", 81), ("num4", 75), ("num5", 76), ("num6", 77), ("num7", 71), ("num8", 72), ("num9", 73),
    ("num.", 83), ("numenter", 96), ("num/", 98), ("num*", 55), ("numminus", 74), ("numplus", 78),
    ("f13", 183), ("f14", 184), ("f15", 185), ("f16", 186), ("f17", 187), ("f18", 188), ("f19", 189), ("f20", 190), ("f21", 191), ("f22", 192),
    ("f23", 193), ("f24", 194),
];
const ALIASES: &[(&str, &str)] = &[
    ("control", "ctrl"),
    ("meta", "super"),
    ("return", "enter"),
    ("escape", "esc"),
    ("del", "delete"),
    ("pgup", "pageup"),
    ("pgdn", "pagedown"),
    ("", "plus"),
];
#[rustfmt::skip]
const SHOWN: &[(&str, &str)] = &[
    ("esc", "Esc"), ("ctrl", "Ctrl"), ("shift", "Shift"), ("alt", "Alt"), ("super", "Meta"), ("enter", "Enter"), ("space", "Пробел"), ("tab", "Tab"),
    ("backspace", "Backspace"), ("delete", "Delete"), ("insert", "Insert"), ("capslock", "Caps Lock"), ("up", "↑"), ("down", "↓"), ("left", "←"), ("right", "→"),
    ("pageup", "Page Up"), ("pagedown", "Page Down"), ("home", "Home"), ("end", "End"), ("print", "Print Screen"), ("pause", "Pause"), ("menu", "Menu"),
    ("minus", "−"), ("equal", "="), ("numminus", "Num −"), ("numplus", "Num +"), ("rightctrl", "Ctrl"), ("rightshift", "Shift"), ("rightsuper", "Meta"), ("altgr", "Alt Gr"),
    ("playpause", "Пауза"), ("next", "Следующий трек"), ("prev", "Предыдущий трек"), ("mute", "Без звука"), ("volumeup", "Громче"), ("volumedown", "Тише"),
    ("numlock", "Num Lock"), ("scrolllock", "Scroll Lock"),
];
const BUTTONS: &[(&str, u16, &str)] = &[
    ("left", 0x110, "левая кнопка мыши"),
    ("right", 0x111, "правая кнопка мыши"),
    ("middle", 0x112, "колёсико"),
    ("side", 0x113, "боковая кнопка мыши"),
    ("extra", 0x114, "вторая боковая кнопка"),
];
/// Макрос может содержать любую клавишу, кроме тех, на которые systemd отвечает выключением и сном.
const POWER: [u16; 4] = [116, 142, 143, 205];
pub const CTRL: u16 = 29;
pub const SHIFT: u16 = 42;
pub const ALT: u16 = 56;
pub const SUPER: u16 = 125;
/// Порядок, в котором модификаторы пишутся в сочетании.
const MODIFIERS: [u16; 8] = [CTRL, 97, ALT, 100, SHIFT, 54, SUPER, 126];

pub fn is_modifier(code: u16) -> bool {
    MODIFIERS.contains(&code)
}

pub fn parse(combo: &str) -> Res<Vec<u16>> {
    let mut codes = Vec::new();
    for part in combo.to_lowercase().replace(' ', "").split('+') {
        let part = ALIASES.iter().find(|(from, _)| *from == part).map_or(part, |(_, to)| to);
        let Some((_, code)) = KEYS.iter().find(|(name, _)| *name == part) else { return fail(format!("Не знаю клавишу «{part}»")) };
        if !codes.contains(code) {
            codes.push(*code);
        }
    }
    Ok(codes)
}

fn name(code: u16) -> Option<&'static str> {
    KEYS.iter().find(|(_, c)| *c == code).map(|(name, _)| *name)
}

/// Подпись клавиши или кнопки для людей.
pub fn shown(code: u16) -> String {
    if let Some((.., title)) = BUTTONS.iter().find(|b| b.1 == code) {
        return (*title).into();
    }
    let Some(name) = name(code) else { return format!("клавиша {code}") };
    if let Some((_, title)) = SHOWN.iter().find(|(key, _)| *key == name) {
        return (*title).into();
    }
    let title = |text: &str| {
        let mut chars = text.chars();
        chars.next().map(|c| c.to_uppercase().chain(chars).collect::<String>()).unwrap_or_default()
    };
    match name.strip_prefix("num") {
        Some(rest) => format!("Num {}", title(rest)),
        None if name.len() < 4 => name.to_uppercase(),
        None => title(name),
    }
}

/// Приводит сочетание к одному виду: «Shift + CTRL + t» → «ctrl+shift+t».
pub fn combo(text: &str) -> Res<String> {
    let codes = parse(text)?;
    let main: Vec<u16> = codes.iter().copied().filter(|c| !is_modifier(*c)).collect();
    let [main] = main[..] else {
        return fail("В сочетании должна быть одна обычная клавиша, например ctrl+alt+k или f6");
    };
    let left = |c: u16| match c {
        97 => CTRL,
        54 => SHIFT,
        126 => SUPER,
        c => c,
    };
    let mods = MODIFIERS.iter().filter(|m| codes.iter().any(|c| is_modifier(*c) && left(*c) == **m));
    Ok(mods.chain([&main]).filter_map(|c| name(*c)).collect::<Vec<_>>().join("+"))
}

// --- устройства -------------------------------------------------------------

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: u16 = 2;
const EV_ABS: u16 = 3;
const REL_WHEEL: u16 = 8;
const ABS_MAX: i32 = 65535;

struct Uinput {
    file: File,
    tablet: Option<Box<Uinput>>,
}

impl Uinput {
    fn open(tablet: bool) -> Io<Uinput> {
        let file = OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open("/dev/uinput")?;
        let set = |request: u32, value: u16| {
            // SAFETY: запросы uinput с целым аргументом ничего не читают и не пишут в нашу память
            if unsafe { libc::ioctl(file.as_raw_fd(), request as _, i32::from(value)) } < 0 { Err(Error::last_os_error()) } else { Ok(()) }
        };
        let (evbit, keybit, relbit, absbit, create) = (0x4004_5564, 0x4004_5565, 0x4004_5566, 0x4004_5567, 0x5501);
        let mut limits = [0i32; 256]; // четыре таблицы по 64 оси: максимум, минимум и две погрешности
        set(evbit, EV_KEY)?;
        if tablet {
            // Указатель с координатами, как в виртуальных машинах
            set(evbit, EV_ABS)?;
            for axis in [0, 1] {
                set(absbit, axis)?;
                limits[usize::from(axis)] = ABS_MAX;
            }
        } else {
            set(evbit, EV_REL)?;
            for rel in [0, 1, REL_WHEEL] {
                set(relbit, rel)?;
            }
            for code in (1..249).filter(|c| !POWER.contains(c)) {
                set(keybit, code)?;
            }
        }
        for (_, code, _) in BUTTONS {
            set(keybit, *code)?;
        }
        let mut about = Vec::with_capacity(1116);
        about.extend(if tablet { &b"Jarvis virtual pointer"[..] } else { &b"Jarvis virtual keyboard"[..] });
        about.resize(80, 0);
        for id in [3u16, 0x1D6B, if tablet { 0x0105 } else { 0x0104 }, 1] {
            about.extend(id.to_ne_bytes());
        }
        about.extend(0i32.to_ne_bytes());
        limits.iter().for_each(|v| about.extend(v.to_ne_bytes()));
        (&file).write_all(&about)?;
        set(create, 0)?;
        std::thread::sleep(Duration::from_millis(400)); // композитору нужно время, чтобы заметить новую клавиатуру
        Ok(Uinput { file, tablet: None })
    }

    fn put(&self, kind: u16, code: u16, value: i32) -> Io<()> {
        let mut event = [0u8; size_of::<libc::input_event>()];
        let at = event.len() - 8;
        event[at..at + 2].copy_from_slice(&kind.to_ne_bytes());
        event[at + 2..at + 4].copy_from_slice(&code.to_ne_bytes());
        event[at + 4..].copy_from_slice(&value.to_ne_bytes());
        (&self.file).write_all(&event)
    }

    fn emit(&self, kind: u16, code: u16, value: i32) -> Io<()> {
        self.put(kind, code, value)?;
        self.put(EV_SYN, 0, 0)
    }

    fn move_to(&mut self, x: f64, y: f64, screen: [i64; 4]) -> Io<()> {
        if self.tablet.is_none() {
            self.tablet = Some(Box::new(Uinput::open(true)?));
        }
        let tablet = self.tablet.as_ref().unwrap();
        for (axis, value, start, size) in [(0, x, screen[0], screen[2]), (1, y, screen[1], screen[3])] {
            let share = (value - start as f64) / size.max(1) as f64;
            tablet.put(EV_ABS, axis, (share * f64::from(ABS_MAX)).round().clamp(0.0, f64::from(ABS_MAX)) as i32)?;
        }
        tablet.put(EV_SYN, 0, 0)
    }
}

enum Device {
    Uinput(Uinput),
    XTest(Box<Display>),
    Kwin(FakeInput),
}

const KEY_PRESS: u8 = 2;
const BUTTON_PRESS: u8 = 4;
const MOTION: u8 = 6;

fn fake(display: &Display, kind: u8, detail: u8, x: i16, y: i16) -> Io<()> {
    display.conn.xtest_fake_input(kind, detail, 0, display.root, x, y, 0).map(drop).map_err(Error::other)
}

fn flush(display: &Display) -> Io<()> {
    display.conn.flush().map_err(Error::other)?;
    display.sync().map_err(Error::other)
}

impl Device {
    fn key(&mut self, code: u16, down: bool) -> Io<()> {
        match self {
            Device::Kwin(kwin) => kwin.key(code, down),
            Device::Uinput(it) => it.emit(EV_KEY, code, down.into()),
            Device::XTest(display) => {
                let up = u8::from(!down);
                if code >= 0x110 {
                    let button = [1, 3, 2, 8, 9].get(usize::from(code - 0x110)).copied().unwrap_or(1);
                    fake(display, BUTTON_PRESS + up, button, 0, 0)?;
                } else {
                    fake(display, KEY_PRESS + up, code as u8 + 8, 0, 0)?; // коды X11 — это коды ядра плюс 8
                }
                flush(display)
            }
        }
    }

    fn scroll(&mut self, clicks: i64) -> Io<()> {
        match self {
            Device::Kwin(kwin) => kwin.scroll(clicks),
            Device::Uinput(it) => {
                for _ in 0..clicks.abs() {
                    it.emit(EV_REL, REL_WHEEL, clicks.signum() as i32)?;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(())
            }
            Device::XTest(display) => {
                let button = if clicks > 0 { 4 } else { 5 };
                for _ in 0..clicks.abs() {
                    fake(display, BUTTON_PRESS, button, 0, 0)?;
                    fake(display, BUTTON_PRESS + 1, button, 0, 0)?;
                }
                flush(display)
            }
        }
    }

    fn move_to(&mut self, x: f64, y: f64, screen: [i64; 4]) -> Io<()> {
        match self {
            Device::Kwin(kwin) => kwin.move_to(x, y),
            Device::Uinput(it) => it.move_to(x, y, screen),
            Device::XTest(display) => {
                fake(display, MOTION, 0, x as i16, y as i16)?;
                flush(display)
            }
        }
    }
}

static DEVICE: Mutex<Option<Device>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Device>> {
    DEVICE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Как нажимаются клавиши: kwin, uinput, xtest или никак.
pub fn method() -> &'static str {
    method_of(&mut lock())
}

fn method_of(device: &mut Option<Device>) -> &'static str {
    if wayland() && !demo() {
        if !matches!(device, Some(Device::Kwin(_)))
            && let Some(kwin) = kwin_input::open()
        {
            *device = Some(Device::Kwin(kwin));
        }
        if matches!(device, Some(Device::Kwin(_))) {
            return "kwin";
        }
    }
    // SAFETY: строка заканчивается нулём
    if unsafe { libc::access(c"/dev/uinput".as_ptr(), libc::W_OK) } == 0 {
        return "uinput";
    }
    if x11() { "xtest" } else { "" }
}

/// Выполняет действие на открытом устройстве. После перезапуска KWin прежнее соединение мертво,
/// поэтому при ошибке подключаемся ещё раз.
fn with(act: impl Fn(&mut Device) -> Io<()>) -> Res<()> {
    let mut device = lock();
    for last in [false, true] {
        if device.is_none() {
            let made = match method_of(&mut device) {
                "kwin" => Ok(None), // соединение с KWin уже открыто проверкой
                "uinput" => Uinput::open(false).map(|d| Some(Device::Uinput(d))).map_err(|e| Fail(e.to_string())),
                "xtest" => Display::open().map(|d| Some(Device::XTest(Box::new(d)))),
                _ => return fail("Нет доступа к виртуальной клавиатуре. Выполните «jarvis setup-keys» и войдите в систему заново"),
            };
            if let Some(new) = made.map_err(|e| Fail(format!("Не удалось создать виртуальную клавиатуру: {e}")))? {
                *device = Some(new);
            }
        }
        match act(device.as_mut().unwrap()) {
            Ok(()) => break,
            Err(e) => {
                *device = None;
                if last {
                    return fail(format!("Виртуальная клавиатура не отвечает: {e}"));
                }
            }
        }
    }
    Ok(())
}

pub fn press(combo: &str, times: i64) -> Res<()> {
    let codes = parse(combo)?;
    if demo() {
        demo_note(if times > 1 { format!("клавиши {combo} ×{times}") } else { format!("клавиши {combo}") });
        return Ok(());
    }
    with(|dev| {
        for _ in 0..times.clamp(1, 50) {
            codes.iter().try_for_each(|code| dev.key(*code, true))?;
            std::thread::sleep(Duration::from_millis(30));
            codes.iter().rev().try_for_each(|code| dev.key(*code, false))?;
            std::thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    })
}

pub fn click(button: &str) -> Res<()> {
    if demo() {
        demo_note(format!("мышь {button}"));
        return Ok(());
    }
    let Some((_, code, _)) = BUTTONS.iter().find(|b| b.0 == button) else { return fail(format!("Не знаю кнопку мыши «{button}»")) };
    with(|dev| {
        dev.key(*code, true)?;
        std::thread::sleep(Duration::from_millis(30));
        dev.key(*code, false)
    })
}

pub fn scroll(clicks: i64) -> Res<()> {
    if demo() {
        demo_note(format!("прокрутка {clicks}"));
        return Ok(());
    }
    with(|dev| dev.scroll(clicks))
}

/// Одно событие макроса.
pub fn send(act: super::record::Act, screen: Option<[i64; 4]>) -> Res<()> {
    use super::record::Act;
    if demo() {
        return Ok(());
    }
    with(|dev| match act {
        Act::Down(code) => dev.key(code, true),
        Act::Up(code) => dev.key(code, false),
        Act::Wheel(clicks) => dev.scroll(clicks),
        Act::Move(x, y) => dev.move_to(x as f64, y as f64, screen.unwrap_or([0, 0, 1920, 1080])),
    })
}

/// Печатает текст в активное окно.
pub fn type_text(text: &str) -> Res<()> {
    if demo() {
        demo_note(format!("напечатать «{text}»"));
        return Ok(());
    }
    let long = Duration::from_secs(60);
    if x11() && has("xdotool") {
        return run_with(&["xdotool", "type", "--clearmodifiers", "--delay", "8", "--", text], None, long).map(drop);
    }
    if method() == "kwin" && matches!(&*lock(), Some(Device::Kwin(kwin)) if kwin.can_type()) {
        return with(|dev| if let Device::Kwin(kwin) = dev { kwin.text(text) } else { Ok(()) });
    }
    // GNOME и KDE не поддерживают протокол wtype — там вставим через буфер
    if !x11() && has("wtype") && run_with(&["wtype", "--", text], None, long).is_ok() {
        return Ok(());
    }
    // Универсальный путь: буфер обмена и Ctrl+V. Прежнее содержимое возвращаем.
    let old = clipboard::read().unwrap_or_default();
    clipboard::write(text, true)?;
    std::thread::sleep(Duration::from_millis(150));
    press("ctrl+v", 1)?;
    if !old.is_empty() {
        std::thread::sleep(Duration::from_millis(400));
        clipboard::write(&old, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos() {
        assert_eq!(combo("Shift + CTRL + t").unwrap(), "ctrl+shift+t");
        assert_eq!(combo("rightctrl+f6").unwrap(), "ctrl+f6");
        assert_eq!(combo("Meta+Alt+K").unwrap(), "alt+super+k");
        assert!(combo("ctrl+shift").is_err() && combo("a+b").is_err() && combo("ctrl+щ").is_err());
        assert_eq!(parse("ctrl++").unwrap(), [29, 13]);
    }

    #[test]
    fn labels() {
        assert_eq!([30, 59, 183, 82, 96, 57, 0x110, 240].map(shown), ["A", "F1", "F13", "Num 0", "Num Enter", "Пробел", "левая кнопка мыши", "клавиша 240"]);
    }
}
