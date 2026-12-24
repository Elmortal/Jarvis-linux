//! Действия — то, из чего собраны все команды: встроенные, пользовательские и вызываемые ИИ.
//!
//! В наборах команд и сценариях действие записывается строкой «имя аргумент»,
//! например «volume.set 30» или «open app:firefox».

use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{Datelike, Duration as Span, NaiveDateTime};
use serde_json::json;

use crate::catalog::{self, Kind};
use crate::desk::{clipboard, keys, power, screen, sound, windows};
use crate::engine::{Cx, human_time};
use crate::info::{self, plural, size, span};
use crate::net::Request;
use crate::planner::{now, parse_iso};
use crate::sys::{Fail, Res, demo, demo_note, expand, fail, has, home, run_with, spawn, url_encode};
use crate::{docs, obs};

pub struct Action {
    pub name: &'static str,
    pub title: &'static str,
    pub group: &'static str,
    /// Подсказка для поля аргумента; пусто — аргумент не нужен.
    pub arg: &'static str,
    /// Показывать в редакторе сценариев.
    pub editor: bool,
}

const fn act(name: &'static str, title: &'static str, group: &'static str, arg: &'static str, editor: bool) -> Action {
    Action { name, title, group, arg, editor }
}

#[rustfmt::skip]
pub const ACTIONS: &[Action] = &[
    act("open", "Открыть программу, сайт, игру или папку", "Запуск", "название или адрес", true),
    act("close", "Закрыть программу", "Запуск", "название программы", true),
    act("url", "Открыть адрес", "Запуск", "https://…", true),
    act("shell", "Выполнить команду в терминале", "Запуск", "команда оболочки", true),
    act("shell.say", "Выполнить команду и прочитать вывод", "Запуск", "команда оболочки", true),
    act("path", "Открыть файл или папку", "Запуск", "путь", true),
    act("search", "Найти в интернете", "Запуск", "что искать", true),
    act("search.yandex", "Найти: yandex", "Запуск", "что искать", false),
    act("search.google", "Найти: google", "Запуск", "что искать", false),
    act("search.duckduckgo", "Найти: duckduckgo", "Запуск", "что искать", false),
    act("search.youtube", "Найти: youtube", "Запуск", "что искать", false),
    act("search.wikipedia", "Найти: wikipedia", "Запуск", "что искать", false),
    act("search.github", "Найти: github", "Запуск", "что искать", false),
    act("search.maps", "Найти: maps", "Запуск", "что искать", false),
    act("search.images", "Найти: images", "Запуск", "что искать", false),
    act("search.ozon", "Найти: ozon", "Запуск", "что искать", false),
    act("search.wildberries", "Найти: wildberries", "Запуск", "что искать", false),
    act("search.translate", "Найти: translate", "Запуск", "что искать", false),
    act("search.kinopoisk", "Найти: kinopoisk", "Запуск", "что искать", false),
    act("search.archwiki", "Найти: archwiki", "Запуск", "что искать", false),
    act("search.route", "Найти: route", "Запуск", "что искать", false),
    act("youtube.play", "Включить видео на YouTube", "Музыка и видео", "название", true),
    act("youtube.pick", "Включить видео из найденных", "Музыка и видео", "номер", false),
    act("volume.set", "Установить громкость", "Звук", "0–100", true),
    act("volume.up", "Громче", "Звук", "на сколько", true),
    act("volume.down", "Тише", "Звук", "на сколько", true),
    act("volume.mute", "Выключить звук", "Звук", "", true),
    act("volume.unmute", "Включить звук", "Звук", "", true),
    act("volume.get", "Сказать громкость", "Звук", "", false),
    act("mic.mute", "Выключить микрофон для всех программ", "Звук", "", true),
    act("mic.unmute", "Включить микрофон", "Звук", "", true),
    act("sound.output", "Направить звук", "Звук", "наушники, колонки или название; пусто — следующее", true),
    act("sound.outputs", "Назвать устройства звука", "Звук", "", false),
    act("sound", "Проиграть звуковой файл", "Звук", "путь к wav, mp3 или ogg", true),
    act("media.play", "Продолжить", "Музыка и видео", "", true),
    act("media.pause", "Пауза", "Музыка и видео", "", true),
    act("media.toggle", "Пауза или продолжить", "Музыка и видео", "", true),
    act("media.next", "Следующий трек", "Музыка и видео", "", true),
    act("media.prev", "Предыдущий трек", "Музыка и видео", "", true),
    act("media.stop", "Остановить", "Музыка и видео", "", true),
    act("media.seek", "Перемотать", "Музыка и видео", "секунды, можно с минусом", true),
    act("media.music", "Включить музыку", "Музыка и видео", "", true),
    act("media.what", "Что играет", "Музыка и видео", "", false),
    act("window.close", "Закрыть окно", "Окна", "", true),
    act("window.minimize", "Свернуть окно", "Окна", "", true),
    act("window.maximize", "Развернуть окно", "Окна", "", true),
    act("window.fullscreen", "На весь экран", "Окна", "", true),
    act("window.show_desktop", "Показать рабочий стол", "Окна", "", true),
    act("window.left", "Окно влево", "Окна", "", true),
    act("window.right", "Окно вправо", "Окна", "", true),
    act("window.next_window", "Следующее окно", "Окна", "", true),
    act("window.overview", "Обзор окон", "Окна", "", true),
    act("window.desktop_next", "Следующий рабочий стол", "Окна", "", true),
    act("window.desktop_prev", "Предыдущий рабочий стол", "Окна", "", true),
    act("window.to_next_desktop", "Окно на следующий стол", "Окна", "", true),
    act("window.on_top", "Поверх всех окон", "Окна", "", true),
    act("window.float", "Плавающее окно", "Окна", "", true),
    act("window.desktop", "Рабочий стол по номеру", "Окна", "номер", true),
    act("window.focus", "Переключиться на программу", "Окна", "название программы", true),
    act("key", "Нажать клавиши", "Клавиатура", "например ctrl+shift+t", true),
    act("scroll", "Прокрутить", "Клавиатура", "щелчки колеса, вниз — с минусом", true),
    act("click", "Щёлкнуть мышью", "Клавиатура", "left, right или middle", true),
    act("type", "Напечатать текст", "Клавиатура", "текст", true),
    act("clipboard.copy", "Скопировать текст в буфер", "Клавиатура", "текст", true),
    act("clipboard.say", "Прочитать буфер обмена вслух", "Клавиатура", "", true),
    act("clipboard.paste", "Вставить из истории буфера", "Клавиатура", "номер: 1 — последнее, 2 — предыдущее", true),
    act("clipboard.history", "Открыть историю буфера", "Клавиатура", "", true),
    act("page", "Открыть раздел программы", "Разговор", "macros, keys, clips, plans…", false),
    act("clipboard.clear", "Очистить историю буфера", "Клавиатура", "", true),
    act("macro.play", "Выполнить макрос", "Макросы и клавиши", "название; пусто — последний", true),
    act("macro.record", "Начать или закончить запись макроса", "Макросы и клавиши", "", true),
    act("macro.start", "Записать макрос", "Макросы и клавиши", "название", false),
    act("macro.finish", "Закончить запись макроса", "Макросы и клавиши", "", false),
    act("macro.stop", "Остановить макрос", "Макросы и клавиши", "", true),
    act("macro.list", "Назвать макросы", "Макросы и клавиши", "", false),
    act("power.off", "Выключить компьютер", "Система", "", true),
    act("power.reboot", "Перезагрузить", "Система", "", true),
    act("power.suspend", "Спящий режим", "Система", "", true),
    act("power.hibernate", "Гибернация", "Система", "", true),
    act("power.lock", "Заблокировать экран", "Система", "", true),
    act("power.logout", "Выйти из сеанса", "Система", "", true),
    act("brightness.set", "Яркость экрана", "Система", "0–100", true),
    act("brightness.up", "Ярче", "Система", "на сколько", true),
    act("brightness.down", "Темнее", "Система", "на сколько", true),
    act("wifi.on", "Включить Wi-Fi", "Система", "", true),
    act("wifi.off", "Выключить Wi-Fi", "Система", "", true),
    act("bluetooth.on", "Включить Bluetooth", "Система", "", true),
    act("bluetooth.off", "Выключить Bluetooth", "Система", "", true),
    act("airplane.on", "Включить режим полёта", "Система", "", true),
    act("airplane.off", "Выключить режим полёта", "Система", "", true),
    act("night.on", "Включить ночной свет", "Система", "", true),
    act("night.off", "Выключить ночной свет", "Система", "", true),
    act("dnd.on", "Включить «Не беспокоить»", "Система", "", true),
    act("dnd.off", "Выключить «Не беспокоить»", "Система", "", true),
    act("theme.dark", "Тёмная тема", "Система", "", true),
    act("theme.light", "Светлая тема", "Система", "", true),
    act("screenshot", "Снимок экрана", "Система", "", true),
    act("screenshot.area", "Снимок области", "Система", "", true),
    act("notify", "Показать уведомление", "Система", "текст", true),
    act("info.time", "Сказать время", "Сведения", "", true),
    act("info.date", "Сказать дату", "Сведения", "", true),
    act("info.weather", "Погода", "Сведения", "город; пусто — из настроек", true),
    act("info.weather_tomorrow", "Погода на завтра", "Сведения", "город; пусто — из настроек", true),
    act("info.rate", "Курс валюты", "Сведения", "доллар, евро, биткоин…", true),
    act("info.system", "Состояние компьютера", "Сведения", "", true),
    act("info.battery", "Заряд батареи", "Сведения", "", true),
    act("info.disk", "Свободное место", "Сведения", "", true),
    act("info.disk_report", "Что занимает место", "Сведения", "", true),
    act("info.uptime", "Время работы", "Сведения", "", true),
    act("info.memory", "Что занимает память", "Сведения", "", true),
    act("info.ip", "IP-адрес", "Сведения", "", true),
    act("file.find", "Найти файл", "Файлы", "часть названия", true),
    act("file.pick", "Открыть найденный файл", "Файлы", "номер", false),
    act("file.last_download", "Открыть последнюю загрузку", "Файлы", "", true),
    act("trash.empty", "Очистить корзину", "Файлы", "", true),
    act("timer", "Запустить таймер", "Время", "секунды | подпись", true),
    act("reminder", "Напомнить", "Время", "секунды или дата | текст", true),
    act("alarm", "Поставить будильник", "Время", "дата и время", true),
    act("schedule.command", "Выполнить команду позже", "Время", "секунды | фраза", false),
    act("focus", "Не отвлекаться", "Время", "минуты; пусто — 25", true),
    act("planner.list", "Перечислить напоминания", "Время", "", false),
    act("planner.clear", "Отменить таймеры", "Время", "timer, reminder или alarm", false),
    act("stopwatch", "Секундомер", "Время", "", false),
    act("note.add", "Записать заметку", "Заметки", "текст", true),
    act("note.list", "Прочитать заметки", "Заметки", "", false),
    act("telegram", "Написать в Telegram", "Сообщения", "имя из контактов | текст", true),
    act("doc.text", "Составить документ с помощью ИИ", "Документы", "о чём документ", true),
    act("doc.table", "Составить таблицу с помощью ИИ", "Документы", "что в таблице", true),
    act("obs.stream_start", "OBS: начать стрим", "Стрим", "", true),
    act("obs.stream_stop", "OBS: закончить стрим", "Стрим", "", true),
    act("obs.record_start", "OBS: начать запись", "Стрим", "", true),
    act("obs.record_stop", "OBS: остановить запись", "Стрим", "", true),
    act("obs.record_pause", "OBS: пауза записи", "Стрим", "", true),
    act("obs.replay_save", "OBS: сохранить клип", "Стрим", "", true),
    act("obs.scene", "OBS: сцена", "Стрим", "название сцены", true),
    act("obs.mute", "OBS: выключить микрофон", "Стрим", "", true),
    act("obs.unmute", "OBS: включить микрофон", "Стрим", "", true),
    act("say", "Сказать фразу", "Разговор", "текст", true),
    act("wait", "Подождать", "Разговор", "секунды", true),
    act("command", "Выполнить другую команду", "Разговор", "фраза, как голосом", true),
    act("ai.ask", "Спросить ИИ", "Разговор", "вопрос", true),
    act("ai.text", "Обработать скопированный текст с помощью ИИ", "Разговор", "что сделать: переведи на английский, перескажи, исправь ошибки", true),
    act("memory.add", "Запомнить о пользователе", "Разговор", "что запомнить", false),
    act("memory.list", "Что ИИ помнит", "Разговор", "", false),
    act("memory.clear", "Забыть всё запомненное", "Разговор", "", false),
    act("webhook", "Вызвать адрес (умный дом)", "Разговор", "https://… для POST-запроса", true),
    act("home.on", "Умный дом: включить", "Умный дом", "название устройства или сцены", true),
    act("home.off", "Умный дом: выключить", "Умный дом", "название устройства", true),
    act("home.set", "Умный дом: установить значение", "Умный дом", "название | число", true),
    act("home.state", "Умный дом: узнать состояние", "Умный дом", "название устройства или датчика", true),
    act("coin", "Подбросить монетку", "Разговор", "", false),
    act("dice", "Случайное число", "Разговор", "от | до", false),
    act("listen", "Слушать команду без имени", "Разговор", "", true),
    act("listen.stop", "Перестать слушать", "Разговор", "", false),
    act("cancel", "Остановить всё", "Разговор", "", false),
    act("help", "Что умеет ассистент", "Разговор", "", false),
];

