//! D-Bus без системных библиотек: вызовы, сигналы и ответы на чужие вызовы.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::io::{ErrorKind, Read, Write};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::sys::{Fail, Res, demo, demo_note, env, fail};

/// Значение любого типа D-Bus.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Str(String),
    Path(String),
    Sig(String),
    /// Тип элементов и сами элементы. Словарь — массив из `Entry`.
    Array(String, Vec<Arg>),
    Entry(Box<(Arg, Arg)>),
    Struct(Vec<Arg>),
    Var(Box<Arg>),
}

impl From<&str> for Arg {
    fn from(v: &str) -> Arg {
        Arg::Str(v.into())
    }
}
impl From<bool> for Arg {
    fn from(v: bool) -> Arg {
        Arg::Bool(v)
    }
}
impl From<i32> for Arg {
    fn from(v: i32) -> Arg {
        Arg::I32(v)
    }
}
impl From<u32> for Arg {
    fn from(v: u32) -> Arg {
        Arg::U32(v)
    }
}

impl Arg {
    pub fn var(value: impl Into<Arg>) -> Arg {
        Arg::Var(Box::new(value.into()))
    }

    pub fn strings<'a>(items: impl IntoIterator<Item = &'a str>) -> Arg {
        Arg::Array("s".into(), items.into_iter().map(Arg::from).collect())
    }

    /// Словарь `a{sv}`.
    pub fn dict<'a>(items: impl IntoIterator<Item = (&'a str, Arg)>) -> Arg {
        Arg::Array("{sv}".into(), items.into_iter().map(|(k, v)| Arg::Entry(Box::new((k.into(), Arg::var(v))))).collect())
    }

    pub fn str(&self) -> &str {
        match self.plain() {
            Arg::Str(s) | Arg::Path(s) | Arg::Sig(s) => s,
            _ => "",
        }
    }

    pub fn int(&self) -> i64 {
        match self.plain() {
            Arg::Byte(n) => (*n).into(),
            Arg::I16(n) => (*n).into(),
            Arg::U16(n) => (*n).into(),
            Arg::I32(n) => (*n).into(),
            Arg::U32(n) => (*n).into(),
            Arg::I64(n) => *n,
            Arg::U64(n) => *n as i64,
            Arg::F64(n) => *n as i64,
            Arg::Bool(b) => (*b).into(),
            _ => 0,
        }
    }

    pub fn float(&self) -> f64 {
        if let Arg::F64(n) = self.plain() { *n } else { self.int() as f64 }
    }

    pub fn is_true(&self) -> bool {
        matches!(self.plain(), Arg::Bool(true))
    }

    pub fn items(&self) -> &[Arg] {
        match self.plain() {
            Arg::Array(_, items) | Arg::Struct(items) => items,
            _ => &[],
        }
    }

    /// Значение словаря по строковому ключу.
    pub fn at(&self, key: &str) -> Option<&Arg> {
        self.items().iter().find_map(|e| match e {
            Arg::Entry(pair) if pair.0.str() == key => Some(pair.1.plain()),
            _ => None,
        })
    }

    pub fn plain(&self) -> &Arg {
        match self {
            Arg::Var(inner) => inner.plain(),
            other => other,
        }
    }

    fn sig(&self) -> String {
        match self {
            Arg::Byte(_) => "y".into(),
            Arg::Bool(_) => "b".into(),
            Arg::I16(_) => "n".into(),
            Arg::U16(_) => "q".into(),
            Arg::I32(_) => "i".into(),
            Arg::U32(_) => "u".into(),
            Arg::I64(_) => "x".into(),
            Arg::U64(_) => "t".into(),
            Arg::F64(_) => "d".into(),
            Arg::Str(_) => "s".into(),
            Arg::Path(_) => "o".into(),
            Arg::Sig(_) => "g".into(),
            Arg::Array(of, _) => format!("a{of}"),
            Arg::Entry(e) => format!("{{{}{}}}", e.0.sig(), e.1.sig()),
            Arg::Struct(items) => format!("({})", items.iter().map(Arg::sig).collect::<String>()),
            Arg::Var(_) => "v".into(),
        }
    }
}

// --- запись и чтение --------------------------------------------------------

