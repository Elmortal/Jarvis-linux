//! Запись клавиш и мыши для макросов.
//!
//! В X11 события отдаёт расширение RECORD. В Wayland программам чужие клавиши не видны, поэтому
//! читаем /dev/input: если у пользователя нет доступа, система на время записи спрашивает пароль,
//! и устройства открывают обычные системные `sh` и `cat`. Постоянный доступ не выдаётся.

use std::fs::File;
use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value as Json, json};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::record::{self as rec, ConnectionExt as _};
use x11rb::protocol::xproto;
use x11rb::x11_utils::TryParse;

use super::x11::{Display, problem};
use super::{keys, kwin};
use crate::sys::{Fail, Res, demo, desktop, fail, has, thread, x11};

/// На столько секунд позже нажатия может прийти положение указателя.
const LAG: f64 = 0.035;

fn is_mouse(code: u16) -> bool {
    (0x110..0x118).contains(&code)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Down(u16),
    Up(u16),
    Move(i64, i64),
    Wheel(i64),
}

/// Шаг макроса: пауза перед ним в миллисекундах и само действие. В файле — `[пауза, "down", 30]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Step(pub u64, pub Act);

impl Step {
    pub fn to_json(self) -> Json {
        match self.1 {
            Act::Down(c) => json!([self.0, "down", c]),
            Act::Up(c) => json!([self.0, "up", c]),
            Act::Move(x, y) => json!([self.0, "move", x, y]),
            Act::Wheel(n) => json!([self.0, "wheel", n]),
        }
    }

    pub fn from_json(step: &Json) -> Option<Step> {
        let (pause, n) = (step[0].as_f64()?, step[2].as_i64()?);
        let act = match step[1].as_str()? {
            "down" => Act::Down(n.try_into().ok()?),
            "up" => Act::Up(n.try_into().ok()?),
            "move" => Act::Move(n, step[3].as_i64()?),
            "wheel" => Act::Wheel(n),
            _ => return None,
        };
        Some(Step(pause.max(0.0) as u64, act))
    }
}

/// Что записалось: время, что и значение (1 — нажата, 0 — отпущена, у колеса — щелчки).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    pub at: f64,
    /// `None` — колесо.
    pub code: Option<u16>,
    pub value: i64,
}

pub type Track = Vec<(f64, i64, i64)>;

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn devices() -> Vec<String> {
    let Ok(dir) = std::fs::read_dir("/dev/input") else { return Vec::new() };
    let names = dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("event"));
    names
        .filter(|name| {
            let about = |file: &str| std::fs::read_to_string(format!("/sys/class/input/{name}/device/{file}")).unwrap_or_default();
            // Свои виртуальные устройства пропускаем, иначе макрос запишет сам себя
            !about("name").starts_with("Jarvis") && about("capabilities/key").trim() != "0"
        })
        .map(|name| format!("/dev/input/{name}"))
        .collect()
}

/// Открываются ли устройства ввода без пароля.
fn readable() -> bool {
    devices().iter().any(|path| File::open(path).is_ok())
}

/// Для проверки системы: можно ли записывать, как и что делать, если нельзя.
pub fn support() -> (bool, &'static str, &'static str) {
    if x11() {
        (true, "через X11", "")
    } else if readable() {
        (true, "напрямую", "")
    } else if has("pkexec") {
        (true, "с паролем: система спросит его в начале записи", "")
    } else {
        (false, "нет доступа к /dev/input", "sudo usermod -aG input $USER, затем войдите в систему заново")
    }
}

type Undo = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub struct Taken {
    pub events: Vec<Event>,
    pub track: Track,
    pub screen: Option<[i64; 4]>,
}

#[derive(Default)]
struct Shared {
    taken: Mutex<Taken>,
    undo: Mutex<Vec<Undo>>,
    stopped: AtomicBool,
}

pub struct Recorder {
    shared: Arc<Shared>,
}

impl Recorder {
    pub fn start(on_ready: impl FnOnce() + Send + 'static, on_fail: impl FnOnce(String) + Send + 'static) -> Recorder {
        let shared = Arc::new(Shared::default());
        let it = Recorder { shared: shared.clone() };
        thread("record", move || {
            let result = if demo() {
                on_ready();
                Ok(())
            } else if x11() {
                from_x11(&shared, on_ready)
            } else {
                from_devices(&shared, on_ready)
            };
            if let Err(e) = result
                && !shared.stopped.load(Ordering::SeqCst)
            {
                on_fail(e.0);
            }
        });
        it
    }

