//! Клавиши и мышь через сам KWin: протокол org_kde_kwin_fake_input, без пароля и /dev/uinput.
//!
//! С Plasma 6.8 он открыт обычным программам. В прежних версиях KWin его просто не показывает,
//! тогда `open` вернёт `None` и работает /dev/uinput. Библиотека Wayland не нужна: из протокола
//! требуются только подключение, список объектов и сами нажатия.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use crate::sys::env;

const INTERFACE: &str = "org_kde_kwin_fake_input";
// Номера запросов в порядке их описания в fake-input.xml
const AUTH: u16 = 0;
const BUTTON: u16 = 2;
const AXIS: u16 = 3;
const MOVE_TO: u16 = 9;
const KEY: u16 = 10;
const KEYSYM: u16 = 12;
/// Один щелчок колеса в единицах Wayland.
const WHEEL: f64 = 15.0;

fn text(value: &str) -> Vec<u8> {
    let mut out = (value.len() as u32 + 1).to_ne_bytes().to_vec();
    out.extend(value.as_bytes());
    out.push(0);
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

fn fixed(value: f64) -> u32 {
    (value * 256.0).round() as i32 as u32
}

fn word(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |b| u32::from_ne_bytes(b.try_into().unwrap()))
}

fn c_text(data: &[u8]) -> String {
    String::from_utf8_lossy(data.split(|b| *b == 0).next().unwrap_or_default()).into_owned()
}

pub struct FakeInput {
    sock: UnixStream,
    data: Vec<u8>,
    last_id: u32,
    device: u32,
    version: u32,
}

struct Event {
    object: u32,
    code: u16,
    body: Vec<u8>,
}

/// Подключается к KWin. `None` — это не KWin или он не пускает.
pub fn open() -> Option<FakeInput> {
    let name = env("WAYLAND_DISPLAY").unwrap_or_else(|| "wayland-0".into());
    let path = if name.starts_with('/') { PathBuf::from(name) } else { PathBuf::from(env("XDG_RUNTIME_DIR")?).join(name) };
    FakeInput::connect(&path).ok().filter(|d| d.version > 0)
}

impl FakeInput {
    fn connect(path: &std::path::Path) -> Result<FakeInput> {
        let sock = UnixStream::connect(path)?;
        sock.set_read_timeout(Some(Duration::from_secs(3)))?;
        // Номер 1 — сам дисплей
        let mut it = FakeInput { sock, data: Vec::new(), last_id: 1, device: 0, version: 0 };
        let registry = it.id();
        it.send(1, 1, &words(&[registry]))?;
        let found = it.sync()?.into_iter().find_map(|e| {
            let size = word(&e.body, 4) as usize;
            let known = e.object == registry && e.code == 0 && c_text(e.body.get(8..)?) == INTERFACE;
            known.then(|| (word(&e.body, 0), word(&e.body, 8 + size.next_multiple_of(4))))
        });
        // До четвёртой версии не было клавиатуры
        if let Some((name, version)) = found.filter(|f| f.1 >= 4) {
            it.version = version.min(6);
            it.device = it.id();
            let (version, device) = (it.version, it.device);
            it.send(registry, 0, &[words(&[name]), text(INTERFACE), words(&[version, device])].concat())?;
            it.send(device, AUTH, &[text("Jarvis"), text("Печать, клавиши и мышь по команде пользователя")].concat())?;
            it.sync()?;
        }
        Ok(it)
    }

    fn id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    fn send(&mut self, object: u32, code: u16, body: &[u8]) -> Result<()> {
        let head = words(&[object, ((8 + body.len()) as u32) << 16 | u32::from(code)]);
        self.sock.write_all(&[&head, body].concat())
    }

    fn event(&mut self) -> Result<Option<Event>> {
        let head = word(&self.data, 4);
        let size = (head >> 16) as usize;
        if self.data.len() < 8 || size < 8 || self.data.len() < size {
            return Ok(None);
        }
        let event = Event { object: word(&self.data, 0), code: head as u16, body: self.data[8..size].to_vec() };
        self.data.drain(..size);
        if event.object == 1 && event.code == 0 {
            return Err(Error::other(format!("KWin отказал: {}", c_text(event.body.get(12..).unwrap_or_default()))));
        }
        Ok(Some(event))
    }

    fn read(&mut self) -> Result<()> {
        let mut chunk = [0; 65536];
        match self.sock.read(&mut chunk)? {
            0 => Err(Error::new(ErrorKind::UnexpectedEof, "KWin закрыл соединение")),
            n => {
                self.data.extend_from_slice(&chunk[..n]);
                Ok(())
            }
        }
    }

    /// Ждёт, пока KWin обработает всё отправленное.
    fn sync(&mut self) -> Result<Vec<Event>> {
        let done = self.id();
        self.send(1, 0, &words(&[done]))?;
        let mut out = Vec::new();
        loop {
            while let Some(event) = self.event()? {
                if event.object == done {
                    return Ok(out);
                }
                out.push(event);
            }
            self.read()?;
        }
    }