fn alignment(sig: &str) -> usize {
    match sig.as_bytes().first() {
        Some(b'y' | b'g' | b'v') => 1,
        Some(b'n' | b'q') => 2,
        Some(b'x' | b't' | b'd' | b'(' | b'{') => 8,
        _ => 4,
    }
}

fn pad(out: &mut Vec<u8>, to: usize) {
    out.resize(out.len().next_multiple_of(to), 0);
}

fn write(out: &mut Vec<u8>, value: &Arg) {
    pad(out, alignment(&value.sig()));
    match value {
        Arg::Byte(n) => out.push(*n),
        Arg::Bool(b) => out.extend(u32::from(*b).to_le_bytes()),
        Arg::I16(n) => out.extend(n.to_le_bytes()),
        Arg::U16(n) => out.extend(n.to_le_bytes()),
        Arg::I32(n) => out.extend(n.to_le_bytes()),
        Arg::U32(n) => out.extend(n.to_le_bytes()),
        Arg::I64(n) => out.extend(n.to_le_bytes()),
        Arg::U64(n) => out.extend(n.to_le_bytes()),
        Arg::F64(n) => out.extend(n.to_le_bytes()),
        Arg::Str(s) | Arg::Path(s) => {
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s.as_bytes());
            out.push(0);
        }
        Arg::Sig(s) => {
            out.push(s.len() as u8);
            out.extend(s.as_bytes());
            out.push(0);
        }
        Arg::Array(of, items) => {
            let at = out.len();
            out.extend([0; 4]);
            pad(out, alignment(of));
            let start = out.len();
            for item in items {
                write(out, item);
            }
            let size = (out.len() - start) as u32;
            out[at..at + 4].copy_from_slice(&size.to_le_bytes());
        }
        Arg::Entry(pair) => {
            write(out, &pair.0);
            write(out, &pair.1);
        }
        Arg::Struct(items) => items.iter().for_each(|i| write(out, i)),
        Arg::Var(inner) => {
            write(out, &Arg::Sig(inner.sig()));
            write(out, inner);
        }
    }
}

/// Один полный тип в начале строки типов.
fn first_type(sig: &str) -> &str {
    let bytes = sig.as_bytes();
    let mut i = 0;
    while bytes.get(i) == Some(&b'a') {
        i += 1;
    }
    let mut depth = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
        if depth == 0 {
            break;
        }
    }
    &sig[..i.min(sig.len())]
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    big: bool,
}