    /// Останавливает запись и отдаёт всё, что было до этой минуты.
    pub fn stop(&self) -> Taken {
        let until = now();
        std::thread::sleep(Duration::from_secs_f64(LAG + 0.03)); // дожидаемся положения указателя для последнего щелчка
        self.shared.stopped.store(true, Ordering::SeqCst);
        let undo = std::mem::take(&mut *self.shared.undo.lock().unwrap());
        undo.into_iter().rev().for_each(|undo| undo());
        let mut taken = std::mem::take(&mut *self.shared.taken.lock().unwrap());
        taken.events.retain(|e| e.at <= until);
        taken
    }
}

// --- /dev/input

fn from_devices(shared: &Arc<Shared>, on_ready: impl FnOnce()) -> Res<()> {
    let paths = devices();
    if paths.is_empty() {
        return fail("Клавиатура и мышь не найдены в /dev/input");
    }
    let mut sources: Vec<File> = Vec::new();
    if readable() {
        let mut open = std::fs::OpenOptions::new();
        open.read(true).custom_flags(libc::O_NONBLOCK);
        sources.extend(paths.iter().filter_map(|p| open.open(p).ok()));
    } else {
        if !has("pkexec") {
            let (_, why, how) = support();
            return fail(format!("Не вижу клавиатуру: {why}. Выполните: {how}"));
        }
        // Когда вход закроется, даже если ассистент упал, программы завершатся сами
        let script = "echo ready; for f; do cat \"$f\" & p=\"$p $!\"; done; read _; kill $p";
        let mut child = Command::new("pkexec")
            .args(["/bin/sh", "-c", script, "sh"])
            .args(&paths)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .map_err(|e| Fail(format!("pkexec: {e}")))?;
        let input = child.stdin.take();
        shared.undo.lock().unwrap().push(Box::new(move || drop(input)));
        let mut out = child.stdout.take().unwrap();
        let mut hello = [0; 6];
        if out.read_exact(&mut hello).is_err() {
            let done = child.wait_with_output().map_err(|e| Fail(e.to_string()))?;
            if matches!(done.status.code(), Some(126 | 127)) {
                return fail("Запись отменена: пароль не введён");
            }
            let detail = String::from_utf8_lossy(&done.stderr).trim().lines().last().unwrap_or_default().to_string();
            return fail(format!("Не удалось открыть клавиатуру: {detail}"));
        }
        std::thread::spawn(move || child.wait());
        sources.push(File::from(OwnedFd::from(out)));
    }
    if desktop() == "kde"
        && let Err(e) = follow_kwin(shared)
    {
        debug!("щелчки запишутся без координат: {e}");
    }
    let (wake, woken) = std::os::unix::net::UnixStream::pair().map_err(|e| Fail(e.to_string()))?;
    shared.undo.lock().unwrap().push(Box::new(move || drop(wake)));
    if shared.stopped.load(Ordering::SeqCst) {
        return Ok(());
    }
    on_ready();
    const SIZE: usize = size_of::<libc::input_event>();
    let mut rest: Vec<(File, Vec<u8>)> = sources.into_iter().map(|f| (f, Vec::new())).collect();
    while !rest.is_empty() {
        let fds: Vec<RawFd> = [woken.as_raw_fd()].into_iter().chain(rest.iter().map(|(f, _)| f.as_raw_fd())).collect();
        let ready = wait(&fds);
        if ready[0] {
            return Ok(());
        }
        let mut ready = ready[1..].iter();
        rest.retain_mut(|(file, data)| {
            if !ready.next().unwrap() {
                return true;
            }
            let mut chunk = [0; SIZE * 64];
            let Some(n) = file.read(&mut chunk).ok().filter(|n| *n > 0) else { return false };
            data.extend_from_slice(&chunk[..n]);
            let whole = data.len() / SIZE * SIZE;
            let got = data.drain(..whole).collect::<Vec<_>>();
            shared.taken.lock().unwrap().events.extend(got.as_chunks::<SIZE>().0.iter().filter_map(|e| event(e)));
            true
        });
    }
    fail("Запись прервалась")
}

fn wait(fds: &[RawFd]) -> Vec<bool> {
    let mut list: Vec<libc::pollfd> = fds.iter().map(|fd| libc::pollfd { fd: *fd, events: libc::POLLIN, revents: 0 }).collect();
    // SAFETY: указатель и длина относятся к одному живому массиву
    unsafe { libc::poll(list.as_mut_ptr(), list.len() as _, -1) };
    list.iter().map(|p| p.revents != 0).collect()
}

