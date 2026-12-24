//! Макросы: запись клавиш и мыши, хранение и повтор.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::config::{read_json, write_json};
use crate::desk::record::{self, Act, Recorder, Step, Taken};
use crate::desk::{keys, power};
use crate::engine::Assistant;
use crate::nlu::name_score;
use crate::outputs::closest;
use crate::planner::{iso, new_id, now};
use crate::sys::{Fail, Flag, Res, demo, demo_note, fail, thread};

/// Событий в одном макросе.
const LIMIT: usize = 20_000;

#[derive(Clone)]
pub struct Macro {
    pub id: String,
    pub title: String,
    steps: Vec<Step>,
    screen: Option<[i64; 4]>,
    /// 0 — без пауз.
    speed: f64,
    /// 0 — пока не остановят.
    repeat: i64,
    /// Секунд между повторами.
    gap: f64,
    at: String,
}

impl Macro {
    /// Проверяет макрос из файла или интерфейса.
    pub fn read(raw: &Json) -> Res<Macro> {
        let bad = || Fail("Неверный макрос".into());
        let list = raw["steps"].as_array().filter(|s| s.len() <= LIMIT).ok_or_else(bad)?;
        let steps = list.iter().map(|s| Step::from_json(s).map(|s| Step(s.0.min(600_000), s.1))).collect::<Option<Vec<_>>>().ok_or_else(bad)?;
        let screen: Option<Vec<i64>> = raw["screen"].as_array().and_then(|s| s.iter().map(Json::as_i64).collect());
        let text = |key: &str| raw[key].as_str().unwrap_or_default().trim().chars().take(80).collect::<String>();
        let or = |text: String, other: String| if text.is_empty() { other } else { text };
        Ok(Macro {
            id: or(text("id"), new_id()),
            title: or(text("title"), "Макрос".into()),
            steps,
            screen: screen.and_then(|s| s.try_into().ok()),
            speed: raw["speed"].as_f64().unwrap_or(1.0).clamp(0.0, 20.0),
            repeat: raw["repeat"].as_f64().unwrap_or(1.0).clamp(0.0, 100_000.0) as i64,
            gap: raw["gap"].as_f64().unwrap_or(0.0).clamp(0.0, 3600.0),
            at: or(text("at"), iso(now())),
        })
    }

    pub fn json(&self) -> Json {
        let steps: Vec<Json> = self.steps.iter().map(|s| s.to_json()).collect();
        json!({"id": self.id, "title": self.title, "steps": steps, "screen": self.screen, "speed": self.speed, "repeat": self.repeat, "gap": self.gap, "at": self.at})
    }

    fn public(&self) -> Json {
        let lines = record::describe(&self.steps);
        let mut out = self.json();
        out["steps"] = Json::Null;
        out["count"] = lines.len().into();
        out["lines"] = lines.into_iter().take(200).collect();
        out["seconds"] = ((self.steps.iter().map(|s| s.0).sum::<u64>() as f64 / 100.0).round() / 10.0).into();
        out["places"] = self.steps.iter().any(|s| matches!(s.1, Act::Move(..))).into();
        out["clicks"] = self.steps.iter().any(|s| matches!(s.1, Act::Down(0x110..0x118))).into();
        out
    }
}

#[derive(Default)]
struct State {
    items: Vec<Macro>,
    recorder: Option<Recorder>,
    /// "" | asking | recording
    stage: &'static str,
    title: String,
    since: f64,
    /// id того, что сейчас повторяется
    playing: String,
}

pub struct Macros {
    path: PathBuf,
    state: Mutex<State>,
    stop: Flag,
    /// Занят, пока макрос выполняется: дождавшись его, знаем, что клавиши отпущены.
    player: Mutex<()>,
}

impl Macros {
    pub fn load(path: PathBuf) -> Macros {
        let mut items = Vec::new();
        for raw in read_json(&path).unwrap_or_default().as_array().into_iter().flatten() {
            match Macro::read(raw) {
                Ok(item) => items.push(item),
                Err(e) => log!("macros.json: макрос пропущен, {}", e.0),
            }
        }
        Macros { path, state: Mutex::new(State { items, ..State::default() }), stop: Flag::default(), player: Mutex::default() }
    }

    // --- хранение

    fn changed(&self, a: &Assistant) {
        a.emit("macros", self.status());
    }

    pub fn status(&self) -> Json {
        let s = self.state.lock().unwrap();
        json!({"state": if s.stage.is_empty() { "idle" } else { s.stage }, "playing": s.playing, "since": s.since})
    }

    pub fn recording(&self) -> bool {
        !self.state.lock().unwrap().stage.is_empty()
    }

