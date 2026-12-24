//! HTTP и HTTPS: обычные запросы, потоковые ответы и загрузка файлов.
//!
//! Шифрованием занимается OpenSSL из системы: он есть в каждом дистрибутиве, обновляется вместе
//! с ней и знает, каким сертификатам она доверяет.

use std::ffi::{CString, c_char, c_int, c_long, c_void};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::dl::Library;
use crate::sys::env;

pub const AGENT: &str = concat!("jarvis-linux/", env!("CARGO_PKG_VERSION"), " (+https://github.com/Elmortal/Jarvis-linux)");

#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    /// На том конце никто не слушает.
    Refused,
    Timeout,
    /// Прервано по просьбе пользователя.
    Stopped,
    Other(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Problem::Refused => "сервер не принимает соединения",
            Problem::Timeout => "сервер не ответил вовремя",
            Problem::Stopped => "прервано",
            Problem::Other(text) => text,
        })
    }
}

impl From<std::io::Error> for Problem {
    fn from(e: std::io::Error) -> Problem {
        match e.kind() {
            ErrorKind::ConnectionRefused => Problem::Refused,
            ErrorKind::TimedOut | ErrorKind::WouldBlock => Problem::Timeout,
            ErrorKind::Interrupted => Problem::Stopped,
            _ => Problem::Other(e.to_string()),
        }
    }
}

type Try<T> = Result<T, Problem>;

fn other<T>(text: impl Into<String>) -> Try<T> {
    Err(Problem::Other(text.into()))
}

// --- OpenSSL ----------------------------------------------------------------

crate::functions! {
    struct Ssl {
        TLS_client_method: fn() -> *const c_void,
        SSL_CTX_new: fn(*const c_void) -> *mut c_void,
        SSL_CTX_set_default_verify_paths: fn(*mut c_void) -> c_int,
        SSL_CTX_set_verify: fn(*mut c_void, c_int, *const c_void),
        SSL_new: fn(*mut c_void) -> *mut c_void,
        SSL_free: fn(*mut c_void),
        SSL_set_fd: fn(*mut c_void, c_int) -> c_int,
        SSL_ctrl: fn(*mut c_void, c_int, c_long, *mut c_void) -> c_long,
        SSL_set1_host: fn(*mut c_void, *const c_char) -> c_int,
        SSL_connect: fn(*mut c_void) -> c_int,
        SSL_read: fn(*mut c_void, *mut c_void, c_int) -> c_int,
        SSL_write: fn(*mut c_void, *const c_void, c_int) -> c_int,
        SSL_get_error: fn(*const c_void, c_int) -> c_int,
        SSL_get_verify_result: fn(*const c_void) -> c_long,
        X509_verify_cert_error_string: fn(c_long) -> *const c_char,
        SSL_CTX_get_cert_store: fn(*const c_void) -> *mut c_void,
        BIO_new_mem_buf: fn(*const c_void, c_int) -> *mut c_void,
        BIO_free: fn(*mut c_void) -> c_int,
        PEM_read_bio_X509: fn(*mut c_void, *mut *mut c_void, *const c_void, *mut c_void) -> *mut c_void,
        X509_STORE_add_cert: fn(*mut c_void, *mut c_void) -> c_int,
        X509_free: fn(*mut c_void),
    }
}

struct Context {
    ssl: Ssl,
    ctx: *mut c_void,
}

// SAFETY: SSL_CTX после настройки только читается, OpenSSL разрешает создавать из него соединения в любых потоках
unsafe impl Send for Context {}
unsafe impl Sync for Context {}

static CONTEXT: LazyLock<Result<Context, String>> = LazyLock::new(|| context(&[]));

/// Серверы GigaChat подписаны корневым сертификатом Минцифры, а в Linux его обычно нет.
/// Доверяем ему только на этих двух серверах: ни один другой сайт с таким сертификатом не откроется.
/// Файл с https://gu-st.ru/content/lending/russian_trusted_root_ca_pem.crt (страница gosuslugi.ru/crt), SHA-256:
/// D26D2D0231B7C39F92CC738512BA54103519E4405D68B5BD703E9788CA8ECF31, действует до 27.02.2032.
const SBER_ROOT: &[u8] = include_bytes!("../certs/russian_trusted_root_ca.pem");
const SBER_HOSTS: [&str; 2] = ["api.giga.chat", "ngw.devices.sberbank.ru"];
static SBER: LazyLock<Result<Context, String>> = LazyLock::new(|| context(SBER_ROOT));

