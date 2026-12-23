//! Переключение звука между наушниками, колонками и телевизором.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::config::Settings;
use crate::desk::sound::{self, Output};
use crate::nlu::name_score;
use crate::resolvers::{HEADPHONES, SCREENS, SPEAKERS, by_title};
use crate::sys::{Res, fail};

fn kind(said: &str) -> &'static str {
    let words = [("headphones", HEADPHONES), ("speakers", SPEAKERS), ("tv", SCREENS)];
    words.into_iter().find(|(_, words)| words.contains(&said)).map_or("", |(kind, _)| kind)
}

/// Самое похожее, если похоже хотя бы на `least`.
pub fn closest<'a, T>(items: &'a [T], least: f64, score: impl Fn(&T) -> f64) -> Option<&'a T> {
    let mut best: Option<(f64, &T)> = None;
    for item in items {
        let value = score(item);
        if value >= least && best.is_none_or(|(top, _)| value > top) {
            best = Some((value, item));
        }
    }
    best.map(|(_, item)| item)
}

pub struct Outputs {
    settings: Arc<Settings>,
    seen: Mutex<Option<(Instant, Vec<String>)>>,
}

impl Outputs {
    pub fn new(settings: Arc<Settings>) -> Outputs {
        Outputs { settings, seen: Mutex::default() }
    }

    fn own_name(&self, id: &str) -> String {
        self.settings.get("sound.names")[id].as_str().unwrap_or_default().into()
    }

    fn title(&self, item: &Output) -> String {
        let own = self.own_name(&item.id);
        if own.is_empty() { item.title.clone() } else { own }
    }

    pub fn list(&self) -> Res<Vec<Output>> {
        let items = sound::outputs()?;
        *self.seen.lock().unwrap() = Some((Instant::now(), items.iter().map(|i| i.title.clone()).collect()));
        Ok(items)
    }

    pub fn public(&self) -> Res<Json> {
        let shown = |i: &Output| json!({"id": i.id, "title": i.title, "kind": i.kind, "active": i.active, "name": self.own_name(&i.id)});
        Ok(self.list()?.iter().map(shown).collect())
    }

    /// Как пользователь сам назвал устройства.
    pub fn names(&self) -> Vec<String> {
        let names = self.settings.get("sound.names");
        names.as_object().into_iter().flat_map(|n| n.values()).filter_map(|v| v.as_str()).filter(|v| !v.is_empty()).map(String::from).collect()
    }

    /// Настоящие названия; список держим десять секунд, чтобы не спрашивать систему на каждом слове.
    pub fn titles(&self) -> Vec<String> {
        if let Some((at, titles)) = &*self.seen.lock().unwrap()
            && at.elapsed() < Duration::from_secs(10)
        {
            return titles.clone();
        }
        self.list().map(|items| items.into_iter().map(|i| i.title).collect()).unwrap_or_default()
    }

    fn find(&self, said: &str, items: &[Output]) -> Option<Output> {
        let said = said.trim().to_lowercase().replace('ё', "е");
        if let Some(exact) = items.iter().find(|i| i.id.to_lowercase() == said || i.title.to_lowercase() == said) {
            return Some(exact.clone());
        }
        let named = closest(items, 0.8, |i| match self.own_name(&i.id) {
            own if own.is_empty() => 0.0,
            own => name_score(&said, &own),
        });
        if named.is_some() {
            return named.cloned();
        }
        let kind = kind(&said);
        if kind.is_empty() {
            let titles: Vec<String> = items.iter().map(|i| i.title.clone()).collect();
            let title = by_title(&said, &titles)?;
            return items.iter().find(|i| i.title == title).cloned();
        }
        let mut fit: Vec<&Output> = items.iter().filter(|i| i.kind == kind).collect();
        if fit.is_empty() && kind != "tv" {
            fit = items.iter().filter(|i| i.kind.is_empty()).collect(); // звуковая карта на USB не всегда говорит, что она такое
        }
        // Из нескольких подходящих нужнее то, на котором звука сейчас нет
        fit.iter().find(|i| !i.active).or(fit.first()).map(|i| (*i).clone())
    }

    /// Пустая строка — следующее устройство по кругу. `tell` сообщает, что идёт подключение по Bluetooth.
    pub fn switch(&self, said: &str, tell: impl Fn(&str)) -> Res<String> {
        let items = self.list()?;
        let item = if said.is_empty() {
            if items.len() < 2 {
                return fail("Переключать не на что: устройство для звука одно");
            }
            let next = items.iter().position(|i| i.active).map_or(0, |n| (n + 1) % items.len());
            Some(items[next].clone())
        } else {
            match self.find(said, &items) {
                Some(item) => Some(item),
                None => self.connect(said, tell)?,
            }
        };
        let Some(item) = item else {
            let have: Vec<String> = items.iter().map(|i| self.title(i)).collect();
            let have = if have.is_empty() { "ничего".into() } else { have.join(", ") };
            return fail(format!("Не нашёл «{said}». Сейчас доступно: {have}. Своё название устройству можно дать в настройках звука"));
        };
        sound::set_output(&item)?;
        Ok(match item.kind {
            "headphones" if self.own_name(&item.id).is_empty() => "Звук в наушниках".into(),
            "speakers" if self.own_name(&item.id).is_empty() => "Звук в колонках".into(),
            "tv" if self.own_name(&item.id).is_empty() => "Звук на телевизоре или мониторе".into(),
            _ => format!("Звук: {}", self.title(&item)),
        })
    }

    /// Наушники Bluetooth сопряжены, но не подключены: подключаем и ждём, пока появятся в списке.
    fn connect(&self, said: &str, tell: impl Fn(&str)) -> Res<Option<Output>> {
        let kind = kind(&said.to_lowercase());
        let mut failed = false;
        for device in sound::bluetooth_audio() {
            if if kind.is_empty() { name_score(said, &device.title) < 0.72 } else { device.kind != kind } {
                continue;
            }
            let before: HashSet<String> = sound::outputs()?.into_iter().map(|i| i.id).collect();
            tell(&format!("Подключаю {}", device.title));
            if sound::bluetooth_connect(&device.path).is_err() {
                failed = true;
                continue;
            }
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(400));
                if let Some(fresh) = self.list()?.into_iter().find(|i| !before.contains(&i.id)) {
                    return Ok(Some(fresh));
                }
            }
        }
        if failed { fail("Не удалось подключить по Bluetooth. Проверьте, что устройство включено и рядом") } else { Ok(None) }
    }

    pub fn tell(&self) -> Res<String> {
        let items = self.list()?;
        let now = items.iter().find(|i| i.active);
        let rest: Vec<String> = items.iter().filter(|i| !i.active).map(|i| self.title(i)).collect();
        let now = now.map_or("Устройство для звука не выбрано".into(), |i| format!("Сейчас звук идёт в {}", self.title(i)));
        Ok(if rest.is_empty() { now } else { format!("{now}. Ещё есть: {}", rest.join(", ")) })
    }
}
