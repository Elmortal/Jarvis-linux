//! Ассистент целиком: понимает фразу, выполняет действия, отвечает.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDateTime};
use regex::{Captures, Regex};
use serde_json::{Map, Value as Json, json};

use crate::actions::{self, choice};
use crate::ai::{Ai, speakable};
use crate::catalog::{Catalog, Item, Kind};
use crate::clips::Clips;
use crate::commands::{Book, Command, builtin_names};
use crate::config::{Settings, read_json, write_json};
use crate::desk::power;
use crate::home::Home;
use crate::hotkeys::Hotkeys;
use crate::info::{Video, span};
use crate::macros::Macros;
use crate::nlu::{Match, Matcher, Phrase, Value, name_score, split_wake};
use crate::outputs::{Outputs, closest};
use crate::planner::{Planner, iso, new_id, now, parse_iso};
use crate::resolvers;
use crate::sys::{Fail, Flag, Res, fail, quote, thread};
use crate::voice::Voice;

const YES: &[&str] = &["да", "ага", "подтверждаю", "давай", "конечно", "выполняй", "угу", "точно", "делай", "yes", "ок", "окей"];
const NO: &[&str] = &["нет", "отмена", "не", "отставить", "стоп", "неа", "отмени", "no"];
/// Ради ответа этих действий команду и дают.
const SPOKEN: &[&str] = &["Сведения", "Разговор", "Файлы", "Время", "Заметки"];
/// Не ждут, пока договорит ИИ или закончится сценарий.
const AT_ONCE: &[&str] = &["Макросы и клавиши", "Клавиатура", "Звук", "Музыка и видео", "Окна"];
pub const MONTHS: [&str; 12] =
    ["января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря"];
/// Сколько сообщений помнит окно.
const LOG: usize = 300;

static SLOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{([a-z]+)(?:\|([^}]*))?\}").unwrap());

type Slots = [(String, Value)];
type Listener = Box<dyn Fn(&str, &Json) + Send + Sync>;

pub struct Assistant {
    pub settings: Arc<Settings>,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub catalog: Arc<Catalog>,
    pub ai: Ai,
    pub home: Arc<Home>,
    pub planner: Arc<Planner>,
    pub macros: Arc<Macros>,
    pub clips: Clips,
    pub hotkeys: Hotkeys,
    pub outputs: Arc<Outputs>,
    /// Подключается отдельно: без микрофона всё остальное работает.
    pub voice: OnceLock<Arc<Voice>>,
    /// Поднять окно программы.
    pub on_show: OnceLock<Box<dyn Fn() + Send + Sync>>,
    pub cancelled: Flag,
    pub log: Mutex<VecDeque<Json>>,
    // О чём шла речь: «включи второй», «открой первый»
    pub videos: Mutex<Vec<Video>>,
    pub files: Mutex<Vec<Json>>,
    pub stopwatch: Mutex<Option<Instant>>,
    book: RwLock<Arc<Book>>,
    scenarios: RwLock<Vec<Json>>,
    stats: Mutex<Map<String, Json>>,
    listeners: RwLock<Vec<Listener>>,
    /// Команды, которые ждут «да», и до какого времени.
    pending: Mutex<Option<(Vec<Match>, Instant)>>,
    busy: Mutex<()>,
}

/// Одно обращение к ассистенту: кому отвечать и как глубоко команды вызвали друг друга.
pub struct Cx<'a> {
    pub a: &'a Arc<Assistant>,
    answers: RefCell<Vec<String>>,
    failed: Cell<bool>,
    /// «Готово» после каждого нажатия клавиши только мешает.
    quiet: bool,
    depth: Cell<u8>,
}

