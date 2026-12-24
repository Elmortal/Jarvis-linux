//! Горячие клавиши: общие и свои для каждой игры или программы.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::actions;
use crate::config::{read_json, write_json};
use crate::desk::shortcuts::{self, Backend, Problems, Wanted};
use crate::desk::keys;
use crate::engine::Assistant;
use crate::planner::new_id;
use crate::sys::{Res, demo, desktop, fail, thread};

/// Класс нашего окна.
const OWN: &str = "jarvis-linux";

#[derive(Clone, Serialize, Deserialize)]
pub struct Key {
    pub key: String,
    #[serde(rename = "do")]
    pub action: String,
    #[serde(default)]
    pub arg: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "match")]
    rules: Vec<String>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    keys: Vec<Key>,
}

fn yes() -> bool {
    true
}

/// Plasma 6 сама занимает Meta с F1…F12, поэтому здесь буквы.
fn default() -> Vec<Profile> {
    let key = |key: &str, action: &str| Key { key: key.into(), action: action.into(), arg: String::new() };
    vec![Profile {
        id: "all".into(),
        title: "Везде".into(),
        rules: Vec::new(),
        enabled: true,
        keys: vec![key("super+z", "listen"), key("super+alt+z", "macro.record")],
    }]
}

fn cut(text: &str, limit: usize) -> String {
    text.trim().chars().take(limit).collect()
}

/// Проверяет профили из файла или интерфейса. Первый — общий, он есть всегда.
fn clean(raw: &Json) -> Res<Vec<Profile>> {
    let Ok(mut profiles) = Vec::<Profile>::deserialize(raw) else { return fail("Неверный список клавиш") };
    for (i, p) in profiles.iter_mut().enumerate() {
        p.title = cut(&p.title, 80);
        if p.title.is_empty() {
            p.title = if i == 0 { "Везде" } else { "Без названия" }.into();
        }
        let mut seen: Vec<String> = Vec::new();
        for k in &mut p.keys {
            k.key = keys::combo(&k.key)?;
            k.arg = cut(&k.arg, 2000);
            if actions::get(&k.action).is_none() {
                return fail(format!("Нет действия «{}»", k.action));
            }
            if seen.contains(&k.key) {
                return fail(format!("{}: сочетание {} назначено дважды", p.title, k.key));
            }
            seen.push(k.key.clone());
        }
        p.rules = p.rules.iter().map(|m| cut(&m.to_lowercase(), 120)).filter(|m| !m.is_empty()).collect();
        if i == 0 {
            (p.id, p.rules) = ("all".into(), Vec::new());
        } else if p.rules.is_empty() {
            return fail(format!("{}: выберите игру или программу", p.title));
        } else if p.id.is_empty() {
            p.id = new_id();
        }
    }
    Ok(if profiles.is_empty() { default() } else { profiles })
}

/// steam_app_730 не должен совпасть с steam_app_7300. С «title:» сравнивается заголовок окна.
fn matches(rule: &str, class: &str, title: &str) -> bool {
    let (place, rule) = rule.strip_prefix("title:").map_or((class, rule), |r| (title, r.trim()));
    let place = place.to_lowercase();
    let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    !rule.is_empty()
        && place.match_indices(rule).any(|(at, _)| !letter(place[..at].chars().next_back()) && !letter(place[at + rule.len()..].chars().next()))
}

#[derive(Default)]
struct State {
    items: Vec<Profile>,
    /// Почему клавиши не работают.
    note: String,
    problems: Problems,
    window: (String, String),
    /// Недавние окна, последнее первым.
    windows: Vec<(String, String)>,
    table: IndexMap<String, Key>,
}

impl State {
    /// Профили, которые действуют в открытом сейчас окне.
    fn active(&self) -> Vec<&Profile> {
        let (class, title) = &self.window;
        let fits = |(i, p): &(usize, &Profile)| p.enabled && (*i == 0 || p.rules.iter().any(|r| matches(r, class, title)));
        self.items.iter().enumerate().filter(fits).map(|(_, p)| p).collect()
    }

    fn active_ids(&self) -> Vec<String> {
        self.active().iter().map(|p| p.id.clone()).collect()
    }
}

pub struct Hotkeys {
    path: PathBuf,
    state: Mutex<State>,
    backend: OnceLock<Box<dyn Backend>>,
    changed: crate::sys::Flag,
    paused: AtomicBool,
    /// Номер последней паузы: старая отсрочка не должна снять новую.
    pause: AtomicU64,
    closed: AtomicBool,
    running: AtomicUsize,
}

impl Hotkeys {
    pub fn load(path: PathBuf) -> Hotkeys {
        let items = read_json(&path).map_or_else(
            default,
            |raw| {
                clean(&raw).unwrap_or_else(|e| {
                    log!("hotkeys.json не прочитан: {}", e.0);
                    default()
                })
            },
        );
        Hotkeys {
            path,
            state: Mutex::new(State { items, ..State::default() }),
            backend: OnceLock::new(),
            changed: Default::default(),
            paused: Default::default(),
            pause: Default::default(),
            closed: Default::default(),
            running: Default::default(),
        }
    }

    pub fn start(&self, a: &Arc<Assistant>) {
        if !demo() {
            let a = a.clone();
            thread("hotkeys", move || a.hotkeys.work(&a));
        }
    }

