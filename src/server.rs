//! Интерфейс программы: страница, запросы к ней и события. Слушает только этот компьютер,
//! а домашнюю сеть — когда включён пульт с телефона.

use std::collections::HashMap;
use std::io::{Error, ErrorKind, Read, Result as Io, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicU16, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::actions::{self, ACTIONS};
use crate::ai::{Access, PROVIDERS, ROLES, guess, provider};
use crate::catalog::{self, Kind, icon_file};
use crate::config::{self, new_secret, valid_patch};
use crate::desk::{clipboard, record, screen, sound};
use crate::engine::Assistant;
use crate::models::{self, ENGINE_ID};
use crate::nlu::{Phrase, compile_template};
use crate::planner::{new_id, now, parse_iso};
use crate::sys::{Fail, demo, distro, env, fail, quiet, thread, url_decode};
use crate::{autostart, doctor, info, obs, ws};

const COOKIE: &str = "jarvis";
/// Что доступно телефону.
const REMOTE_PATHS: &[&str] = &["/ws", "/api/command", "/api/listen", "/api/stop", "/api/remote/state"];
const REMOTE_EVENTS: &[&str] = &["message", "state", "voice", "speaking", "level"];
const TICKET_LIFE: Duration = Duration::from_secs(120);
const HEAD_LIMIT: usize = 32 * 1024;
const BODY_LIMIT: usize = 4 * 1024 * 1024;

macro_rules! files {
    ($($name:literal: $kind:literal),* $(,)?) => {
        &[$(($name, $kind, include_bytes!(concat!("../web/", $name)))),*]
    };
}
const FILES: &[(&str, &str, &[u8])] = files! {
    "index.html": "text/html; charset=utf-8",
    "remote.html": "text/html; charset=utf-8",
    "app.js": "text/javascript; charset=utf-8",
    "ui.js": "text/javascript; charset=utf-8",
    "ring.js": "text/javascript; charset=utf-8",
    "home.js": "text/javascript; charset=utf-8",
    "links.js": "text/javascript; charset=utf-8",
    "auto.js": "text/javascript; charset=utf-8",
    "things.js": "text/javascript; charset=utf-8",
    "settings.js": "text/javascript; charset=utf-8",
    "app.css": "text/css; charset=utf-8",
    "icons.svg": "image/svg+xml",
    "icon.svg": "image/svg+xml",
    "LICENSES.txt": "text/plain; charset=utf-8",
    "fonts/onest-cyrillic-wght-normal.woff2": "font/woff2",
    "fonts/onest-latin-wght-normal.woff2": "font/woff2",
    "fonts/unbounded-cyrillic-wght-normal.woff2": "font/woff2",
    "fonts/unbounded-latin-wght-normal.woff2": "font/woff2",
};

// --- запрос и ответ ---------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Role {
    Owner,
    Remote,
    Nobody,
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    /// Имена строчными буквами.
    headers: HashMap<String, String>,
    body: Vec<u8>,
    role: Role,
}

impl Request {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", String::as_str)
    }

    fn json(&self) -> Result<Json, Refuse> {
        serde_json::from_slice(&self.body).map_err(|e| Refuse(400, format!("Неверный запрос: {e}")))
    }
}

struct Reply {
    status: u16,
    kind: String,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn new(status: u16, kind: &str, body: impl Into<Vec<u8>>) -> Reply {
        Reply { status, kind: kind.into(), headers: Vec::new(), body: body.into() }
    }

    fn with(mut self, name: &'static str, value: impl Into<String>) -> Reply {
        self.headers.push((name, value.into()));
        self
    }

    fn write(&self, tcp: &mut TcpStream, head_only: bool) -> Io<()> {
        let reason = match self.status {
            200 => "OK",
            302 => "Found",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            409 => "Conflict",
            _ => "Error",
        };
        let mut head = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\n",
            self.status,
            self.kind,
            self.body.len()
        );
        if !self.headers.iter().any(|h| h.0 == "Cache-Control") {
            head += "Cache-Control: no-cache\r\n";
        }
        for (name, value) in &self.headers {
            head += &format!("{name}: {value}\r\n");
        }
        head += "\r\n";
        let mut out = head.into_bytes();
        if !head_only {
            out.extend(&self.body);
        }
        tcp.write_all(&out)
    }
}

impl From<Json> for Reply {
    fn from(data: Json) -> Reply {
        Reply::new(200, "application/json", data.to_string())
    }
}

/// Отказ: код и объяснение.
struct Refuse(u16, String);

impl From<Fail> for Refuse {
    fn from(e: Fail) -> Refuse {
        Refuse(409, e.0)
    }
}

type Answer = Result<Reply, Refuse>;

/// Непустая строка из запроса, без лишних пробелов.
fn text(data: &Json, key: &str, limit: usize) -> Result<String, Refuse> {
    match data[key].as_str() {
        Some(text) => Ok(text.trim().chars().take(limit).collect()),
        None => Err(Refuse(400, format!("Неверный запрос: нет поля {key}"))),
    }
}

fn optional(data: &Json, key: &str, limit: usize) -> String {
    data[key].as_str().unwrap_or_default().trim().chars().take(limit).collect()
}

fn ok() -> Answer {
    Ok(json!({}).into())
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

/// Читает один запрос. `Ok(None)` — собеседник закрыл соединение.
fn read_request(tcp: &mut TcpStream, buffer: &mut Vec<u8>) -> Io<Option<Request>> {
    let bad = |text: &str| Error::new(ErrorKind::InvalidData, text.to_string());
    let mut chunk = [0; 16 * 1024];
    let end = loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break end + 4;
        }
        if buffer.len() > HEAD_LIMIT {
            return Err(bad("слишком длинный заголовок"));
        }
        match tcp.read(&mut chunk)? {
            0 => return Ok(None),
            n => buffer.extend_from_slice(&chunk[..n]),
        }
    };
    let mut lines = [httparse::EMPTY_HEADER; 64];
    let mut parsed = httparse::Request::new(&mut lines);
    parsed.parse(&buffer[..end]).map_err(|e| bad(&e.to_string()))?;
    let target = parsed.path.unwrap_or("/");
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let value = |text: &str| url_decode(&text.replace('+', " "));
    let mut request = Request {
        method: parsed.method.unwrap_or_default().into(),
        path: url_decode(path),
        query: query.split('&').filter_map(|pair| pair.split_once('=')).map(|(k, v)| (value(k), value(v))).collect(),
        headers: parsed.headers.iter().map(|h| (h.name.to_lowercase(), String::from_utf8_lossy(h.value).into_owned())).collect(),
        body: Vec::new(),
        role: Role::Nobody,
    };
    if !request.header("transfer-encoding").is_empty() {
        return Err(bad("такой способ передачи не поддерживается"));
    }
    let size: usize = request.header("content-length").parse().unwrap_or(0);
    if size > BODY_LIMIT {
        return Err(bad("слишком большой запрос"));
    }
    buffer.drain(..end);
    while buffer.len() < size {
        match tcp.read(&mut chunk)? {
            0 => return Ok(None),
            n => buffer.extend_from_slice(&chunk[..n]),
        }
    }
    request.body = buffer.drain(..size).collect();
    Ok(Some(request))
}

