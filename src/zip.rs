//! Архивы zip: распаковка пакетов и сборка документов.

use std::fs;
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::{Component, Path};

fn bad() -> Error {
    Error::new(ErrorKind::InvalidData, "архив повреждён")
}

fn half(data: &[u8], at: usize) -> Result<usize> {
    data.get(at..at + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]]))).ok_or_else(bad)
}

fn word(data: &[u8], at: usize) -> Result<usize> {
    data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize).ok_or_else(bad)
}

struct Entry {
    name: String,
    packed: bool,
    size: usize,
    full: usize,
    at: usize,
}

pub struct Archive {
    file: std::cell::RefCell<fs::File>,
    entries: Vec<Entry>,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Archive> {
        let mut file = fs::File::open(path)?;
        let length = file.metadata()?.len();
        // Оглавление описано в последних байтах, перед ними может быть примечание
        let tail_at = length.saturating_sub(66_000);
        let mut tail = Vec::new();
        file.seek(SeekFrom::Start(tail_at))?;
        file.read_to_end(&mut tail)?;
        let end = tail.windows(4).rposition(|w| w == b"PK\x05\x06").ok_or_else(bad)?;
        let (count, size, start) = (half(&tail, end + 10)?, word(&tail, end + 12)?, word(&tail, end + 16)?);
        let mut list = vec![0; size];
        file.seek(SeekFrom::Start(start as u64))?;
        file.read_exact(&mut list)?;
        let mut entries = Vec::new();
        let mut at = 0;
        for _ in 0..count {
            if list.get(at..at + 4) != Some(b"PK\x01\x02") {
                return Err(bad());
            }
            let (name, extra, note) = (half(&list, at + 28)?, half(&list, at + 30)?, half(&list, at + 32)?);
            let text = list.get(at + 46..at + 46 + name).ok_or_else(bad)?;
            let packed = match half(&list, at + 10)? {
                0 => false,
                8 => true,
                _ => return Err(bad()),
            };
            entries.push(Entry {
                name: String::from_utf8_lossy(text).into_owned(),
                packed,
                size: word(&list, at + 20)?,
                full: word(&list, at + 24)?,
                at: word(&list, at + 42)?,
            });
            at += 46 + name + extra + note;
        }
        Ok(Archive { file: file.into(), entries })
    }

    fn read(&self, entry: &Entry) -> Result<Vec<u8>> {
        let mut file = self.file.borrow_mut();
        let mut head = [0; 30];
        file.seek(SeekFrom::Start(entry.at as u64))?;
        file.read_exact(&mut head)?;
        file.seek(SeekFrom::Current((half(&head, 26)? + half(&head, 28)?) as i64))?;
        let mut data = vec![0; entry.size];
        file.read_exact(&mut data)?;
        if !entry.packed {
            return Ok(data);
        }
        miniz_oxide::inflate::decompress_to_vec_with_limit(&data, entry.full).map_err(|_| bad())
    }

    /// Распаковывает файлы, имена которых подходят. Пути наружу пропускает.
    pub fn unpack(&self, target: &Path, wanted: impl Fn(&str) -> bool) -> Result<()> {
        for entry in self.entries.iter().filter(|e| !e.name.ends_with('/') && wanted(&e.name)) {
            let name = Path::new(&entry.name);
            if !name.components().all(|c| matches!(c, Component::Normal(_))) {
                continue;
            }
            let to = target.join(name);
            fs::create_dir_all(to.parent().unwrap_or(target))?;
            fs::write(to, self.read(entry)?)?;
        }
        Ok(())
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, b| (0..8).fold(crc ^ u32::from(*b), |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 }))
}

/// Собирает архив из файлов с такими именами и содержимым.
pub fn pack(files: &[(&str, String)]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let data = miniz_oxide::deflate::compress_to_vec(text.as_bytes(), 6);
        let at = out.len() as u32;
        // Общая часть заголовка: версия 2.0, имена в UTF-8, сжатие, время 1 января 1980
        let mut about = vec![20, 0, 0, 8, 8, 0, 0, 0, 33, 0];
        for n in [crc32(text.as_bytes()), data.len() as u32, text.len() as u32] {
            about.extend(n.to_le_bytes());
        }
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(data);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&about);
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let (count, start) = ((files.len() as u16).to_le_bytes(), out.len() as u32);
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([count, count].concat());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("jarvis-zip-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let long = "привет ".repeat(1000);
        fs::write(dir.join("a.zip"), pack(&[("папка/a.txt", long.clone()), ("../b.txt", "x".into()), ("c.txt", "нет".into())])).unwrap();
        // Обычная программа тоже должна понять такой архив
        if let Ok(done) = std::process::Command::new("python3").args(["-m", "zipfile", "-t"]).arg(dir.join("a.zip")).output() {
            assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
        }
        let zip = Archive::open(&dir.join("a.zip")).unwrap();
        zip.unpack(&dir.join("out"), |name| name != "c.txt").unwrap();
        let got = fs::read_to_string(dir.join("out/папка/a.txt"));
        let extra = dir.join("b.txt").exists() || dir.join("out/c.txt").exists();
        fs::remove_dir_all(&dir).unwrap();
        assert!(got.unwrap() == long && !extra);
    }
}