/// Событие ядра: время, вид, код и значение.
fn event(data: &[u8]) -> Option<Event> {
    let half = |at: usize| u16::from_ne_bytes([data[at], data[at + 1]]);
    let word = size_of::<libc::c_long>();
    let long = |at: usize| data[at..at + word].iter().rev().fold(0i64, |n, b| n << 8 | i64::from(*b)) as f64;
    let tail = data.len() - 8;
    let (kind, code, value) = (half(tail), half(tail + 2), i32::from_ne_bytes(data[tail + 4..].try_into().unwrap()));
    let at = long(0) + long(word) / 1e6;
    match kind {
        1 if value < 2 && (code < 0x100 || is_mouse(code)) => Some(Event { at, code: Some(code), value: value.into() }),
        2 if code == 8 => Some(Event { at, code: None, value: value.into() }),
        _ => None,
    }
}

/// Скрипт в KWin сообщает, где указатель: из /dev/input это не узнать.
fn follow_kwin(shared: &Arc<Shared>) -> Res<()> {
    let to = shared.clone();
    let listener = kwin::listen(&[], move |name, body| {
        let numbers: Vec<i64> = body.iter().map(|v| v.float().round() as i64).collect();
        if let ("cursor", [x, y, screen @ ..]) = (name, &numbers[..]) {
            let mut taken = to.taken.lock().unwrap();
            taken.track.push((now(), *x, *y));
            taken.screen = screen.try_into().ok();
        }
    })?;
    let call = kwin::js(&listener.address, "cursor", &["x", "y", "g.x", "g.y", "g.width", "g.height"]);
    let loaded = kwin::load_script(
        "jarvis-cursor",
        &format!(
            r#"
let x = null, y = null;
const timer = new QTimer();
timer.interval = 25;
timer.timeout.connect(() => {{
  const p = workspace.cursorPos, g = workspace.virtualScreenGeometry;
  if (Math.round(p.x) === x && Math.round(p.y) === y) return;
  x = Math.round(p.x); y = Math.round(p.y);
  {call}
}});
timer.start();
"#
        ),
    );
    shared.undo.lock().unwrap().push(Box::new(move || {
        let _ = kwin::unload_script("jarvis-cursor");
        listener.close();
    }));
    loaded
}

// --- X11

fn from_x11(shared: &Arc<Shared>, on_ready: impl FnOnce()) -> Res<()> {
    let (control, data) = (Display::open()?, Display::open()?);
    if control.conn.extension_information(rec::X11_EXTENSION_NAME).map_err(problem)?.is_none() {
        return fail("У X-сервера нет расширения RECORD, запись невозможна");
    }
    shared.taken.lock().unwrap().screen = Some([0, 0, data.size.0.into(), data.size.1.into()]);
    let context = control.conn.generate_id().map_err(problem)?;
    let none = rec::Range8 { first: 0, last: 0 };
    let ext = rec::ExtRange { major: none, minor: rec::Range16 { first: 0, last: 0 } };
    let range = rec::Range {
        core_requests: none,
        core_replies: none,
        ext_requests: ext,
        ext_replies: ext,
        delivered_events: none,
        device_events: rec::Range8 { first: xproto::KEY_PRESS_EVENT, last: xproto::MOTION_NOTIFY_EVENT },
        errors: none,
        client_started: false,
        client_died: false,
    };
    let made = control.conn.record_create_context(context, 0, &[rec::CS::ALL_CLIENTS.into()], &[range]).map_err(problem)?;
    made.check().map_err(problem)?;
    shared.undo.lock().unwrap().push(Box::new(move || {
        let _ = control.conn.record_disable_context(context);
        let _ = control.sync();
    }));
    on_ready();
    let mut start = None;
    for reply in data.conn.record_enable_context(context).map_err(problem)? {
        let reply = reply.map_err(problem)?;
        if reply.category == 5 {
            break; // запись остановлена
        }
        if reply.client_swapped || reply.category != 0 {
            continue;
        }
        let mut rest = &reply.data[..];
        // События ввода устроены одинаково, поэтому разбираем их одним типом
        while let Ok((event, tail)) = xproto::KeyPressEvent::try_parse(rest) {
            rest = tail;
            let time = f64::from(event.time) / 1000.0;
            let at = *start.get_or_insert_with(|| now() - time) + time;
            let mut taken = shared.taken.lock().unwrap();
            let kind = event.response_type & 0x7F;
            let down = i64::from(matches!(kind, xproto::KEY_PRESS_EVENT | xproto::BUTTON_PRESS_EVENT));
            let mut add = |code: Option<u16>, value: i64| taken.events.push(Event { at, code, value });
            if matches!(kind, xproto::KEY_PRESS_EVENT | xproto::KEY_RELEASE_EVENT) {
                add(Some(u16::from(event.detail).saturating_sub(8)), down);
                continue;
            }
            if kind != xproto::MOTION_NOTIFY_EVENT {
                match event.detail {
                    4 | 5 if down == 1 => add(None, if event.detail == 4 { 1 } else { -1 }),
                    1 => add(Some(0x110), down),
                    2 => add(Some(0x112), down),
                    3 => add(Some(0x111), down),
                    8 => add(Some(0x113), down),
                    9 => add(Some(0x114), down),
                    _ => {}
                }
            }
            taken.track.push((at, event.root_x.into(), event.root_y.into()));
        }
    }
    if shared.stopped.load(Ordering::SeqCst) { Ok(()) } else { fail("Запись прервалась") }
}