// --- сервер -----------------------------------------------------------------

struct Socket {
    number: u64,
    remote: bool,
    send: SyncSender<Arc<str>>,
    tcp: TcpStream,
}

type Hook = Box<dyn Fn() + Send + Sync>;

pub struct Server {
    a: Arc<Assistant>,
    port: AtomicU16,
    host: Option<Ipv4Addr>,
    /// Только для показа: команды там ничего не запускают.
    open: bool,
    token: String,
    tickets: Mutex<Vec<(String, Instant)>>,
    listener: Mutex<Option<TcpListener>>,
    sockets: Mutex<Vec<Socket>>,
    /// Что скачивается и сколько процентов готово.
    downloads: Mutex<HashMap<String, u64>>,
    pub on_quit: OnceLock<Hook>,
}

impl Server {
    pub fn new(a: &Arc<Assistant>, host: Option<Ipv4Addr>, open: bool) -> crate::sys::Res<Arc<Server>> {
        let token = config::server_token(&a.config_dir).map_err(|e| Fail(format!("Не сохраняются настройки: {e}")))?;
        let server = Arc::new(Server {
            a: a.clone(),
            port: AtomicU16::default(),
            host,
            open,
            token,
            tickets: Mutex::default(),
            listener: Mutex::default(),
            sockets: Mutex::default(),
            downloads: Mutex::default(),
            on_quit: OnceLock::new(),
        });
        let me = Arc::downgrade(&server);
        a.listen_events(move |kind, data| {
            if let Some(server) = me.upgrade() {
                server.broadcast(kind, data);
            }
        });
        Ok(server)
    }

    pub fn port(&self) -> u16 {
        self.port.load(Relaxed)
    }

    /// Адрес, по которому интерфейс откроется без вопросов. Действует один раз и недолго:
    /// адрес может быть виден в списке процессов и в истории браузера.
    pub fn url(&self) -> String {
        let ticket = new_secret().unwrap_or_default();
        let mut tickets = self.tickets.lock().unwrap();
        tickets.retain(|t| t.1.elapsed() < TICKET_LIFE);
        tickets.push((ticket.clone(), Instant::now()));
        format!("http://127.0.0.1:{}/?t={ticket}", self.port())
    }

    fn exchange(&self, ticket: &str) -> Option<&str> {
        let mut tickets = self.tickets.lock().unwrap();
        let at = tickets.iter().position(|t| t.1.elapsed() < TICKET_LIFE && same(&t.0, ticket))?;
        tickets.swap_remove(at);
        Some(&self.token)
    }

    /// Страницы сейчас где-то открыты?
    pub fn watched(&self) -> bool {
        self.sockets.lock().unwrap().iter().any(|s| !s.remote)
    }

    // --- запуск

    /// Занимает порт; если он занят другой программой — один из следующих.
    pub fn start(self: &Arc<Self>, port: u16) -> crate::sys::Res<()> {
        let tries = if self.open { 1 } else { 10 };
        let mut last = String::new();
        for port in (0..tries).filter_map(|i| port.checked_add(i)) {
            match self.bind(port) {
                Ok(()) => return Ok(()),
                Err(e) => last = e.to_string(),
            }
        }
        fail(format!("Не удалось открыть порт {port}: {last}"))
    }

    fn bind(self: &Arc<Self>, port: u16) -> Io<()> {
        let everywhere = self.a.settings.flag("remote.enabled");
        self.bind_to(self.host.unwrap_or(if everywhere { Ipv4Addr::UNSPECIFIED } else { Ipv4Addr::LOCALHOST }), port)
    }

    fn bind_to(self: &Arc<Self>, host: Ipv4Addr, port: u16) -> Io<()> {
        let listener = TcpListener::bind((host, port))?;
        self.port.store(listener.local_addr()?.port(), Relaxed);
        let accept = listener.try_clone()?;
        *self.listener.lock().unwrap() = Some(listener);
        let me = self.clone();
        thread("server", move || {
            loop {
                match accept.accept() {
                    Ok((tcp, _)) => {
                        let me = me.clone();
                        thread("request", move || me.serve(tcp));
                    }
                    // Закрытый слушатель отвечает так
                    Err(e) if matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::NotConnected) => return,
                    Err(e) => {
                        debug!("соединение не принято: {e}");
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });
        Ok(())
    }

    fn unbind(&self) {
        if let Some(listener) = self.listener.lock().unwrap().take() {
            // SAFETY: номер принадлежит открытому сокету; вызов будит поток, который ждёт соединений
            unsafe { libc::shutdown(listener.as_raw_fd(), libc::SHUT_RDWR) };
        }
    }

    /// Пульт включили или выключили: теперь слушать другой адрес.
    fn rebind(self: &Arc<Self>) {
        let me = self.clone();
        thread("rebind", move || {
            std::thread::sleep(Duration::from_millis(300)); // ответ на запрос должен успеть уйти
            me.unbind();
            let mut why = String::new();
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(50));
                match me.bind(me.port()) {
                    Ok(()) => return,
                    Err(e) => why = e.to_string(),
                }
            }
            // Порт на другом адресе занят чужой программой: телефон не подключится, но интерфейс должен остаться
            log!("порт {} для телефона не открылся: {why}", me.port());
            match me.bind_to(Ipv4Addr::LOCALHOST, me.port()) {
                Ok(()) => me.a.complain(&format!("Доступ с телефона не включился: порт {} занят другой программой", me.port())),
                Err(e) => log!("не удалось снова открыть порт {}: {e}", me.port()),
            }
        });
    }

    pub fn close(&self) {
        self.unbind();
        self.drop_sockets(false);
    }

