//! Пути XDG и настройки пользователя.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Map, Value, json};

use crate::sys::{env, home};

pub const APP: &str = "jarvis-linux";

fn xdg(var: &str, default: &str) -> PathBuf {
    env(var).map_or_else(|| home().join(default), PathBuf::from).join(APP)
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share")
}

pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}

pub fn models_dir() -> PathBuf {
    env("JARVIS_MODELS").map_or_else(|| data_dir().join("models"), PathBuf::from)
}

/// Точная модель понимает заметно больше, но ей нужны процессор и память.
fn default_stt() -> &'static str {
    // SAFETY: sysconf только читает параметры системы
    let memory = unsafe { libc::sysconf(libc::_SC_PAGESIZE) as f64 * libc::sysconf(libc::_SC_PHYS_PAGES) as f64 };
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    if cores >= 4 && memory > 3.5e9 { "gigaam-v3-ru" } else { "vosk-small-ru" }
}

/// Все настройки и их значения по умолчанию.
pub fn defaults() -> Value {
    json!({
        "assistant": {
            "name": "Джарвис",
            "wake_words": ["джарвис"],
            "heard_as": [], // как распознаётся имя именно у этого пользователя
            "address": "сэр", // как ассистент обращается к пользователю
            "follow_up_seconds": 6, // сколько ждать следующую команду без имени
            "replies": "all", // all | answers | off
        },
        "voice": {
            "enabled": true,
            "stt": default_stt(),
            "tts": "piper-dmitri",
            "speed": 1.0,
            "volume": 1.0,
            "sensitivity": 0.5,
            "input_device": "",
            "chime": true,
            "push_to_talk": false, // слушать только по «jarvis listen»
            "clap": "", // фраза, которую выполнит двойной хлопок
        },
        "ai": {
            "enabled": false,
            "provider": "ollama",
            "base_url": "",
            "model": "",
            "keys": {},
            "role": "short",
            "roles": {}, // свои тексты ролей: {"short": "…"}
            "allow_commands": true,
            "memory": [], // что ассистент помнит о пользователе
        },
        "general": {
            "city": "",
            "music_url": "https://music.yandex.ru",
            "search": "yandex",
            "screenshots_dir": "",
            "autostart": false,
            "confirm_power": true,
            "proxy": "", // для ИИ, погоды и загрузок; пусто — из окружения
        },
        "appearance": {"theme": "dark", "accent": "#e8b04a", "background": "", "background_dim": 0.6},
        "clipboard": {"enabled": true, "keep": false, "limit": 100}, // keep — помнить историю после перезапуска
        "sound": {"names": {}}, // {"id устройства": "как его называют"}
        "remote": {"enabled": false, "port": 8765, "token": ""},
        "obs": {"host": "127.0.0.1", "port": 4455, "password": ""},
        "home": {"url": "", "token": ""}, // Home Assistant
        "contacts": [], // [{"name": "Петя", "telegram": "username или +7…"}]
        "app_aliases": {}, // {"id приложения": ["моё название"]}
        "disabled_commands": [],
        "extra_phrases": {}, // {"id команды": ["своя фраза"]}
        "favorites": ["открой ютуб", "включи музыку", "сделай скриншот", "какая погода"],
        "setup_done": false,
    })
}

/// Словари с произвольными ключами заменяем целиком, иначе из них нельзя удалять.
const WHOLE: &[&str] = &["app_aliases", "extra_phrases", "roles", "names"];