// --- из событий в шаги ------------------------------------------------------

/// Сырые события → шаги.
///
/// Лишнее по краям убирается: недожатые клавиши, которыми запись остановили, и, если остановили
/// кнопкой в окне (`by_click`), сам этот щелчок.
pub fn build(mut events: Vec<Event>, mut track: Track, by_click: bool) -> Vec<Step> {
    events.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut clean: Vec<Event> = Vec::new();
    let mut held: Vec<(u16, usize)> = Vec::new();
    for event in events {
        if let Some(code) = event.code {
            let at = held.iter().position(|(c, _)| *c == code);
            if (event.value != 0) == at.is_some() {
                continue; // автоповтор или клавиша, нажатая ещё до записи
            }
            let up = |e: &Event| e.code == Some(code) && e.value == 0;
            if event.value != 0 && clean.last().is_some_and(|last| up(last) && event.at - last.at < 0.002) {
                clean.pop(); // X11 повторяет зажатую клавишу парами «отпущена, нажата»
                let down = clean.iter().rposition(|e| e.code == Some(code) && e.value == 1).unwrap_or(0);
                held.push((code, down));
                continue;
            }
            match at {
                None => held.push((code, clean.len())),
                Some(i) => drop(held.remove(i)),
            }
        }
        clean.push(event);
    }
    let mut dropped: Vec<usize> = held.iter().map(|(_, i)| *i).collect();
    if by_click
        && let Some(last) = clean.iter().rposition(|e| e.code == Some(0x110) && e.value == 1)
        && clean[last..].iter().all(|e| e.code == Some(0x110))
    {
        dropped.extend(last..clean.len());
    }
    let clean: Vec<Event> = clean.into_iter().enumerate().filter(|(i, _)| !dropped.contains(i)).map(|(_, e)| e).collect();
    let Some(first) = clean.first() else { return Vec::new() };

    track.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut now = first.at;
    let mut add = |at: f64, act: Act| {
        out.push(Step(((at - now) * 1000.0).round().max(0.0) as u64, act));
        now = now.max(at);
        now
    };
    let (mut time, mut place, mut seen, mut dragging) = (first.at, None, 0, 0);
    for Event { at, code, value } in clean {
        while seen < track.len() && track[seen].0 <= at + LAG {
            let (when, x, y) = track[seen];
            // Путь важен, только когда что-то тащат
            if dragging > 0 && when < at && place != Some((x, y)) {
                time = add(when, Act::Move(x, y));
                place = Some((x, y));
            }
            seen += 1;
        }
        let pos = seen.checked_sub(1).map(|i| (track[i].1, track[i].2));
        if code.is_none_or(is_mouse)
            && let Some((x, y)) = pos.filter(|p| Some(*p) != place)
        {
            add(time.max(at - 0.02), Act::Move(x, y));
            place = pos;
        }
        time = match code {
            None => add(at, Act::Wheel(value)),
            Some(code) => {
                if is_mouse(code) {
                    dragging += if value != 0 { 1 } else { -1 };
                }
                add(at, if value != 0 { Act::Down(code) } else { Act::Up(code) })
            }
        };
    }
    out
}

fn seconds(ms: u64) -> String {
    format!("{:.1} с", ms as f64 / 1000.0).replace('.', ",")
}