/// Аргумент у них есть, но без него тоже понятно, что делать.
const OPTIONAL: &[&str] = &[
    "macro.play", "sound.output", "clipboard.paste", "volume.up", "volume.down", "brightness.up", "brightness.down", "click", "info.rate", "scroll", "focus",
];

const SEARCH: &[(&str, &str)] = &[
    ("yandex", "https://yandex.ru/search/?text="),
    ("google", "https://www.google.com/search?q="),
    ("duckduckgo", "https://duckduckgo.com/?q="),
    ("youtube", "https://www.youtube.com/results?search_query="),
    ("wikipedia", "https://ru.wikipedia.org/w/index.php?search="),
    ("github", "https://github.com/search?q="),
    ("maps", "https://yandex.ru/maps/?text="),
    ("images", "https://yandex.ru/images/search?text="),
    ("ozon", "https://www.ozon.ru/search/?text="),
    ("wildberries", "https://www.wildberries.ru/catalog/0/search.aspx?search="),
    ("translate", "https://translate.yandex.ru/?text="),
    ("kinopoisk", "https://www.kinopoisk.ru/index.php?kp_query="),
    ("archwiki", "https://wiki.archlinux.org/index.php?search="),
    ("route", "https://yandex.ru/maps/?rtext=~"),
];

