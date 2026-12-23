//! Пока только разбор фраз: остальное ещё работает в версии на Python.

use std::sync::Arc;
use std::time::Instant;

use jarvis::catalog::Catalog;
use jarvis::commands::{Book, builtin_names};
use jarvis::nlu::{Matcher, Phrase, Value};
use jarvis::{config, resolvers};

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let [first, phrase @ ..] = words.as_slice() else { return usage() };
    if first != "parse" || phrase.is_empty() {
        return usage();
    }
    let started = Instant::now();
    let settings = config::Settings::load(config::config_dir().join("settings.json"));
    let (sites, spoken) = builtin_names();
    let catalog = Arc::new(Catalog::new(&sites, spoken));
    catalog.scan();
    let nothing: resolvers::Names = Arc::new(Vec::new);
    let contacts: Vec<String> =
        settings.get("contacts").as_array().into_iter().flatten().filter_map(|c| Some(c["name"].as_str()?.to_string())).collect();
    let sources = resolvers::Sources {
        contacts: Arc::new(move || contacts.clone()),
        macros: nothing.clone(),
        sound_names: nothing.clone(),
        sound_titles: nothing,
    };
    let matcher = Matcher::new(|| chrono::Local::now().naive_local(), resolvers::all(&catalog, sources));
    let book = Book::build(matcher, &settings, &config::config_dir().join("packs"), &[], |_| true);
    for problem in &book.problems {
        eprintln!("{problem}");
    }
    let ready = started.elapsed();
    let found = book.matcher.parse(&Phrase::parse(&phrase.join(" ")));
    println!("подготовка {ready:.1?}, разбор {:.1?}", started.elapsed() - ready);
    if found.is_empty() {
        println!("не понял");
    }
    for m in found {
        let slots: Vec<String> = m.slots.iter().map(|(name, value)| format!("{name} = {}", shown(value))).collect();
        println!("{} — {} {}", m.command.id, m.command.title, slots.join(", "));
    }
}

fn shown(value: &Value) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::Duration(seconds) => format!("{seconds} с"),
        Value::Time(at) => at.format("%d.%m.%Y %H:%M").to_string(),
        Value::Text(text) => text.clone(),
        Value::Item(item) => format!("{} ({})", item.title, item.target),
    }
}

fn usage() {
    eprintln!("jarvis parse <фраза> — показать, как понята фраза");
    std::process::exit(2);
}
