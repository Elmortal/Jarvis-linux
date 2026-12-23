//! Наборы команд: встроенные, пользовательские из `packs/*.toml` и сценарии.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use indexmap::IndexMap;
use regex::{Captures, Regex};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::catalog::Spoken;
use crate::config::{Settings, strings};
use crate::nlu::{Matcher, Phrase, Template, compile_template, like_wake, split_wake};

#[derive(Debug, Clone)]
pub struct Command {
    pub id: String,
    pub title: String,
    pub group: String,
    pub phrases: Vec<String>,
    pub steps: Vec<String>,
    /// `None` — короткое «Готово», пустой список — молчим.
    pub replies: Option<Vec<String>>,
    pub confirm: String,
    /// Ответить до выполнения, а не после.
    pub early: bool,
    pub own: bool,
    pub enabled: bool,
    pub priority: i32,
    pub slots: BTreeSet<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Lines {
    One(String),
    Many(Vec<String>),
}

impl Lines {
    fn list(self) -> Vec<String> {
        match self {
            Lines::One(line) => vec![line],
            Lines::Many(lines) => lines,
        }
    }
}

/// Команда, как она записана в файле.
#[derive(Deserialize)]
struct Raw {
    id: String,
    title: Option<String>,
    group: Option<String>,
    phrases: Option<Vec<String>>,
    #[serde(rename = "do")]
    steps: Option<Lines>,
    reply: Option<Lines>,
    #[serde(default)]
    confirm: String,
    #[serde(default)]
    early: bool,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct Pack {
    #[serde(default)]
    macros: HashMap<String, String>,
    #[serde(default)]
    command: Vec<toml::Value>,
}

#[derive(Deserialize)]
struct Step {
    #[serde(rename = "do")]
    action: String,
    #[serde(default)]
    arg: String,
}

#[derive(Deserialize)]
struct Scenario {
    id: String,
    title: Option<String>,
    phrases: Option<Vec<String>>,
    #[serde(default)]
    steps: Vec<Step>,
    reply: Option<Lines>,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Deserialize)]
struct Sites {
    sites: Spoken,
    app_names: Spoken,
}

/// Встроенные сайты и то, как произносят названия программ.
pub fn builtin_names() -> (Spoken, Spoken) {
    let names: Sites = toml::from_str(include_str!("../jarvis/packs/sites.toml")).expect("sites.toml проверен тестами");
    (names.sites, names.app_names)
}

/// Все команды вместе с тем, кто узнаёт их во фразе.
pub struct Book {
    pub commands: IndexMap<String, Arc<Command>>,
    pub matcher: Matcher,
    /// Что не удалось понять в файлах пользователя.
    pub problems: Vec<String>,
    pub macros: HashMap<String, String>,
}

impl Book {
    /// Собирает команды заново. `known` проверяет, есть ли такое действие.
    pub fn build(matcher: Matcher, settings: &Settings, packs: &Path, scenarios: &[Json], known: impl Fn(&str) -> bool) -> Book {
        let builtin: Pack = toml::from_str(include_str!("../jarvis/packs/commands.toml")).expect("commands.toml проверен тестами");
        let disabled: HashSet<String> = settings.list("disabled_commands").into_iter().collect();
        let extra = settings.get("extra_phrases");
        let mut builder = Builder {
            book: Book { commands: IndexMap::new(), matcher, problems: Vec::new(), macros: builtin.macros },
            disabled,
            extra,
            known: &known,
        };
        for raw in builtin.command {
            builder.add_toml(raw, false, "встроенные команды");
        }
        let mut files: Vec<_> = std::fs::read_dir(packs).into_iter().flatten().flatten().map(|e| e.path()).collect();
        files.retain(|p| p.extension().is_some_and(|e| e == "toml"));
        files.sort();
        for path in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let pack = std::fs::read_to_string(&path).map_err(|e| e.to_string());
            match pack.and_then(|text| toml::from_str::<Pack>(&text).map_err(|e| e.to_string())) {
                Ok(pack) => {
                    builder.book.macros.extend(pack.macros);
                    for raw in pack.command {
                        builder.add_toml(raw, true, &name);
                    }
                }
                Err(e) => builder.book.problems.push(format!("{name}: {}", e.trim())),
            }
        }
        for scenario in scenarios {
            match Scenario::deserialize(scenario) {
                Ok(s) => builder.add(
                    Raw {
                        id: s.id,
                        title: s.title,
                        group: None,
                        phrases: s.phrases,
                        steps: Some(Lines::Many(s.steps.iter().map(|s| format!("{} {}", s.action, s.arg).trim().to_string()).collect())),
                        reply: s.reply.filter(|r| !matches!(r, Lines::One(text) if text.is_empty())),
                        confirm: String::new(),
                        early: false,
                        enabled: s.enabled,
                    },
                    true,
                    "сценарии",
                ),
                // Файл правили руками
                Err(e) => builder.book.problems.push(format!("scenarios.json: сценарий пропущен, {e}")),
            }
        }
        builder.book
    }