pub fn get(name: &str) -> Option<&'static Action> {
    ACTIONS.iter().find(|a| a.name == name)
}

impl Action {
    /// Нужно ли заполнить поле, чтобы шаг имел смысл.
    pub fn wants_arg(&self) -> bool {
        !self.arg.is_empty() && !self.arg.contains("пусто") && !OPTIONAL.contains(&self.name)
    }
}

/// Первое целое число в строке.
fn first_int(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let digits: String = text[start..].chars().take_while(char::is_ascii_digit).collect();
    let n: i64 = digits.parse().ok()?;
    Some(if text[..start].ends_with('-') { -n } else { n })
}

fn int(text: &str) -> Res<i64> {
    first_int(text).ok_or_else(|| Fail("Нужно число".into()))
}

fn or(text: &str, default: i64) -> i64 {
    first_int(text).unwrap_or(default)
}

/// «название | остальное»
fn halves(arg: &str) -> (&str, &str) {
    let (left, right) = arg.split_once('|').unwrap_or((arg, ""));
    (left.trim(), right.trim())
}

fn browse(url: &str) -> Res<()> {
    spawn(&["xdg-open".into(), url.into()])
}

fn find(engine: &str, text: &str) -> Res<()> {
    let base = SEARCH.iter().find(|s| s.0 == engine).unwrap_or(&SEARCH[0]).1;
    browse(&format!("{base}{}", url_encode(text)))
}

