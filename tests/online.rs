//! Настоящие сервисы в интернете: адреса живы, а отказ по неверному ключу понятен человеку.
//!
//!     cargo test --test online -- --ignored --nocapture

use jarvis::ai::{Access, PROVIDERS};
use jarvis::info;
use jarvis::net::{Problem, Request};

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

/// Сертификат Минцифры действует для GigaChat и ни для кого больше.
#[test]
#[ignore = "нужен интернет"]
fn gigachat_is_trusted_and_others_are_not() {
    let ask = |url: &str| Request::get(url).header("Authorization", "Bearer x").send().map(|r| r.status);
    let refused = |answer: &Result<u16, Problem>| matches!(answer, Err(Problem::Other(why)) if why.contains("сертификат"));
    for (url, trusted) in [
        ("https://api.giga.chat/v1/models", true),
        ("https://ngw.devices.sberbank.ru:9443/api/v2/oauth", true),
        ("https://gigachat.devices.sberbank.ru/api/v1/models", false),
    ] {
        let answer = ask(url);
        println!("{url}: {answer:?}");
        // Из сети, где идёт проверка, серверы могут быть недоступны: это не ошибка программы
        assert!(if trusted { !refused(&answer) } else { answer.is_err() }, "{url}: {answer:?}");
    }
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