impl Reader<'_> {
    fn skip(&mut self, to: usize) {
        self.at = self.at.next_multiple_of(to);
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.skip(N);
        let mut bytes: [u8; N] = self.data.get(self.at..self.at + N)?.try_into().ok()?;
        self.at += N;
        if self.big {
            bytes.reverse();
        }
        Some(bytes)
    }

    fn text(&mut self, size: usize) -> Option<String> {
        let bytes = self.data.get(self.at..self.at + size)?;
        self.at += size + 1;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    fn all(&mut self, mut sig: &str) -> Option<Vec<Arg>> {
        let mut out = Vec::new();
        while !sig.is_empty() {
            let one = first_type(sig);
            out.push(self.one(one, 0)?);
            sig = &sig[one.len()..];
        }
        Some(out)
    }

    fn one(&mut self, sig: &str, depth: u32) -> Option<Arg> {
        if depth > 32 {
            return None;
        }
        Some(match sig.as_bytes().first()? {
            b'y' => Arg::Byte(self.take::<1>()?[0]),
            b'b' => Arg::Bool(u32::from_le_bytes(self.take()?) != 0),
            b'n' => Arg::I16(i16::from_le_bytes(self.take()?)),
            b'q' => Arg::U16(u16::from_le_bytes(self.take()?)),
            b'i' => Arg::I32(i32::from_le_bytes(self.take()?)),
            b'u' | b'h' => Arg::U32(u32::from_le_bytes(self.take()?)),
            b'x' => Arg::I64(i64::from_le_bytes(self.take()?)),
            b't' => Arg::U64(u64::from_le_bytes(self.take()?)),
            b'd' => Arg::F64(f64::from_le_bytes(self.take()?)),
            c @ (b's' | b'o') => {
                let size = u32::from_le_bytes(self.take()?) as usize;
                let text = self.text(size)?;
                if *c == b's' { Arg::Str(text) } else { Arg::Path(text) }
            }
            b'g' => {
                let size = self.take::<1>()?[0] as usize;
                Arg::Sig(self.text(size)?)
            }
            b'v' => {
                let Arg::Sig(inner) = self.one("g", depth + 1)? else { return None };
                Arg::Var(Box::new(self.one(first_type(&inner), depth + 1)?))
            }
            b'a' => {
                let of = &sig[1..];
                let size = u32::from_le_bytes(self.take()?) as usize;
                self.skip(alignment(of));
                let end = self.at.checked_add(size).filter(|end| *end <= self.data.len())?;
                let mut items = Vec::new();
                while self.at < end {
                    items.push(self.one(of, depth + 1)?);
                }
                Arg::Array(of.into(), items)
            }
            b'(' => {
                self.skip(8);
                Arg::Struct(self.all(&sig[1..sig.len() - 1])?)
            }
            b'{' => {
                self.skip(8);
                let mut pair = self.all(&sig[1..sig.len() - 1])?.into_iter();
                Arg::Entry(Box::new((pair.next()?, pair.next()?)))
            }
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Call = 1,
    Reply = 2,
    Error = 3,
    Signal = 4,
}

#[derive(Debug, Clone)]
pub struct Message {
    pub kind: Kind,
    pub serial: u32,
    pub reply_to: u32,
    pub wants_reply: bool,
    pub path: String,
    pub iface: String,
    pub member: String,
    pub error: String,
    pub sender: String,
    pub body: Vec<Arg>,
}

impl Message {
    /// Разбирает одно сообщение в начале буфера; `Ok(None)` — пришло ещё не всё.
    fn parse(data: &[u8]) -> Result<Option<(Message, usize)>, Fail> {
        let bad = || Fail("Шина D-Bus прислала непонятное сообщение".into());
        if data.len() < 16 {
            return Ok(None);
        }
        let big = data[0] == b'B';
        let word = |at: usize| {
            let bytes: [u8; 4] = data[at..at + 4].try_into().unwrap();
            if big { u32::from_be_bytes(bytes) } else { u32::from_le_bytes(bytes) }
        };
        let (body, serial, fields) = (word(4) as usize, word(8), word(12) as usize);
        let start = (16 + fields).next_multiple_of(8);
        let total = start + body;
        if total > 1 << 27 {
            return Err(bad());
        }
        if data.len() < total {
            return Ok(None);
        }
        let kind = match data[1] {
            1 => Kind::Call,
            2 => Kind::Reply,
            3 => Kind::Error,
            _ => Kind::Signal,
        };
        let empty = String::new;
        let mut msg = Message {
            kind,
            serial,
            reply_to: 0,
            wants_reply: kind == Kind::Call && data[2] & 1 == 0,
            path: empty(),
            iface: empty(),
            member: empty(),
            error: empty(),
            sender: empty(),
            body: Vec::new(),
        };
        let mut sig = empty();
        let mut reader = Reader { data: &data[..start], at: 12, big };
        for field in reader.one("a(yv)", 0).ok_or_else(bad)?.items() {
            let [Arg::Byte(code), value] = field.items() else { return Err(bad()) };
            let text = value.str().to_string();
            match code {
                1 => msg.path = text,
                2 => msg.iface = text,
                3 => msg.member = text,
                4 => msg.error = text,
                5 => msg.reply_to = value.int() as u32,
                7 => msg.sender = text,
                8 => sig = text,
                _ => {}
            }
        }
        msg.body = Reader { data: &data[start..total], at: 0, big }.all(&sig).ok_or_else(bad)?;
        Ok(Some((msg, total)))
    }
}

struct Head<'a> {
    kind: Kind,
    dest: &'a str,
    path: &'a str,
    iface: &'a str,
    member: &'a str,
    error: &'a str,
    reply_to: u32,
}

const EMPTY: Head = Head { kind: Kind::Signal, dest: "", path: "", iface: "", member: "", error: "", reply_to: 0 };

fn encode(head: &Head, serial: u32, body: &[Arg]) -> Vec<u8> {
    let mut data = Vec::new();
    body.iter().for_each(|arg| write(&mut data, arg));
    let mut fields = Vec::new();
    let mut add = |code: u8, value: Arg| fields.push(Arg::Struct(vec![Arg::Byte(code), Arg::Var(Box::new(value))]));
    if !head.path.is_empty() {
        add(1, Arg::Path(head.path.into()));
    }
    for (code, text) in [(2, head.iface), (3, head.member), (4, head.error), (6, head.dest)] {
        if !text.is_empty() {
            add(code, text.into());
        }
    }
    if head.reply_to != 0 {
        add(5, Arg::U32(head.reply_to));
    }
    if !body.is_empty() {
        add(8, Arg::Sig(body.iter().map(Arg::sig).collect()));
    }
    // Флаг 1 — «ответ не нужен»: его ставим сигналам и ответам
    let mut out = vec![b'l', head.kind as u8, u8::from(head.kind != Kind::Call), 1];
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(serial.to_le_bytes());
    write(&mut out, &Arg::Array("(yv)".into(), fields));
    pad(&mut out, 8);
    out.extend(data);
    out
}

// --- соединение -------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Bus {
    Session,
    System,
}

/// Кому и что: служба, путь, интерфейс.
pub type Place<'a> = (&'a str, &'a str, &'a str);