fn cut(text: &str, limit: usize, empty: &str) -> String {
    let text: String = text.trim().chars().take(limit).collect();
    if text.is_empty() { empty.into() } else { text }
}

fn random(below: u64) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish() % below.max(1)
}

/// Один вариант из нескольких.
pub fn choice<'a, T: ?Sized>(items: &[&'a T]) -> &'a T {
    items[random(items.len() as u64) as usize]
}

fn later(seconds: i64) -> NaiveDateTime {
    now() + Span::seconds(seconds)
}

/// Выполняет действие. Возвращает, что ответить; `None` — ответ не нужен.
pub fn run(cx: &Cx, name: &str, arg: &str) -> Res<Option<String>> {
    let a = cx.a;
    let done = |result: Res<()>| result.map(|()| None);
    let said = |text: String| Ok(Some(text));
    if let Some(engine) = name.strip_prefix("search.") {
        return done(find(engine, arg));
    }
    if let Some(command) = name.strip_prefix("obs.") {
        return obs::command(&a.settings, command, arg);
    }
    match name {
        // --- открыть и закрыть
        "open" => done(catalog::open(&*a.item(arg, &Kind::ALL)?)),
        "close" => {
            let item = a.item(arg, &[Kind::App, Kind::Game])?;
            for query in [item.id.rsplit('.').next().unwrap_or_default(), &item.process] {
                if !query.is_empty() && windows::by_app(query, true)? {
                    return Ok(None);
                }
            }
            if item.process.is_empty() {
                return fail(format!("Не получилось закрыть «{}»", item.title));
            }
            if demo() {
                return done(spawn(&["pkill".into(), item.process.clone()]));
            }
            // Вежливое завершение: программа успеет спросить про несохранённые файлы. SAFETY: getuid только читает
            let uid = unsafe { libc::getuid() }.to_string();
            let short: String = item.process.chars().take(15).collect();
            let done = crate::sys::finish(&["pkill", "-TERM", "-u", &uid, "-x", &short], None, Duration::from_secs(5))?;
            if done.code == 0 { Ok(None) } else { fail(format!("{} не запущен", item.title)) }
        }
        "url" => {
            let scheme = arg.split_once(':').is_some_and(|(s, _)| s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) && !s.contains('.') && s != "localhost");
            done(browse(&if scheme { arg.to_string() } else { format!("https://{arg}") }))
        }
        "shell" => done(spawn(&["sh".into(), "-c".into(), arg.into()])),
        "shell.say" => said(cut(&run_with(&["sh", "-c", arg], None, Duration::from_secs(30))?, 500, "Команда ничего не вывела")),
        "path" => {
            let path = expand(arg);
            if !demo() && !path.exists() {
                return fail(format!("Нет такого файла: {arg}"));
            }
            done(browse(&path.to_string_lossy()))
        }
        "search" => done(find(&a.settings.text("general.search"), arg)),
        "youtube.play" => {
            let found = if demo() { Vec::new() } else { info::youtube_search(arg)? };
            // Разметка страницы могла поменяться — хотя бы откроем поиск
            let Some(first) = found.first() else { return done(find("youtube", arg)) };
            browse(&first.url)?;
            let title = first.title.clone();
            *a.videos.lock().unwrap() = found;
            said(format!("Включаю: {title}"))
        }
        "youtube.pick" => {
            let videos = a.videos.lock().unwrap();
            if videos.is_empty() {
                return fail("Сначала скажите: включи на ютубе — и название");
            }
            let n = int(arg)?;
            let Some(video) = usize::try_from(n - 1).ok().and_then(|n| videos.get(n)) else { return fail(format!("Нашлось только {}", videos.len())) };
            browse(&video.url)?;
            said(format!("Включаю: {}", video.title))
        }

        // --- звук
        "volume.set" => said(format!("Громкость {}", sound::set_volume(int(arg)?, sound::Side::Out)?)),
        "volume.up" => said(format!("Громкость {}", sound::change_volume(or(arg, 10))?)),
        "volume.down" => said(format!("Громкость {}", sound::change_volume(-or(arg, 10))?)),
        "volume.mute" => done(sound::mute(Some(true), sound::Side::Out)),
        "volume.unmute" => done(sound::mute(Some(false), sound::Side::Out)),
        "volume.get" => {
            let (value, muted) = sound::volume(sound::Side::Out)?;
            said(format!("Громкость {value}{}", if muted { ", звук выключен" } else { "" }))
        }
        "mic.mute" => {
            sound::mute(Some(true), sound::Side::Mic)?;
            said("Микрофон выключен. Включить его голосом не получится: я тоже не услышу".into())
        }
        "mic.unmute" => done(sound::mute(Some(false), sound::Side::Mic)),
        "sound.output" => {
            let text = a.outputs.switch(arg, |text| cx.say(text, true))?;
            a.emit("outputs", json!({}));
            said(text)
        }
        "sound.outputs" => a.outputs.tell().map(Some),
        "sound" => done(sound::play_file(&expand(arg).to_string_lossy())),

        // --- проигрыватель
        "media.play" => done(sound::media("Play")),
        "media.pause" => done(sound::media("Pause")),
        "media.toggle" => done(sound::media("PlayPause")),
        "media.next" => done(sound::media("Next")),
        "media.prev" => done(sound::media("Previous")),
        "media.stop" => done(sound::media("Stop")),
        "media.seek" => done(sound::seek(int(arg)?)),
        "media.music" => done(if !demo() && sound::active_player().is_some() { sound::media("Play") } else { browse(&a.settings.text("general.music_url")) }),
        "media.what" => said(match sound::now_playing() {
            Some(p) if !p.title.is_empty() && !p.artist.is_empty() => format!("{} — {}", p.artist, p.title),
            Some(p) if !p.title.is_empty() => p.title,
            _ => "Сейчас ничего не играет".into(),
        }),

        // --- окна, клавиши, текст
        "window.desktop" => done(windows::act("desktop", int(arg)?)),
        "window.focus" => {
            let item = a.item(arg, &[Kind::App, Kind::Game])?;
            for query in [item.id.rsplit('.').next().unwrap_or_default(), &item.process] {
                if !query.is_empty() && windows::by_app(query, false)? {
                    return Ok(None);
                }
            }
            done(catalog::open(&item)) // не открыта или окружение не пускает: запуск обычно поднимает окно
        }
        _ if name.starts_with("window.") => done(windows::act(&name[7..], 0)),
        "key" => {
            let (combo, times) = arg.split_once(' ').unwrap_or((arg, ""));
            done(keys::press(combo, or(times, 1)))
        }
        "scroll" => done(keys::scroll(int(arg)?)),
        "click" => done(keys::click(if arg.is_empty() { "left" } else { arg })),
        "type" => done(keys::type_text(arg)),
        "clipboard.copy" => done(clipboard::write(arg, false)),
        "clipboard.say" => said(cut(&clipboard::read()?, 600, "Буфер обмена пуст")),
        "clipboard.paste" => {
            let n = or(arg, 1);
            let text = a.clips.nth(a, n)?;
            if n > 1 {
                clipboard::write(&text, false)?;
                std::thread::sleep(Duration::from_millis(if demo() { 0 } else { 150 }));
            }
            done(keys::press("ctrl+v", 1))
        }
        "clipboard.history" => {
            a.open_page("clips");
            Ok(None)
        }
        "page" => {
            a.open_page(arg);
            Ok(None)
        }
        "clipboard.clear" => {
            let (_, left) = a.clips.clear(a);
            said(format!("История буфера очищена{}", if left > 0 { ", закреплённое осталось" } else { "" }))
        }

        // --- макросы
        "macro.play" => a.macros.play(a, arg),
        "macro.record" => if a.macros.recording() { a.macros.finish(a, false) } else { a.macros.record(a, "") }.map(Some),
        "macro.start" => a.macros.record(a, arg).map(Some),
        "macro.finish" => a.macros.finish(a, false).map(Some),
        "macro.stop" => if a.macros.stop() { Ok(None) } else { said("Ни один макрос не выполняется".into()) },
        "macro.list" => {
            let names = a.macros.titles();
            said(if names.is_empty() { "Макросов пока нет. Скажите «запиши макрос»".into() } else { format!("Макросы: {}", names.join(", ")) })
        }

        // --- система
        "power.off" => done(power::power("PowerOff")),
        "power.reboot" => done(power::power("Reboot")),
        "power.suspend" => done(power::power("Suspend")),
        "power.hibernate" => done(power::power("Hibernate")),
        "power.lock" => done(power::lock()),
        "power.logout" => done(power::logout()),
        "brightness.set" => said(format!("Яркость {}", power::set_brightness(int(arg)?)?)),
        "brightness.up" | "brightness.down" => {
            let level = if demo() { 50 } else { power::brightness()? };
            let delta = or(arg, 10);
            said(format!("Яркость {}", power::set_brightness(level + if name.ends_with("up") { delta } else { -delta })?))
        }
        "wifi.on" | "wifi.off" => done(power::wifi(name.ends_with("on"))),
        "bluetooth.on" | "bluetooth.off" => done(power::bluetooth(name.ends_with("on"))),
        "airplane.on" | "airplane.off" => done(power::airplane(name.ends_with("on"))),
        "night.on" | "night.off" => done(power::night_light(name.ends_with("on"))),
        "dnd.on" | "dnd.off" => done(power::do_not_disturb(name.ends_with("on"))),
        "theme.dark" => done(power::theme(true)),
        "theme.light" => done(power::theme(false)),
        "screenshot" | "screenshot.area" => {
            let path = screen::screenshot(&a.settings.text("general.screenshots_dir"), name.ends_with("area"))?;
            said(format!("Снимок сохранён: {}", info::file_name(&path)))
        }
        "notify" => done(power::notify("Jarvis", arg, false)),

        // --- сведения
        "info.time" => said(format!("Сейчас {}", now().format("%H:%M"))),
        "info.date" => {
            let days = ["понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье"];
            let now = now();
            said(format!("Сегодня {}, {} {}", days[now.weekday().num_days_from_monday() as usize], now.day(), crate::engine::MONTHS[now.month0() as usize]))
        }
        "info.weather" | "info.weather_tomorrow" => {
            let city = if arg.is_empty() { a.settings.text("general.city") } else { arg.into() };
            let got = info::weather(&city, usize::from(name.ends_with("tomorrow")))?;
            said(got["text"].as_str().unwrap_or_default().into())
        }
        "info.rate" => info::rate(if arg.is_empty() { "доллар" } else { arg }).map(Some),
        "info.system" => {
            let s = info::system();
            let mut text = format!("Процессор загружен на {} процентов, память на {}, на диске свободно {}", s["cpu"], s["mem"], size(s["disk_free"].as_u64().unwrap_or(0)));
            if let Some(temp) = s["temp"].as_f64().filter(|t| *t > 0.0) {
                let temp = temp.round() as i64;
                text += &format!(", температура {temp} {}", plural(temp, "градус", "градуса", "градусов"));
            }
            said(text)
        }
        "info.battery" => said(match info::battery() {
            None => "Батареи нет: компьютер работает от сети".into(),
            Some((percent, charging)) => format!("Заряд {percent} процентов{}", if charging { ", заряжается" } else { "" }),
        }),
        "info.disk" => {
            let (total, free) = info::disk(&home());
            said(format!("Свободно {} из {}", size(free), size(total)))
        }
        "info.disk_report" => {
            let (items, complete) = info::disk_report(&home(), Duration::from_secs(20));
            let shown = |(path, bytes): &(std::path::PathBuf, u64)| json!({"name": info::file_name(path), "path": path.to_string_lossy(), "bytes": bytes});
            a.emit("card", json!({"kind": "disk", "items": items.iter().map(shown).collect::<Vec<_>>(), "complete": complete}));
            let top: Vec<String> = items.iter().take(3).map(|(path, bytes)| format!("{} — {}", info::file_name(path), size(*bytes))).collect();
            said(format!("Больше всего занимают: {}", top.join(", ")))
        }
        "info.uptime" => said(format!("Компьютер работает {}", span(info::uptime()))),
        "info.memory" => {
            let top: Vec<String> = info::top_processes(3).iter().map(|(name, bytes)| format!("{name} — {}", size(*bytes))).collect();
            said(format!("Больше всего памяти занимают: {}", top.join(", ")))
        }
        "info.ip" => said(format!("Адрес в локальной сети: {}", info::lan_address())),
        "file.find" => {
            let found = info::find_files(arg, &home());
            a.emit("card", json!({"kind": "files", "query": arg, "items": found.iter().take(12).collect::<Vec<_>>()}));
            let name = |n: usize| found[n]["name"].as_str().unwrap_or_default().to_string();
            let text = match found.len() {
                0 => format!("Не нашёл файлов со словами «{arg}»"),
                1 => {
                    browse(found[0]["path"].as_str().unwrap_or_default())?;
                    format!("Нашёл и открываю: {}", name(0))
                }
                n => format!("Нашлось {n}. Самый свежий — {}. Скажите: открой первый", name(0)),
            };
            *a.files.lock().unwrap() = found;
            said(text)
        }
        "file.pick" => {
            let files = a.files.lock().unwrap();
            let picked = usize::try_from(int(arg)? - 1).ok().and_then(|n| files.get(n));
            let Some(file) = picked else { return fail("Сначала скажите: найди файл — и часть названия") };
            browse(file["path"].as_str().unwrap_or_default())?;
            said(file["name"].as_str().unwrap_or_default().into())
        }
        "file.last_download" => {
            let folder = a.catalog.get(Kind::Folder, "download").map(|f| f.target.clone()).unwrap_or_default();
            let unfinished = |p: &Path| p.extension().is_some_and(|e| e == "part" || e == "crdownload");
            let files = std::fs::read_dir(expand(&folder)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && !unfinished(p));
            let Some(newest) = files.max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok()) else { return fail("В загрузках пусто") };
            browse(&newest.to_string_lossy())?;
            said(info::file_name(&newest))
        }
        "trash.empty" => {
            let minute = Duration::from_secs(60);
            if has("gio") || demo() {
                run_with(&["gio", "trash", "--empty"], None, minute)?;
            } else if has("trash-empty") {
                run_with(&["trash-empty", "-f"], None, minute)?;
            } else {
                return fail("Не нашёл, чем очистить корзину: нужен пакет glib2 или trash-cli");
            }
            Ok(None)
        }

        // --- время
        "timer" => {
            let (seconds, text) = halves(arg);
            let seconds = int(seconds)?;
            a.planner.add("timer", later(seconds), text, "");
            said(format!("Таймер на {}", span(seconds)).replace("минута", "минуту").replace("секунда", "секунду"))
        }
        "reminder" => {
            let (when, text) = halves(arg);
            let at = when.parse().ok().map(later).or_else(|| parse_iso(when)).ok_or_else(|| Fail("Не понял время".into()))?;
            a.planner.add("reminder", at, if text.is_empty() { "Напоминание" } else { text }, "");
            said(format!("Напомню {}: {text}", human_time(at)))
        }
        "alarm" => {
            let at = parse_iso(arg).ok_or_else(|| Fail("Не понял время".into()))?;
            a.planner.add("alarm", at, "Будильник", "");
            said(format!("Будильник {}", human_time(at)))
        }
        "schedule.command" => {
            let (seconds, phrase) = halves(arg);
            a.planner.add("command", later(int(seconds)?), phrase, "");
            Ok(None)
        }
        "focus" => {
            let minutes = or(arg, 25).clamp(1, 600);
            let quiet = power::do_not_disturb(true).is_ok();
            if quiet {
                a.planner.add("command", later(minutes * 60 - 1), "выключи режим не беспокоить", "");
            }
            a.planner.add("timer", later(minutes * 60), "пора сделать перерыв", "");
            said(format!("Работаем {}{}", span(minutes * 60).replace("минута", "минуту"), if quiet { ". Уведомления выключил" } else { "" }))
        }
        "planner.list" => {
            let items = a.planner.upcoming();
            let line = |i: &serde_json::Value| {
                let text = i["text"].as_str().filter(|t| !t.is_empty()).unwrap_or("таймер");
                format!("{} — {text}", i["at"].as_str().and_then(parse_iso).map(human_time).unwrap_or_default())
            };
            said(if items.is_empty() { "Ничего не запланировано".into() } else { items.iter().take(5).map(line).collect::<Vec<_>>().join("; ") })
        }
        "planner.clear" => said(match a.planner.clear(arg) {
            0 => "Отменять нечего".into(),
            n => format!("Отменено: {n}"),
        }),
        "stopwatch" => {
            let mut watch = a.stopwatch.lock().unwrap();
            said(match watch.take() {
                None => {
                    *watch = Some(Instant::now());
                    "Секундомер запущен".into()
                }
                Some(since) => format!("Прошло {}", span(since.elapsed().as_secs() as i64)),
            })
        }
        "note.add" => {
            a.planner.add_note(arg);
            said("Записал".into())
        }
        "note.list" => {
            let notes: Vec<String> = a.planner.notes().iter().take(3).filter_map(|n| n["text"].as_str().map(String::from)).collect();
            said(if notes.is_empty() { "Заметок нет".into() } else { format!("Последние заметки: {}", notes.join("; ")) })
        }

        // --- сообщения и документы
        "telegram" => {
            // Открывает чат с готовым черновиком. Отправляет только сам пользователь — голосом «отправь» или Enter
            let (name, text) = halves(arg);
            let Some((name, who)) = a.contact(name) else { return fail(format!("Нет контакта «{name}». Добавьте его в настройках: имя и ник в Telegram")) };
            let digits: String = who.chars().filter(char::is_ascii_digit).collect();
            let target = if who.starts_with('+') { format!("phone={digits}") } else { format!("domain={}", url_encode(who.trim_start_matches('@'))) };
            browse(&format!("tg://resolve?{target}&text={}", url_encode(text)))?;
            said(format!("Черновик для {name} готов. Скажите «отправь»"))
        }
        "doc.text" | "doc.table" => {
            let text = name == "doc.text";
            let path = if text { docs::make_text(&a.ai, arg)? } else { docs::make_table(&a.ai, arg)? };
            browse(&path.to_string_lossy())?;
            said(format!("{}: {}", if text { "Документ готов" } else { "Таблица готова" }, info::file_name(&path)))
        }

        // --- умный дом
        "home.on" => a.home.turn(arg, true).map(Some),
        "home.off" => a.home.turn(arg, false).map(Some),
        "home.set" => {
            let (device, value) = halves(arg);
            a.home.set(device, int(value)?).map(Some)
        }
        "home.state" => a.home.state(arg).map(Some),
        "webhook" => {
            if demo() {
                return done(spawn(&["POST".into(), arg.into()]));
            }
            match Request::post(arg, &serde_json::Value::Null).idle(8).send() {
                Ok(reply) if reply.ok() => Ok(None),
                Ok(reply) => fail(format!("Адрес ответил ошибкой {}", reply.status)),
                Err(e) => fail(format!("Адрес не ответил: {e}")),
            }
        }

        // --- разговор и прочее
        "say" => said(arg.into()),
        "wait" => {
            let Ok(seconds) = arg.replace(',', ".").parse::<f64>() else { return fail("Пауза задаётся в секундах") };
            if !demo() {
                a.cancelled.wait(Duration::from_secs_f64(seconds.clamp(0.0, 600.0)));
            }
            Ok(None)
        }
        "command" => done(cx.run_phrase(arg)),
        "ai.ask" => a.ai.complete(arg, 800, false).map(Some),
        "ai.text" => {
            let text = if demo() { a.clips.nth(a, 1)? } else { clipboard::read()? };
            if text.trim().is_empty() {
                return fail("Сначала скопируйте текст, с которым нужно поработать");
            }
            let text: String = text.chars().take(20_000).collect();
            let ask = format!("{arg}. Верни только готовый текст, без пояснений и кавычек вокруг. Текст:\n\n{text}");
            let answer = a.ai.complete(&ask, 3000, true)?;
            clipboard::write(&answer, false)?;
            said(answer)
        }
        "memory.add" => {
            let mut facts = a.settings.list("ai.memory");
            if !facts.iter().any(|f| f == arg) {
                facts.push(cut(arg, 300, ""));
            }
            a.update_settings(json!({"ai": {"memory": facts}}));
            said("Запомнил".into())
        }
        "memory.list" => {
            let facts = a.settings.list("ai.memory");
            said(if facts.is_empty() { "Пока ничего. Скажите: запомни обо мне, что…".into() } else { format!("Вот что я помню: {}", facts.join("; ")) })
        }
        "memory.clear" => {
            a.update_settings(json!({"ai": {"memory": []}}));
            said("Всё забыл".into())
        }
        "coin" => said(choice(&["Орёл", "Решка"]).into()),
        "dice" => {
            let (low, high) = halves(arg);
            let (low, high) = (or(low, 1), or(high, 6));
            let (low, high) = (low.min(high), low.max(high));
            said((low + random((high - low) as u64 + 1) as i64).to_string())
        }
        "listen" => done(a.listen()),
        "listen.stop" => {
            a.update_settings(json!({"voice": {"enabled": false}}));
            said("Хорошо, больше не слушаю. Включить можно в окне программы".into())
        }
        "cancel" => {
            a.stop_everything();
            Ok(None)
        }
        "help" => said(
            "Открываю программы, сайты и игры, управляю звуком, музыкой и окнами, ставлю таймеры и напоминания, \
             говорю погоду и курсы, ищу файлы. Полный список — в разделе «Команды»"
                .into(),
        ),
        _ => {
            if demo() {
                demo_note(format!("нет действия {name}"));
            }
            fail(format!("Нет действия «{name}»"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_action_does_something() {
        let code = include_str!("actions.rs");
        for action in ACTIONS {
            let known = ["search.", "obs.", "window."].iter().any(|p| action.name.starts_with(p));
            assert!(known || code.matches(&format!("\"{}\"", action.name)).count() > 1, "{}", action.name);
        }
    }

    #[test]
    fn arguments() {
        assert_eq!([first_int("-15 секунд"), first_int("30%"), first_int("нет")], [Some(-15), Some(30), None]);
        assert_eq!(halves("Петя | привет | как дела"), ("Петя", "привет | как дела"));
        assert!((0..50).all(|_| random(3) < 3));
    }
}