    fn request(&mut self, code: u16, body: &[u8]) -> Result<()> {
        // Входящие события не нужны, но если их не забирать, KWin отключит нас за переполнение
        self.sock.set_nonblocking(true)?;
        let drained = loop {
            match self.read() {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break Ok(()),
                Err(e) => break Err(e),
            }
        };
        self.sock.set_nonblocking(false)?;
        drained?;
        while self.event()?.is_some() {}
        self.send(self.device, code, body)
    }

    pub fn key(&mut self, code: u16, down: bool) -> Result<()> {
        self.request(if code >= 0x110 { BUTTON } else { KEY }, &words(&[code.into(), down.into()]))
    }

    pub fn move_to(&mut self, x: f64, y: f64) -> Result<()> {
        self.request(MOVE_TO, &words(&[fixed(x), fixed(y)]))
    }

    pub fn scroll(&mut self, clicks: i64) -> Result<()> {
        for _ in 0..clicks.abs() {
            self.request(AXIS, &words(&[0, fixed(if clicks > 0 { -WHEEL } else { WHEEL })]))?;
            std::thread::sleep(Duration::from_millis(10));
        }
        Ok(())
    }

    pub fn can_type(&self) -> bool {
        self.version >= 6
    }

    /// Печатает любые буквы, какой бы ни была раскладка.
    pub fn text(&mut self, text: &str) -> Result<()> {
        for c in text.chars() {
            let sym = keysym(c);
            self.request(KEYSYM, &words(&[sym, 1]))?;
            self.request(KEYSYM, &words(&[sym, 0]))?;
            std::thread::sleep(Duration::from_millis(8));
        }
        self.sync().map(drop)
    }
}

/// У русских букв в раскладках свои коды (KOI8-R + 0x600), по ним KWin находит клавишу.
fn keysym(c: char) -> u32 {
    const SMALL: &str = "юабцдефгхийклмнопярстужвьызшэщчъ";
    let place = |c: char| SMALL.chars().position(|s| s == c).map(|i| i as u32);
    match c {
        '\n' => 0xFF0D,
        '\t' => 0xFF09,
        'ё' => 0x6A3,
        'Ё' => 0x6B3,
        ' '..'\u{100}' => c.into(),
        _ => {
            let small = c.to_lowercase().next().unwrap_or(c);
            place(small).map_or(0x0100_0000 | u32::from(c), |i| if small == c { 0x6C0 + i } else { 0x6E0 + i })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_letters_have_their_own_codes() {
        assert_eq!(["ю", "а", "П", "ъ", "Ъ", "ё"].map(|s| keysym(s.chars().next().unwrap())), [0x6C0, 0x6C1, 0x6F0, 0x6DF, 0x6FF, 0x6A3]);
        assert_eq!((keysym('a'), keysym('€')), (0x61, 0x0100_20AC));
    }

    /// Ответы KWin с нужным протоколом: читаем и проверяем, что ушло в ответ.
    #[test]
    fn talks_to_kwin() {
        let dir = std::env::temp_dir().join(format!("jarvis-kwin-{}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        let server = std::os::unix::net::UnixListener::bind(&dir).unwrap();
        let kwin = std::thread::spawn(move || {
            let (mut sock, _) = server.accept().unwrap();
            let mut seen = Vec::new();
            loop {
                let mut head = [0; 8];
                if sock.read_exact(&mut head).is_err() {
                    return seen;
                }
                let (object, rest) = (word(&head, 0), word(&head, 4));
                let mut body = vec![0; (rest >> 16) as usize - 8];
                sock.read_exact(&mut body).unwrap();
                let code = rest as u16;
                let mut answer = |object: u32, code: u16, body: &[u8]| {
                    let head = words(&[object, ((8 + body.len()) as u32) << 16 | u32::from(code)]);
                    sock.write_all(&[&head, body].concat()).unwrap();
                };
                match (object, code) {
                    (1, 1) => {
                        answer(word(&body, 0), 0, &[words(&[3]), text("wl_shm"), words(&[1])].concat());
                        answer(word(&body, 0), 0, &[words(&[7]), text(INTERFACE), words(&[6])].concat());
                    }
                    (1, 0) => answer(word(&body, 0), 0, &words(&[0])),
                    _ => seen.push((code, body)),
                }
            }
        });
        let mut input = FakeInput::connect(&dir).unwrap();
        assert!(input.can_type());
        input.key(30, true).unwrap();
        input.key(0x110, false).unwrap();
        input.text("я").unwrap();
        drop(input);
        let seen = kwin.join().unwrap();
        let _ = std::fs::remove_file(&dir);
        assert_eq!(word(&seen[0].1, 0), 7); // подключились к объекту с нужным номером
        assert_eq!((seen[1].0, seen[2].0, seen[3].0), (AUTH, KEY, BUTTON));
        assert_eq!(seen[2].1, words(&[30, 1]));
        assert_eq!(seen[4], (KEYSYM, words(&[0x6D1, 1])));
    }
}
