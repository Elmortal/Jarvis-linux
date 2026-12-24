//! История буфера обмена. По умолчанию живёт до выхода из программы, на диск попадает только закреплённое.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::config::{read_json, write_json};
use crate::desk::clipboard;
use crate::engine::Assistant;
use crate::planner::new_id;
use crate::sys::{Fail, Res, demo, fail};

/// Более длинное не храним.
const MAX_TEXT: usize = 200_000;

#[derive(Clone, Serialize, Deserialize)]
struct Clip {
    id: String,
    text: String,
    at: f64,
    #[serde(default)]
    pin: bool,
}

#[derive(Default)]
struct Watch {
    stop: Option<clipboard::Stop>,
    source: &'static str,
    note: String,
}

pub struct Clips {
    path: PathBuf,
    items: Mutex<Vec<Clip>>,
    watch: Mutex<Watch>,
}

impl Clips {
    pub fn load(path: PathBuf) -> Clips {
        let saved = read_json(&path).unwrap_or_default();
        let items = saved.as_array().into_iter().flatten().filter_map(|i| Clip::deserialize(i).ok()).collect();
        Clips { path, items: Mutex::new(items), watch: Mutex::default() }
    }

    /// Включает или выключает наблюдение по настройкам.
    pub fn start(&self, a: &Arc<Assistant>) {
        let want = a.settings.flag("clipboard.enabled") && !demo();
        let mut watch = self.watch.lock().unwrap();
        if want == watch.stop.is_some() {
            return;
        }
        if let Some(stop) = watch.stop.take() {
            stop();
            watch.source = "";
            return;
        }
        let it = a.clone();
        match clipboard::watch(move |text| it.clips.add(&it, &text)) {
            Ok((source, stop)) => *watch = Watch { stop: Some(stop), source, note: String::new() },
            Err(e) => watch.note = e.0,
        }
    }

    pub fn close(&self) {
        if let Some(stop) = self.watch.lock().unwrap().stop.take() {
            stop();
        }
    }

    pub fn add(&self, a: &Assistant, text: &str) {
        if text.trim().is_empty() || text.len() > MAX_TEXT * 2 || text.chars().count() > MAX_TEXT {
            return;
        }
        let mut items = self.items.lock().unwrap();
        let old = items.iter().position(|i| i.text == text);
        if old == Some(0) {
            return;
        }
        let mut item = match old {
            Some(n) => items.remove(n),
            None => Clip { id: new_id(), text: text.into(), at: 0.0, pin: false },
        };
        item.at = chrono::Local::now().timestamp_millis() as f64 / 1000.0;
        items.insert(0, item);
        let mut left = a.settings.number("clipboard.limit").max(1.0) as i64;
        // Закреплённое в счёт не идёт
        items.retain(|i| {
            left -= i64::from(!i.pin);
            i.pin || left >= 0
        });
        drop(items);
        self.save(a);
    }

    pub fn save(&self, a: &Assistant) {
        let keep = a.settings.flag("clipboard.keep");
        let items = self.items.lock().unwrap();
        let stored: Vec<&Clip> = items.iter().filter(|i| keep || i.pin).collect();
        if (!stored.is_empty() || self.path.exists())
            && let Err(e) = write_json(&self.path, &json!(stored), true)
        {
            log!("история буфера не сохранилась: {e}");
        }
        drop(items);
        a.emit("clips", json!({}));
    }

    /// Меняет одну запись, если она ещё есть.
    fn change(&self, a: &Assistant, id: &str, change: impl FnOnce(&mut Vec<Clip>, usize)) -> Res<()> {
        let mut items = self.items.lock().unwrap();
        let Some(n) = items.iter().position(|i| i.id == id) else { return fail("Этой записи уже нет") };
        change(&mut items, n);
        drop(items);
        self.save(a);
        Ok(())
    }

    pub fn pin(&self, a: &Assistant, id: &str, on: bool) -> Res<()> {
        self.change(a, id, |items, n| items[n].pin = on)
    }

    pub fn remove(&self, a: &Assistant, id: &str) -> Res<()> {
        self.change(a, id, |items, n| drop(items.remove(n)))
    }

    pub fn text(&self, id: &str) -> Res<String> {
        self.items.lock().unwrap().iter().find(|i| i.id == id).map(|i| i.text.clone()).ok_or_else(|| Fail("Этой записи уже нет".into()))
    }

    /// n-е скопированное: 1 — последнее, 2 — то, что было перед ним.
    pub fn nth(&self, a: &Assistant, n: i64) -> Res<String> {
        if !a.settings.flag("clipboard.enabled") {
            return fail("История буфера выключена в настройках");
        }
        let items = self.items.lock().unwrap();
        match usize::try_from(n - 1).ok().and_then(|n| items.get(n)) {
            Some(item) => Ok(item.text.clone()),
            None => {
                let note = self.watch.lock().unwrap().note.clone();
                let count = items.len();
                fail(if !note.is_empty() { note } else if count == 0 { "История буфера пуста".into() } else { format!("В истории только {count}") })
            }
        }
    }

    /// Стирает всё, кроме закреплённого; возвращает, сколько стёрто и сколько осталось.
    pub fn clear(&self, a: &Assistant) -> (usize, usize) {
        let mut items = self.items.lock().unwrap();
        let before = items.len();
        items.retain(|i| i.pin);
        let left = items.len();
        drop(items);
        self.save(a);
        (before - left, left)
    }

    pub fn public(&self) -> Json {
        let shown = |i: &Clip| json!({"id": i.id, "text": i.text.chars().take(4000).collect::<String>(), "at": i.at, "pin": i.pin, "size": i.text.chars().count()});
        let items: Vec<Json> = self.items.lock().unwrap().iter().map(shown).collect();
        let watch = self.watch.lock().unwrap();
        let note = if watch.note.is_empty() { clipboard::trouble(watch.source).to_string() } else { watch.note.clone() };
        json!({"items": items, "note": note})
    }
}