/// Рекурсивно накладывает patch на base (списки заменяются целиком).
pub fn merge(base: &mut Map<String, Value>, patch: Map<String, Value>) {
    for (key, value) in patch {
        match (base.get_mut(&key), value) {
            (Some(Value::Object(old)), Value::Object(new)) if !WHOLE.contains(&key.as_str()) => merge(old, new),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

/// Атомарная запись: при сбое старый файл остаётся целым.
pub fn write_json(path: &Path, data: &Value, private: bool) -> std::io::Result<()> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temp = dir.join(format!(".{name}.{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    let written = (|| {
        let mode = if private { 0o600 } else { 0o644 };
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&temp)?;
        file.write_all(serde_json::to_string_pretty(data)?.as_bytes())?;
        std::fs::rename(&temp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}

/// Читает JSON; файла нет или он повреждён — `None`.
pub fn read_json(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    let parsed = serde_json::from_slice(&bytes).ok();
    if parsed.is_none() {
        // Повреждённый файл не теряем молча: откладываем рядом и начинаем с чистого.
        let mut broken = path.as_os_str().to_owned();
        broken.push(".broken");
        let _ = std::fs::rename(path, broken);
    }
    parsed
}

pub struct Settings {
    path: PathBuf,
    data: RwLock<Map<String, Value>>,
}

impl Settings {
    pub fn load(path: PathBuf) -> Self {
        let Value::Object(mut data) = defaults() else { unreachable!("настройки по умолчанию — словарь") };
        if let Some(Value::Object(saved)) = read_json(&path) {
            merge(&mut data, saved);
        }
        Settings { path, data: RwLock::new(data) }
    }

    /// Значение по пути через точку: `voice.stt`. Нет такого — `Null`.
    pub fn get(&self, dotted: &str) -> Value {
        let data = self.data.read().unwrap();
        let mut parts = dotted.split('.');
        let first = parts.next().and_then(|key| data.get(key));
        parts.fold(first, |node, key| node.and_then(|n| n.get(key))).cloned().unwrap_or(Value::Null)
    }

    pub fn text(&self, dotted: &str) -> String {
        self.get(dotted).as_str().unwrap_or_default().to_string()
    }

    pub fn flag(&self, dotted: &str) -> bool {
        self.get(dotted).as_bool().unwrap_or(false)
    }

    pub fn number(&self, dotted: &str) -> f64 {
        self.get(dotted).as_f64().unwrap_or(0.0)
    }

    pub fn list(&self, dotted: &str) -> Vec<String> {
        strings(&self.get(dotted))
    }

    pub fn update(&self, patch: Map<String, Value>) -> std::io::Result<()> {
        let mut data = self.data.write().unwrap();
        merge(&mut data, patch);
        write_json(&self.path, &Value::Object(data.clone()), true)
    }

    /// Все настройки вместе с секретами.
    pub fn all(&self) -> Value {
        Value::Object(self.data.read().unwrap().clone())
    }

    /// Копия для интерфейса: вместо ключей и паролей — только признак, что они есть.
    pub fn public(&self) -> Value {
        let filled = |v: &Value| Value::Bool(v.as_str().is_some_and(|s| !s.is_empty()));
        let mut out = Value::Object(self.data.read().unwrap().clone());
        if let Some(keys) = out["ai"]["keys"].as_object_mut() {
            keys.values_mut().for_each(|v| *v = filled(v));
        }
        out["obs"]["password"] = filled(&out["obs"]["password"]);
        out["home"]["token"] = filled(&out["home"]["token"]);
        if let Some(remote) = out["remote"].as_object_mut() {
            remote.shift_remove("token");
        }
        out
    }
}

/// Не даёт записать в настройки неизвестные ключи и значения не того типа. Ошибка — почему нельзя.
pub fn valid_patch(patch: &Value) -> Result<Map<String, Value>, String> {
    fn check(patch: &Value, shape: &Value, path: &str) -> Result<Map<String, Value>, String> {
        let Some(patch) = patch.as_object() else { return Err("Ожидались настройки".into()) };
        let mut out = Map::new();
        for (key, value) in patch {
            let place = format!("{path}{key}");
            let good = match shape.get(key) {
                None => return Err(format!("Нет такой настройки: {place}")),
                Some(old @ Value::Object(inside)) if !inside.is_empty() => {
                    out.insert(key.clone(), Value::Object(check(value, old, &format!("{place}."))?));
                    continue;
                }
                Some(old) => std::mem::discriminant(old) == std::mem::discriminant(value),
            };
            if !good {
                return Err(format!("Неверное значение: {place}"));
            }
            out.insert(key.clone(), value.clone());
        }
        Ok(out)
    }
    check(patch, &defaults(), "")
}

/// Строки из списка JSON; всё остальное пропускается.
pub fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(String::from)).collect()
}

/// Случайная строка для секретов: 32 байта, base64url без «=».
pub fn new_secret() -> std::io::Result<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut out = String::with_capacity(43);
    for chunk in bytes.chunks(3) {
        let n = (0..3).fold(0u32, |n, i| n << 8 | u32::from(chunk.get(i).copied().unwrap_or(0)));
        out.extend((0..=chunk.len()).map(|i| char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize])));
    }
    Ok(out)
}

/// Постоянный секрет, которым интерфейс доказывает, что его открыл пользователь.
pub fn server_token(dir: &Path) -> std::io::Result<String> {
    let path = dir.join("token");
    if let Ok(token) = std::fs::read_to_string(&path)
        && token.trim().len() >= 32
    {
        return Ok(token.trim().to_string());
    }
    let token = new_secret()?;
    std::fs::create_dir_all(dir)?;
    // Старый файл мог быть открыт всем: права задаём новому, а не дописываем в прежний
    let _ = std::fs::remove_file(&path);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(token.as_bytes())?;
    Ok(token)
}
