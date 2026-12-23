//! Модели распознавания и голоса, библиотека для них: список, загрузка с проверкой контрольной
//! суммы, распаковка.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::config;
use crate::info;
use crate::net::{Problem, Request};
use crate::sys::{Fail, Res, fail};

pub struct Model {
    pub id: &'static str,
    /// vad | stt | tts | lib
    pub kind: &'static str,
    pub title: &'static str,
    pub note: &'static str,
    /// Полный адрес или путь внутри выпусков sherpa-onnx.
    url: &'static str,
    pub bytes: u64,
    sha256: &'static str,
}

const BASE: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download/";

#[rustfmt::skip]
pub const MODELS: &[Model] = &[
    Model {
        id: "silero-vad", kind: "vad", title: "Silero VAD", note: "Находит речь в звуке", bytes: 643_854,
        url: "asr-models/silero_vad.onnx", sha256: "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
    },
    Model {
        id: "vosk-small-ru", kind: "stt", title: "Быстрая", note: "24 МБ, для слабых компьютеров; имя и редкие слова слышит хуже", bytes: 24_110_855,
        url: "asr-models/sherpa-onnx-streaming-zipformer-small-ru-vosk-int8-2025-08-16.tar.bz2", sha256: "6ba68a01ff3c5445aaf2d61e9b97b026f1149dcc9049d11af3f44f55176341d8",
    },
    Model {
        id: "gigaam-v3-ru", kind: "stt", title: "Точная", note: "163 МБ, понимает заметно лучше; нужны 4 ядра и 4 ГБ памяти", bytes: 163_286_197,
        url: "asr-models/sherpa-onnx-nemo-ctc-giga-am-v3-russian-2025-12-16.tar.bz2", sha256: "e1291d704460cab4a01716081170c86c12f6b15338a1534f71cc5956922adb52",
    },
    Model {
        id: "piper-dmitri", kind: "tts", title: "Дмитрий", note: "мужской, спокойный", bytes: 21_129_441,
        url: "tts-models/vits-piper-ru_RU-dmitri-medium-int8.tar.bz2", sha256: "7636793307f634ce54c6e65528a91a61683114f1a6635a08caf64ba6c54e6a63",
    },
    Model {
        id: "piper-ruslan", kind: "tts", title: "Руслан", note: "мужской, низкий", bytes: 21_127_907,
        url: "tts-models/vits-piper-ru_RU-ruslan-medium-int8.tar.bz2", sha256: "93b9f8c7b34c1420bdc253a0ce5ab1cb6b6be2e8fa26c1f3b36c6189233c3e7e",
    },
    Model {
        id: "piper-denis", kind: "tts", title: "Денис", note: "мужской, живой", bytes: 21_058_905,
        url: "tts-models/vits-piper-ru_RU-denis-medium-int8.tar.bz2", sha256: "d710e29eb7854c42461d16d65d3cef753cc559639ca75806edc75ba71f23af66",
    },
    Model {
        id: "piper-irina", kind: "tts", title: "Ирина", note: "женский", bytes: 21_149_417,
        url: "tts-models/vits-piper-ru_RU-irina-medium-int8.tar.bz2", sha256: "b0000a509f7551a80742eed5c43b8eb03f469cb9f0a42f6feee96ce0da0ebab8",
    },
];