impl Assistant {
    pub fn new(config_dir: PathBuf, data_dir: PathBuf) -> Arc<Assistant> {
        let settings = Arc::new(Settings::load(config_dir.join("settings.json")));
        let (sites, spoken) = builtin_names();
        let scenarios = match read_json(&config_dir.join("scenarios.json")) {
            Some(Json::Array(saved)) => saved,
            _ => default_scenarios(),
        };
        let nobody = Matcher::new(now, []);
        let empty = Book { commands: Default::default(), matcher: nobody, problems: Vec::new(), macros: HashMap::new() };
        let home = Arc::new(Home::new(settings.clone()));
        let a = Arc::new(Assistant {
            catalog: Arc::new(Catalog::new(&sites, spoken)),
            ai: Ai::new(settings.clone(), home.clone()),
            home,
            planner: Arc::new(Planner::load(data_dir.join("planner.json"))),
            macros: Arc::new(Macros::load(config_dir.join("macros.json"))),
            clips: Clips::load(data_dir.join("clipboard.json")),
            hotkeys: Hotkeys::load(config_dir.join("hotkeys.json")),
            outputs: Arc::new(Outputs::new(settings.clone())),
            voice: OnceLock::new(),
            on_show: OnceLock::new(),
            cancelled: Flag::default(),
            log: Mutex::default(),
            videos: Mutex::default(),
            files: Mutex::default(),
            stopwatch: Mutex::default(),
            book: RwLock::new(Arc::new(empty)),
            scenarios: RwLock::new(scenarios),
            stats: Mutex::new(read_json(&data_dir.join("stats.json")).and_then(|s| s.as_object().cloned()).unwrap_or_default()),
            listeners: RwLock::default(),
            pending: Mutex::default(),
            busy: Mutex::default(),
            settings,
            config_dir,
            data_dir,
        });
        let (due, change) = (Arc::downgrade(&a), Arc::downgrade(&a));
        let _ = a.planner.on_due.set(Box::new(move |item, late| {
            if let Some(a) = due.upgrade() {
                a.due(&item, late);
            }
        }));
        let _ = a.planner.on_change.set(Box::new(move || {
            if let Some(a) = change.upgrade() {
                a.emit("planner", json!({}));
            }
        }));
        a.reload();
        a
    }

    pub fn start(self: &Arc<Self>) {
        self.catalog.scan();
        self.planner.start();
        self.hotkeys.start(self);
        self.clips.start(self);
        self.home.names(); // список устройств понадобится к первой фразе
    }

    pub fn close(&self) {
        self.stop_everything();
        self.hotkeys.close();
        self.macros.close();
        self.clips.close();
        self.planner.close();
        if let Some(voice) = self.voice.get() {
            voice.close();
        }
    }

    // --- события для интерфейса

    pub fn listen_events(&self, listener: impl Fn(&str, &Json) + Send + Sync + 'static) {
        self.listeners.write().unwrap().push(Box::new(listener));
    }

    pub fn emit(&self, kind: &str, data: Json) {
        self.listeners.read().unwrap().iter().for_each(|tell| tell(kind, &data));
    }

    fn remember(&self, entry: Json) {
        let mut log = self.log.lock().unwrap();
        log.push_back(entry.clone());
        while log.len() > LOG {
            log.pop_front();
        }
        drop(log);
        self.emit("message", entry);
    }

    fn message(&self, role: &str, text: &str, extra: Json) {
        let mut entry = json!({"id": new_id(), "role": role, "text": text, "at": iso(now())});
        if let (Json::Object(entry), Json::Object(extra)) = (&mut entry, extra) {
            entry.extend(extra);
        }
        self.remember(entry);
    }

    // --- набор команд

    pub fn book(&self) -> Arc<Book> {
        self.book.read().unwrap().clone()
    }

    /// Собирает команды заново: встроенные, наборы пользователя, сценарии.
    pub fn reload(&self) {
        let aliases = self.settings.get("app_aliases");
        let words = |v: &Json| crate::config::strings(v);
        self.catalog.set_aliases(aliases.as_object().into_iter().flatten().map(|(id, names)| (id.clone(), words(names))).collect());
        let (settings, macros, own, titles, home) =
            (self.settings.clone(), self.macros.clone(), self.outputs.clone(), self.outputs.clone(), self.home.clone());
        let sources = resolvers::Sources {
            contacts: Arc::new(move || contacts(&settings).into_iter().map(|c| c.0).collect()),
            macros: Arc::new(move || macros.titles()),
            sound_names: Arc::new(move || own.names()),
            sound_titles: Arc::new(move || titles.titles()),
            devices: Arc::new(move || home.names()),
        };
        let matcher = Matcher::new(now, resolvers::all(&self.catalog, sources));
        let scenarios = self.scenarios();
        let book = Book::build(matcher, &self.settings, &self.config_dir.join("packs"), &scenarios, |name| actions::get(name).is_some());
        for problem in &book.problems {
            log!("{problem}");
        }
        *self.book.write().unwrap() = Arc::new(book);
        self.emit("commands", json!({}));
    }

