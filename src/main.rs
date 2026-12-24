//! Команда jarvis.

use std::net::Ipv4Addr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use jarvis::desk::{keys, sound};
use jarvis::engine::Assistant;
use jarvis::net::{Problem, Request};
use jarvis::nlu::{Phrase, Value};
use jarvis::server::Server;
use jarvis::speech::Speaker;
use jarvis::sys::{self, Fail, Flag, Res, env, fail, wayland, x11};
use jarvis::tray::Tray;
use jarvis::voice::{Voice, wav};
use jarvis::window::{self, Window};
use jarvis::{autostart, config, demo, doctor, log, models, net};
use serde_json::{Value as Json, json};

const HELP: &str = "\
Jarvis — голосовой ассистент для Linux

  jarvis                     открыть окно (и запустить ассистента, если он не работает)
  jarvis start --hidden      запустить в фоне, без окна
  jarvis do открой ютуб      выполнить команду
  jarvis say Чай готов       произнести текст: удобно в своих скриптах; --file звук.wav — в файл
  jarvis listen              послушать одну фразу без имени — удобно повесить на клавишу
  jarvis press super+alt+z   выполнить действие, назначенное сочетанию в разделе «Клавиши»
  jarvis stop                остановить речь и выполняющиеся действия
  jarvis quit                завершить работу
  jarvis doctor              проверить, что работает на этом компьютере
  jarvis models              список моделей; install <id> и remove <id>
  jarvis setup-keys          разрешить нажимать клавиши и печатать (нужен пароль администратора)
  jarvis autostart on|off    запускать вместе с сеансом
  jarvis parse <фраза>       показать, как понята фраза, ничего не выполняя
  jarvis demo                посмотреть интерфейс, ничего не запуская на компьютере

Ключи: --hidden, --browser (интерфейс в браузере), --no-voice, --port N, --host АДРЕС (для demo),
       --debug (подробный журнал), --version, --help
";

struct Options {
    words: Vec<String>,
    hidden: bool,
    browser: bool,
    no_voice: bool,
    port: Option<u16>,
    host: Ipv4Addr,
}

fn options() -> Res<Options> {
    let mut out = Options { words: Vec::new(), hidden: false, browser: false, no_voice: false, port: None, host: Ipv4Addr::LOCALHOST };
    let mut args = std::env::args().skip(1).peekable();
    while let Some(arg) = args.next() {
        // После «do» и «parse» идёт фраза: в ней может быть что угодно
        if matches!(out.words.first().map(String::as_str), Some("do" | "say" | "parse" | "window")) {
            out.words.push(arg);
            continue;
        }
        let (name, inline) = arg.split_once('=').map_or((arg.as_str(), None), |(n, v)| (n, Some(v.to_string())));
        let mut value = || inline.clone().or_else(|| args.next()).ok_or_else(|| Fail(format!("После {name} нужно значение")));
        match name {
            "--hidden" => out.hidden = true,
            "--browser" => out.browser = true,
            "--no-voice" => out.no_voice = true,
            "--debug" | "-v" | "--verbose" => log::DEBUG.store(true, Ordering::Relaxed),
            "--port" => out.port = Some(value()?.parse().map_err(|_| Fail("Порт — число от 1 до 65535".into()))?),
            "--host" => out.host = value()?.parse().map_err(|_| Fail("Адрес вида 0.0.0.0".into()))?,
            "--help" | "-h" => out.words = vec!["help".into()],
            "--version" | "-V" => out.words = vec!["version".into()],
            _ if name.starts_with('-') => return fail(format!("Нет такого ключа: {name}. Все ключи: jarvis --help")),
            _ => out.words.push(arg),
        }
    }
    Ok(out)
}

fn main() -> ExitCode {
    if env("JARVIS_LOG").is_some_and(|l| l == "debug") {
        log::DEBUG.store(true, Ordering::Relaxed);
    }
    match options().and_then(|o| run(&o)) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("{}", e.0);
            ExitCode::FAILURE
        }
    }
}