    fn drop_sockets(&self, only_remote: bool) {
        self.sockets.lock().unwrap().retain(|s| {
            let keep = only_remote && !s.remote;
            if !keep {
                let _ = s.tcp.shutdown(Shutdown::Both);
            }
            keep
        });
    }

    // --- события

    fn broadcast(&self, kind: &str, data: &Json) {
        let mut sockets = self.sockets.lock().unwrap();
        if sockets.is_empty() {
            return;
        }
        let mut data = data.clone();
        data["event"] = kind.into();
        let text: Arc<str> = data.to_string().into();
        sockets.retain(|s| {
            // Кто не успевает читать, тот отключается, а не тормозит ассистента
            let fine = s.remote && !REMOTE_EVENTS.contains(&kind) || s.send.try_send(text.clone()).is_ok();
            if !fine {
                let _ = s.tcp.shutdown(Shutdown::Both);
            }
            fine
        });
    }

    fn websocket(self: &Arc<Self>, request: &Request, mut tcp: TcpStream, already: Vec<u8>) -> Io<()> {
        static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        write!(
            tcp,
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
            ws::accept(request.header("sec-websocket-key"))
        )?;
        // Раз в 25 секунд — проверка связи, на неё страница обязана ответить
        tcp.set_read_timeout(Some(Duration::from_secs(70)))?;
        let (send, receive) = sync_channel::<Arc<str>>(512);
        let number = NUMBER.fetch_add(1, Relaxed);
        let mut out = tcp.try_clone()?;
        out.set_write_timeout(Some(Duration::from_secs(5)))?;
        self.sockets.lock().unwrap().push(Socket { number, remote: request.role == Role::Remote, send, tcp: tcp.try_clone()? });
        thread("events", move || {
            loop {
                let frame = match receive.recv_timeout(Duration::from_secs(25)) {
                    Ok(text) => ws::frame(ws::TEXT, text.as_bytes(), false),
                    Err(RecvTimeoutError::Timeout) => ws::frame(ws::PING, b"", false),
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if out.write_all(&frame).is_err() {
                    let _ = out.shutdown(Shutdown::Both);
                    return;
                }
            }
        });
        let mut reader = ws::Reader::new(tcp, already, false);
        while let Ok(Some(_)) = reader.message() {}
        self.sockets.lock().unwrap().retain(|s| s.number != number);
        Ok(())
    }

    // --- доступ

    fn role(&self, request: &Request) -> Role {
        if self.open {
            return Role::Owner;
        }
        let cookies = request.header("cookie").split(';').filter_map(|c| c.trim().split_once('='));
        let cookie = cookies.filter(|(name, _)| *name == COOKIE).map(|(_, value)| value).next().unwrap_or_default();
        let given = request.header("authorization").strip_prefix("Bearer ").unwrap_or(cookie);
        if given.is_empty() {
            return Role::Nobody;
        }
        if same(given, &self.token) {
            return Role::Owner;
        }
        let remote = self.a.settings.text("remote.token");
        if self.a.settings.flag("remote.enabled") && !remote.is_empty() && same(given, &remote) { Role::Remote } else { Role::Nobody }
    }

    fn serve(self: Arc<Self>, mut tcp: TcpStream) {
        let _ = tcp.set_nodelay(true);
        let _ = tcp.set_read_timeout(Some(Duration::from_secs(60)));
        let _ = tcp.set_write_timeout(Some(Duration::from_secs(60)));
        let mut buffer = Vec::new();
        loop {
            let mut request = match read_request(&mut tcp, &mut buffer) {
                Ok(Some(request)) => request,
                Ok(None) => return,
                Err(e) if e.kind() == ErrorKind::InvalidData => {
                    let _ = Reply::new(400, "text/plain; charset=utf-8", e.to_string()).write(&mut tcp, false);
                    return;
                }
                Err(_) => return,
            };
            request.role = self.role(&request);
            let wants_socket = request.path == "/ws";
            let answer = match self.guard(&request) {
                Some(reply) => reply,
                None if wants_socket && request.header("upgrade").eq_ignore_ascii_case("websocket") => {
                    let _ = self.websocket(&request, tcp, buffer);
                    return;
                }
                None => {
                    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.route(&request)));
                    match done.unwrap_or_else(|_| Err(Refuse(500, "Внутренняя ошибка. Подробности — в журнале".into()))) {
                        Ok(reply) => reply,
                        Err(Refuse(status, why)) => {
                            debug!("{} {}: {status} {why}", request.method, request.path);
                            Reply::new(status, "application/json", json!({"error": why}).to_string())
                        }
                    }
                }
            };
            let last = request.header("connection").eq_ignore_ascii_case("close");
            if answer.write(&mut tcp, request.method == "HEAD").is_err() || last {
                return;
            }
        }
    }

    /// Кого не пускаем. `None` — можно.
    fn guard(&self, request: &Request) -> Option<Reply> {
        let path = request.path.as_str();
        if matches!(path, "/" | "/remote")
            && let Some(token) = request.query.get("t")
        {
            // Секрет из ссылки сразу уходит в cookie, чтобы не остаться в истории браузера
            let token = self.exchange(token).unwrap_or(token);
            let safe: String = token.chars().filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c)).collect();
            let cookie = format!("{COOKIE}={safe}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Strict");
            return Some(Reply::new(302, "text/plain", "").with("Location", path).with("Set-Cookie", cookie));
        }
        let public = path.starts_with("/static/") || path == "/remote";
        let allowed = public || request.role == Role::Owner || request.role == Role::Remote && REMOTE_PATHS.contains(&path);
        if !allowed {
            if path == "/" {
                let note = "Откройте Jarvis из меню программ или командой jarvis: у этой вкладки нет доступа.";
                return Some(Reply::new(403, "text/plain; charset=utf-8", note));
            }
            return Some(Reply::new(403, "application/json", json!({"error": "Нет доступа"}).to_string()));
        }
        // Чужая страница в браузере не должна управлять ассистентом
        let origin = request.header("origin");
        if !origin.is_empty() && !self.open && origin.rsplit("://").next() != Some(request.header("host")) {
            return Some(Reply::new(403, "application/json", json!({"error": "Запрос с другого сайта отклонён"}).to_string()));
        }
        None
    }

    // --- маршруты

    fn route(self: &Arc<Self>, request: &Request) -> Answer {
        let a = &self.a;
        let parts: Vec<&str> = request.path.trim_matches('/').split('/').collect();
        let method = if request.method == "HEAD" { "GET" } else { request.method.as_str() };
        if let ("GET", ["static", rest @ ..]) = (method, parts.as_slice()) {
            return page(&rest.join("/"));
        }
        let ["api", path @ ..] = parts.as_slice() else {
            return match (method, parts.as_slice()) {
                ("GET", [""]) => page("index.html"),
                ("GET", ["remote"]) => page("remote.html"),
                _ => Err(Refuse(404, "Нет такой страницы".into())),
            };
        };
        match (method, path) {
            // --- общее
            ("GET", ["boot"]) => Ok(self.boot().into()),
            ("POST", ["command"]) => {
                let data = request.json()?;
                let said = text(&data, "text", 2000)?;
                if data["wait"] == true && request.role == Role::Owner {
                    let (answer, fine) = a.handle(&said, "text"); // терминалу нужен ответ и признак ошибки
                    return Ok(json!({"answer": answer, "error": !fine}).into());
                }
                a.submit(&said, if request.role == Role::Remote { "remote" } else { "text" });
                ok()
            }
            ("POST", ["listen"]) => a.listen().map_err(Refuse::from).and_then(|()| ok()),
            ("POST", ["stop"]) => {
                a.stop_everything();
                ok()
            }
            ("POST", ["quit"]) => {
                if demo() {
                    return Err(Refuse(409, "В показе выключать нечего".into()));
                }
                if let Some(quit) = self.on_quit.get() {
                    quit();
                }
                ok()
            }
            ("POST", ["show"]) => {
                a.show();
                ok()
            }
            ("PATCH", ["settings"]) => self.settings(request.json()?),

            // --- команды и сценарии
            ("GET", ["commands"]) => {
                let (book, extra) = (a.book(), a.settings.get("extra_phrases"));
                let items: Vec<Json> = book
                    .commands
                    .values()
                    .map(|c| {
                        let mut item = book.public(c);
                        item["extra"] = extra.get(&c.id).cloned().unwrap_or_else(|| json!([]));
                        item["used"] = a.used(&c.id).into();
                        item
                    })
                    .collect();
                Ok(json!({"items": items, "problems": book.problems}).into())
            }
            ("PATCH", ["commands", id]) => self.command_edit(id, &request.json()?),
            ("GET", ["scenarios"]) => Ok(json!({"items": a.scenarios(), "actions": editor_actions()}).into()),
            ("PUT", ["scenarios"]) => {
                let data = request.json()?;
                let items: Vec<Json> = list(&data["items"]).map(|s| self.clean_scenario(s)).collect::<Result<_, _>>()?;
                a.save_scenarios(items.clone());
                Ok(json!({"items": items}).into())
            }
            ("POST", ["scenarios", "test"]) => {
                let mut data = request.json()?;
                (data["title"], data["phrases"]) = ("Проверка".into(), json!(["проверка"]));
                let checked = self.clean_scenario(&data)?;
                let steps: Vec<(String, String)> = list(&checked["steps"]).map(|s| (optional(s, "do", 80), optional(s, "arg", 2000))).collect();
                a.test_steps(&steps, &optional(&checked, "reply", 500))?;
                ok()
            }

            // --- расписание и заметки
            ("GET", ["planner"]) => Ok(json!({"items": a.planner.upcoming(), "notes": a.planner.notes()}).into()),
            ("POST", ["planner"]) => self.planner_add(&request.json()?),
            ("DELETE", ["planner", id]) => {
                a.planner.remove(id);
                ok()
            }
            ("POST", ["notes"]) => {
                let said = text(&request.json()?, "text", 20_000)?;
                if said.is_empty() {
                    return Err(Refuse(409, "Заметка пустая".into()));
                }
                Ok(a.planner.add_note(&said).into())
            }
            ("PATCH", ["notes", id]) => {
                a.planner.edit_note(id, &text(&request.json()?, "text", 20_000)?);
                ok()
            }
            ("DELETE", ["notes", id]) => {
                a.planner.remove_note(id);
                ok()
            }

            // --- программы
            ("GET", ["catalog"]) => {
                if request.query.contains_key("scan") {
                    a.catalog.scan();
                }
                let items: Vec<Json> = a.catalog.items(&Kind::ALL).iter().map(|i| i.public()).collect();
                Ok(json!({"items": items, "aliases": a.settings.get("app_aliases")}).into())
            }
            ("POST", ["catalog", "open"]) => {
                catalog::open(&*a.item(&text(&request.json()?, "id", 1000)?, &Kind::ALL)?)?;
                ok()
            }
            ("GET", ["icon"]) => {
                let file = icon_file(request.query.get("name").map_or("", String::as_str)).ok_or(Refuse(404, "Нет значка".into()))?;
                Ok(from_disk(&file)?.with("Cache-Control", "max-age=86400").with("Content-Security-Policy", "script-src 'none'"))
            }

            // --- модели и голос
            ("GET", ["models"]) => {
                let downloads = self.downloads.lock().unwrap();
                let mut items = models::status();
                items.iter_mut().for_each(|m| m["progress"] = m["id"].as_str().and_then(|id| downloads.get(id)).map_or(Json::Null, |p| json!(p)));
                Ok(json!({"items": items, "engine": models::ENGINE.is_some()}).into())
            }
            ("POST", ["models", id]) => self.model_install(id),
            ("DELETE", ["models", id]) => {
                if [a.settings.text("voice.stt"), a.settings.text("voice.tts")].iter().any(|used| used == id) {
                    return Err(Refuse(409, "Эта модель сейчас используется. Сначала выберите другую".into()));
                }
                models::remove(id);
                ok()
            }
            ("GET", ["devices"]) => {
                let items: Vec<Json> = sound::microphones().into_iter().map(|(id, title)| json!({"id": id, "title": title})).collect();
                Ok(json!({"items": items}).into())
            }
            ("POST", ["say"]) => {
                let Some(voice) = a.voice.get() else { return Err(Refuse(409, "Голос выключен".into())) };
                voice.say(&text(&request.json()?, "text", 2000)?);
                ok()
            }
            ("POST", ["voice", "preview"]) => {
                let Some(voice) = a.voice.get() else { return Err(Refuse(409, "Голос выключен".into())) };
                let said = optional(&request.json()?, "text", 300);
                voice.silence();
                voice.say(&a.fill(if said.is_empty() { "К вашим услугам, {address}. Меня зовут {name}" } else { &said }, &[]));
                ok()
            }
            ("POST", ["voice", "training"]) => {
                let Some(voice) = a.voice.get() else { return Err(Refuse(409, "Голос выключен: приложение запущено без микрофона".into())) };
                voice.training.store(request.json()?["on"] == true, Relaxed);
                ok()
            }

            // --- ИИ
            ("GET", ["ai", "models"]) if demo() && a.settings.text("ai.base_url").is_empty() => Ok(json!({"suggest": "demo", "items": ["demo"]}).into()),
            ("GET", ["ai", "models"]) => {
                let access = a.ai.access()?;
                let items = access.models()?;
                Ok(json!({"suggest": access.suggest(&items), "items": items}).into())
            }
            ("POST", ["ai", "key"]) => self.ai_key(&request.json()?),
            ("DELETE", ["ai", "key", id]) => {
                a.update_settings(json!({"ai": {"keys": {*id: ""}}}));
                if a.settings.text("ai.provider") == *id && provider(id).is_some_and(|p| p.key) {
                    a.update_settings(json!({"ai": {"enabled": false, "model": ""}}));
                }
                Ok(a.settings.public().into())
            }
            ("POST", ["ai", "clear"]) => {
                a.ai.forget();
                a.log.lock().unwrap().clear();
                ok()
            }

            // --- умный дом
            ("GET", ["obs"]) => Ok(obs::check(&a.settings)?.into()),
            ("GET", ["home"]) => Ok(json!({"items": a.home.public()?}).into()),
            ("POST", ["home", id]) => {
                let data = request.json()?;
                match data["value"].as_i64() {
                    Some(value) => drop(a.home.set(id, value)?),
                    None => drop(a.home.turn(id, data["on"] == true)?),
                }
                ok()
            }

            // --- сведения
            ("GET", ["info"]) => {
                let mut data = info::system();
                data["playing"] = sound::now_playing().map_or(Json::Null, |p| json!({"title": p.title, "artist": p.artist, "status": p.status}));
                Ok(data.into())
            }
            ("GET", ["weather"]) => Ok(info::weather(&a.settings.text("general.city"), 0)?.into()),
            ("GET", ["rates"]) => Ok(json!({"items": info::rates_brief()?}).into()),
            ("GET", ["disk"]) => {
                let (items, complete) = info::disk_report(&crate::sys::home(), Duration::from_secs(20));
                let shown = items.iter().map(|(path, bytes)| json!({"name": info::file_name(path), "path": path.to_string_lossy(), "bytes": bytes}));
                Ok(json!({"items": shown.collect::<Vec<_>>(), "complete": complete}).into())
            }
            ("GET", ["doctor"]) => Ok(json!({
                "items": doctor::report(&a.settings), "session": doctor::session(),
                "listen_hint": autostart::listen_hint(), "autostart_hint": autostart::manual_hint(),
            })
            .into()),
            ("GET", ["shots"]) => {
                let folder = screen::folder(&a.settings.text("general.screenshots_dir"));
                let taken = |f: &std::fs::DirEntry| f.metadata().and_then(|m| m.modified()).ok()?.duration_since(std::time::UNIX_EPOCH).ok();
                let files = std::fs::read_dir(&folder).into_iter().flatten().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "png"));
                let mut files: Vec<(u64, String)> = files.filter_map(|f| Some((taken(&f)?.as_secs(), f.file_name().to_string_lossy().into_owned()))).collect();
                files.sort_by(|x, y| y.cmp(x));
                let items: Vec<Json> = files.iter().take(60).map(|(at, name)| json!({"name": name, "at": at})).collect();
                Ok(json!({"folder": folder.to_string_lossy(), "items": items}).into())
            }
            ("GET", ["shots", name]) => {
                if name.contains('/') || !name.ends_with(".png") {
                    return Err(Refuse(404, "Нет такого снимка".into()));
                }
                from_disk(&screen::folder(&a.settings.text("general.screenshots_dir")).join(name))
            }

            // --- перенос настроек
            ("GET", ["export"]) => {
                let name = format!("attachment; filename=\"jarvis-{}.json\"", now().format("%Y-%m-%d"));
                let body = serde_json::to_string_pretty(&self.export()).unwrap_or_default();
                Ok(Reply::new(200, "application/json", body).with("Content-Disposition", name))
            }
            ("POST", ["import"]) => self.import(&request.json()?),

            // --- макросы
            ("GET", ["macros"]) => {
                let (fine, detail, fix) = if demo() { (true, "", "") } else { record::support() };
                Ok(json!({"items": a.macros.public(), "status": a.macros.status(), "support": {"ok": fine, "detail": detail, "fix": fix}}).into())
            }
            ("POST", ["macros", "record"]) => Ok(json!({"text": a.macros.record(a, &optional(&request.json()?, "title", 80))?}).into()),
            // Остановили мышью в окне: этот щелчок в макрос не нужен
            ("POST", ["macros", "finish"]) => Ok(json!({"text": a.macros.finish(a, true)?}).into()),
            ("POST", ["macros", "stop"]) => {
                a.macros.stop();
                ok()
            }
            ("POST", ["macros", id, "play"]) => {
                let (a, id) = (a.clone(), a.macros.get(id)?.id);
                thread("macro", move || a.hotkey("macro.play", &id));
                ok()
            }
            ("PATCH", ["macros", id]) => {
                a.macros.edit(a, id, &request.json()?)?;
                ok()
            }
            ("DELETE", ["macros", id]) => {
                a.macros.remove(a, id)?;
                ok()
            }

            // --- горячие клавиши
            ("GET", ["hotkeys"]) => {
                let games = a.catalog.items(&[Kind::Game]);
                let games = games.iter().filter_map(|g| Some(json!({"title": g.title, "cls": format!("steam_app_{}", g.id.strip_prefix("steam-")?)})));
                let mut data = a.hotkeys.public();
                (data["games"], data["actions"]) = (games.collect(), editor_actions());
                Ok(data.into())
            }
            ("PUT", ["hotkeys"]) => {
                a.hotkeys.save(&request.json()?["profiles"])?;
                Ok(a.hotkeys.public().into())
            }
            ("POST", ["hotkeys", "pause"]) => {
                a.hotkeys.pause(a, request.json()?["on"] == true);
                ok()
            }
            ("POST", ["hotkeys", "press"]) => {
                a.hotkeys.press(a, &text(&request.json()?, "key", 80)?)?;
                ok()
            }

            // --- история буфера обмена
            ("GET", ["clips"]) => Ok(a.clips.public().into()),
            ("POST", ["clips", "clear"]) => {
                let (gone, left) = a.clips.clear(a);
                Ok(json!({"count": gone, "left": left}).into())
            }
            ("POST", ["clips", id, "copy"]) => {
                clipboard::write(&a.clips.text(id)?, false)?;
                ok()
            }
            ("PATCH", ["clips", id]) => {
                a.clips.pin(a, id, request.json()?["pin"] == true)?;
                ok()
            }
            ("DELETE", ["clips", id]) => {
                a.clips.remove(a, id)?;
                ok()
            }

            // --- куда идёт звук
            ("GET", ["outputs"]) => Ok(json!({"items": a.outputs.public()?}).into()),
            ("POST", ["outputs"]) => {
                let said = a.outputs.switch(&text(&request.json()?, "id", 400)?, |_| ())?;
                a.emit("outputs", json!({}));
                Ok(json!({"text": said}).into())
            }

            // --- телефон
            ("GET", ["remote"]) => self.remote(),
            ("POST", ["remote", "reset"]) => {
                a.update_settings(json!({"remote": {"token": secret()?}}));
                self.drop_sockets(true);
                ok()
            }
            ("GET", ["remote", "state"]) => {
                let scenarios = a.scenarios();
                let shown = scenarios.iter().filter(|s| s["enabled"] != false).filter_map(|s| Some(json!({"title": s["title"], "phrase": s["phrases"].get(0)?})));
                let log = a.log.lock().unwrap();
                Ok(json!({
                    "name": a.settings.text("assistant.name"), "favorites": a.settings.list("favorites"), "accent": a.settings.text("appearance.accent"),
                    "voice": self.voice(), "scenarios": shown.collect::<Vec<_>>(), "log": log.iter().skip(log.len().saturating_sub(20)).collect::<Vec<_>>(),
                })
                .into())
            }
            _ => Err(Refuse(404, "Нет такого запроса".into())),
        }
    }

    // --- подробнее

    fn voice(&self) -> Json {
        self.a.voice.get().map_or_else(|| json!({"state": "off", "problem": "", "stt_ready": false, "tts_ready": false, "heard": ""}), |v| v.status())
    }

    fn boot(&self) -> Json {
        let a = &self.a;
        let providers: Vec<Json> = PROVIDERS.iter().map(|p| json!({"id": p.id, "title": p.title, "key": p.key, "site": p.site, "note": p.note, "prefix": p.prefix})).collect();
        let roles: Vec<Json> = ROLES.iter().map(|r| json!({"id": r.0, "title": r.1})).collect();
        json!({
            "version": env!("CARGO_PKG_VERSION"), "demo": demo(), "settings": a.settings.public(), "voice": self.voice(), "log": *a.log.lock().unwrap(),
            "providers": providers, "roles": roles, "problems": a.book().problems, "session": doctor::session(), "distro": pretty_distro(),
            "microphone": a.voice.get().is_some(),
        })
    }

    fn settings(self: &Arc<Self>, patch: Json) -> Answer {
        let a = &self.a;
        let mut patch = Json::Object(valid_patch(&patch).map_err(|why| Refuse(400, why))?);
        let before = (a.settings.flag("remote.enabled"), a.settings.flag("general.autostart"));
        if patch["remote"]["enabled"] == true && a.settings.text("remote.token").is_empty() {
            patch["remote"]["token"] = secret()?.into();
        }
        if list(&patch["contacts"]).any(|c| optional(c, "name", 80).is_empty() || optional(c, "telegram", 80).is_empty()) {
            return Err(Refuse(409, "У контакта должны быть имя и ник или телефон".into()));
        }
        let heavy = |key: &String| !["speed", "volume", "chime", "tts", "clap"].contains(&key.as_str());
        let voice_changed = patch["voice"].as_object().is_some_and(|v| v.keys().any(heavy));
        a.update_settings(patch);
        if voice_changed && let Some(voice) = a.voice.get() {
            voice.reload();
        }
        let (remote, start) = (a.settings.flag("remote.enabled"), a.settings.flag("general.autostart"));
        if start != before.1 && !demo() {
            autostart::set(start)?;
        }
        if remote != before.0 {
            if !remote {
                self.drop_sockets(true);
            }
            if self.host.is_none() {
                self.rebind();
            }
        }
        Ok(a.settings.public().into())
    }

    fn command_edit(&self, id: &str, data: &Json) -> Answer {
        let a = &self.a;
        let book = a.book();
        let Some(command) = book.commands.get(id) else { return Err(Refuse(404, "Нет такой команды".into())) };
        let mut patch = json!({});
        if let Some(on) = data["enabled"].as_bool() {
            let mut off = a.settings.list("disabled_commands");
            off.retain(|c| c != id);
            if !on {
                off.push(id.into());
            }
            off.sort();
            patch["disabled_commands"] = json!(off);
        }
        if data["extra"].is_array() {
            let phrases: Vec<String> = config::strings(&data["extra"]).iter().map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).collect();
            for phrase in &phrases {
                let template = compile_template(phrase, &book.macros).map_err(|e| Refuse(409, e.to_string()))?;
                if let Some(slot) = template.slots.iter().find(|s| !command.slots.contains(*s)) {
                    return Err(Refuse(409, format!("У этой команды нет слота {{{slot}}}")));
                }
            }
            let mut extra = a.settings.get("extra_phrases");
            extra[id] = json!(phrases);
            patch["extra_phrases"] = extra;
        }
        a.update_settings(patch);
        ok()
    }

    fn clean_scenario(&self, raw: &Json) -> Result<Json, Refuse> {
        let refuse = |text: String| Err(Refuse(409, text));
        let title = optional(raw, "title", 80);
        if title.is_empty() {
            return refuse("Назовите сценарий".into());
        }
        let phrases: Vec<String> = config::strings(&raw["phrases"]).iter().map(|p| p.trim().to_lowercase()).filter(|p| !p.is_empty()).take(20).collect();
        if phrases.is_empty() {
            return refuse(format!("«{title}»: добавьте хотя бы одну фразу"));
        }
        for phrase in &phrases {
            if let Err(e) = compile_template(phrase, &self.a.book().macros) {
                return refuse(format!("«{title}»: {e}"));
            }
        }
        let mut steps = Vec::new();
        for step in list(&raw["steps"]).take(60) {
            let (name, arg) = (text(step, "do", 80)?, optional(step, "arg", 2000));
            let Some(action) = actions::get(&name) else { return refuse(format!("«{title}»: нет действия {name}")) };
            if action.wants_arg() && arg.is_empty() {
                return refuse(format!("«{title}»: заполните поле у шага «{}»", action.title));
            }
            steps.push(json!({"do": name, "arg": arg}));
        }
        let id = optional(raw, "id", 60);
        Ok(json!({
            "id": if id.is_empty() { format!("sc-{}", new_id()) } else { id }, "title": title, "phrases": phrases, "steps": steps,
            "reply": optional(raw, "reply", 500), "confirm": optional(raw, "confirm", 200), "enabled": raw["enabled"] != false,
        }))
    }

    fn planner_add(&self, data: &Json) -> Answer {
        let (kind, said, repeat) = (text(data, "kind", 20)?, optional(data, "text", 500), optional(data, "repeat", 20));
        let refuse = |text: String| Err(Refuse(409, text));
        if !["reminder", "alarm", "command", "timer"].contains(&kind.as_str()) {
            return refuse("Неизвестный вид записи".into());
        }
        if said.is_empty() && kind == "command" {
            return refuse("Впишите команду".into());
        }
        if said.is_empty() && kind == "reminder" {
            return refuse("Впишите, о чём напомнить".into());
        }
        let Some(at) = parse_iso(&text(data, "at", 40)?) else { return Err(Refuse(400, "Не понял время".into())) };
        if at <= now() && repeat.is_empty() {
            return refuse("Это время уже прошло".into());
        }
        if kind == "command" && self.a.book().matcher.parse(&Phrase::parse(&said)).is_empty() {
            return refuse(format!("Не понимаю команду «{said}»"));
        }
        Ok(self.a.planner.add(&kind, at, &said, &repeat).into())
    }

    /// Скачивает модель вместе с тем, без чего она не заработает.
    fn model_install(self: &Arc<Self>, id: &str) -> Answer {
        let Some(model) = models::get(id) else { return Err(Refuse(404, "Нет такой модели".into())) };
        if demo() {
            return Err(Refuse(409, "В показе модели не скачиваются".into()));
        }
        if self.downloads.lock().unwrap().insert(id.into(), 0).is_some() {
            return ok();
        }
        let mut wanted = vec![ENGINE_ID];
        if model.kind == "stt" {
            wanted.push("silero-vad");
        }
        wanted.push(model.id);
        let me = self.clone();
        thread("download", move || {
            wanted.retain(|m| !models::installed(m));
            let total: u64 = wanted.iter().filter_map(|m| models::get(m)).map(|m| m.bytes).sum::<u64>().max(1);
            let (mut before, mut error, mut shown) = (0, String::new(), Instant::now());
            for part in wanted {
                let progress = |done: u64, _: u64| {
                    let percent = ((before + done) * 100 / total).min(99);
                    let mut downloads = me.downloads.lock().unwrap();
                    if downloads.insert(model.id.into(), percent) != Some(percent) || shown.elapsed() > Duration::from_secs(2) {
                        shown = Instant::now();
                        drop(downloads);
                        me.a.emit("download", json!({"id": model.id, "percent": percent}));
                    }
                };
                if let Err(e) = install_shared(part, progress) {
                    error = e.0;
                    break;
                }
                before += models::get(part).map_or(0, |m| m.bytes);
            }
            me.downloads.lock().unwrap().remove(model.id);
            me.a.emit("download", json!({"id": model.id, "percent": null, "error": error}));
            if let Some(voice) = me.a.voice.get()
                && error.is_empty()
            {
                voice.reload();
                me.a.emit("voice", voice.status());
            }
        });
        ok()
    }

    /// Свой ключ: узнаём сервис, проверяем, что ключ работает, и сразу выбираем модель.
    fn ai_key(&self, data: &Json) -> Answer {
        let (key, chosen, url) = (optional(data, "key", 1000), optional(data, "provider", 40), optional(data, "url", 400));
        let found = if chosen.is_empty() { guess(&key) } else { provider(&chosen) };
        let Some(found) = found else { return Err(Refuse(409, "Не узнал сервис по ключу. Выберите его из списка".into())) };
        // Без ключа — вернуться к сервису, ключ которого уже сохранён
        let key = if key.is_empty() { self.a.settings.get("ai.keys")[found.id].as_str().unwrap_or_default().into() } else { key };
        if key.is_empty() && found.key {
            return Err(Refuse(409, "Вставьте ключ".into()));
        }
        if demo() && url.is_empty() {
            // Настоящий ключ в показе не нужен: не проверяем его и не храним
            self.a.update_settings(json!({"ai": {"enabled": true, "provider": found.id, "model": "demo", "keys": {found.id: "показ"}}}));
            return Ok(json!({"provider": found.id, "title": found.title, "model": "demo", "models": ["demo"], "settings": self.a.settings.public()}).into());
        }
        let access = Access::new(found.id, &key, &url)?;
        let names = access.models()?;
        let Some(model) = access.suggest(&names).or_else(|| names.first().cloned()) else {
            return Err(Refuse(409, format!("{} принял ключ, но не дал ни одной модели", found.title)));
        };
        let mut ai = json!({"enabled": true, "provider": found.id, "model": model});
        if !key.is_empty() {
            ai["keys"] = json!({found.id: key});
        }
        if matches!(found.id, "custom" | "ollama") {
            ai["base_url"] = url.into();
        }
        self.a.update_settings(json!({"ai": ai}));
        Ok(json!({"provider": found.id, "title": found.title, "model": model, "models": names, "settings": self.a.settings.public()}).into())
    }

    /// Резервная копия без ключей и паролей: файл часто пересылают.
    fn export(&self) -> Json {
        let a = &self.a;
        let mut data = a.settings.all();
        data["ai"]["keys"] = json!({});
        (data["obs"]["password"], data["home"]["token"]) = ("".into(), "".into());
        data["remote"] = json!({"enabled": false, "port": data["remote"]["port"]});
        let repeated: Vec<Json> = a.planner.upcoming().into_iter().filter(|i| i["repeat"].as_str().is_some_and(|r| !r.is_empty())).collect();
        json!({
            "app": config::APP, "version": 1, "settings": data, "scenarios": a.scenarios(), "notes": a.planner.notes(),
            "macros": a.macros.export(), "hotkeys": a.hotkeys.export(), "planner": repeated,
        })
    }

    fn import(&self, data: &Json) -> Answer {
        let a = &self.a;
        if data["app"] != config::APP {
            return Err(Refuse(409, "Это не резервная копия Jarvis".into()));
        }
        let shape = config::defaults();
        let mut known = json!({});
        for (key, value) in data["settings"].as_object().into_iter().flatten() {
            if !shape[key].is_null() && key != "remote" {
                known[key] = value.clone();
            }
        }
        for (part, secret) in [("ai", "keys"), ("obs", "password"), ("home", "token")] {
            known[part].as_object_mut().map(|m| m.shift_remove(secret));
        }
        let empty = |v: &Json| v.is_null();
        let known: serde_json::Map<String, Json> = known.as_object().into_iter().flatten().filter(|(_, v)| !empty(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
        let patch = valid_patch(&Json::Object(known)).map_err(|why| Refuse(400, why))?;
        let scenarios: Vec<Json> = list(&data["scenarios"]).map(|s| self.clean_scenario(s)).collect::<Result<_, _>>()?;
        a.update_settings(Json::Object(patch));
        a.save_scenarios(scenarios);
        if let Some(macros) = data["macros"].as_array() {
            a.macros.merge(a, macros)?;
        }
        if data["hotkeys"].is_array() {
            a.hotkeys.save(&data["hotkeys"])?;
        }
        let have: Vec<Json> = a.planner.notes().iter().map(|n| n["text"].clone()).collect();
        for note in list(&data["notes"]).collect::<Vec<_>>().into_iter().rev() {
            if let Some(said) = note["text"].as_str().filter(|_| !have.contains(&note["text"])) {
                a.planner.add_note(said);
            }
        }
        let planned = a.planner.upcoming();
        for item in list(&data["planner"]) {
            let known = planned.iter().any(|p| ["kind", "text", "repeat"].iter().all(|k| p[k] == item[k]));
            if let Some(at) = parse_iso(&optional(item, "at", 40))
                && !known
            {
                a.planner.add(&optional(item, "kind", 20), at, &optional(item, "text", 500), &optional(item, "repeat", 20));
            }
        }
        ok()
    }

    fn remote(&self) -> Answer {
        let s = &self.a.settings;
        if !s.flag("remote.enabled") {
            return Ok(json!({"enabled": false}).into());
        }
        let address = info::lan_address();
        let url = format!("http://{address}:{}/remote?t={}", self.port(), s.text("remote.token"));
        let code = qrcode::QrCode::with_error_correction_level(&url, qrcode::EcLevel::M).map_err(|e| Refuse(500, e.to_string()))?;
        let picture = code.render::<qrcode::render::svg::Color>().min_dimensions(240, 240).dark_color(qrcode::render::svg::Color("#111")).light_color(qrcode::render::svg::Color("#fff")).build();
        let picture = picture.split_once("?>").map_or(picture.as_str(), |(_, svg)| svg);
        Ok(json!({"enabled": true, "url": url, "qr": picture, "firewall": firewall_hint(&address, self.port())}).into())
    }
}

// --- мелочи -----------------------------------------------------------------

fn list(value: &Json) -> impl Iterator<Item = &Json> {
    value.as_array().into_iter().flatten()
}

fn secret() -> Result<String, Refuse> {
    new_secret().map_err(|e| Refuse(500, e.to_string()))
}

fn pretty_distro() -> String {
    let name = distro("PRETTY_NAME");
    if name.is_empty() { "Linux".into() } else { name }
}

fn editor_actions() -> Json {
    ACTIONS.iter().filter(|a| a.editor).map(|a| json!({"name": a.name, "title": a.title, "group": a.group, "arg": a.arg, "need": a.wants_arg()})).collect()
}

/// Движок нужен нескольким моделям сразу: второй загрузке достаточно подождать первую.
fn install_shared(id: &str, progress: impl FnMut(u64, u64)) -> crate::sys::Res<()> {
    static ONE: Mutex<()> = Mutex::new(());
    let _turn = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if models::installed(id) { Ok(()) } else { models::install(id, progress) }
}

/// Страница из программы; с `JARVIS_WEB` — из папки, чтобы править интерфейс без пересборки.
fn page(name: &str) -> Answer {
    let Some((_, kind, body)) = FILES.iter().find(|f| f.0 == name) else { return Err(Refuse(404, "Нет такого файла".into())) };
    let body = match env("JARVIS_WEB") {
        Some(dir) => std::fs::read(Path::new(&dir).join(name)).map_err(|e| Refuse(404, e.to_string()))?,
        None => body.to_vec(),
    };
    let reply = Reply::new(200, kind, body);
    Ok(if name.starts_with("fonts/") { reply.with("Cache-Control", "max-age=31536000, immutable") } else { reply })
}

fn from_disk(path: &Path) -> Answer {
    let kind = match path.extension().and_then(|e| e.to_str()).unwrap_or_default() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    };
    std::fs::read(path).map(|body| Reply::new(200, kind, body)).map_err(|_| Refuse(404, "Нет такого файла".into()))
}

/// Команда, которая пустит телефон через брандмауэр. Есть ли уже такое правило, без пароля не узнать.
fn firewall_hint(address: &str, port: u16) -> String {
    if demo() {
        return String::new();
    }
    let conf = std::fs::read_to_string("/etc/ufw/ufw.conf").unwrap_or_default();
    if conf.lines().any(|l| l.trim().eq_ignore_ascii_case("ENABLED=yes")) {
        let known = quiet(&["ip", "-o", "-4", "addr"]);
        let size = known.split_whitespace().find_map(|w| w.strip_prefix(address)?.strip_prefix('/')?.parse::<u32>().ok()).unwrap_or(24).min(32);
        let Ok(ip) = address.parse::<Ipv4Addr>() else { return String::new() };
        let mask = u32::MAX.checked_shl(32 - size).unwrap_or(0);
        return format!("sudo ufw allow from {}/{size} to any port {port} proto tcp", Ipv4Addr::from(u32::from(ip) & mask));
    }
    if crate::sys::has("firewall-cmd") && quiet(&["firewall-cmd", "--state"]).trim() == "running" {
        return format!("sudo firewall-cmd --permanent --add-port={port}/tcp && sudo firewall-cmd --reload");
    }
    String::new()
}