    pub fn scenarios(&self) -> Vec<Json> {
        self.scenarios.read().unwrap().clone()
    }

    pub fn save_scenarios(&self, items: Vec<Json>) {
        if let Err(e) = write_json(&self.config_dir.join("scenarios.json"), &json!(items), true) {
            log!("сценарии не сохранились: {e}");
        }
        *self.scenarios.write().unwrap() = items;
        self.reload();
    }

    pub fn update_settings(self: &Arc<Self>, patch: Json) {
        let Json::Object(patch) = patch else { return };
        let has = |keys: &[&str]| keys.iter().any(|k| patch.contains_key(*k));
        let (words, aliases, clips, home) =
            (has(&["app_aliases", "disabled_commands", "extra_phrases", "contacts"]), has(&["app_aliases"]), has(&["clipboard"]), has(&["home"]));
        if let Err(e) = self.settings.update(patch) {
            log!("настройки не сохранились: {e}");
        }
        if words {
            self.reload();
            if aliases {
                self.catalog.scan();
            }
        }
        if clips {
            self.clips.start(self);
            self.clips.save(self); // «помнить после перезапуска» могли выключить: файл надо очистить
        }
        crate::net::set_proxy(&self.settings.text("general.proxy"));
        if home {
            self.home.reset();
            self.home.names();
        }
        self.emit("settings", json!({}));
    }

    /// Имя ассистента и то, как его слышит модель у этого пользователя.
    pub fn wake_words(&self) -> Vec<String> {
        [self.settings.list("assistant.wake_words"), self.settings.list("assistant.heard_as")].concat()
    }

    pub fn addressed(&self, text: &str) -> (bool, String) {
        self.book().addressed(text, &self.wake_words())
    }

    pub fn used(&self, id: &str) -> i64 {
        self.stats.lock().unwrap().get(id).and_then(Json::as_i64).unwrap_or(0)
    }

    // --- поиск объектов

    /// «app:firefox» из редактора или название голосом.
    pub fn item(&self, arg: &str, kinds: &[Kind]) -> Res<Arc<Item>> {
        if let Some((kind, id)) = arg.split_once(':')
            && let Some(kind) = Kind::ALL.into_iter().find(|k| k.name() == kind)
            && !id.is_empty()
        {
            return self.catalog.get(kind, id).ok_or_else(|| Fail(format!("Не нашёл «{id}»: возможно, программу удалили")));
        }
        if arg.starts_with("http://") || arg.starts_with("https://") {
            return Ok(Arc::new(Item::new(Kind::Site, arg, arg, arg, [arg])));
        }
        self.catalog.find(arg, kinds).map(|found| found.0).ok_or_else(|| Fail(format!("Не нашёл «{arg}»")))
    }

    /// Имя и ник или телефон в Telegram.
    pub fn contact(&self, name: &str) -> Option<(String, String)> {
        closest(&contacts(&self.settings), 0.65, |c| name_score(name, &c.0)).cloned()
    }

    // --- главный вход

