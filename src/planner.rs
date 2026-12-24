//! Таймеры, напоминания, будильники, расписание и заметки. Переживают перезапуск.

use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDateTime, TimeDelta};
use serde_json::{Value as Json, json};

use crate::config::{read_json, write_json};
use crate::sys::thread;

/// Просроченные команды не выполняем: иначе «выключи через час» сработает на следующее утро.
const LATE: TimeDelta = TimeDelta::minutes(2);

pub fn now() -> NaiveDateTime {
    Local::now().naive_local()
}

pub fn iso(at: NaiveDateTime) -> String {
    at.format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// Время из файла или от интерфейса, с секундами или без.
pub fn parse_iso(text: &str) -> Option<NaiveDateTime> {
    ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"].iter().find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
}

pub fn new_id() -> String {
    crate::config::new_secret().map(|s| s.replace(['-', '_'], "x")[..10].to_lowercase()).unwrap_or_else(|_| now().and_utc().timestamp_micros().to_string())
}

pub fn next_time(mut at: NaiveDateTime, repeat: &str, now: NaiveDateTime) -> NaiveDateTime {
    let step = TimeDelta::days(if repeat == "weekly" { 7 } else { 1 });
    let day = |at: NaiveDateTime| at.weekday().num_days_from_monday();
    while at <= now || (repeat == "weekdays" && day(at) > 4) || (repeat == "weekends" && day(at) < 5) {
        at += step;
    }
    at
}

fn time_of(item: &Json) -> NaiveDateTime {
    item["at"].as_str().and_then(parse_iso).unwrap_or_default()
}

#[derive(Default)]
struct State {
    items: Vec<Json>,
    notes: Vec<Json>,
    stop: bool,
}

type OnDue = Box<dyn Fn(Json, bool) + Send + Sync>;

pub struct Planner {
    path: PathBuf,
    state: Mutex<State>,
    wake: Condvar,
    /// Что сделать, когда срок наступил: запись и опоздала ли она.
    pub on_due: OnceLock<OnDue>,
    pub on_change: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Planner {
    pub fn load(path: PathBuf) -> Planner {
        let saved = read_json(&path).unwrap_or_default();
        let list = |key: &str| saved[key].as_array().cloned().unwrap_or_default();
        let items = list("items").into_iter().filter(|i| i["at"].as_str().and_then(parse_iso).is_some()).collect();
        let state = State { items, notes: list("notes"), stop: false };
        Planner { path, state: Mutex::new(state), wake: Condvar::new(), on_due: OnceLock::new(), on_change: OnceLock::new() }
    }

    pub fn start(self: &Arc<Self>) {
        let it = self.clone();
        thread("planner", move || it.run());
    }

    pub fn close(&self) {
        self.state.lock().unwrap().stop = true;
        self.wake.notify_all();
    }

    fn save(&self, state: MutexGuard<State>) {
        if let Err(e) = write_json(&self.path, &json!({"items": state.items, "notes": state.notes}), true) {
            log!("расписание не сохранилось: {e}");
        }
        drop(state);
        self.wake.notify_all();
        if let Some(tell) = self.on_change.get() {
            tell();
        }
    }

    // --- расписание

    pub fn add(&self, kind: &str, at: NaiveDateTime, text: &str, repeat: &str) -> Json {
        let at = if repeat.is_empty() { at } else { next_time(at, repeat, now()) };
        let item = json!({"id": new_id(), "kind": kind, "at": iso(at), "text": text, "repeat": repeat, "created": iso(now())});
        let mut state = self.state.lock().unwrap();
        state.items.push(item.clone());
        self.save(state);
        item
    }

    /// Убирает то, что подходит под условие, и возвращает, сколько убрал.
    fn drop_where(&self, pick: impl Fn(&mut State) -> &mut Vec<Json>, gone: impl Fn(&Json) -> bool) -> usize {
        let mut state = self.state.lock().unwrap();
        let list = pick(&mut state);
        let before = list.len();
        list.retain(|i| !gone(i));
        let count = before - list.len();
        if count > 0 {
            self.save(state);
        }
        count
    }

    pub fn remove(&self, id: &str) -> bool {
        self.drop_where(|s| &mut s.items, |i| i["id"] == id) > 0
    }

    /// Отмена голосом. Разовые отложенные команды отменяются вместе с таймерами, расписание остаётся.
    pub fn clear(&self, kind: &str) -> usize {
        self.drop_where(|s| &mut s.items, |i| i["kind"] == kind || (kind == "timer" && i["kind"] == "command" && i["repeat"] == ""))
    }

    pub fn upcoming(&self) -> Vec<Json> {
        let mut items = self.state.lock().unwrap().items.clone();
        items.sort_by_key(time_of);
        items
    }

    fn run(&self) {
        let mut state = self.state.lock().unwrap();
        while !state.stop {
            let now = now();
            let (due, rest): (Vec<Json>, Vec<Json>) = std::mem::take(&mut state.items).into_iter().partition(|i| time_of(i) <= now);
            state.items = rest;
            if due.is_empty() {
                // Не спим дольше 20 секунд: после сна компьютера и перевода часов время прыгает
                let soonest = state.items.iter().map(|i| (time_of(i) - now).num_milliseconds()).min().unwrap_or(i64::MAX);
                let wait = Duration::from_millis(soonest.clamp(50, 20_000) as u64);
                state = self.wake.wait_timeout(state, wait).unwrap().0;
                continue;
            }
            let mut fire = Vec::new();
            for item in due {
                let late = now - time_of(&item) > LATE;
                if let Some(repeat) = item["repeat"].as_str().filter(|r| !r.is_empty()) {
                    let mut again = item.clone();
                    again["at"] = iso(next_time(time_of(&item), repeat, now)).into();
                    state.items.push(again);
                }
                if item["kind"] != "command" || !late {
                    fire.push((item, late));
                }
            }
            self.save(state);
            if let Some(tell) = self.on_due.get() {
                fire.into_iter().for_each(|(item, late)| tell(item, late));
            }
            state = self.state.lock().unwrap();
        }
    }

    // --- заметки

    pub fn notes(&self) -> Vec<Json> {
        self.state.lock().unwrap().notes.clone()
    }

    pub fn add_note(&self, text: &str) -> Json {
        let note = json!({"id": new_id(), "text": text.trim(), "at": iso(now())});
        let mut state = self.state.lock().unwrap();
        state.notes.insert(0, note.clone());
        self.save(state);
        note
    }

    pub fn edit_note(&self, id: &str, text: &str) -> bool {
        let mut state = self.state.lock().unwrap();
        let Some(note) = state.notes.iter_mut().find(|n| n["id"] == id) else { return false };
        note["text"] = text.trim().into();
        self.save(state);
        true
    }

    pub fn remove_note(&self, id: &str) -> bool {
        self.drop_where(|s| &mut s.notes, |n| n["id"] == id) > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn repeats_fall_on_the_right_days() {
        let at = |text: &str| parse_iso(text).unwrap();
        let friday = at("2026-12-25T10:00");
        assert_eq!(next_time(at("2026-12-25T09:00"), "weekdays", friday), at("2026-12-28T09:00"));
        assert_eq!(next_time(at("2026-12-25T09:00"), "weekends", friday), at("2026-12-26T09:00"));
        assert_eq!(next_time(at("2026-12-25T11:00"), "daily", friday), at("2026-12-25T11:00"));
        assert_eq!(next_time(at("2026-12-20T09:00"), "weekly", friday), at("2026-12-27T09:00"));
    }

    #[test]
    fn fires_and_forgets_late_commands() {
        let path = std::env::temp_dir().join(format!("jarvis-plan-{}.json", std::process::id()));
        let old = iso(now() - TimeDelta::hours(3));
        let item = |id: &str, kind: &str, repeat: &str| json!({"id": id, "kind": kind, "at": old, "text": id, "repeat": repeat});
        write_json(&path, &json!({"items": [item("late", "command", ""), item("daily", "command", "daily"), item("tea", "timer", "")]}), true).unwrap();
        let plan = Arc::new(Planner::load(path.clone()));
        let (send, got) = mpsc::channel();
        let _ = plan.on_due.set(Box::new(move |item, late| send.send((item["text"].as_str().unwrap().to_string(), late)).unwrap()));
        plan.add("timer", now(), "сейчас", "");
        plan.start();
        let wait = || got.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!((wait(), wait()), (("tea".to_string(), true), ("сейчас".to_string(), false)));
        let left = plan.upcoming();
        plan.close();
        let _ = std::fs::remove_file(path);
        assert!(left.len() == 1 && left[0]["id"] == "daily" && time_of(&left[0]) > now());
    }
}