const DRIVER: Place = ("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus");
const LOST: &str = "Связь с D-Bus прервалась";

pub struct Conn {
    stream: UnixStream,
    buffer: Vec<u8>,
    serial: u32,
    pub name: String,
}

impl Conn {
    pub fn open(bus: Bus) -> Res<Conn> {
        Self::connect(bus)
            .ok_or_else(|| Fail(format!("Нет связи с D-Bus ({} шиной)", if bus == Bus::System { "системной" } else { "пользовательской" })))
    }

    fn connect(bus: Bus) -> Option<Conn> {
        let addresses = match bus {
            Bus::System => env("DBUS_SYSTEM_BUS_ADDRESS").unwrap_or_else(|| "unix:path=/run/dbus/system_bus_socket;unix:path=/var/run/dbus/system_bus_socket".into()),
            Bus::Session => {
                env("DBUS_SESSION_BUS_ADDRESS").or_else(|| Some(format!("unix:path={}/bus", env("XDG_RUNTIME_DIR")?)))?
            }
        };
        let mut stream = addresses.split(';').find_map(open_socket)?;
        stream.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
        // SAFETY: getuid ничего не меняет и не может завершиться ошибкой
        let uid = unsafe { libc::getuid() }.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        stream.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes()).ok()?;
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).ok()?;
            answer.push(byte[0]);
        }
        if !answer.starts_with(b"OK ") {
            return None;
        }
        stream.write_all(b"BEGIN\r\n").ok()?;
        let mut conn = Conn { stream, buffer: Vec::new(), serial: 0, name: String::new() };
        conn.name = conn.call(DRIVER, "Hello", &[], Duration::from_secs(4)).ok()?.first()?.str().to_string();
        Some(conn)
    }

    fn send(&mut self, head: &Head, body: &[Arg]) -> Res<u32> {
        self.serial += 1;
        self.stream.write_all(&encode(head, self.serial, body)).map_err(|_| Fail(LOST.into()))?;
        Ok(self.serial)
    }

    /// Следующее сообщение; `Ok(None)` — за отведённое время ничего не пришло.
    pub fn receive(&mut self, wait: Duration) -> Res<Option<Message>> {
        let until = Instant::now() + wait;
        loop {
            if let Some((msg, size)) = Message::parse(&self.buffer)? {
                self.buffer.drain(..size);
                return Ok(Some(msg));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let _ = self.stream.set_read_timeout(Some(left));
            let mut chunk = [0; 16384];
            match self.stream.read(&mut chunk) {
                Ok(0) => return fail(LOST),
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(_) => return fail(LOST),
            }
        }
    }

    pub fn call(&mut self, to: Place, method: &str, args: &[Arg], timeout: Duration) -> Res<Vec<Arg>> {
        let head = Head { kind: Kind::Call, dest: to.0, path: to.1, iface: to.2, member: method, ..EMPTY };
        let serial = self.send(&head, args)?;
        let until = Instant::now() + timeout;
        loop {
            let Some(msg) = self.receive(until.saturating_duration_since(Instant::now()))? else {
                return fail(format!("{} не отвечает", to.0));
            };
            if msg.reply_to == serial && matches!(msg.kind, Kind::Reply | Kind::Error) {
                if msg.kind == Kind::Reply {
                    return Ok(msg.body);
                }
                let detail = msg.body.first().map(Arg::str).filter(|s| !s.is_empty()).unwrap_or(&msg.error);
                return fail(format!("{}: {detail}", to.0));
            }
        }
    }

    pub fn listen(&mut self, rule: &str) -> Res<()> {
        self.call(DRIVER, "AddMatch", &[rule.into()], WAIT).map(drop)
    }

    pub fn own(&mut self, name: &str) -> Res<()> {
        self.call(DRIVER, "RequestName", &[name.into(), Arg::U32(4)], WAIT).map(drop)
    }

    pub fn signal(&mut self, path: &str, iface: &str, member: &str, body: &[Arg]) -> Res<()> {
        self.send(&Head { path, iface, member, ..EMPTY }, body).map(drop)
    }

    pub fn reply(&mut self, to: &Message, answer: Option<Vec<Arg>>) -> Res<()> {
        if !to.wants_reply {
            return Ok(());
        }
        let (kind, error) = if answer.is_some() { (Kind::Reply, "") } else { (Kind::Error, "org.freedesktop.DBus.Error.UnknownMethod") };
        self.send(&Head { kind, dest: &to.sender, error, reply_to: to.serial, ..EMPTY }, &answer.unwrap_or_default()).map(drop)
    }
}