    pub fn playing(&self) -> String {
        self.state.lock().unwrap().playing.clone()
    }

    pub fn titles(&self) -> Vec<String> {
        self.state.lock().unwrap().items.iter().map(|m| m.title.clone()).collect()
    }

    pub fn public(&self) -> Json {
        self.state.lock().unwrap().items.iter().map(Macro::public).collect()
    }

    pub fn export(&self) -> Json {
        self.state.lock().unwrap().items.iter().map(Macro::json).collect()
    }

    fn update(&self, a: &Assistant, change: impl FnOnce(&mut Vec<Macro>)) {
        let mut state = self.state.lock().unwrap();
        change(&mut state.items);
        let all: Json = state.items.iter().map(Macro::json).collect();
        // В макросе может оказаться напечатанное, поэтому файл закрыт от других
        if let Err(e) = write_json(&self.path, &all, true) {
            log!("макросы не сохранились: {e}");
        }
        drop(state);
        self.changed(a);
    }

    pub fn edit(&self, a: &Assistant, id: &str, patch: &Json) -> Res<()> {
        let old = self.get(id)?;
        let mut raw = old.json();
        for key in ["title", "speed", "repeat", "gap"] {
            if !patch[key].is_null() {
                raw[key] = patch[key].clone();
            }
        }
        let new = Macro::read(&raw)?;
        self.update(a, |items| items.iter_mut().filter(|m| m.id == old.id).for_each(|m| *m = new.clone()));
        Ok(())
    }

    /// Из резервной копии: одноимённые заменяются, остальные остаются.
    pub fn merge(&self, a: &Assistant, raw: &[Json]) -> Res<()> {
        let fresh = raw.iter().map(Macro::read).collect::<Res<Vec<_>>>()?;
        self.update(a, |items| {
            items.retain(|m| !fresh.iter().any(|n| m.id == n.id || m.title == n.title));
            items.extend(fresh);
        });
        Ok(())
    }

    pub fn remove(&self, a: &Assistant, id: &str) -> Res<()> {
        let old = self.get(id)?;
        if self.playing() == old.id {
            self.stop();
        }
        self.update(a, |items| items.retain(|m| m.id != old.id));
        Ok(())
    }

    /// По id или названию; пусто — последний записанный.
    pub fn get(&self, name: &str) -> Res<Macro> {
        let state = self.state.lock().unwrap();
        if state.items.is_empty() {
            return fail("Макросов пока нет. Скажите «запиши макрос»");
        }
        let found = if name.is_empty() {
            state.items.iter().max_by(|a, b| a.at.cmp(&b.at))
        } else {
            state.items.iter().find(|m| m.id == name).or_else(|| closest(&state.items, 0.65, |m| name_score(name, &m.title)))
        };
        found.cloned().ok_or_else(|| Fail(format!("Нет макроса «{name}»")))
    }

    // --- запись

    pub fn record(&self, a: &Arc<Assistant>, title: &str) -> Res<String> {
        if self.recording() {
            return fail("Запись уже идёт");
        }
        self.stop();
        {
            let mut state = self.state.lock().unwrap();
            (state.title, state.stage) = (title.trim().into(), "asking");
        }
        self.changed(a);
        let password = !demo() && record::support().1.starts_with("с паролем");
        let (ready, failed) = (a.clone(), a.clone());
        let recorder = Recorder::start(
            move || {
                let it = &ready.macros;
                let mut state = it.state.lock().unwrap();
                if state.stage != "asking" {
                    return;
                }
                (state.stage, state.since) = ("recording", chrono::Local::now().timestamp_millis() as f64 / 1000.0);
                drop(state);
                it.changed(&ready);
                it.tell(&ready, "Запись пошла", "Чтобы закончить, скажите «стоп запись»".into());
            },
            move |why| {
                let mut state = failed.macros.state.lock().unwrap();
                (state.stage, state.recorder) = ("", None);
                drop(state);
                failed.macros.changed(&failed);
                failed.complain(&why);
            },
        );
        let mut state = self.state.lock().unwrap();
        if !state.stage.is_empty() {
            state.recorder = Some(recorder);
        }
        Ok(if password { "Введите пароль, и запись начнётся" } else { "Начинаю запись" }.into())
    }

    fn tell(&self, a: &Assistant, title: &'static str, text: String) {
        // Без службы уведомлений ответа можно ждать несколько секунд
        thread("notify", move || {
            if let Err(e) = power::notify(title, &text, false) {
                log!("уведомление не показано: {}", e.0);
            }
        });
        if let Some(voice) = a.voice.get() {
            voice.chime("done");
        }
    }