    /// Все обращения к системе — отсюда: ответ X-сервера нельзя ждать в потоке, который его читает.
    fn work(&self, a: &Arc<Assistant>) {
        let (press, window) = (a.clone(), a.clone());
        let on_press = Box::new(move |key: &str| {
            let binding = press.hotkeys.state.lock().unwrap().table.get(key).cloned();
            if let Some(binding) = binding {
                press.hotkeys.go(&press, binding);
            }
        });
        let on_window = Box::new(move |class: String, title: String| window.hotkeys.window(class, title));
        let note = match shortcuts::open(on_press, on_window) {
            Ok(Some(backend)) => {
                let _ = self.backend.set(backend);
                String::new()
            }
            Ok(None) => "В этом окружении программа не может занять клавишу сама. Назначьте команду из строки в настройках клавиш окружения.".into(),
            Err(e) => e.0,
        };
        self.state.lock().unwrap().note = note;
        self.changed.set();
        while let Some(backend) = self.backend.get() {
            while !self.changed.wait(Duration::from_secs(3600)) {}
            self.changed.clear();
            if self.closed.load(Ordering::Relaxed) {
                return;
            }
            let paused = self.paused.load(Ordering::Relaxed);
            let mut table: IndexMap<String, Key> = IndexMap::new();
            if !paused {
                let state = self.state.lock().unwrap();
                // Профиль игры важнее общего, поэтому идёт позже
                table.extend(state.active().into_iter().flat_map(|p| &p.keys).map(|k| (k.key.clone(), k.clone())));
            }
            let wanted: Wanted = table.iter().map(|(key, k)| (key.clone(), title(k))).collect();
            self.state.lock().unwrap().table = table;
            let problems = backend.set(&wanted).unwrap_or_else(|e| {
                log!("клавиши не назначены: {}", e.0);
                wanted.keys().map(|key| (key.clone(), e.0.clone())).collect()
            });
            if !paused {
                self.state.lock().unwrap().problems = problems;
            }
            a.emit("hotkeys", json!({}));
        }
    }

    fn window(&self, class: String, title: String) {
        let mut state = self.state.lock().unwrap();
        if !class.is_empty() && !class.to_lowercase().split_whitespace().any(|w| w == OWN) {
            state.windows.retain(|w| w.0 != class);
            state.windows.insert(0, (class.clone(), title.clone()));
            state.windows.truncate(12);
        }
        let before = state.active_ids();
        state.window = (class, title);
        if state.active_ids() != before {
            self.changed.set();
        }
    }

    // --- нажатие

    fn go(&self, a: &Arc<Assistant>, binding: Key) {
        if self.running.fetch_add(1, Ordering::SeqCst) >= 4 {
            self.running.fetch_sub(1, Ordering::SeqCst);
            return; // прошлые нажатия ещё выполняются
        }
        let a = a.clone();
        thread("hotkey", move || {
            a.hotkey(&binding.action, &binding.arg);
            a.hotkeys.running.fetch_sub(1, Ordering::SeqCst);
        });
    }

    /// Нажатие, о котором сообщило само окружение: команда jarvis press.
    pub fn press(&self, a: &Arc<Assistant>, key: &str) -> Res<()> {
        let combo = keys::combo(key)?;
        let state = self.state.lock().unwrap();
        let find = |profiles: Vec<&Profile>| profiles.into_iter().rev().flat_map(|p| &p.keys).find(|k| k.key == combo).cloned();
        let found = find(state.active()).or_else(|| find(state.items.iter().filter(|p| p.enabled).collect()));
        drop(state);
        let Some(binding) = found else { return fail(format!("Сочетание {combo} не назначено")) };
        self.go(a, binding);
        Ok(())
    }

    // --- интерфейс

    pub fn export(&self) -> Json {
        json!(self.state.lock().unwrap().items)
    }

    pub fn public(&self) -> Json {
        let state = self.state.lock().unwrap();
        let windows: Vec<Json> = state.windows.iter().map(|(c, t)| json!({"cls": c, "title": t})).collect();
        json!({
            "profiles": state.items, "problems": state.problems, "note": state.note, "ready": self.backend.get().is_some() || demo(),
            "kde": desktop() == "kde", "windows": windows, "active": state.active_ids(),
            "window": {"cls": state.window.0, "title": state.window.1},
        })
    }

    pub fn save(&self, raw: &Json) -> Res<()> {
        let items = clean(raw)?;
        if let Err(e) = write_json(&self.path, &json!(items), true) {
            log!("клавиши не сохранились: {e}");
        }
        self.state.lock().unwrap().items = items;
        self.changed.set();
        Ok(())
    }

    /// Пока в окне выбирают сочетание, занятые клавиши должны дойти до него, а не сработать.
    pub fn pause(&self, a: &Arc<Assistant>, on: bool) {
        let number = self.pause.fetch_add(1, Ordering::SeqCst) + 1;
        self.paused.store(on, Ordering::Relaxed);
        self.changed.set();
        if on {
            // Окно могли закрыть, не закончив
            let a = a.clone();
            thread("pause", move || {
                std::thread::sleep(Duration::from_secs(20));
                if a.hotkeys.pause.load(Ordering::SeqCst) == number {
                    a.hotkeys.pause(&a, false);
                }
            });
        }
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.changed.set();
        if let Some(backend) = self.backend.get() {
            backend.close();
        }
    }
}

fn title(binding: &Key) -> String {
    let title = actions::get(&binding.action).map_or("", |a| a.title);
    if binding.arg.is_empty() { title.into() } else { cut(&format!("{title}: {}", binding.arg), 120) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_rules() {
        assert!(matches("steam_app_730", "steam_app_730", "") && !matches("steam_app_730", "steam_app_7300 x", ""));
        assert!(matches("title: дота", "x", "Дота 2") && !matches("title:", "", "x"));
        assert!(clean(&json!([{"keys": [{"key": "win+z", "do": "listen"}, {"key": "super+z", "do": "listen"}]}])).is_err());
        assert!(clean(&json!([{}, {"title": "Игра"}])).is_err());
        assert_eq!(clean(&json!([])).unwrap()[0].keys.len(), 2);
    }
}