/// Макрос словами: по строке на действие.
pub fn describe(steps: &[Step]) -> Vec<String> {
    #[derive(Default)]
    struct Text {
        lines: Vec<String>,
        typed: Vec<String>,
        wheel: i64,
    }
    impl Text {
        fn flush(&mut self) {
            if !self.typed.is_empty() {
                self.lines.push(std::mem::take(&mut self.typed).join(" "));
            }
            if self.wheel != 0 {
                let way = if self.wheel > 0 { "вверх" } else { "вниз" };
                self.lines.push(format!("колесо {way}, щелчков: {}", self.wheel.abs()));
                self.wheel = 0;
            }
        }
        fn line(&mut self, text: String) -> usize {
            self.flush();
            self.lines.push(text);
            self.lines.len() - 1
        }
    }
    let mut text = Text::default();
    let mut mods: Vec<u16> = Vec::new(); // зажатые клавиши-модификаторы
    let mut alone: Vec<u16> = Vec::new(); // из них те, с которыми ещё ничего не нажали
    let mut pressed: Vec<(u16, u64, Option<usize>)> = Vec::new(); // код, когда нажат, номер строки
    let (mut now, mut place) = (0, String::new());
    for Step(pause, act) in steps {
        now += pause;
        if *pause >= 1000 && pressed.is_empty() && mods.is_empty() {
            text.line(format!("пауза {}", seconds(*pause)));
        }
        match *act {
            Act::Move(x, y) => place = format!(" в точке {x}, {y}"),
            Act::Wheel(n) => {
                if !text.typed.is_empty() || text.wheel * n < 0 {
                    text.flush();
                }
                text.wheel += n;
            }
            Act::Down(code) if keys::is_modifier(code) => {
                mods.push(code);
                alone.push(code);
            }
            Act::Down(code) => {
                alone.clear();
                let name = mods.iter().chain([&code]).map(|c| keys::shown(*c)).collect::<Vec<_>>().join(" + ");
                let line = if is_mouse(code) {
                    Some(text.line(name + &place))
                } else if !mods.is_empty() {
                    Some(text.line(name))
                } else {
                    if text.wheel != 0 {
                        text.flush();
                    }
                    text.typed.push(name);
                    None
                };
                pressed.push((code, now, line));
            }
            Act::Up(code) if mods.contains(&code) => {
                mods.retain(|c| *c != code);
                if alone.contains(&code) {
                    alone.retain(|c| *c != code);
                    text.line(keys::shown(code));
                }
            }
            Act::Up(code) => {
                let Some(i) = pressed.iter().position(|p| p.0 == code) else { continue };
                let (_, since, line) = pressed.remove(i);
                if now - since < 500 {
                    continue;
                }
                let held = format!(", держать {}", seconds(now - since));
                match line {
                    Some(line) => text.lines[line] += &held,
                    None if text.typed.last() == Some(&keys::shown(code)) => {
                        text.typed.pop();
                        text.line(keys::shown(code) + &held);
                    }
                    None => {}
                }
            }
        }
    }
    text.flush();
    text.lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(at: f64, code: u16, down: bool) -> Event {
        Event { at, code: Some(code), value: down.into() }
    }

    #[test]
    fn edges_and_repeats_are_dropped() {
        let events = vec![
            key(0.0, 29, false), // нажата ещё до записи
            key(1.0, 30, true),
            key(1.3, 30, false),
            key(1.301, 30, true), // автоповтор X11
            key(1.5, 30, false),
            key(2.0, 125, true), // клавиша, которой остановили запись
        ];
        assert_eq!(build(events, vec![], false), [Step(0, Act::Down(30)), Step(500, Act::Up(30))]);
    }

    #[test]
    fn clicks_know_the_place() {
        let events = vec![
            key(1.0, 0x110, true),
            key(1.1, 0x110, false),
            Event { at: 1.5, code: None, value: -1 },
            key(3.0, 0x110, true),
            key(3.1, 0x110, false),
        ];
        let track = vec![(0.5, 10, 20), (1.02, 11, 20), (2.9, 500, 500)];
        let steps = build(events.clone(), track.clone(), true);
        assert_eq!(
            steps,
            [Step(0, Act::Move(11, 20)), Step(0, Act::Down(0x110)), Step(100, Act::Up(0x110)), Step(400, Act::Wheel(-1))]
        );
        assert_eq!(build(events, track, false).len(), 7);
        assert_eq!(describe(&steps), ["левая кнопка мыши в точке 11, 20", "колесо вниз, щелчков: 1"]);
        assert!(steps.iter().all(|s| Step::from_json(&s.to_json()) == Some(*s)));
    }

    #[test]
    fn words_for_people() {
        let steps = [
            Step(0, Act::Down(29)),
            Step(10, Act::Down(46)),
            Step(10, Act::Up(46)),
            Step(10, Act::Up(29)),
            Step(1500, Act::Down(30)),
            Step(700, Act::Up(30)),
            Step(10, Act::Down(31)),
            Step(10, Act::Up(31)),
            Step(10, Act::Down(125)),
            Step(10, Act::Up(125)),
        ];
        assert_eq!(describe(&steps), ["Ctrl + C", "пауза 1,5 с", "A, держать 0,7 с", "S", "Meta"]);
    }
}