    /// `by_click` — остановили мышью в окне: этот щелчок в макрос не нужен.
    pub fn finish(&self, a: &Assistant, by_click: bool) -> Res<String> {
        let mut state = self.state.lock().unwrap();
        let (recorder, stage) = (state.recorder.take(), std::mem::take(&mut state.stage));
        let title = std::mem::take(&mut state.title);
        drop(state);
        let Some(recorder) = recorder else { return fail("Запись не идёт") };
        let Taken { events, track, screen } = recorder.stop();
        let mut steps = record::build(events, track, by_click);
        if demo() && steps.is_empty() {
            let (down, up) = (|code| Act::Down(code), |code| Act::Up(code));
            steps = vec![Step(0, down(29)), Step(60, down(30)), Step(70, up(30)), Step(40, down(46)), Step(70, up(46)), Step(50, up(29))];
        }
        if stage == "asking" && !demo() || steps.is_empty() {
            self.changed(a);
            return fail("Запись остановлена: ни одной клавиши не нажато");
        }
        steps.truncate(LIMIT);
        let used = self.titles();
        let title = if title.is_empty() { (1..).map(|n| format!("Макрос {n}")).find(|t| !used.contains(t)).unwrap() } else { crate::info::capital(&title) };
        let item = Macro { id: new_id(), title, steps, screen, speed: 1.0, repeat: 1, gap: 0.0, at: iso(now()) };
        let (id, title, count) = (item.id.clone(), item.title.clone(), record::describe(&item.steps).len());
        self.update(a, |items| {
            items.retain(|m| m.title != item.title); // записали заново под тем же именем
            items.push(item);
        });
        a.emit("macro", json!({"id": id}));
        self.tell(a, "Макрос записан", format!("{title}. Действий: {count}"));
        Ok(format!("Макрос «{title}» записан"))
    }

    // --- повтор

    pub fn play(&self, a: &Arc<Assistant>, name: &str) -> Res<Option<String>> {
        let item = self.get(name)?;
        if self.recording() {
            return fail("Сначала закончите запись");
        }
        self.stop();
        if demo() {
            demo_note(format!("макрос {}", item.title));
            return Ok(None);
        }
        self.stop.clear();
        if item.repeat > 0 {
            return self.run(a, &item).map(|()| None);
        }
        // До остановки: другие команды при этом должны работать
        let it = a.clone();
        thread("macro", move || {
            if let Err(e) = it.macros.run(&it, &item) {
                it.complain(&e.0);
            }
        });
        Ok(Some("Повторяю, пока не скажете «стоп макрос»".into()))
    }

    fn run(&self, a: &Assistant, item: &Macro) -> Res<()> {
        let _busy = self.player.lock().unwrap();
        self.state.lock().unwrap().playing = item.id.clone();
        self.changed(a);
        let mut held = BTreeSet::new();
        let mut result = Ok(());
        let mut count = 0;
        while result.is_ok() && !self.stop.is_set() && (item.repeat == 0 || count < item.repeat) {
            if count > 0 {
                // Без паузы бесконечный повтор завесил бы программу, в которую печатает
                self.stop.wait(Duration::from_secs_f64(item.gap.max(0.05)));
            }
            result = self.once(item, &mut held);
            count += 1;
        }
        // Остановили на середине — ничего не должно остаться зажатым
        for code in held {
            if keys::send(Act::Up(code), None).is_err() {
                break;
            }
        }
        self.state.lock().unwrap().playing.clear();
        self.changed(a);
        result
    }

    fn once(&self, item: &Macro, held: &mut BTreeSet<u16>) -> Res<()> {
        let mut due = Instant::now();
        for (i, Step(pause, act)) in item.steps.iter().enumerate() {
            let pause = *pause as f64 / 1000.0;
            let wait = if item.speed > 0.0 { pause / item.speed } else { pause.min(0.012) };
            due += Duration::from_secs_f64(if i == 0 { wait.min(0.05) } else { wait });
            if self.stop.wait(due.saturating_duration_since(Instant::now())) {
                return Ok(());
            }
            keys::send(*act, item.screen)?;
            match act {
                Act::Down(code) => drop(held.insert(*code)),
                Act::Up(code) => drop(held.remove(code)),
                _ => {}
            }
        }
        Ok(())
    }

    /// Прерывает повтор. Возвращает, было ли что прерывать.
    pub fn stop(&self) -> bool {
        let was = !self.playing().is_empty();
        self.stop.set();
        if was {
            drop(self.player.lock().unwrap());
        }
        was
    }

    pub fn close(&self) {
        self.stop.set();
        let recorder = self.state.lock().unwrap().recorder.take();
        if let Some(recorder) = recorder {
            recorder.stop();
        }
    }
}