fn run(o: &Options) -> Res<u8> {
    let words: Vec<&str> = o.words.iter().map(String::as_str).collect();
    if matches!(words.first(), Some(&("help" | "doctor" | "models" | "parse"))) {
        // SAFETY: обычная обработка SIGPIPE, чтобы `jarvis models | head` завершался молча
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    }
    match words.as_slice() {
        [] | ["start"] => start(o),
        ["help"] => {
            print!("{HELP}");
            Ok(0)
        }
        ["version"] => {
            println!("jarvis {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        ["demo"] => show_demo(o),
        ["do", phrase @ ..] if !phrase.is_empty() => perform(&phrase.join(" ")),
        ["say", phrase @ ..] if !phrase.is_empty() => speak(phrase),
        ["parse", phrase @ ..] if !phrase.is_empty() => explain(&phrase.join(" ")),
        [name @ ("listen" | "stop" | "quit")] => call(&format!("/api/{name}"), Some(json!({})), 10).map(|_| 0),
        ["press", key] => call("/api/hotkeys/press", Some(json!({"key": key})), 10).map(|_| 0),
        ["doctor"] => {
            print!("{}", doctor::text(&settings()));
            Ok(0)
        }
        ["models"] | ["models", "list"] => {
            for m in models::status() {
                let mark = if m["installed"] == true { '✓' } else { ' ' };
                let text = |key: &str| m[key].as_str().unwrap_or_default().to_string();
                println!(" {mark} {:15} {:6.0} МБ  {}: {}", text("id"), m["bytes"].as_f64().unwrap_or(0.0) / 1e6, text("title"), text("note"));
            }
            Ok(0)
        }
        ["models", "remove", ids @ ..] => {
            ids.iter().for_each(|id| models::remove(id));
            Ok(0)
        }
        ["models", "install", ids @ ..] => install(ids),
        // Для установщика: чего не хватает в системе и можно ли нажимать клавиши
        ["packages", without @ ..] => {
            println!("{}", doctor::packages(!without.contains(&"voice"), !without.contains(&"window")).join(" "));
            Ok(0)
        }
        ["can-type"] => Ok(keys::method().is_empty().into()),
        ["setup-keys"] => {
            println!("{}", autostart::setup_keys()?);
            Ok(0)
        }
        ["autostart", state @ ("on" | "off")] => {
            let on = *state == "on";
            autostart::set(on)?;
            let Json::Object(patch) = json!({"general": {"autostart": on}}) else { unreachable!("это словарь") };
            settings().update(patch).map_err(|e| Fail(format!("Настройки не сохранились: {e}")))?;
            println!("{}", if on { "Автозапуск включён" } else { "Автозапуск выключен" });
            let hint = autostart::manual_hint();
            if on && !hint.is_empty() {
                println!("Ваше окружение не читает общий автозапуск. Добавьте строку в {hint}");
            }
            Ok(0)
        }
        ["window", kind, rest @ ..] => std::process::exit(window::run(kind, rest.contains(&"--check"))),
        _ => {
            eprint!("{HELP}");
            Ok(2)
        }
    }
}

fn settings() -> config::Settings {
    config::Settings::load(config::config_dir().join("settings.json"))
}

// --- связь с работающим ассистентом -----------------------------------------

const NOT_RUNNING: &str = "Jarvis не запущен. Запустите его из меню программ или командой jarvis";

fn run_file() -> std::path::PathBuf {
    config::cache_dir().join("run.json")
}

fn call(path: &str, body: Option<Json>, seconds: u64) -> Res<Json> {
    let absent = || Fail(NOT_RUNNING.into());
    let port = config::read_json(&run_file()).and_then(|r| r["port"].as_u64()).ok_or_else(absent)?;
    let url = format!("http://127.0.0.1:{port}{path}");
    let token = config::server_token(&config::config_dir()).map_err(|e| Fail(e.to_string()))?;
    let request = body.map_or_else(|| Request::get(&url), |b| Request::post(&url, &b));
    let reply = request.header("Authorization", &format!("Bearer {token}")).idle(seconds).send();
    let mut reply = reply.map_err(|e| if matches!(e, Problem::Timeout) { Fail("Jarvis не отвечает".into()) } else { absent() })?;
    let data = reply.json().map_err(|_| absent())?;
    if reply.ok() { Ok(data) } else { fail(data["error"].as_str().unwrap_or(NOT_RUNNING)) }
}

fn running() -> bool {
    call("/api/boot", None, 3).is_ok_and(|boot| boot["version"].is_string())
}

// --- запуск -----------------------------------------------------------------

/// Завершение по Ctrl+C, SIGTERM или из меню.
fn on_signals(quit: &Arc<Flag>) {
    static PIPE: AtomicI32 = AtomicI32::new(-1);
    extern "C" fn wake(_: libc::c_int) {
        // SAFETY: в обработчике сигнала можно только write
        unsafe { libc::write(PIPE.load(Ordering::Relaxed), b"!".as_ptr().cast(), 1) };
    }
    let mut ends = [0; 2];
    // SAFETY: ends — место для двух номеров; обработчик остаётся до конца процесса и не переходит к дочерним
    unsafe {
        if libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) != 0 {
            return;
        }
        PIPE.store(ends[1], Ordering::Relaxed);
        let handler = wake as extern "C" fn(libc::c_int);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(signal, handler as libc::sighandler_t);
        }
    }
    let quit = quit.clone();
    sys::thread("signals", move || {
        let mut byte = 0u8;
        // SAFETY: читаем один байт в свою переменную
        while unsafe { libc::read(ends[0], std::ptr::from_mut(&mut byte).cast(), 1) } != 1 {}
        quit.set();
    });
}