fn open_socket(address: &str) -> Option<UnixStream> {
    let options: HashMap<&str, String> = address
        .strip_prefix("unix:")?
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (key, unescape(value)))
        .collect();
    if let Some(name) = options.get("abstract") {
        return UnixStream::connect_addr(&SocketAddr::from_abstract_name(name).ok()?).ok();
    }
    UnixStream::connect(options.get("path")?).ok()
}

fn unescape(text: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        let code = (b == b'%').then(|| [bytes.next(), bytes.next()].into_iter().flatten().map(char::from).collect::<String>());
        out.push(code.and_then(|hex| u8::from_str_radix(&hex, 16).ok()).unwrap_or(b));
    }
    String::from_utf8_lossy(&out).into_owned()
}

// --- короткие вызовы --------------------------------------------------------

pub const WAIT: Duration = Duration::from_secs(4);

thread_local! {
    static OPEN: RefCell<HashMap<Bus, Conn>> = RefCell::default();
}

/// Вызов на соединении этого потока.
pub fn call(to: Place, method: &str, args: &[Arg]) -> Res<Vec<Arg>> {
    call_on(Bus::Session, to, method, args, WAIT)
}

pub fn call_on(bus: Bus, to: Place, method: &str, args: &[Arg], timeout: Duration) -> Res<Vec<Arg>> {
    if demo() {
        demo_note(format!("dbus {} {}.{method}", to.0, to.2));
        return Ok(Vec::new());
    }
    OPEN.with_borrow_mut(|open| {
        let conn = match open.entry(bus) {
            Entry::Occupied(ready) => ready.into_mut(),
            Entry::Vacant(place) => place.insert(Conn::open(bus)?),
        };
        let got = conn.call(to, method, args, timeout);
        if got.as_ref().is_err_and(|e| e.0 == LOST) {
            open.remove(&bus); // шина перезапустилась — подключимся заново в следующий раз
        }
        got
    })
}

/// Свойство объекта.
pub fn get(bus: Bus, to: Place, prop: &str) -> Res<Option<Arg>> {
    let body = call_on(bus, (to.0, to.1, "org.freedesktop.DBus.Properties"), "Get", &[to.2.into(), prop.into()], WAIT)?;
    Ok(body.first().map(|v| v.plain().clone()))
}

pub fn names() -> Vec<String> {
    let body = call(DRIVER, "ListNames", &[]).unwrap_or_default();
    body.first().map(|list| list.items().iter().map(|n| n.str().to_string()).collect()).unwrap_or_default()
}