/// Библиотека распознавания и синтеза речи: собранная для любых Linux с glibc, из пакета на PyPI.
const fn engine(url: &'static str, bytes: u64, sha256: &'static str) -> Option<Model> {
    Some(Model { id: ENGINE_ID, kind: "lib", title: "Движок речи", note: "Распознавание и синтез", url, bytes, sha256 })
}
pub const ENGINE_ID: &str = "engine-1.13.8";
#[cfg(target_arch = "x86_64")]
pub static ENGINE: Option<Model> = engine(
    "https://files.pythonhosted.org/packages/b6/ca/e27c1fb5c54b181d4a5450f3d5c789d9da02eb42dc9b20cfdab5dda4c864/sherpa_onnx_core-1.13.8-py3-none-manylinux2014_x86_64.whl",
    10_642_497,
    "4da90acf435373d7b2ba9cc0be806e7e274d28f63f5780880b5dea6721626e36",
);
#[cfg(target_arch = "aarch64")]
pub static ENGINE: Option<Model> = engine(
    "https://files.pythonhosted.org/packages/9c/72/02227b14cd3fb3d504a8814ad144ed321a53331948c893821e02f4abb1d7/sherpa_onnx_core-1.13.8-py3-none-manylinux2014_aarch64.whl",
    13_353_426,
    "a51a03d55c376c32e15dd63ea852236042ba91a5cd73e253bbf7cf21f6582ba9",
);
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
pub static ENGINE: Option<Model> = None;

static LOCK: Mutex<()> = Mutex::new(());

pub fn get(id: &str) -> Option<&'static Model> {
    MODELS.iter().chain(ENGINE.as_ref()).find(|m| m.id == id)
}

pub fn path(id: &str) -> PathBuf {
    config::models_dir().join(id)
}

pub fn installed(id: &str) -> bool {
    path(id).join(".ok").is_file()
}

pub fn status() -> Vec<Json> {
    let all = MODELS.iter();
    all.map(|m| json!({"id": m.id, "kind": m.kind, "title": m.title, "note": m.note, "bytes": m.bytes, "installed": installed(m.id)})).collect()
}

/// Файл внутри модели по началу и концу имени; из нескольких лучше сжатый.
pub fn find(id: &str, start: &str, end: &str) -> Res<String> {
    let mut found: Vec<(bool, String)> = fs::read_dir(path(id))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(start) && name.ends_with(end))
        .map(|name| (!name.contains("int8"), name))
        .collect();
    found.sort();
    match found.first() {
        Some((_, name)) => Ok(path(id).join(name).to_string_lossy().into_owned()),
        None => fail(format!("Модель «{}» повреждена: нет {start}*{end}. Скачайте её заново", get(id).map_or(id, |m| m.title))),
    }
}

pub fn remove(id: &str) {
    if get(id).is_some() {
        let _ = fs::remove_dir_all(path(id));
    }
}