fn start(o: &Options) -> Res<u8> {
    if running() {
        if !o.hidden {
            call("/api/show", Some(json!({})), 10)?;
        }
        return Ok(0);
    }
    let begun = Instant::now();
    let quit = Arc::new(Flag::default());
    on_signals(&quit);
    let a = Assistant::new(config::config_dir(), config::data_dir());
    net::set_proxy(&a.settings.text("general.proxy"));
    if !o.no_voice {
        match Voice::new(&a) {
            Ok(voice) => drop(a.voice.set(voice)),
            Err(e) => eprintln!("Голос недоступен: {}", e.0),
        }
    }
    let server = Server::new(&a, None, false)?;
    let wanted = o.port.unwrap_or(a.settings.number("remote.port") as u16).max(1);
    server.start(wanted)?;
    if server.port() != wanted {
        eprintln!("Порт {wanted} занят, работаю на {}", server.port());
    }
    let _ = config::write_json(&run_file(), &json!({"port": server.port(), "pid": std::process::id()}), true);
    let stop = quit.clone();
    let _ = server.on_quit.set(Box::new(move || stop.set()));

    let window = Arc::new(Window::default());
    let (opened, link, browser) = (window.clone(), server.clone(), o.browser);
    let _ = a.on_show.set(Box::new(move || {
        let link = link.clone();
        if !browser {
            opened.show(move || link.url());
        } else if !link.watched() {
            window::open_browser(&link.url());
        }
    }));
    a.start();
    if let Some(voice) = a.voice.get() {
        voice.start();
    }
    let stop = quit.clone();
    let tray = if wayland() || x11() { Tray::start(&a, move || stop.set()).inspect_err(|e| eprintln!("Без значка в панели: {}", e.0)).ok() } else { None };
    if !o.hidden {
        a.show();
    }
    println!("Jarvis работает: http://127.0.0.1:{}/ (готов за {} мс). Завершить: Ctrl+C или jarvis quit", server.port(), begun.elapsed().as_millis());
    while !quit.wait(Duration::from_secs(3600)) {}

    window.close();
    if let Some(tray) = tray {
        tray.close();
    }
    let _ = std::fs::remove_file(run_file());
    server.close();
    a.close();
    Ok(0)
}

/// Показ интерфейса: отдельные настройки, выдуманные программы, ничего не запускается.
fn show_demo(o: &Options) -> Res<u8> {
    let quit = Arc::new(Flag::default());
    on_signals(&quit);
    sys::set_demo(true);
    let folder = std::env::temp_dir().join(format!("jarvis-demo-{}", std::process::id()));
    let a = Assistant::new(folder.join("config"), folder.join("data"));
    demo::fill(&a);
    let server = Server::new(&a, Some(o.host), true)?;
    server.start(o.port.unwrap_or(8765))?;
    a.start();
    println!("Показ: http://{}:{}/  Команды ничего не запускают.", o.host, server.port());
    while !quit.wait(Duration::from_secs(3600)) {}
    server.close();
    a.close();
    let _ = std::fs::remove_dir_all(folder);
    Ok(0)
}

