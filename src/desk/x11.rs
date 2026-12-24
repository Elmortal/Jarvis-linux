//! Общее для всего, что работает через X-сервер.

use std::sync::Mutex;
use std::time::Duration;

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::sys::{Fail, Res, fail};

pub struct Display {
    pub conn: RustConnection,
    pub root: Window,
    pub size: (u16, u16),
    atoms: Mutex<Vec<(String, u32)>>,
}

pub fn problem(e: impl std::fmt::Display) -> Fail {
    Fail(format!("X-сервер не ответил: {e}"))
}

const KEY_DOWN: u8 = 2;
const KEY_UP: u8 = 3;

fn keysym(c: char) -> u32 {
    match (c, u32::from(c)) {
        ('\n', _) => 0xff0d,
        ('\t', _) => 0xff09,
        (_, code @ (0x20..=0x7e | 0xa0..=0xff)) => code,
        (_, code) => 0x0100_0000 | code,
    }
}

impl Display {
    pub fn open() -> Res<Display> {
        let (conn, number) = RustConnection::connect(None).map_err(problem)?;
        let screen = &conn.setup().roots[number];
        let (root, size) = (screen.root, (screen.width_in_pixels, screen.height_in_pixels));
        Ok(Display { conn, root, size, atoms: Mutex::default() })
    }

    pub fn atom(&self, name: &str) -> Res<u32> {
        let mut known = self.atoms.lock().unwrap();
        if let Some((_, atom)) = known.iter().find(|(n, _)| n == name) {
            return Ok(*atom);
        }
        let atom = self.conn.intern_atom(false, name.as_bytes()).map_err(problem)?.reply().map_err(problem)?.atom;
        known.push((name.into(), atom));
        Ok(atom)
    }

    fn property(&self, window: Window, atom: u32) -> Res<Vec<u8>> {
        let got = self.conn.get_property(false, window, atom, AtomEnum::ANY, 0, 1 << 20).map_err(problem)?.reply().map_err(problem)?;
        Ok(got.value)
    }

    pub fn numbers(&self, window: Window, name: &str) -> Vec<u32> {
        let bytes = self.atom(name).and_then(|a| self.property(window, a)).unwrap_or_default();
        bytes.as_chunks().0.iter().map(|b| u32::from_ne_bytes(*b)).collect()
    }

    pub fn text(&self, window: Window, name: &str) -> String {
        String::from_utf8_lossy(&self.atom(name).and_then(|a| self.property(window, a)).unwrap_or_default()).into_owned()
    }

    /// Класс окна: «имя Класс».
    pub fn class(&self, window: Window) -> String {
        let bytes = self.property(window, AtomEnum::WM_CLASS.into()).unwrap_or_default();
        let parts: Vec<_> = bytes.split(|b| *b == 0).filter(|p| !p.is_empty()).map(String::from_utf8_lossy).collect();
        parts.join(" ")
    }

    pub fn title(&self, window: Window) -> String {
        let modern = self.text(window, "_NET_WM_NAME");
        if !modern.is_empty() {
            return modern;
        }
        String::from_utf8_lossy(&self.property(window, AtomEnum::WM_NAME.into()).unwrap_or_default()).into_owned()
    }

    pub fn active(&self) -> Option<Window> {
        self.numbers(self.root, "_NET_ACTIVE_WINDOW").first().copied().filter(|w| *w != 0)
    }

    /// Просьба оконному менеджеру.
    pub fn ask(&self, window: Window, kind: &str, data: [u32; 5]) -> Res<()> {
        let event = ClientMessageEvent::new(32, window, self.atom(kind)?, data);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn.send_event(false, self.root, mask, event).map_err(problem)?;
        self.sync()
    }

    /// Ждёт, пока сервер обработает отправленное.
    /// Коды клавиш, за которыми ничего не закреплено.
    fn free_keys(&self) -> Res<Vec<u8>> {
        let setup = self.conn.setup();
        let first = setup.min_keycode;
        let map = self.conn.get_keyboard_mapping(first, setup.max_keycode - first + 1).map_err(problem)?.reply().map_err(problem)?;
        let keys = map.keysyms.chunks(usize::from(map.keysyms_per_keycode).max(1)).zip(first..);
        Ok(keys.filter(|(signs, _)| signs.iter().all(|s| *s == 0)).map(|(_, key)| key).collect())
    }

    pub fn can_type(&self) -> bool {
        self.conn.extension_information("XTEST").is_ok_and(|e| e.is_some()) && self.free_keys().is_ok_and(|keys| keys.len() >= 4)
    }