/// Настройка OpenSSL: сертификаты системы и, если дан, ещё один корневой в формате PEM.
fn context(root: &[u8]) -> Result<Context, String> {
    let lib = Library::open(&["libssl.so.3", "libssl.so.4", "libssl.so.1.1", "libssl.so"])
        .map_err(|_| "нет библиотеки OpenSSL, без неё сайты по https недоступны".to_string())?;
    // SAFETY: сигнатуры взяты из openssl/ssl.h и openssl/x509_vfy.h, они одинаковы в версиях 1.1, 3 и 4
    unsafe {
        let ssl = Ssl::load(&lib)?;
        let ctx = (ssl.SSL_CTX_new)((ssl.TLS_client_method)());
        if ctx.is_null() || (ssl.SSL_CTX_set_default_verify_paths)(ctx) != 1 {
            return Err("OpenSSL не настроился".into());
        }
        (ssl.SSL_CTX_set_verify)(ctx, 1, std::ptr::null()); // без верного сертификата соединения не будет
        if !root.is_empty() {
            let file = (ssl.BIO_new_mem_buf)(root.as_ptr().cast(), root.len() as c_int);
            let cert = (ssl.PEM_read_bio_X509)(file, std::ptr::null_mut(), std::ptr::null(), std::ptr::null_mut());
            (ssl.BIO_free)(file);
            let added = !cert.is_null() && (ssl.X509_STORE_add_cert)((ssl.SSL_CTX_get_cert_store)(ctx), cert) == 1;
            (ssl.X509_free)(cert); // хранилище держит свою ссылку
            if !added {
                return Err("OpenSSL не принял корневой сертификат".into());
            }
        }
        Ok(Context { ssl, ctx })
    }
}

struct Tls {
    context: &'static Context,
    ssl: *mut c_void,
    tcp: TcpStream,
}

// SAFETY: соединением владеет один поток за раз
unsafe impl Send for Tls {}

impl Drop for Tls {
    fn drop(&mut self) {
        // SAFETY: указатель создан SSL_new и освобождается один раз
        unsafe { (self.context.ssl.SSL_free)(self.ssl) }
    }
}

const WANT_READ: c_int = 2;
const WANT_WRITE: c_int = 3;
const CLOSED: c_int = 6;

