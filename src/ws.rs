//! WebSocket: рукопожатие и кадры, с обеих сторон.

use std::io::{Error, ErrorKind, Read, Result, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use sha1::{Digest, Sha1};

pub const TEXT: u8 = 1;
pub const CLOSE: u8 = 8;
pub const PING: u8 = 9;
const PONG: u8 = 10;
/// Длиннее сообщений у нас не бывает.
const LIMIT: usize = 16 << 20;

/// Ответ сервера на ключ клиента.
pub fn accept(key: &str) -> String {
    BASE64.encode(Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")))
}

pub fn frame(op: u8, data: &[u8], masked: bool) -> Vec<u8> {
    let mut out = vec![0x80 | op];
    let mask = if masked { 0x80 } else { 0 };
    match data.len() {
        n @ 0..=125 => out.push(mask | n as u8),
        n @ 126..=65535 => {
            out.push(mask | 126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(mask | 127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    if masked {
        // Маска — ровно четыре байта
        let key = (std::hash::BuildHasher::hash_one(&std::hash::RandomState::new(), data.len()) as u32).to_ne_bytes();
        out.extend(key);
        out.extend(data.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
    } else {
        out.extend(data);
    }
    out
}

/// Чтение сообщений с одной стороны соединения.
pub struct Reader {
    tcp: TcpStream,
    data: Vec<u8>,
    message: Vec<u8>,
    /// Отвечающая сторона — клиент, его кадры закрываются маской.
    masked: bool,
}

impl Reader {
    pub fn new(tcp: TcpStream, already: Vec<u8>, masked: bool) -> Reader {
        Reader { tcp, data: already, message: Vec::new(), masked }
    }

    fn take_frame(&mut self) -> Result<Option<(bool, u8, Vec<u8>)>> {
        let data = &self.data;
        if data.len() < 2 {
            return Ok(None);
        }
        let (short, masked) = (usize::from(data[1] & 0x7F), data[1] & 0x80 != 0);
        let wide = match short {
            126 => 2,
            127 => 8,
            _ => 0,
        };
        let start = 2 + wide + if masked { 4 } else { 0 };
        if data.len() < start {
            return Ok(None);
        }
        let size = if wide == 0 { short } else { data[2..2 + wide].iter().fold(0usize, |n, b| n.saturating_mul(256) + usize::from(*b)) };
        if size > LIMIT || self.message.len() > LIMIT {
            return Err(Error::new(ErrorKind::InvalidData, "слишком длинное сообщение"));
        }
        if data.len() < start + size {
            return Ok(None);
        }
        let mut body = data[start..start + size].to_vec();
        if masked {
            let key: [u8; 4] = data[start - 4..start].try_into().unwrap();
            body.iter_mut().enumerate().for_each(|(i, b)| *b ^= key[i % 4]);
        }
        let head = data[0];
        self.data.drain(..start + size);
        Ok(Some((head & 0x80 != 0, head & 0x0F, body)))
    }

    /// Следующее текстовое сообщение. `Ok(None)` — соединение закрыли.
    pub fn message(&mut self) -> Result<Option<String>> {
        loop {
            while let Some((last, op, body)) = self.take_frame()? {
                match op {
                    CLOSE => return Ok(None),
                    PING => self.tcp.write_all(&frame(PONG, &body, self.masked))?,
                    PONG => {}
                    _ => {
                        self.message.extend(body);
                        if last {
                            return Ok(Some(String::from_utf8_lossy(&std::mem::take(&mut self.message)).into_owned()));
                        }
                    }
                }
            }
            let mut chunk = [0; 8192];
            match self.tcp.read(&mut chunk)? {
                0 => return Ok(None),
                n => self.data.extend_from_slice(&chunk[..n]),
            }
        }
    }
}

/// Подключение к чужому серверу.
pub struct Client {
    tcp: TcpStream,
    reader: Reader,
}

impl Client {
    pub fn connect(host: &str, port: u16, path: &str) -> Result<Client> {
        let address = (host, port).to_socket_addrs()?.next().ok_or(ErrorKind::NotFound)?;
        let mut tcp = TcpStream::connect_timeout(&address, Duration::from_secs(4))?;
        tcp.set_read_timeout(Some(Duration::from_secs(8)))?;
        let key = BASE64.encode(&crate::config::new_secret()?.as_bytes()[..16]);
        let hello = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        tcp.write_all(hello.as_bytes())?;
        let mut data = Vec::new();
        let end = loop {
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            let mut chunk = [0; 1024];
            match tcp.read(&mut chunk)? {
                0 => return Err(ErrorKind::ConnectionAborted.into()),
                n => data.extend_from_slice(&chunk[..n]),
            }
        };
        let head = String::from_utf8_lossy(&data[..end]).into_owned();
        if !head.starts_with("HTTP/1.1 101") || !head.contains(&accept(&key)) {
            return Err(Error::new(ErrorKind::InvalidData, "сервер не говорит по WebSocket"));
        }
        let reader = Reader::new(tcp.try_clone()?, data.split_off(end), true);
        Ok(Client { tcp, reader })
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        self.tcp.write_all(&frame(TEXT, text.as_bytes(), true))
    }

    pub fn receive(&mut self) -> Result<Option<String>> {
        self.reader.message()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.tcp.write_all(&frame(CLOSE, &[], true));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn handshake_key() {
        assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn long_and_split_messages() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut out = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut reader = Reader::new(listener.accept().unwrap().0, Vec::new(), false);
        let long = "я".repeat(40_000);
        out.write_all(&frame(TEXT, long.as_bytes(), true)).unwrap();
        assert_eq!(reader.message().unwrap().unwrap(), long);
        let mut first = frame(TEXT, b"one ", true);
        first[0] &= 0x7F; // не последний кадр
        out.write_all(&[first, frame(PING, b"?", true), frame(0, b"two", true)].concat()).unwrap();
        assert_eq!(reader.message().unwrap().unwrap(), "one two");
        let mut pong = [0; 3];
        out.read_exact(&mut pong).unwrap();
        assert_eq!(pong, [0x80 | PONG, 1, b'?']);
        out.write_all(&frame(CLOSE, &[], true)).unwrap();
        assert!(reader.message().unwrap().is_none());
    }
}