    fn cx(self: &Arc<Self>, quiet: bool) -> Cx<'_> {
        Cx { a: self, answers: RefCell::default(), failed: Cell::new(false), quiet, depth: Cell::new(0) }
    }

    pub fn submit(self: &Arc<Self>, text: &str, source: &'static str) {
        let (a, text) = (self.clone(), text.to_string());
        thread("command", move || drop(a.handle(&text, source)));
    }

    /// Выполняет фразу целиком. Возвращает ответ и не было ли ошибки.
    /// `source`: text | voice | follow | remote.
    pub fn handle(self: &Arc<Self>, text: &str, source: &str) -> (String, bool) {
        let mut text = text.trim().to_string();
        if source != "voice" {
            let rest = split_wake(&text, &self.wake_words()).1;
            text = if rest.is_empty() { text } else { rest };
        }
        if text.is_empty() {
            return (String::new(), true);
        }
        let phrase = Phrase::parse(&text);
        let matches = self.book().matcher.parse(&phrase);
        if source == "follow" && matches.is_empty() && self.pending.lock().unwrap().is_none() && !self.ai.enabled() {
            return (String::new(), true); // без имени и не команда: скорее всего, говорят не с нами
        }
        self.message("user", &text, json!({"source": source}));
        let stops = |m: &Match| m.command.id == "cancel" || (m.command.id == "macro.stop" && !self.macros.playing().is_empty());
        if matches.iter().any(stops) {
            *self.pending.lock().unwrap() = None;
            self.stop_everything();
            return (String::new(), true);
        }
        let _busy = self.busy.lock().unwrap_or_else(|e| e.into_inner());
        self.cancelled.clear();
        self.emit("state", json!({"state": "thinking"}));
        let cx = self.cx(false);
        // Сбой в одной команде не должен остановить всю программу
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cx.answer(&phrase, &text, matches)));
        match result {
            Ok(Ok(())) => {}
            Ok(Err(e)) => cx.complain(&e.0),
            Err(_) => cx.complain("Внутренняя ошибка. Подробности — в журнале"),
        }
        self.emit("state", json!({"state": "idle"}));
        (cx.answers.take().join(" "), !cx.failed.get())
    }

    /// Действие по горячей клавише.
    pub fn hotkey(self: &Arc<Self>, name: &str, arg: &str) {
        let cx = self.cx(true);
        let group = actions::get(name).map_or("", |a| a.group);
        if name == "macro.play"
            && let Ok(item) = self.macros.get(arg)
            && self.macros.playing() == item.id
        {
            self.macros.stop(); // та же клавиша запускает и останавливает
            return;
        }
        let at_once = matches!(name, "cancel" | "listen" | "page") || AT_ONCE.contains(&group);
        let _busy = (!at_once).then(|| self.busy.lock().unwrap_or_else(|e| e.into_inner()));
        if !at_once {
            self.cancelled.clear();
        }
        match cx.run_action(name, arg) {
            Ok(Some(text)) => cx.say(&text, !SPOKEN.contains(&group)),
            Ok(None) => {}
            Err(e) => cx.complain(&e.0),
        }
    }

    /// Проверка сценария из редактора: только шаги и ответ, без имени и записи в статистику.
    pub fn test_steps(self: &Arc<Self>, steps: &[(String, String)], reply: &str) -> Res<()> {
        let cx = self.cx(false);
        self.cancelled.clear();
        for (name, arg) in steps {
            if self.cancelled.is_set() {
                return Ok(());
            }
            if let Some(text) = cx.run_action(name, arg)? {
                cx.say(&text, false);
            }
        }
        cx.say(&self.fill(reply, &[]), false);
        Ok(())
    }

    /// Показывает раздел в окне программы.
    pub fn open_page(&self, page: &str) {
        self.show();
        self.emit("page", json!({"page": page}));
    }

    pub fn show(&self) {
        if let Some(show) = self.on_show.get() {
            show();
        }
    }

    /// Слушать одну фразу без имени: кнопка, клавиша или «jarvis listen».
    pub fn listen(&self) -> Res<()> {
        let Some(voice) = self.voice.get() else { return fail("Голос выключен: приложение запущено без микрофона") };
        if !voice.status()["stt_ready"].as_bool().unwrap_or(false) {
            return fail("Сначала скачайте модель распознавания в настройках голоса");
        }
        if !self.settings.flag("voice.enabled") {
            return fail("Микрофон выключен в настройках");
        }
        voice.listen_once();
        Ok(())
    }

    /// Подставляет в ответ сказанное, имя ассистента и обращение.
    pub fn fill(&self, template: &str, slots: &Slots) -> String {
        static COMMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r",\s*($|[.!?])").unwrap());
        let text = SLOT.replace_all(template, |m: &Captures| match &m[1] {
            "address" => self.settings.text("assistant.address"),
            "name" => self.settings.text("assistant.name"),
            name => match slots.iter().find(|s| s.0 == name) {
                Some((_, value)) => shown(value),
                None => m.get(2).map_or("", |d| d.as_str()).into(),
            },
        });
        COMMA.replace_all(&text, "$1").trim().into()
    }

    // --- ответы

    fn speak(&self, text: &str) {
        if !text.is_empty()
            && let Some(voice) = self.voice.get()
            && self.settings.text("assistant.replies") != "off"
        {
            voice.say(text);
        }
    }

    /// Ошибка, случившаяся сама по себе, без вопроса пользователя.
    pub fn complain(self: &Arc<Self>, text: &str) {
        self.cx(false).complain(text);
    }

    pub fn stop_everything(&self) {
        self.cancelled.set();
        self.macros.stop();
        self.ai.stop();
        if let Some(voice) = self.voice.get() {
            voice.silence();
        }
        self.emit("state", json!({"state": "idle"}));
    }

    // --- сработало расписание

    fn due(self: &Arc<Self>, item: &Json, late: bool) {
        let kind = item["kind"].as_str().unwrap_or_default().to_string();
        let text = item["text"].as_str().unwrap_or_default().to_string();
        let a = self.clone();
        if kind == "command" {
            thread("scheduled", move || {
                let _busy = a.busy.lock().unwrap_or_else(|e| e.into_inner());
                a.cancelled.clear();
                let cx = a.cx(false);
                if let Err(e) = cx.run_phrase(&text) {
                    cx.complain(&e.0);
                }
            });
            return;
        }
        let (title, mut spoken) = match kind.as_str() {
            "timer" if text.is_empty() => ("Таймер", "Время вышло".into()),
            "timer" => ("Таймер", format!("Время вышло: {text}")),
            "alarm" => ("Будильник", "Пора вставать".into()),
            _ => ("Напоминание", format!("Напоминаю: {text}")),
        };
        if late {
            let at = item["at"].as_str().and_then(parse_iso).map(human_time).unwrap_or_default();
            spoken = format!("Пропущено, пока я не работал: {}, {at}", if text.is_empty() { "таймер" } else { &text });
        }
        let note = spoken.clone();
        thread("notify", move || {
            if let Err(e) = power::notify(title, &note, true) {
                log!("уведомление не показано: {}", e.0);
            }
        });
        self.emit("due", json!({"kind": kind, "text": spoken}));
        self.message("assistant", &spoken, json!({"due": kind}));
        if let Some(voice) = self.voice.get() {
            voice.ring(&spoken, if kind == "alarm" && !late { 8 } else { 1 });
        }
    }
}