impl Tls {
    fn start(tcp: TcpStream, host: &str, line: &Line) -> Try<Tls> {
        let context = if SBER_HOSTS.contains(&host) { &SBER } else { &CONTEXT };
        let context = context.as_ref().map_err(|e| Problem::Other(e.clone()))?;
        let name = CString::new(host).map_err(|e| Problem::Other(e.to_string()))?;
        let ssl = &context.ssl;
        // SAFETY: все указатели живы: имя — до конца блока, сокет и SSL принадлежат этому же объекту
        unsafe {
            let it = Tls { context, ssl: (ssl.SSL_new)(context.ctx), tcp };
            if it.ssl.is_null() || (ssl.SSL_set_fd)(it.ssl, it.tcp.as_raw_fd()) != 1 {
                return other("OpenSSL не создал соединение");
            }
            (ssl.SSL_ctrl)(it.ssl, 55, 0, name.as_ptr() as *mut c_void); // имя сайта для SNI
            (ssl.SSL_set1_host)(it.ssl, name.as_ptr());
            loop {
                let got = (ssl.SSL_connect)(it.ssl);
                if got == 1 {
                    return Ok(it);
                }
                match (ssl.SSL_get_error)(it.ssl, got) {
                    WANT_READ | WANT_WRITE => line.check()?,
                    _ => {
                        let code = (ssl.SSL_get_verify_result)(it.ssl);
                        if code != 0 {
                            let why = std::ffi::CStr::from_ptr((ssl.X509_verify_cert_error_string)(code)).to_string_lossy();
                            return other(format!("не удалось проверить сертификат {host}: {why}"));
                        }
                        return other(format!("не удалось установить защищённое соединение с {host}"));
                    }
                }
            }
        }
    }

    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        // SAFETY: OpenSSL пишет не больше out.len() байт
        unsafe {
            let got = (self.context.ssl.SSL_read)(self.ssl, out.as_mut_ptr().cast(), out.len().min(1 << 20) as c_int);
            if got > 0 {
                return Ok(got as usize);
            }
            match (self.context.ssl.SSL_get_error)(self.ssl, got) {
                WANT_READ | WANT_WRITE => Err(ErrorKind::WouldBlock.into()),
                CLOSED => Ok(0),
                _ => Err(ErrorKind::ConnectionAborted.into()),
            }
        }
    }

    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        // SAFETY: OpenSSL читает не больше data.len() байт
        unsafe {
            let got = (self.context.ssl.SSL_write)(self.ssl, data.as_ptr().cast(), data.len().min(1 << 20) as c_int);
            if got > 0 {
                return Ok(got as usize);
            }
            match (self.context.ssl.SSL_get_error)(self.ssl, got) {
                WANT_READ | WANT_WRITE => Err(ErrorKind::WouldBlock.into()),
                _ => Err(ErrorKind::ConnectionAborted.into()),
            }
        }
    }
}

// --- соединение -------------------------------------------------------------

/// Сколько ждать и не попросили ли остановиться.
struct Line {
    idle: Duration,
    seen: Instant,
    stop: Arc<AtomicBool>,
}

impl Line {
    fn check(&self) -> Try<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(Problem::Stopped);
        }
        if self.seen.elapsed() > self.idle { Err(Problem::Timeout) } else { Ok(()) }
    }
}

enum Stream {
    Plain(TcpStream),
    Tls(Tls),
}

struct Wire {
    stream: Stream,
    line: Line,
    data: Vec<u8>,
}