    /// Обратились ли к ассистенту, и что сказали после имени.
    pub fn addressed(&self, text: &str, wake_words: &[String]) -> (bool, String) {
        let (woke, rest) = split_wake(text, wake_words);
        if woke {
            return (true, rest);
        }
        match like_wake(text, wake_words) {
            Some(rest) if !self.matcher.parse(&Phrase::parse(&rest)).is_empty() => (true, rest),
            _ => (false, text.to_string()),
        }
    }

    /// Команда для интерфейса.
    pub fn public(&self, command: &Command) -> Json {
        json!({
            "id": command.id, "title": command.title, "group": command.group, "phrases": command.phrases, "own": command.own,
            "enabled": command.enabled,
            "example": command.phrases.first().map_or(String::new(), |phrase| example(phrase, &self.macros)),
        })
    }
}

struct Builder<'a> {
    book: Book,
    disabled: HashSet<String>,
    extra: Json,
    known: &'a dyn Fn(&str) -> bool,
}

impl Builder<'_> {
    fn add_toml(&mut self, raw: toml::Value, own: bool, place: &str) {
        match raw.try_into::<Raw>() {
            Ok(raw) => self.add(raw, own, place),
            Err(e) => self.book.problems.push(format!("{place}: {}", e.to_string().trim())),
        }
    }

    fn add(&mut self, raw: Raw, own: bool, place: &str) {
        let title = raw.title.filter(|t| !t.is_empty()).unwrap_or_else(|| raw.id.clone());
        let mut command = Command {
            enabled: raw.enabled && !self.disabled.contains(&raw.id),
            group: raw.group.filter(|g| !g.is_empty()).unwrap_or_else(|| "Мои команды".into()),
            phrases: raw.phrases.unwrap_or_default(),
            steps: raw.steps.map_or(Vec::new(), Lines::list),
            replies: raw.reply.map(|r| r.list().into_iter().filter(|line| !line.is_empty()).collect()),
            confirm: raw.confirm,
            early: raw.early,
            own,
            priority: if own { 100 } else { 0 },
            slots: BTreeSet::new(),
            id: raw.id,
            title,
        };
        let mut problem = |text: String| self.book.problems.push(format!("{place}, «{}»: {text}", command.title));
        let mut templates: Vec<Template> = Vec::new();
        for phrase in command.phrases.iter().cloned().chain(strings(&self.extra[&command.id])) {
            // «включи игровой режим» и просто «игровой режим»
            let phrase = if own && !phrase.contains(['(', '[', '{', '<', '|']) { format!("[<on>|выполни] {phrase}") } else { phrase };
            match compile_template(&phrase, &self.book.macros) {
                Ok(template) => {
                    command.slots.extend(template.slots.iter().cloned());
                    templates.push(template);
                }
                Err(e) => problem(e.to_string()),
            }
        }
        for step in &command.steps {
            let name = step.trim_start_matches('?').split(' ').next().unwrap_or("");
            if !(self.known)(name) {
                problem(format!("нет действия «{name}»"));
            }
        }
        let command = Arc::new(command);
        self.book.commands.insert(command.id.clone(), command.clone());
        if command.enabled {
            for template in templates {
                if let Err(e) = self.book.matcher.add(template, command.clone()) {
                    self.book.problems.push(format!("{place}, «{}»: {e}", command.title));
                }
            }
        }
    }
}

/// Шаблон → живая фраза для подсказки: первый вариант из скобок, без необязательных частей.
pub fn example(template: &str, macros: &HashMap<String, String>) -> String {
    static MACRO: LazyLock<Regex> = LazyLock::new(|| Regex::new("<([a-z_]+)>").unwrap());
    static OPTIONAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\[\]]*\]").unwrap());
    static CHOICE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(([^()]*)\)").unwrap());
    static SLOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([a-z]+)\}").unwrap());
    /// Повторяет замену, пока есть что менять: скобки бывают вложенными.
    fn settle(mut text: String, rule: &Regex, to: impl Fn(&Captures) -> String) -> String {
        for _ in 0..20 {
            let next = rule.replace_all(&text, &to).into_owned();
            if next == text {
                break;
            }
            text = next;
        }
        text
    }
    let text = settle(template.to_string(), &MACRO, |m| format!("({})", macros.get(&m[1]).map_or("", String::as_str)));
    let text = settle(text, &OPTIONAL, |_| " ".into());
    let text = settle(text, &CHOICE, |m| m[1].split('|').next().unwrap_or("").to_string());
    let text = SLOT.replace_all(&text, |m: &Captures| match &m[1] {
        "n" => "30",
        "ord" => "второй",
        "duration" => "10 минут",
        "time" => "завтра в 9",
        "wake" => "завтра в 7",
        "app" => "файрфокс",
        "game" => "доту",
        "site" | "target" => "ютуб",
        "folder" => "загрузки",
        "city" => "Москве",
        "currency" => "доллара",
        "contact" => "Пете",
        "expr" => "15 умножить на 4",
        "macro" => "вход в игру",
        "sound" | "ears" => "наушники",
        _ => "…",
    });
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