impl Cx<'_> {
    fn answer(&self, phrase: &Phrase, text: &str, matches: Vec<Match>) -> Res<()> {
        let waiting = self.a.pending.lock().unwrap().take();
        if let Some((waiting, until)) = waiting
            && Instant::now() < until
        {
            let words = phrase.words();
            if words.iter().any(|w| NO.contains(w)) {
                self.say("Отменил", false);
                return Ok(());
            }
            if words.iter().any(|w| YES.contains(w)) {
                return self.run(waiting, true);
            }
        }
        if !matches.is_empty() {
            return self.run(matches, false);
        }
        if self.a.ai.enabled() {
            return self.ask_ai(text);
        }
        if let Some(name) = self.unknown_name(phrase) {
            return fail(format!("Не нашёл «{name}». Своё название программе можно дать в разделе «Программы»"));
        }
        const ASKING: [&str; 14] =
            ["что", "кто", "как", "почему", "зачем", "где", "когда", "какой", "какая", "какие", "расскажи", "объясни", "придумай", "посоветуй"];
        if phrase.tokens.len() > 2 && phrase.words().first().is_some_and(|w| ASKING.contains(w)) {
            return fail("На вопросы отвечает ИИ. Чтобы его включить, вставьте ключ в разделе «Подключения»");
        }
        fail(choice(&["Не понял команду", "Такого я пока не умею", "Повторите, пожалуйста"]))
    }

    /// Что открыть или закрыть просили, но такого нет: «открой гимп и блендер» → «блендер».
    fn unknown_name(&self, phrase: &Phrase) -> Option<String> {
        const VERBS: [&str; 6] = ["открой", "открыть", "запусти", "запустить", "закрой", "закрыть"];
        let text = phrase.joined();
        let mut opening = false;
        text.split(" и ").find_map(|part| {
            let (verb, rest) = part.split_once(' ').unwrap_or((part, ""));
            // Без глагола это название, только если слов немного: дальше может идти другая команда
            let name = if VERBS.contains(&verb) { rest } else if part.split(' ').count() < 3 { part } else { "" };
            opening |= VERBS.contains(&verb);
            let known = || self.a.catalog.find(name, &Kind::ALL).is_some() || !self.a.book().matcher.parse(&Phrase::parse(part)).is_empty();
            (opening && !name.is_empty() && !known()).then(|| name.to_string())
        })
    }

    fn run(&self, matches: Vec<Match>, confirmed: bool) -> Res<()> {
        for (i, found) in matches.iter().enumerate() {
            let command = &found.command;
            if !command.confirm.is_empty() && self.a.settings.flag("general.confirm_power") && !(confirmed && i == 0) {
                *self.a.pending.lock().unwrap() = Some((matches[i..].to_vec(), Instant::now() + Duration::from_secs(20)));
                self.tell(&format!("{} Скажите да или нет", command.confirm), false, json!({"confirm": true}));
                return Ok(());
            }
            self.execute(command, &found.slots)?;
            if self.a.cancelled.is_set() {
                break;
            }
        }
        Ok(())
    }

    fn execute(&self, command: &Arc<Command>, slots: &Slots) -> Res<()> {
        let a = self.a;
        let mut command = command.clone();
        if command.id == "obs.record_stop" && a.macros.recording() {
            // «останови запись» — о том, что записывается сейчас
            command = a.book().commands.get("macro.finish").cloned().unwrap_or(command);
        }
        {
            let mut stats = a.stats.lock().unwrap();
            let count = stats.get(&command.id).and_then(Json::as_i64).unwrap_or(0) + 1;
            stats.insert(command.id.clone(), count.into());
            if let Err(e) = write_json(&a.data_dir.join("stats.json"), &Json::Object(stats.clone()), false) {
                log!("не сохранилась статистика: {e}");
            }
        }
        a.emit("command", json!({"id": command.id, "title": command.title}));
        let replies: Vec<&str> = command.replies.iter().flatten().map(String::as_str).collect();
        let reply = if replies.is_empty() { String::new() } else { a.fill(choice(&replies), slots) };
        if command.early {
            self.say(&reply, true);
        }
        let mut spoken = false;
        for step in &command.steps {
            if a.cancelled.is_set() {
                return Ok(());
            }
            let (name, arg) = step.trim_start_matches('?').split_once(' ').unwrap_or((step.trim_start_matches('?'), ""));
            let result = match self.run_action(name, &fill_step(arg, slots, name.starts_with("shell"))) {
                Err(_) if step.starts_with('?') => continue,
                other => other?,
            };
            // В своём сценарии ответ шага нужен, только если ради него шаг и добавили
            let wanted = !command.own || matches!(name, "say" | "ai.ask" | "ai.text" | "shell.say" | "home.state") || name.starts_with("info.");
            if let Some(text) = result.filter(|t| wanted && !t.is_empty()) {
                self.say(&text, !actions::get(name).is_some_and(|x| SPOKEN.contains(&x.group)));
                spoken = true;
            }
        }
        if command.early || spoken {
        } else if !reply.is_empty() {
            self.say(&reply, !command.steps.is_empty());
        } else if command.replies.is_none() && !command.steps.is_empty() {
            self.say("Готово", true);
        }
        Ok(())
    }

    pub fn run_action(&self, name: &str, arg: &str) -> Res<Option<String>> {
        actions::run(self, name, arg.trim())
    }

    /// Команда из другой команды, расписания или ответа ИИ.
    pub fn run_phrase(&self, text: &str) -> Res<()> {
        if self.depth.get() >= 5 {
            return fail("Команды вызывают друг друга по кругу");
        }
        let matches = self.a.book().matcher.parse(&Phrase::parse(text));
        if matches.is_empty() {
            return fail(format!("Не понял команду «{text}»"));
        }
        self.depth.set(self.depth.get() + 1);
        let result = self.run(matches, false);
        self.depth.set(self.depth.get() - 1);
        result
    }

    fn ask_ai(&self, text: &str) -> Res<()> {
        static END: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([.!?…])\s+|\n+").unwrap());
        let a = self.a;
        let id = new_id();
        let hide = || a.emit("stream", json!({"id": id, "text": null}));
        a.emit("stream", json!({"id": id, "text": ""}));
        let (mut full, mut buffer) = (String::new(), String::new());
        let result = a.ai.chat(text, |piece| {
            if a.cancelled.is_set() {
                a.ai.stop();
                return;
            }
            full += piece;
            buffer += piece;
            a.emit("stream", json!({"id": id, "text": full}));
            // Говорим по предложениям, не дожидаясь конца ответа
            while buffer.matches("```").count() % 2 == 0
                && let Some(m) = END.captures(&buffer)
            {
                let (end, rest) = (m.get(1).map_or(m.get(0).unwrap().start(), |c| c.end()), m.get(0).unwrap().end());
                a.speak(&speakable(&buffer[..end]));
                buffer.drain(..rest);
            }
        });
        let (clean, commands) = result.inspect_err(|_| hide())?;
        if clean.is_empty() {
            hide();
            if a.cancelled.is_set() {
                return Ok(());
            }
            if commands.is_empty() {
                return fail("ИИ ничего не ответил. Попробуйте другую модель");
            }
        } else {
            a.speak(&speakable(&buffer));
            a.remember(json!({"id": id, "role": "assistant", "text": clean, "at": iso(now()), "ai": true}));
            self.answers.borrow_mut().push(clean);
        }
        for phrase in commands {
            if a.cancelled.is_set() {
                break;
            }
            self.run_phrase(&phrase)?;
        }
        Ok(())
    }

    /// Показывает и произносит. `brief` — служебное «готово», его можно отключить в настройках.
    pub fn say(&self, text: &str, brief: bool) {
        self.tell(text, brief, json!({}));
    }

    fn complain(&self, text: &str) {
        self.failed.set(true);
        self.tell(text, false, json!({"error": true}));
    }

    fn tell(&self, text: &str, brief: bool, extra: Json) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let confirm = extra["confirm"] == true;
        self.a.message("assistant", text, extra);
        self.answers.borrow_mut().push(text.into());
        if brief && self.quiet {
            return;
        }
        let mode = self.a.settings.text("assistant.replies");
        if confirm || mode == "all" || (mode == "answers" && !brief) {
            self.a.speak(&speakable(text));
        } else if mode != "off"
            && let Some(voice) = self.a.voice.get()
        {
            voice.chime("done");
        }
    }
}