impl Wire {
    /// Дочитывает в буфер ещё немного; `false` — сервер закончил.
    fn more(&mut self) -> Try<bool> {
        let mut chunk = [0; 1 << 16];
        loop {
            let got = match &mut self.stream {
                Stream::Plain(tcp) => tcp.read(&mut chunk),
                Stream::Tls(tls) => tls.read(&mut chunk),
            };
            match got {
                Ok(0) => return Ok(false),
                Ok(n) => {
                    self.line.seen = Instant::now();
                    self.data.extend_from_slice(&chunk[..n]);
                    return Ok(true);
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => self.line.check()?,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn send(&mut self, mut data: &[u8]) -> Try<()> {
        while !data.is_empty() {
            let sent = match &mut self.stream {
                Stream::Plain(tcp) => tcp.write(data),
                Stream::Tls(tls) => tls.write(data),
            };
            match sent {
                Ok(n) => data = &data[n..],
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => self.line.check()?,
                Err(e) => return Err(e.into()),
            }
        }
        self.line.seen = Instant::now();
        Ok(())
    }
}

/// Прокси из настроек программы; пустая строка — взять из окружения.
static PROXY: RwLock<String> = RwLock::new(String::new());

pub fn set_proxy(url: &str) {
    *PROXY.write().unwrap() = url.trim().into();
}

fn is_local(host: &str) -> bool {
    host == "localhost" || host == "::1" || host.starts_with("127.")
}

fn proxy_for(host: &str) -> Option<Url> {
    if is_local(host) {
        return None;
    }
    let chosen = PROXY.read().unwrap().clone();
    if chosen.is_empty() {
        let except = env("no_proxy").or_else(|| env("NO_PROXY")).unwrap_or_default();
        if except.split(',').map(|e| e.trim().trim_start_matches(['.', '*'])).any(|e| !e.is_empty() && host.ends_with(e)) {
            return None;
        }
        return ["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"].iter().find_map(|n| env(n)).and_then(|p| Url::parse(&p));
    }
    Url::parse(&chosen).or_else(|| Url::parse(&format!("http://{chosen}")))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Url {
    pub scheme: String,
    /// `имя:пароль`, если они есть в адресе.
    pub login: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Url {
    pub fn parse(text: &str) -> Option<Url> {
        let (scheme, rest) = text.trim().split_once("://")?;
        let scheme = scheme.to_lowercase();
        let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (place, path) = rest.split_at(cut);
        let path = path.split('#').next().unwrap_or_default();
        let (login, place) = place.rsplit_once('@').unwrap_or(("", place));
        let port = match scheme.as_str() {
            "https" => 443,
            "socks5" | "socks5h" | "socks" => 1080,
            _ => 80,
        };
        let (host, port) = match place.strip_prefix('[').and_then(|p| p.split_once(']')) {
            Some((host, rest)) => (host, rest.strip_prefix(':').map_or(Some(port), |p| p.parse().ok())?),
            None => match place.rsplit_once(':') {
                Some((host, p)) => (host, p.parse().ok()?),
                None => (place, port),
            },
        };
        let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
        (!host.is_empty()).then(|| Url { scheme, login: login.into(), host: host.into(), port, path })
    }

    /// Адрес, на который перенаправил сервер.
    fn join(&self, to: &str) -> Option<Url> {
        if to.contains("://") {
            return Url::parse(to);
        }
        let mut url = self.clone();
        url.path = match to.strip_prefix("//") {
            Some(rest) => return Url::parse(&format!("{}://{rest}", self.scheme)),
            None if to.starts_with('/') => to.into(),
            None => format!("{}/{to}", self.path.split('?').next()?.rsplit_once('/')?.0),
        };
        Some(url)
    }

    fn place(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let usual = matches!((self.scheme.as_str(), self.port), ("https", 443) | ("http", 80));
        if usual { host } else { format!("{host}:{}", self.port) }
    }
}

fn dial(host: &str, port: u16, limit: Duration) -> Try<TcpStream> {
    let addresses = (host, port).to_socket_addrs().map_err(|_| Problem::Other(format!("не найден сервер {host}")))?;
    let mut problem = Problem::Other(format!("не найден сервер {host}"));
    for address in addresses {
        match TcpStream::connect_timeout(&address, limit) {
            Ok(tcp) => {
                let _ = tcp.set_nodelay(true);
                // Короткими порциями: между ними проверяем, не пора ли остановиться
                tcp.set_read_timeout(Some(Duration::from_millis(200)))?;
                tcp.set_write_timeout(Some(Duration::from_millis(200)))?;
                return Ok(tcp);
            }
            Err(e) => problem = e.into(),
        }
    }
    Err(problem)
}

fn connect(url: &Url, line: Line) -> Try<Wire> {
    let limit = line.idle.min(Duration::from_secs(10));
    let tcp = match proxy_for(&url.host) {
        None => dial(&url.host, url.port, limit)?,
        Some(proxy) => {
            let tcp = dial(&proxy.host, proxy.port, limit).map_err(|e| Problem::Other(format!("прокси {}:{}: {e}", proxy.host, proxy.port)))?;
            let mut wire = Wire { stream: Stream::Plain(tcp), line, data: Vec::new() };
            if proxy.scheme.starts_with("socks") { socks(&mut wire, &proxy, url)? } else { tunnel(&mut wire, &proxy, url)? }
            let Stream::Plain(tcp) = wire.stream else { unreachable!("прокси всегда без шифрования") };
            return finish(url, tcp, wire.line);
        }
    };
    finish(url, tcp, line)
}

fn finish(url: &Url, tcp: TcpStream, line: Line) -> Try<Wire> {
    let stream = if url.scheme == "https" { Stream::Tls(Tls::start(tcp, &url.host, &line)?) } else { Stream::Plain(tcp) };
    Ok(Wire { stream, line, data: Vec::new() })
}

fn tunnel(wire: &mut Wire, proxy: &Url, to: &Url) -> Try<()> {
    let place = format!("{}:{}", to.host, to.port);
    let login = if proxy.login.is_empty() {
        String::new()
    } else {
        format!("Proxy-Authorization: Basic {}\r\n", BASE64.encode(crate::sys::url_decode(&proxy.login)))
    };
    wire.send(format!("CONNECT {place} HTTP/1.1\r\nHost: {place}\r\n{login}\r\n").as_bytes())?;
    let (status, _) = head(wire)?;
    if status == 200 { Ok(()) } else { other(format!("прокси отказал ({status})")) }
}

fn socks(wire: &mut Wire, proxy: &Url, to: &Url) -> Try<()> {
    fn take(wire: &mut Wire, n: usize) -> Try<Vec<u8>> {
        while wire.data.len() < n {
            if !wire.more()? {
                return other("прокси закрыл соединение");
            }
        }
        Ok(wire.data.drain(..n).collect())
    }
    let login = crate::sys::url_decode(&proxy.login);
    wire.send(if login.is_empty() { &[5, 1, 0] } else { &[5, 1, 2] })?;
    let answer = take(wire, 2)?;
    if answer[1] == 2 {
        let (name, password) = login.split_once(':').unwrap_or((&login, ""));
        wire.send(&[&[1, name.len() as u8], name.as_bytes(), &[password.len() as u8], password.as_bytes()].concat())?;
        if take(wire, 2)?[1] != 0 {
            return other("прокси не принял имя или пароль");
        }
    } else if answer[1] != 0 {
        return other("прокси требует имя и пароль");
    }
    let host = to.host.as_bytes();
    wire.send(&[&[5, 1, 0, 3, host.len() as u8], host, &to.port.to_be_bytes()].concat())?;
    let answer = take(wire, 5)?;
    if answer[1] != 0 {
        return other(format!("прокси не соединился с {}", to.host));
    }
    // Остаток ответа — адрес, который нам не нужен
    take(wire, 1 + if answer[3] == 3 { usize::from(answer[4]) + 1 } else if answer[3] == 4 { 16 } else { 4 }).map(drop)
}

// --- запрос и ответ ---------------------------------------------------------

type Headers = Vec<(String, String)>;

/// Читает строку состояния и заголовки.
fn head(wire: &mut Wire) -> Try<(u16, Headers)> {
    loop {
        let mut space = [httparse::EMPTY_HEADER; 128];
        let mut parsed = httparse::Response::new(&mut space);
        match parsed.parse(&wire.data) {
            Ok(httparse::Status::Complete(size)) => {
                let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
                let headers = parsed.headers.iter().map(|h| (h.name.to_lowercase(), text(h.value))).collect();
                let status = parsed.code.unwrap_or(0);
                wire.data.drain(..size);
                if status / 100 != 1 {
                    return Ok((status, headers));
                }
            }
            Ok(httparse::Status::Partial) if wire.data.len() < 1 << 20 => {
                if !wire.more()? {
                    return other("сервер закрыл соединение");
                }
            }
            _ => return other("сервер ответил не по HTTP"),
        }
    }
}

pub struct Request {
    pub method: &'static str,
    pub url: String,
    pub headers: Headers,
    pub body: Vec<u8>,
    /// Сколько ждать следующей порции ответа.
    pub idle: Duration,
    pub stop: Arc<AtomicBool>,
}

impl Request {
    pub fn get(url: &str) -> Request {
        Request { method: "GET", url: url.into(), headers: Vec::new(), body: Vec::new(), idle: Duration::from_secs(10), stop: Arc::default() }
    }

    pub fn post(url: &str, json: &serde_json::Value) -> Request {
        let mut it = Request::get(url).header("Content-Type", "application/json");
        it.method = "POST";
        it.body = json.to_string().into_bytes();
        it
    }

    /// Обычная форма: `body` вида `a=1&b=2`.
    pub fn form(url: &str, body: &str) -> Request {
        let mut it = Request::get(url).header("Content-Type", "application/x-www-form-urlencoded");
        it.method = "POST";
        it.body = body.into();
        it
    }

    pub fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn idle(mut self, seconds: u64) -> Request {
        self.idle = Duration::from_secs(seconds);
        self
    }

    pub fn send(&self) -> Try<Response> {
        let mut url = Url::parse(&self.url).filter(|u| matches!(u.scheme.as_str(), "http" | "https"));
        let mut headers = self.headers.clone();
        for _ in 0..8 {
            let Some(to) = &url else { return other(format!("непонятный адрес {}", self.url)) };
            let response = self.once(to, &headers)?;
            if !matches!(response.status, 301 | 302 | 303 | 307 | 308) || self.method != "GET" {
                return Ok(response);
            }
            let next = response.header("location").and_then(|l| to.join(l));
            // С https на http не уходим, а ключи другому серверу не показываем
            let next = next.filter(|n| n.scheme == to.scheme || n.scheme == "https");
            if next.as_ref().is_some_and(|n| n.host != to.host) {
                headers.retain(|(name, _)| !matches!(name.to_lowercase().as_str(), "authorization" | "x-api-key" | "cookie"));
            }
            url = next;
        }
        other("слишком много перенаправлений")
    }

    fn once(&self, url: &Url, headers: &Headers) -> Try<Response> {
        let line = Line { idle: self.idle, seen: Instant::now(), stop: self.stop.clone() };
        let mut wire = connect(url, line)?;
        let mut text = format!("{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nAccept-Encoding: identity\r\n", self.method, url.path, url.place());
        if !headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("user-agent")) {
            text += &format!("User-Agent: {AGENT}\r\n");
        }
        for (name, value) in headers {
            // Перевод строки в ключе из буфера обмена не должен превратиться в новый заголовок
            let clean: String = value.chars().filter(|c| !c.is_control()).collect();
            text += &format!("{name}: {clean}\r\n");
        }
        if self.method != "GET" || !self.body.is_empty() {
            text += &format!("Content-Length: {}\r\n", self.body.len());
        }
        wire.send(&[text.as_bytes(), b"\r\n", &self.body].concat())?;
        let (status, headers) = head(&mut wire)?;
        let find = |name: &str| headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
        let left = if find("transfer-encoding").is_some_and(|v| v.to_lowercase().contains("chunked")) {
            Left::Chunks(0)
        } else if matches!(status, 204 | 304) || self.method == "HEAD" {
            Left::Bytes(0)
        } else {
            find("content-length").and_then(|v| v.trim().parse().ok()).map_or(Left::UntilClose, Left::Bytes)
        };
        Ok(Response { status, headers, wire, left })
    }
}

enum Left {
    Bytes(u64),
    /// Сколько осталось в текущем куске.
    Chunks(u64),
    UntilClose,
    Nothing,
}

pub struct Response {
    pub status: u16,
    headers: Headers,
    wire: Wire,
    left: Left,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    pub fn ok(&self) -> bool {
        self.status / 100 == 2
    }

    /// Следующая порция тела; пустая — ответ закончился.
    pub fn chunk(&mut self) -> Try<Vec<u8>> {
        loop {
            match self.left {
                Left::Nothing | Left::Bytes(0) => return Ok(Vec::new()),
                Left::UntilClose => {
                    if self.wire.data.is_empty() && !self.wire.more()? {
                        self.left = Left::Nothing;
                    }
                    return Ok(std::mem::take(&mut self.wire.data));
                }
                Left::Chunks(0) => {
                    let Some(size) = self.chunk_size()? else {
                        self.left = Left::Nothing;
                        continue;
                    };
                    self.left = Left::Chunks(size);
                }
                Left::Bytes(left) | Left::Chunks(left) => {
                    if self.wire.data.is_empty() && !self.wire.more()? {
                        return other("связь оборвалась на середине ответа");
                    }
                    let n = left.min(self.wire.data.len() as u64);
                    self.left = if matches!(self.left, Left::Bytes(_)) { Left::Bytes(left - n) } else { Left::Chunks(left - n) };
                    return Ok(self.wire.data.drain(..n as usize).collect());
                }
            }
        }
    }

    /// Размер следующего куска; `None` — последний был последним.
    fn chunk_size(&mut self) -> Try<Option<u64>> {
        loop {
            // Перед размером стоит перевод строки, закончивший прошлый кусок
            while self.wire.data.first().is_some_and(|b| matches!(b, b'\r' | b'\n')) {
                self.wire.data.remove(0);
            }
            if let Some(end) = self.wire.data.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&self.wire.data[..end]).into_owned();
                let size = u64::from_str_radix(line.split(';').next().unwrap_or_default().trim(), 16);
                let size = size.map_err(|_| Problem::Other("сервер ответил непонятно".into()))?;
                self.wire.data.drain(..end + 2);
                return Ok(Some(size).filter(|s| *s > 0));
            }
            if !self.wire.more()? {
                return other("связь оборвалась на середине ответа");
            }
        }
    }

    pub fn bytes(&mut self, limit: usize) -> Try<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            let chunk = self.chunk()?;
            if chunk.is_empty() || out.len() > limit {
                return Ok(out);
            }
            out.extend(chunk);
        }
    }

    pub fn text(&mut self) -> Try<String> {
        self.bytes(16 << 20).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    pub fn json(&mut self) -> Try<serde_json::Value> {
        serde_json::from_slice(&self.bytes(64 << 20)?).map_err(|_| Problem::Other("сервер прислал непонятный ответ".into()))
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        let tcp = match &self.wire.stream {
            Stream::Plain(tcp) => tcp,
            Stream::Tls(tls) => &tls.tcp,
        };
        let _ = tcp.shutdown(Shutdown::Both);
    }
}

/// Есть ли шифрование: нужно для проверки системы.
pub fn tls_ready() -> Result<(), String> {
    CONTEXT.as_ref().map(drop).map_err(Clone::clone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    /// Сервер, который на каждый запрос отвечает заготовкой и запоминает, что спросили.
    fn server(answers: Vec<String>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for answer in answers {
                let (mut tcp, _) = listener.accept().unwrap();
                let mut data = [0; 4096];
                let n = tcp.read(&mut data).unwrap();
                asked.push(String::from_utf8_lossy(&data[..n]).into_owned());
                tcp.write_all(answer.as_bytes()).unwrap();
            }
            asked
        });
        (port, handle)
    }

    #[test]
    fn extra_root_is_readable() {
        assert_eq!(SBER.as_ref().err(), None);
        assert!(context(b"not a certificate").is_err());
        // Общие настройки после этого работают как раньше
        assert_eq!(tls_ready(), Ok(()));
    }

    #[test]
    fn addresses() {
        let url = Url::parse("https://user:p@example.org:8443/a?b=1#c").unwrap();
        assert_eq!((url.host.as_str(), url.port, url.path.as_str(), url.login.as_str()), ("example.org", 8443, "/a?b=1", "user:p"));
        assert_eq!(Url::parse("http://[::1]:80/x").unwrap().place(), "[::1]");
        assert_eq!(url.join("/new").unwrap().path, "/new");
        assert_eq!(url.join("http://b/c").unwrap().host, "b");
        assert!(Url::parse("нет").is_none());
    }

    #[test]
    fn redirects_chunks_and_secrets() {
        let (port, asked) = server(vec![
            "HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\n\r\n".into(),
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n7;x=y\r\n, world\r\n0\r\n\r\n".into(),
        ]);
        let request = Request::get(&format!("http://127.0.0.1:{port}/start")).header("Authorization", "Bearer a\r\nX-Evil: 1");
        let mut reply = request.send().unwrap();
        assert_eq!((reply.status, reply.text().unwrap().as_str()), (200, "hello, world"));
        let asked = asked.join().unwrap();
        assert!(asked[1].starts_with("GET /next HTTP/1.1\r\n"));
        assert!(asked[1].contains("Authorization: Bearer aX-Evil: 1\r\n"));
    }

    #[test]
    fn breaks_and_refusals_are_told_apart() {
        let (port, _asked) = server(vec!["HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort".into()]);
        let mut reply = Request::get(&format!("http://127.0.0.1:{port}/")).send().unwrap();
        assert!(matches!(reply.text(), Err(Problem::Other(_))));
        let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(Request::get(&format!("http://127.0.0.1:{free}/")).send().err(), Some(Problem::Refused));
    }
}
