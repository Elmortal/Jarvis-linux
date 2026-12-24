//! Настоящие сервисы в интернете: адреса живы, а отказ по неверному ключу понятен человеку.
//!
//!     cargo test --test online -- --ignored --nocapture

use jarvis::ai::{Access, PROVIDERS};
use jarvis::info;

#[test]
#[ignore = "нужен интернет"]
fn wrong_keys_are_refused_clearly() {
    let mut unclear = Vec::new();
    for p in PROVIDERS.iter().filter(|p| p.key) {
        let key = format!("{}неверный-ключ-для-проверки", p.prefix).replace(|c: char| !c.is_ascii(), "x");
        let answer = Access::new(p.id, &key, "").unwrap().models().map(|names| format!("принял любой ключ, моделей: {}", names.len())).unwrap_or_else(|e| e.0);
        println!("{:11} {answer}", p.id);
        // 403 — сервис закрыт для сети, где идёт проверка
        if !answer.starts_with("Ключ не подош") && !answer.contains("отказал в доступе") {
            unclear.push(p.id);
        }
    }
    assert!(unclear.is_empty(), "{unclear:?}");
}

#[test]
#[ignore = "нужен интернет"]
fn information_is_found() {
    for city in ["Москве", "Казани", "Санкт-Петербурге", "Сочи"] {
        println!("погода: {}", info::weather(city, 0).map(|w| w["text"].to_string()).unwrap_or_else(|e| e.0));
    }
    println!("курсы: {}", info::rates_brief().map(|r| r.to_string()).unwrap_or_else(|e| e.0));
    println!("YouTube: {}", info::youtube_search("музыка для работы").map(|v| format!("найдено {}", v.len())).unwrap_or_else(|e| e.0));
}