fn contacts(settings: &Settings) -> Vec<(String, String)> {
    let text = |c: &Json, key: &str| c[key].as_str().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    settings.get("contacts").as_array().into_iter().flatten().filter_map(|c| Some((text(c, "name")?, text(c, "telegram")?))).collect()
}

fn fill_step(template: &str, slots: &Slots, shell: bool) -> String {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"["'](\{[a-z]+(?:\|[^}"']*)?\})["']"#).unwrap());
    // Сказанное попадает в команду оболочки одним аргументом и не может её изменить
    let template = if shell { QUOTED.replace_all(template, "$1") } else { template.into() };
    let text = SLOT.replace_all(&template, |m: &Captures| {
        let Some((_, value)) = slots.iter().find(|s| s.0 == m[1]) else { return m.get(2).map_or("", |d| d.as_str()).to_string() };
        let text = match value {
            Value::Number(n) | Value::Duration(n) => n.to_string(),
            Value::Time(at) => iso(*at),
            Value::Text(text) => text.clone(),
            Value::Item(item) if shell => item.title.clone(),
            Value::Item(item) if item.kind == Kind::Site && item.id == item.target => item.target.clone(),
            Value::Item(item) => format!("{}:{}", item.kind.name(), item.id),
        };
        if shell { quote(&text) } else { text }
    });
    text.trim_matches([' ', '|']).into()
}

