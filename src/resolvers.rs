//! Слоты, значение которых ищут среди того, что есть у пользователя: контакты, макросы, устройства звука.

use std::sync::Arc;

use crate::catalog::{Catalog, Kind};
use crate::money::currency;
use crate::nlu::{Phrase, Resolver, Sounded, Value, by_part};

/// Названия на данный момент: список меняется, пока программа работает.
pub type Names = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Самое похожее название, если похоже хотя бы на `least`.
pub fn best_name(said: &str, names: &[String], least: f64) -> Option<String> {
    let said = Sounded::new(said);
    let mut best: Option<(f64, &String)> = None;
    for name in names {
        let score = said.score(&Sounded::new(name));
        if score >= least && best.is_none_or(|(top, _)| score > top) {
            best = Some((score, name));
        }
    }
    best.map(|(_, name)| name.clone())
}

pub const HEADPHONES: &[&str] = &["наушники", "наушник", "уши", "гарнитура", "гарнитуру"];
pub const SPEAKERS: &[&str] = &["колонки", "колонка", "колонку", "динамики", "динамик", "акустика", "акустику"];
pub const SCREENS: &[&str] = &["телевизор", "телек", "телик", "монитор", "экран"];

pub fn is_sound_kind(said: &str) -> bool {
    [HEADPHONES, SPEAKERS, SCREENS].iter().any(|words| words.contains(&said))
}

/// Название целиком или одно слово из него: «сони» → «Sony WH-1000XM5».
pub fn by_title(said: &str, titles: &[String]) -> Option<String> {
    let said = Sounded::new(said);
    let score = |title: &str| {
        let parts = title.split(|c: char| c.is_whitespace() || c == '(' || c == ')').filter(|w| w.chars().count() > 2);
        let part = parts.map(|w| said.score(&Sounded::new(w))).fold(0.0, f64::max) - 0.05;
        said.score(&Sounded::new(title)).max(part)
    };
    let mut best: Option<(f64, &String)> = None;
    for title in titles {
        let value = score(title);
        if value >= 0.72 && best.is_none_or(|(top, _)| value > top) {
            best = Some((value, title));
        }
    }
    best.map(|(_, title)| title.clone())
}

pub struct Sources {
    pub contacts: Names,
    pub macros: Names,
    /// Как пользователь сам назвал устройства звука.
    pub sound_names: Names,
    /// Настоящие названия устройств: спрашиваем систему, только когда без этого не обойтись.
    pub sound_titles: Names,
    /// Устройства умного дома.
    pub devices: Names,
}

/// Все слоты, которым мало самой фразы.
pub fn all(catalog: &Arc<Catalog>, from: Sources) -> Vec<(String, Resolver)> {
    fn sure(text: String) -> (Value, f64) {
        (Value::Text(text), 1.0)
    }
    fn known(said: &str, names: &Names) -> Option<(Value, f64)> {
        if is_sound_kind(said) && !matches!(said, "монитор" | "экран") {
            return Some(sure(said.to_string()));
        }
        best_name(said, &names(), 0.8).map(sure)
    }
    let Sources { contacts, macros, sound_names, sound_titles, devices } = from;
    let ears = sound_names.clone();
    let slots: Vec<(&str, Resolver)> = vec![
        ("target", catalog.resolver(&Kind::ALL)),
        ("app", catalog.resolver(&[Kind::App])),
        ("game", catalog.resolver(&[Kind::Game])),
        ("site", catalog.resolver(&[Kind::Site])),
        ("folder", catalog.resolver(&[Kind::Folder])),
        ("expr", Box::new(crate::calc::resolve)),
        ("currency", Box::new(|p: &Phrase| {
            let said = p.joined();
            (p.tokens.len() <= 2 && currency(&said).is_some()).then_some((Value::Text(said), 0.95))
        })),
        ("contact", Box::new(move |p: &Phrase| {
            if p.tokens.len() > 3 { None } else { best_name(&p.joined(), &contacts(), 0.65).map(sure) }
        })),
        ("macro", Box::new(move |p: &Phrase| {
            if p.tokens.len() > 5 { None } else { best_name(&p.joined(), &macros(), 0.65).map(sure) }
        })),
        ("device", Box::new(move |p: &Phrase| {
            let (said, devices) = (p.joined(), devices());
            if p.tokens.len() > 6 {
                return None;
            }
            best_name(&said, &devices, 0.8).map(sure).or_else(|| by_part(&said, &devices).map(|title| (Value::Text(title), 0.85)))
        })),
        ("ears", Box::new(move |p: &Phrase| known(&p.joined(), &ears))),
        ("sound", Box::new(move |p: &Phrase| {
            let said = p.joined();
            if is_sound_kind(&said) {
                return Some(sure(said));
            }
            known(&said, &sound_names).or_else(|| {
                let title = if p.tokens.len() > 5 { None } else { by_title(&said, &sound_titles()) };
                title.map(|title| (Value::Text(title), 0.95))
            })
        })),
    ];
    slots.into_iter().map(|(name, resolver)| (name.to_string(), resolver)).collect()
}