    /// Печатает текст при любой раскладке: закрепляет нужные знаки за свободными клавишами и нажимает их.
    /// Знаки закрепляются пачкой: если менять их перед каждой буквой, программы не успевают и теряют буквы.
    pub fn type_text(&self, text: &str) -> Res<()> {
        let free = self.free_keys()?;
        let assign = |key: u8, sign: u32| self.conn.change_keyboard_mapping(1, key, 2, &[sign, sign]).map(drop).map_err(problem);
        let press = |kind: u8, key: u8| self.conn.xtest_fake_input(kind, key, 0, self.root, 0, 0, 0).map(drop).map_err(problem);
        let settle = || std::thread::sleep(Duration::from_millis(120));

        // Клавиши, которыми вызвали команду, могут быть ещё зажаты: с ними вместо букв вышли бы сочетания
        let down = self.conn.query_keymap().map_err(problem)?.reply().map_err(problem)?.keys;
        let mods = self.conn.get_modifier_mapping().map_err(problem)?.reply().map_err(problem)?.keycodes;
        for key in mods.into_iter().filter(|k| *k > 0 && down[usize::from(k / 8)] >> (k % 8) & 1 == 1) {
            press(KEY_UP, key)?;
        }

        let mut left: &[char] = &text.chars().filter(|c| *c != '\r').collect::<Vec<_>>();
        let mut used = 0;
        let mut result = Ok(());
        while !left.is_empty() && result.is_ok() {
            let mut signs: Vec<char> = Vec::new();
            let mut take = 0;
            for c in left {
                if !signs.contains(c) {
                    if signs.len() == free.len() {
                        break;
                    }
                    signs.push(*c);
                }
                take += 1;
            }
            let (now, later) = left.split_at(take);
            left = later;
            used = used.max(signs.len());
            result = (|| {
                for (key, sign) in free.iter().zip(&signs) {
                    assign(*key, keysym(*sign))?;
                }
                self.sync()?;
                settle();
                for c in now {
                    let key = free[signs.iter().position(|s| s == c).unwrap_or_default()];
                    press(KEY_DOWN, key)?;
                    press(KEY_UP, key)?;
                    self.sync()?;
                    std::thread::sleep(Duration::from_millis(5));
                }
                settle();
                Ok(())
            })();
        }
        for key in &free[..used] {
            assign(*key, 0)?;
        }
        self.sync()?;
        result
    }

    pub fn sync(&self) -> Res<()> {
        self.conn.get_input_focus().map_err(problem)?.reply().map_err(problem).map(drop)
    }

    pub fn windows(&self) -> Vec<(Window, String)> {
        let all = self.numbers(self.root, "_NET_CLIENT_LIST");
        all.into_iter().map(|w| (w, format!("{} {}", self.class(w), self.title(w)).to_lowercase())).collect()
    }

    /// Действие с активным окном или рабочим столом. `Ok(false)` — такого в X11 нет.
    pub fn act(&self, name: &str, arg: i64) -> Res<bool> {
        let root = self.root;
        let first = |prop: &str| self.numbers(root, prop).first().copied();
        match name {
            "show_desktop" => {
                let on = first("_NET_SHOWING_DESKTOP").unwrap_or(0) == 0;
                self.ask(root, "_NET_SHOWING_DESKTOP", [on.into(), 0, 0, 0, 0])?;
            }
            "desktop" | "desktop_next" | "desktop_prev" => {
                let count = i64::from(first("_NET_NUMBER_OF_DESKTOPS").unwrap_or(1)).max(1);
                let now = i64::from(first("_NET_CURRENT_DESKTOP").unwrap_or(0));
                let target = match name {
                    "desktop" => arg - 1,
                    "desktop_next" => (now + 1) % count,
                    _ => (now - 1).rem_euclid(count),
                };
                if !(0..count).contains(&target) {
                    return fail(format!("Рабочих столов всего {count}"));
                }
                self.ask(root, "_NET_CURRENT_DESKTOP", [target as u32, 0, 0, 0, 0])?;
            }
            "close" | "minimize" | "maximize" | "fullscreen" | "on_top" => {
                let window = self.active().ok_or_else(|| Fail("Нет активного окна".into()))?;
                let state = |names: [&str; 2]| -> Res<()> {
                    let atom = |n: &str| if n.is_empty() { Ok(0) } else { self.atom(&format!("_NET_WM_STATE_{n}")) };
                    self.ask(window, "_NET_WM_STATE", [2, atom(names[0])?, atom(names[1])?, 1, 0])
                };
                match name {
                    "close" => self.close(window)?,
                    "minimize" => self.ask(window, "WM_CHANGE_STATE", [3, 0, 0, 0, 0])?,
                    "maximize" => state(["MAXIMIZED_VERT", "MAXIMIZED_HORZ"])?,
                    "fullscreen" => state(["FULLSCREEN", ""])?,
                    _ => state(["ABOVE", ""])?,
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn close(&self, window: Window) -> Res<()> {
        self.ask(window, "_NET_CLOSE_WINDOW", [0, 1, 0, 0, 0])
    }

    pub fn focus(&self, window: Window) -> Res<()> {
        self.ask(window, "_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0])
    }
}