fn shown(value: &Value) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::Duration(seconds) => span(*seconds),
        Value::Time(at) => human_time(*at),
        Value::Text(text) => text.clone(),
        Value::Item(item) => item.title.clone(),
    }
}

pub fn human_time(at: NaiveDateTime) -> String {
    let day = match (at.date() - now().date()).num_days() {
        0 => "сегодня".into(),
        1 => "завтра".into(),
        2 => "послезавтра".into(),
        _ => format!("{} {}", at.day(), MONTHS[at.month0() as usize]),
    };
    format!("{day} в {}", at.format("%H:%M"))
}

/// Два примера, которые пользователь настраивает под себя.
fn default_scenarios() -> Vec<Json> {
    let step = |name: &str, arg: &str| json!({"do": name, "arg": arg});
    vec![
        json!({
            "id": "game-mode", "title": "Игровой режим", "phrases": ["игровой режим", "режим игры", "хочу поиграть"], "enabled": true,
            "steps": [step("dnd.on", ""), step("volume.set", "60"), step("open", "Discord"), step("open", "Steam")],
            "reply": "Игровой режим включён. Удачи, {address}",
        }),
        json!({
            "id": "work-mode", "title": "Рабочий режим", "phrases": ["рабочий режим", "режим работы", "давай работать"], "enabled": true,
            "steps": [step("dnd.on", ""), step("media.pause", ""), step("open", "https://mail.yandex.ru"), step("wait", "1"), step("open", "https://calendar.yandex.ru")],
            "reply": "Рабочий режим. Не отвлекаю",
        }),
    ]
}