fn perform(phrase: &str) -> Res<u8> {
    match call("/api/command", Some(json!({"text": phrase, "wait": true})), 900) {
        Ok(got) => {
            if let Some(answer) = got["answer"].as_str().filter(|a| !a.is_empty()) {
                println!("{answer}");
            }
            return Ok((got["error"] == true).into());
        }
        Err(e) if e.0 != NOT_RUNNING => return Err(e),
        Err(_) => {}
    }
    // Ассистент не запущен — выполняем сами, без голоса
    let a = Assistant::new(config::config_dir(), config::data_dir());
    net::set_proxy(&a.settings.text("general.proxy"));
    a.catalog.scan();
    if a.home.ready() {
        let _ = a.home.refresh();
    }
    let (answer, fine) = a.handle(phrase, "text");
    if !answer.is_empty() {
        println!("{answer}");
    }
    Ok((!fine).into())
}

fn install(ids: &[&str]) -> Res<u8> {
    use std::io::{IsTerminal, Write};
    let s = settings();
    let (stt, tts) = (s.text("voice.stt"), s.text("voice.tts"));
    net::set_proxy(&s.text("general.proxy"));
    let chosen: Vec<&str> = if ids.is_empty() { vec!["silero-vad", &stt, &tts] } else { ids.to_vec() };
    let live = std::io::stdout().is_terminal();
    for id in std::iter::once(models::ENGINE_ID).chain(chosen) {
        if models::installed(id) {
            println!("{id}: уже есть");
            continue;
        }
        let mut shown = 101;
        models::install(id, |done, total| {
            let percent = done * 100 / total.max(1);
            if percent != shown && (live || percent % 25 == 0) {
                shown = percent;
                print!("{}{id}: {percent}%{}", if live { "\r" } else { "" }, if live { "" } else { "\n" });
                let _ = std::io::stdout().flush();
            }
        })?;
        println!("{}{id}: готово", if live { "\r" } else { "" });
    }
    Ok(0)
}

/// Произносит через работающего ассистента, а если он не запущен или нужен файл — сам.
fn speak(words: &[&str]) -> Res<u8> {
    let s = settings();
    let (mut words, mut voice, mut file) = (words, s.text("voice.tts"), "");
    while let [name @ ("--voice" | "--file"), value, rest @ ..] = words {
        if *name == "--file" { file = value } else { voice = value.to_string() }
        words = rest;
    }
    let text = words.join(" ");
    if text.is_empty() {
        return fail("Что произнести? Например: jarvis say Чай готов");
    }
    if file.is_empty() && voice == s.text("voice.tts") && call("/api/say", Some(json!({"text": text})), 10).is_ok() {
        return Ok(0);
    }
    let (samples, rate) = Speaker::new(&voice)?.render(&text, s.number("voice.speed").clamp(0.3, 3.0) as f32)?;
    let sound = wav(&samples, rate, s.number("voice.volume") as f32);
    let temp = std::env::temp_dir().join(format!("jarvis-say-{}.wav", std::process::id()));
    let path = if file.is_empty() { temp.as_path() } else { Path::new(file) };
    std::fs::write(path, sound).map_err(|e| Fail(format!("Не удалось записать {}: {e}", path.display())))?;
    if !file.is_empty() {
        return Ok(0);
    }
    let path = temp.to_string_lossy();
    let played = sound::play_command(&path).is_some_and(|argv| std::process::Command::new(argv[0]).args(&argv[1..]).status().is_ok_and(|s| s.success()));
    let _ = std::fs::remove_file(&temp);
    if played { Ok(0) } else { fail(format!("Нечем воспроизвести звук. Поставьте программу: {}", sys::install_hint("paplay"))) }
}

/// Как понята фраза: для своих наборов команд и сообщений об ошибках.
fn explain(phrase: &str) -> Res<u8> {
    let a = Assistant::new(config::config_dir(), config::data_dir());
    a.catalog.scan();
    let book = a.book();
    for problem in &book.problems {
        eprintln!("{problem}");
    }
    let begun = Instant::now();
    let found = book.matcher.parse(&Phrase::parse(phrase));
    println!("разобрано за {:.1?}", begun.elapsed());
    if found.is_empty() {
        println!("не понял");
        return Ok(1);
    }
    for m in found {
        let slots: Vec<String> = m.slots.iter().map(|(name, value)| format!("{name} = {}", shown(value))).collect();
        println!("{} — {} {}", m.command.id, m.command.title, slots.join(", "));
    }
    Ok(0)
}

fn shown(value: &Value) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::Duration(seconds) => format!("{seconds} с"),
        Value::Time(at) => at.format("%d.%m.%Y %H:%M").to_string(),
        Value::Text(text) => text.clone(),
        Value::Item(item) => format!("{} ({})", item.title, Path::new(&item.target).display()),
    }
}