pub fn available(service: &str) -> bool {
    names().iter().any(|n| n == service)
}

// --- постоянный слушатель ---------------------------------------------------

type Handler = Box<dyn FnMut(&Message) -> Option<Vec<Arg>> + Send>;

/// Своё соединение с шиной и поток, который разбирает сигналы и чужие вызовы.
pub struct Listener {
    pub address: String,
    out: Arc<Mutex<Conn>>,
    closed: Arc<AtomicBool>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Listener {
    /// `handle` получает сигналы и вызовы; ответ на вызов — `Some`, незнакомый метод — `None`.
    pub fn start(rules: &[String], mut handle: Handler) -> Res<Listener> {
        let mut conn = Conn::open(Bus::Session)?;
        for rule in rules {
            conn.listen(rule)?;
        }
        let address = conn.name.clone();
        // Читает только поток слушателя, а писать может кто угодно, поэтому половины соединения раздельные
        let writer = Conn { stream: conn.stream.try_clone().map_err(|_| Fail(LOST.into()))?, buffer: Vec::new(), serial: 1 << 20, name: address.clone() };
        let (out, closed) = (Arc::new(Mutex::new(writer)), Arc::new(AtomicBool::new(false)));
        let (reply, stop) = (out.clone(), closed.clone());
        let thread = std::thread::Builder::new().name("dbus".into()).spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match conn.receive(Duration::from_secs(3600)) {
                    Ok(Some(msg)) if matches!(msg.kind, Kind::Call | Kind::Signal) => {
                        let answer = handle(&msg);
                        if msg.kind == Kind::Call {
                            let _ = reply.lock().unwrap().reply(&msg, answer);
                        }
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
        let thread = Mutex::new(Some(thread.map_err(|e| Fail(e.to_string()))?));
        Ok(Listener { address, out, closed, thread })
    }

    pub fn own(&self, name: &str) -> Res<()> {
        let head = Head { kind: Kind::Call, dest: DRIVER.0, path: DRIVER.1, iface: DRIVER.2, member: "RequestName", ..EMPTY };
        self.out.lock().unwrap().send(&head, &[name.into(), Arg::U32(4)]).map(drop)
    }

    pub fn signal(&self, path: &str, iface: &str, member: &str, body: &[Arg]) {
        let _ = self.out.lock().unwrap().signal(path, iface, member, body);
    }

    pub fn close(&self) {
        if self.closed.swap(true, Ordering::Relaxed) {
            return;
        }
        // Будит поток, который ждёт чтения
        let _ = self.out.lock().unwrap().stream.shutdown(std::net::Shutdown::Both);
        if let Some(thread) = self.thread.lock().unwrap().take()
            && thread.thread().id() != std::thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.close();
    }
}

/// Правило для сигнала о том, что служба на шине появилась или пропала.
pub fn owner_changed(name: &str) -> String {
    format!("type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{name}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_the_wire() {
        let body = vec![
            Arg::from("привет"),
            Arg::Byte(7),
            Arg::dict([("urgency", Arg::Byte(2)), ("name", "x".into())]),
            Arg::Array("(ai)".into(), vec![Arg::Struct(vec![Arg::Array("i".into(), vec![1.into(), 0.into()])])]),
            Arg::I64(-5),
            Arg::strings(["а", "б"]),
            Arg::F64(1.5),
        ];
        let head = Head { kind: Kind::Call, dest: "org.x", path: "/a", iface: "org.y", member: "Do", ..EMPTY };
        let data = encode(&head, 9, &body);
        let (msg, size) = Message::parse(&data).unwrap().unwrap();
        assert_eq!((size, msg.serial, msg.member.as_str(), msg.path.as_str()), (data.len(), 9, "Do", "/a"));
        assert_eq!(msg.body, body);
        assert_eq!(msg.body[2].at("urgency").unwrap().int(), 2);
        assert!(Message::parse(&data[..data.len() - 1]).unwrap().is_none());
    }

    #[test]
    fn types_are_split() {
        assert_eq!(first_type("a{sv}i"), "a{sv}");
        assert_eq!(first_type("(ai)s"), "(ai)");
        assert_eq!(first_type("asa(ai)u"), "as");
    }
}