/// Скачивает и распаковывает модель; `progress(готово, всего)` — в байтах.
pub fn install(id: &str, mut progress: impl FnMut(u64, u64)) -> Res<()> {
    let Some(model) = get(id) else { return fail(format!("Нет такой модели: {id}")) };
    let _lock = LOCK.lock().unwrap();
    if installed(id) {
        return Ok(());
    }
    let dir = config::models_dir();
    let disk = |e: std::io::Error| Fail(format!("Не удалось записать модель на диск: {e}"));
    fs::create_dir_all(&dir).map_err(disk)?;
    if info::disk(&dir).1 < model.bytes * 4 {
        return fail(format!("Мало места на диске: нужно {}", info::size(model.bytes * 4)));
    }
    let temp = dir.join(format!(".download-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    fs::create_dir_all(temp.join("out")).map_err(disk)?;
    let done = (|| {
        let name = model.url.rsplit('/').next().unwrap_or_default();
        let archive = temp.join(name);
        download(model, &archive, &mut progress)?;
        let mut unpacked = temp.join("out");
        if name.ends_with(".tar.bz2") {
            untar(&archive, &unpacked).map_err(disk)?;
        } else if name.ends_with(".whl") {
            crate::zip::Archive::open(&archive).and_then(|zip| zip.unpack(&unpacked, |name| name.starts_with("sherpa_onnx/lib/"))).map_err(disk)?;
        } else {
            fs::rename(&archive, unpacked.join(name)).map_err(disk)?;
        }
        // Если внутри одна папка, нужна она, а не обёртка
        loop {
            let inner: Vec<_> = fs::read_dir(&unpacked).map_err(disk)?.flatten().map(|e| e.path()).collect();
            match &inner[..] {
                [only] if only.is_dir() => unpacked = only.clone(),
                _ => break,
            }
        }
        fs::write(unpacked.join(".ok"), model.sha256).map_err(disk)?;
        let _ = fs::remove_dir_all(path(id));
        fs::rename(&unpacked, path(id)).map_err(disk)
    })();
    let _ = fs::remove_dir_all(&temp);
    done
}

fn download(model: &Model, target: &Path, progress: &mut impl FnMut(u64, u64)) -> Res<()> {
    let url = if model.url.starts_with("https:") { model.url.to_string() } else { format!("{BASE}{}", model.url) };
    let broken = |e: &dyn std::fmt::Display| Fail(format!("Не удалось скачать «{}»: {e}", model.title));
    let mut file = fs::File::create(target).map_err(|e| broken(&e))?;
    let mut digest = Sha256::new();
    let mut done = 0;
    for attempt in 0..5 {
        // При обрыве докачиваем с места остановки
        let mut request = Request::get(&url).idle(30);
        if done > 0 {
            std::thread::sleep(std::time::Duration::from_secs(attempt));
            request = request.header("Range", &format!("bytes={done}-"));
        }
        let result = request.send().and_then(|mut reply| {
            if !reply.ok() {
                return Err(Problem::Other(format!("сервер ответил {}", reply.status)));
            }
            if done > 0 && reply.status != 206 {
                (digest, done) = (Sha256::new(), 0);
                file = fs::File::create(target)?;
            }
            loop {
                let chunk = reply.chunk()?;
                if chunk.is_empty() {
                    return Ok(());
                }
                file.write_all(&chunk)?;
                digest.update(&chunk);
                done += chunk.len() as u64;
                progress(done, model.bytes);
            }
        });
        match result {
            Ok(()) if done >= model.bytes => break,
            Err(e) if attempt == 4 => return Err(broken(&e)),
            _ => {}
        }
    }
    let sum: String = digest.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum == model.sha256 { Ok(()) } else { fail(format!("Файл «{}» повреждён или подменён: контрольная сумма не совпала", model.title)) }
}

/// Распаковывает только обычные файлы и папки: ссылки и пути наружу моделям не нужны.
fn untar(archive: &Path, target: &Path) -> std::io::Result<()> {
    let file = std::io::BufReader::new(fs::File::open(archive)?);
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(file));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let name = entry.path()?.into_owned();
        let safe = name.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        let to = target.join(&name);
        if !safe {
            continue;
        }
        if entry.header().entry_type().is_dir() {
            fs::create_dir_all(&to)?;
        } else if entry.header().entry_type().is_file() {
            if let Some(dir) = to.parent() {
                fs::create_dir_all(dir)?;
            }
            std::io::copy(&mut entry.by_ref(), &mut fs::File::create(&to)?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_cannot_escape() {
        let dir = std::env::temp_dir().join(format!("jarvis-tar-{}", std::process::id()));
        fs::create_dir_all(dir.join("out")).unwrap();
        let mut pack = tar::Builder::new(bzip2::write::BzEncoder::new(fs::File::create(dir.join("a.tar.bz2")).unwrap(), bzip2::Compression::fast()));
        for name in ["model/tokens.txt", "evil"] {
            let mut head = tar::Header::new_gnu();
            head.set_size(2);
            head.set_mode(0o644);
            let raw: &[u8] = if name == "evil" { b"../evil.txt" } else { name.as_bytes() };
            head.as_old_mut().name[..raw.len()].copy_from_slice(raw);
            head.set_cksum();
            pack.append(&head, &b"ok"[..]).unwrap();
        }
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        pack.append_link(&mut link, "model/link", "/etc/passwd").unwrap();
        pack.into_inner().unwrap().finish().unwrap();
        untar(&dir.join("a.tar.bz2"), &dir.join("out")).unwrap();
        let good = fs::read_to_string(dir.join("out/model/tokens.txt")).unwrap();
        let bad = dir.join("evil.txt").exists() || dir.join("out/model/link").exists();
        fs::remove_dir_all(&dir).unwrap();
        assert!(good == "ok" && !bad);
    }
}
