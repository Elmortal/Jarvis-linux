//! Фразы, на которых ответ известен заранее.
//!
//! `tests/data/phrases.json` записан версией на Python (`tests/golden.py`): переписанный разбор обязан понимать всё так же.
//! Другой набор можно подставить через переменную JARVIS_CASES.

use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime};
use indexmap::IndexMap;
use jarvis::catalog::{Catalog, Item, Kind};
use jarvis::commands::{Book, builtin_names, example};
use jarvis::config::{Settings, strings};
use jarvis::nlu::{Matcher, Phrase, Value, parse_time};
use jarvis::resolvers;
use serde_json::{Map, Value as Json, json};

/// Среда, 17:00 — от этого момента считаются все «завтра» и «в восемь».
fn now() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 12, 23).unwrap().and_hms_opt(17, 0, 0).unwrap()
}

fn golden() -> Json {
    let path = std::env::var("JARVIS_CASES").unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/phrases.json").into());
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn book(golden: &Json) -> Book {
    let (sites, spoken) = builtin_names();
    let catalog = Arc::new(Catalog::new(&sites, spoken));
    let table = |kind: Kind| -> IndexMap<String, Item> {
        let items = golden["items"].as_array().unwrap().iter().filter(|i| i["kind"] == kind.name());
        items
            .map(|i| {
                let text = |key: &str| i[key].as_str().unwrap();
                (text("id").to_string(), Item::new(kind, text("id"), text("title"), text("target"), strings(&i["names"])))
            })
            .collect()
    };
    catalog.fill([table(Kind::App), table(Kind::Game), table(Kind::Site), table(Kind::Folder)]);
    let names = |key: &str| -> resolvers::Names {
        let list = strings(&golden[key]);
        Arc::new(move || list.clone())
    };
    let sources = resolvers::Sources {
        contacts: names("contacts"),
        macros: names("macros"),
        sound_names: names("sound_names"),
        sound_titles: names("sound_titles"),
        devices: Arc::new(Vec::new),
    };
    let dir = std::env::temp_dir().join(format!("jarvis-phrases-{}", std::process::id()));
    let settings = Settings::load(dir.join("settings.json"));
    let scenarios = golden["scenarios"].as_array().unwrap();
    Book::build(Matcher::new(now, resolvers::all(&catalog, sources)), &settings, &dir.join("packs"), scenarios, |_| true)
}

fn shown(value: &Value) -> Json {
    match value {
        Value::Number(n) | Value::Duration(n) => json!(n),
        Value::Time(at) => json!(at.format("%Y-%m-%dT%H:%M:%S").to_string()),
        Value::Text(text) => json!(text),
        Value::Item(item) => json!(format!("{}:{}", item.kind.name(), item.id)),
    }
}

fn understood(book: &Book, text: &str) -> Json {
    let found = book.matcher.parse(&Phrase::parse(text));
    let shown = |m: jarvis::nlu::Match| {
        let slots: Map<String, Json> = m.slots.iter().map(|(name, value)| (name.clone(), shown(value))).collect();
        json!([m.command.id, slots])
    };
    found.into_iter().map(shown).collect()
}

#[test]
fn phrases_are_understood_as_before() {
    let golden = golden();
    let book = book(&golden);
    assert_eq!(book.problems, Vec::<String>::new());
    let cases = golden["cases"].as_array().unwrap();
    let mut wrong = Vec::new();
    for case in cases {
        let text = case[0].as_str().unwrap();
        let got = understood(&book, text);
        if got != case[1] {
            wrong.push(format!("«{text}»\n  было  {}\n  стало {got}", case[1]));
        }
    }
    assert!(wrong.is_empty(), "разошлись {} из {}:\n{}", wrong.len(), cases.len(), wrong[..wrong.len().min(40)].join("\n"));
}

#[test]
fn name_is_heard_as_before() {
    let golden = golden();
    let book = book(&golden);
    for case in golden["wake"].as_array().unwrap() {
        let (woke, rest) = book.addressed(case[0].as_str().unwrap(), &["джарвис".to_string()]);
        assert_eq!(json!([woke, rest]), case[1], "{}", case[0]);
    }
}

#[test]
fn examples_are_the_same() {
    let golden = golden();
    let book = book(&golden);
    for (id, want) in golden["examples"].as_object().unwrap() {
        assert_eq!(&example(&book.commands[id].phrases[0], &book.macros), want.as_str().unwrap(), "{id}");
    }
    assert_eq!(book.commands.len(), golden["examples"].as_object().unwrap().len());
}

#[test]
fn time() {
    for (text, want) in [
        ("в 8", "23 20:00"), ("завтра в 9 утра", "24 09:00"), ("в 7 вечера", "23 19:00"), ("в 19:45", "23 19:45"),
        ("в 7 0 5", "23 19:05"), ("в пятницу в 6 вечера", "25 18:00"), ("завтра", "24 09:00"), ("в полночь", "24 00:00"),
        ("послезавтра утром", "25 09:00"),
    ] {
        let words: Vec<&str> = text.split(' ').collect();
        assert_eq!(parse_time(&words, now(), false).unwrap().format("%d %H:%M").to_string(), want, "{text}");
    }
    // Будильник «на семь тридцать» — это утро
    assert_eq!(parse_time(&["в", "7", "30"], now(), true).unwrap().format("%d %H:%M").to_string(), "24 07:30");
}
