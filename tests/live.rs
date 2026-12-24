//! Ассистент целиком: команды, сценарии, ИИ, сервер. Режим показа — на компьютере ничего не запускается.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use jarvis::engine::Assistant;
use jarvis::net::Request;
use jarvis::server::Server;
use jarvis::sys::{set_demo, take_demo_log};
use jarvis::{config, demo, ws};
use serde_json::{Value as Json, json};

/// Журнал показа один на процесс, поэтому тесты идут по очереди.
struct World {
    a: Arc<Assistant>,
    dir: PathBuf,
    server: Option<Arc<Server>>,
    _turn: MutexGuard<'static, ()>,
}

impl World {
    fn new() -> World {
        static TURN: Mutex<()> = Mutex::new(());
        static HOME: OnceLock<PathBuf> = OnceLock::new();
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        HOME.get_or_init(|| {
            let home = std::env::temp_dir().join(format!("jarvis-live-{}", std::process::id()));
            std::fs::create_dir_all(&home).unwrap();
            // SAFETY: другие тесты ждут очереди и переменные ещё не читают
            unsafe {
                std::env::set_var("HOME", &home);
                std::env::set_var("XDG_DATA_DIRS", home.join("none"));
                for name in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME"] {
                    std::env::remove_var(name);
                }
            }
            home
        });
        set_demo(true);
        let dir = std::env::temp_dir().join(format!("jarvis-live-{}-{}", std::process::id(), config::new_secret().unwrap()));
        let a = Assistant::new(dir.join("config"), dir.join("data"));
        demo::fill(&a);
        a.update_settings(json!({"contacts": [{"name": "Петя", "telegram": "petya"}, {"name": "Мама", "telegram": "+79001234567"}]}));
        take_demo_log();
        World { a, dir, server: None, _turn: turn }
    }

    fn say(&self, text: &str) -> String {
        self.a.handle(text, "text").0
    }

    fn web(&mut self) -> &Arc<Server> {
        self.server.get_or_insert_with(|| {
            let server = Server::new(&self.a, None, false).unwrap();
            server.start(18_765).unwrap();
            server
        })
    }

    fn token(&self) -> String {
        config::server_token(&self.dir.join("config")).unwrap()
    }

    fn ask(&mut self, method: &'static str, path: &str, token: &str, body: Option<Json>) -> (u16, Json) {
        let port = self.web().port();
        let mut request = Request::get(&format!("http://127.0.0.1:{port}{path}")).header("Authorization", &format!("Bearer {token}"));
        if let Some(body) = body {
            request.body = body.to_string().into_bytes();
            request = request.header("Content-Type", "application/json");
        }
        request.method = method;
        let mut reply = request.send().map_err(|_| "нет ответа").unwrap();
        let text = reply.text().map_err(|_| "ответ оборвался").unwrap();
        (reply.status, serde_json::from_str(&text).unwrap_or(Json::String(text)))
    }

    fn own(&mut self, method: &'static str, path: &str, body: Option<Json>) -> (u16, Json) {
        let token = self.token();
        self.ask(method, path, &token, body)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        if let Some(server) = &self.server {
            server.close();
        }
        self.a.close();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn soon(check: impl Fn() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

// --- команды

#[test]
fn chain_runs_in_order() {
    let w = World::new();
    w.say("открой ютуб и сделай громкость 30");
    let did = take_demo_log();
    assert!(did.len() == 2 && did[0].contains("youtube.com") && did[1].contains("30"), "{did:?}");
}

#[test]
fn unknown_program_is_named() {
    let w = World::new();
    for text in ["открой гимп и блендер", "открой блендер и сделай громкость 30", "сделай громкость 30 и запусти блендер"] {
        assert!(w.say(text).contains("«блендер»"), "{text}: {}", w.say(text));
    }
    assert!(!w.say("абракадабра").contains('«'));
    assert!(w.say("почему трава зелёная").contains("«Подключения»"));
}

#[test]
fn power_needs_yes() {
    let w = World::new();
    assert!(w.say("выключи компьютер").contains("Выключить"));
    w.say("нет");
    assert!(take_demo_log().is_empty());
    w.say("выключи компьютер");
    w.say("который час"); // другая команда снимает вопрос
    w.say("да");
    assert!(take_demo_log().is_empty());
    w.say("выключи компьютер и открой ютуб");
    w.say("да");
    let did = take_demo_log();
    assert!(did.len() == 2 && did[0].contains("PowerOff") && did[1].contains("youtube"), "{did:?}");
}

#[test]
fn own_commands() {
    let w = World::new();
    w.a.save_scenarios(vec![
        json!({"id": "log", "title": "Журнал", "phrases": ["запиши в журнал {text}"], "steps": [{"do": "note.add", "arg": "{text}"}, {"do": "open", "arg": "YouTube"}], "reply": "Записал", "enabled": true}),
        json!({"id": "x", "title": "Круг", "phrases": ["круг"], "steps": [{"do": "command", "arg": "круг"}], "reply": "", "enabled": true}),
        json!({"title": "Эхо", "id": "e", "phrases": ["эхо {text}"], "steps": [{"do": "shell", "arg": "echo \"{text}\" >> log"}]}),
        json!({"title": "Без шагов", "steps": ["open"]}),
        json!("мусор"),
    ]);
    assert_eq!(w.say("запиши в журнал купил хлеб"), "Записал");
    assert!(take_demo_log().last().unwrap().contains("youtube"));
    assert_eq!(w.a.planner.notes().iter().filter(|n| n["text"] == "купил хлеб").count(), 1);
    assert!(w.say("круг").contains("по кругу"));
    // Сказанное попадает в свою команду оболочки одним словом
    w.say("эхо привет; rm -rf ~ $(reboot)");
    let did = take_demo_log();
    assert!(did.last().unwrap().contains("echo 'привет; rm -rf ~ $(reboot)' >> log"), "{did:?}");
    w.say("найди в интернете кот; rm -rf ~ $(reboot) `reboot`");
    let did = take_demo_log();
    assert!(did.len() == 1 && did[0].starts_with("xdg-open https://") && did[0].matches(' ').count() == 1, "{did:?}");
}

#[test]
fn disabled_command_and_extra_phrase() {
    let w = World::new();
    w.a.update_settings(json!({"disabled_commands": ["info.time"], "extra_phrases": {"screenshot": ["щёлкни экран"]}}));
    assert!(!w.say("который час").to_lowercase().contains("сейчас"));
    assert!(w.a.handle("щёлкни экран", "text").1);
    assert_eq!(w.a.handle("ну и что ты думаешь об этом фильме", "follow").0, "");
}

// --- макросы, клавиши, буфер

#[test]
fn macro_is_recorded_by_voice() {
    let w = World::new();
    w.say("запиши макрос копировать всё");
    assert!(soon(|| w.a.macros.status()["state"] == "recording"));
    assert!(w.say("останови запись").contains("записан")); // без имени: OBS тут ни при чём
    assert!(w.a.macros.public().as_array().unwrap().iter().any(|m| m["title"] == "Копировать всё"));
    assert!(w.say("стоп запись").contains("не идёт"));
}

#[test]
fn hotkeys_are_checked_and_pressed() {
    let w = World::new();
    w.a.hotkeys.save(&json!([{"keys": [{"key": "f8", "do": "clipboard.copy", "arg": "привет"}, {"key": "Shift + CTRL + t", "do": "listen"}]}])).unwrap();
    assert_eq!(w.a.hotkeys.public()["profiles"][0]["keys"][1]["key"], "ctrl+shift+t");
    w.a.hotkeys.press(&w.a, "F8").unwrap();
    let did = Mutex::new(Vec::new());
    assert!(soon(|| {
        did.lock().unwrap().extend(take_demo_log());
        !did.lock().unwrap().is_empty()
    }));
    assert_eq!(*did.lock().unwrap(), ["скопировать «привет»"]);
    assert!(w.a.hotkeys.press(&w.a, "f5").is_err());
    for bad in [json!({"keys": [{"key": "ctrl+shift", "do": "listen"}]}), json!({"keys": [{"key": "f5", "do": "нет"}]}), json!({"keys": [{"key": "f5", "do": "listen"}, {"key": "F5", "do": "listen"}]})] {
        assert!(w.a.hotkeys.save(&json!([bad])).is_err());
    }
}

#[test]
fn clipboard_history() {
    let w = World::new();
    let texts = || -> Vec<String> { w.a.clips.public()["items"].as_array().unwrap().iter().map(|i| i["text"].as_str().unwrap().to_string()).collect() };
    let pinned = texts().len(); // из показа: одна закреплена, три обычных
    assert_eq!(pinned, 4);
    for text in ["первое", "второе", "  "] {
        w.a.clips.add(&w.a, text);
    }
    take_demo_log();
    w.say("вставь предыдущее");
    assert_eq!(take_demo_log(), ["скопировать «первое»", "клавиши ctrl+v"]);
    let file = w.dir.join("data/clipboard.json");
    assert!(!std::fs::read_to_string(&file).unwrap().contains("второе"), "без спроса на диск ничего не пишем");
    w.a.update_settings(json!({"clipboard": {"keep": true}}));
    assert!(std::fs::read_to_string(&file).unwrap().contains("второе"));
    w.a.update_settings(json!({"clipboard": {"keep": false}}));
    assert!(!std::fs::read_to_string(&file).unwrap().contains("второе"));
    assert!(w.say("очисти историю буфера").contains("закреплённое осталось"));
    assert_eq!(texts().len(), 1);
}

// --- ИИ

/// Сервер с тем же протоколом, что у Ollama и остальных. Возвращает адрес и список того, что у него спросили.
fn model(answer: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let mut tcp = tcp.unwrap();
            let mut data = Vec::new();
            let mut chunk = [0; 4096];
            loop {
                let n = tcp.read(&mut chunk).unwrap_or(0);
                data.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&data);
                let size = text.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").map(|s| s.parse::<usize>().unwrap())).unwrap_or(0);
                if n == 0 || text.find("\r\n\r\n").is_some_and(|at| data.len() >= at + 4 + size) {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&data).into_owned();
            let body = if request.starts_with("GET") {
                json!({"data": [{"id": "nomic-embed-text"}, {"id": "qwen3"}]}).to_string()
            } else {
                let letters: Vec<char> = format!("<think>думаю</think>{answer}").chars().collect();
                let parts = letters.chunks(7).map(|c| json!({"choices": [{"delta": {"content": c.iter().collect::<String>()}}]}));
                parts.map(|p| format!("data: {p}\n\n")).chain(["data: [DONE]\n\n".to_string()]).collect()
            };
            log.lock().unwrap().push(request);
            let _ = tcp.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    (url, seen)
}

#[test]
fn ai_answers_and_runs_commands() {
    let w = World::new();
    let (url, seen) = model("Конечно, сэр. [[громкость 20]] Уже делаю. [[открой ютуб]]");
    w.a.update_settings(json!({"ai": {"enabled": true, "provider": "ollama", "base_url": url, "memory": ["меня зовут Тимур"]}}));
    let parts = Arc::new(Mutex::new(String::new()));
    let into = parts.clone();
    w.a.listen_events(move |kind, data| {
        if kind == "stream" {
            into.lock().unwrap().push_str(data["text"].as_str().unwrap_or_default());
        }
    });
    let answer = w.say("сделай что-нибудь приятное для меня");
    assert!(answer.contains("Конечно") && !answer.contains('[') && !answer.contains("думаю") && !parts.lock().unwrap().contains('['), "{answer}");
    let did = take_demo_log();
    assert!(did.iter().any(|d| d.contains("20")) && did.iter().any(|d| d.contains("youtube")), "{did:?}");
    let asked = seen.lock().unwrap().last().unwrap().clone();
    assert!(asked.contains("qwen3") && asked.contains("меня зовут Тимур"));

    w.a.update_settings(json!({"ai": {"allow_commands": false}}));
    w.say("сделай ещё что-нибудь приятное для меня");
    assert!(take_demo_log().is_empty());
}

#[test]
fn ai_power_command_still_asks() {
    let w = World::new();
    let (url, _) = model("Хорошо, выключаю всё. [[выключи компьютер]]");
    w.a.update_settings(json!({"ai": {"enabled": true, "provider": "ollama", "base_url": url}}));
    w.say("я устал и пойду спать");
    assert!(take_demo_log().is_empty());
    assert!(w.a.log.lock().unwrap().back().unwrap()["text"].as_str().unwrap().contains("да или нет"));
    w.a.update_settings(json!({"ai": {"base_url": "http://127.0.0.1:9/v1"}}));
    assert!(w.say("расскажи про космос подробно").contains("ollama serve"));
}

#[test]
fn copied_text_goes_to_ai() {
    let w = World::new();
    let (url, seen) = model("Коротко: встреча в пятницу.");
    w.a.update_settings(json!({"ai": {"enabled": true, "provider": "ollama", "base_url": url}}));
    assert!(w.say("перескажи скопированное").contains("пятницу"));
    assert!(seen.lock().unwrap().iter().any(|s| s.contains("Перескажи этот текст") && s.contains("договор")));
    assert!(take_demo_log().iter().any(|d| d.contains("встреча в пятницу")));
}

#[test]
fn memory_and_focus() {
    let w = World::new();
    w.say("запомни обо мне что я вегетарианец");
    assert!(w.say("что ты знаешь обо мне").contains("вегетарианец"));
    w.say("забудь всё обо мне");
    assert!(!w.say("что ты помнишь обо мне").contains("вегетарианец"));
    assert!(w.say("включи режим фокуса на 50 минут").contains("50 минут"));
    assert_eq!(w.a.planner.upcoming().iter().filter(|i| i["kind"] == "timer").count(), 1);
}

#[test]
fn smart_home() {
    let w = World::new();
    assert!(soon(|| w.a.home.names().len() > 5));
    take_demo_log();
    w.say("включи настольную лампу");
    assert_eq!(w.say("закрой шторы и свет в гостиной на 40"), "Шторы: закрываю Свет в гостиной: 40%");
    let did = take_demo_log();
    assert!(did.len() == 3 && did[0].contains("light.lamp") && did[1].contains("cover.curtain") && did[2].contains("40"), "{did:?}");
    assert!(w.say("какая температура в спальне").contains("21,5"));
    // Части названия хватает, если такое устройство одно
    w.say("сделай лампу на 30 процентов и выключи свет");
    let did = take_demo_log();
    assert!(did.len() == 2 && did[0].contains("light.lamp") && did[1].contains("light.hall"), "{did:?}");
    assert!(!w.say("включи батарею на кухне").contains("Готово"));
}

#[test]
fn own_key_is_checked_and_hidden() {
    let mut w = World::new();
    let (url, seen) = model("да");
    let (status, got) = w.own("POST", "/api/ai/key", Some(json!({"provider": "custom", "key": "my-very-secret", "url": url})));
    assert_eq!(status, 200, "{got}");
    assert_eq!((got["provider"].as_str(), got["model"].as_str()), (Some("custom"), Some("qwen3")));
    assert!(seen.lock().unwrap().iter().any(|s| s.contains("Bearer my-very-secret")));
    assert!(w.a.settings.flag("ai.enabled") && !got.to_string().contains("very-secret"));
    assert_eq!(w.own("DELETE", "/api/ai/key/custom", None).0, 200);
    assert_eq!(w.a.settings.text("ai.keys.custom"), "");
    let (status, got) = w.own("POST", "/api/ai/key", Some(json!({"provider": "custom", "key": "x", "url": "http://127.0.0.1:9/v1"})));
    assert!(status == 409 && !got["error"].as_str().unwrap().is_empty());
}

// --- сервер

#[test]
fn every_page_request_answers() {
    let mut w = World::new();
    for path in ["/", "/remote", "/static/app.js", "/static/icons.svg", "/api/boot", "/api/commands", "/api/scenarios", "/api/planner", "/api/catalog", "/api/models",
        "/api/devices", "/api/info", "/api/weather", "/api/rates", "/api/doctor", "/api/shots", "/api/export", "/api/remote", "/api/remote/state", "/api/macros",
        "/api/hotkeys", "/api/clips", "/api/outputs", "/api/home"]
    {
        let (status, body) = w.own("GET", path, None);
        assert_eq!(status, 200, "{path}: {body}");
    }
    assert_eq!(w.own("GET", "/api/нет", None).0, 404);
    assert_eq!(w.own("GET", "/static/../../Cargo.toml", None).0, 404);
}

#[test]
fn stranger_gets_nothing() {
    let mut w = World::new();
    assert_eq!(w.ask("GET", "/api/boot", "wrong", None).0, 403);
    let port = w.web().port();
    let url = format!("http://127.0.0.1:{port}/api/command");
    let request = Request::post(&url, &json!({"text": "открой ютуб"})).header("Authorization", &format!("Bearer {}", w.token())).header("Origin", "https://evil.example");
    assert_eq!(request.send().map_err(drop).unwrap().status, 403);
    assert!(take_demo_log().is_empty());
}

/// Запрос как есть: так видно перенаправления и cookie.
fn raw(port: u16, request: &str) -> String {
    let mut tcp = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = tcp.read_to_string(&mut out);
    out
}

#[test]
fn link_works_once() {
    let mut w = World::new();
    let link = w.web().url();
    let port = w.web().port();
    let path = link.split_once(&format!(":{port}")).unwrap().1.to_string();
    assert!(!link.contains(&w.token()));
    let open = |port| raw(port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    let first = open(port);
    let cookie = first.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap().to_string();
    assert!(first.starts_with("HTTP/1.1 302") && first.contains("HttpOnly") && first.contains("SameSite=Strict"));
    let page = |cookie: &str| raw(port, &format!("GET /api/boot HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"));
    assert!(page(&cookie).starts_with("HTTP/1.1 200"));
    let second = open(port);
    let cookie = second.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap().to_string();
    assert!(page(&cookie).starts_with("HTTP/1.1 403"));
}

#[test]
fn terminal_gets_the_answer_and_the_error() {
    let mut w = World::new();
    let ask = |w: &mut World, text: &str| w.own("POST", "/api/command", Some(json!({"text": text, "wait": true}))).1;
    assert_eq!(ask(&mut w, "сколько будет 7 умножить на 8"), json!({"answer": "56", "error": false}));
    assert_eq!(ask(&mut w, "абракадабра кракозябра")["error"], true);
}

#[test]
fn phone_can_command_but_not_configure() {
    let mut w = World::new();
    assert_eq!(w.own("PATCH", "/api/settings", Some(json!({"remote": {"enabled": true}}))).0, 200);
    std::thread::sleep(Duration::from_millis(1800)); // сервер переходит на другой адрес
    let phone = w.a.settings.text("remote.token");
    assert!(phone.len() > 20);
    assert_eq!(w.ask("POST", "/api/command", &phone, Some(json!({"text": "открой ютуб"}))).0, 200);
    for (method, path) in [("GET", "/api/boot"), ("PATCH", "/api/settings"), ("GET", "/api/export"), ("POST", "/api/quit"), ("PUT", "/api/scenarios"), ("GET", "/api/shots"), ("GET", "/api/clips"), ("POST", "/api/ai/key")] {
        assert!(matches!(w.ask(method, path, &phone, Some(json!({}))).0, 403 | 405), "{path}");
    }
    assert_eq!(w.own("POST", "/api/remote/reset", None).0, 200);
    assert_eq!(w.ask("GET", "/api/remote/state", &phone, None).0, 403);
}

#[test]
fn secrets_never_leave() {
    let mut w = World::new();
    w.own("PATCH", "/api/settings", Some(json!({"ai": {"keys": {"openai": "sk-very-secret"}}, "obs": {"password": "obs-very-secret"}, "home": {"token": "ha-very-secret"}})));
    assert_eq!(w.a.settings.text("ai.keys.openai"), "sk-very-secret");
    for path in ["/api/boot", "/api/export", "/api/home"] {
        assert!(!w.own("GET", path, None).1.to_string().contains("very-secret"), "{path}");
    }
}

#[test]
fn export_and_import() {
    let mut w = World::new();
    w.a.planner.add_note("проверка");
    let copy = w.own("GET", "/api/export", None).1;
    let before = w.a.scenarios().len();
    w.a.save_scenarios(Vec::new());
    assert_eq!(w.own("POST", "/api/import", Some(copy)).0, 200);
    assert_eq!(w.a.scenarios().len(), before);
    assert_eq!(w.own("POST", "/api/import", Some(json!({"app": "other"}))).0, 409);
}

#[test]
fn wrong_data_is_rejected() {
    let mut w = World::new();
    assert_eq!(w.own("PATCH", "/api/settings", Some(json!({"voice": {"speed": "быстро"}}))).0, 400);
    assert_eq!(w.own("PATCH", "/api/settings", Some(json!({"nope": 1}))).0, 400);
    assert_eq!(w.own("PATCH", "/api/settings", Some(json!({"voice": {"speed": 1}}))).0, 200);
    let before = w.a.scenarios();
    let (status, _) = w.own("PUT", "/api/scenarios", Some(json!({"items": [{"title": "x", "phrases": ["x"], "steps": [{"do": "нет такого"}]}]})));
    assert!(matches!(status, 400 | 409) && w.a.scenarios() == before, "{status}");
}

#[test]
fn events_reach_the_page() {
    let mut w = World::new();
    let port = w.web().port();
    let mut tcp = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    let head = format!("GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nCookie: jarvis={}\r\n\r\n", w.token());
    tcp.write_all(head.as_bytes()).unwrap();
    let mut answer = Vec::new();
    while !answer.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        tcp.read_exact(&mut byte).unwrap();
        answer.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&answer).contains("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
    assert!(soon(|| w.server.as_ref().unwrap().watched()));
    let mut reader = ws::Reader::new(tcp, Vec::new(), true);
    w.say("который час");
    let first: Json = serde_json::from_str(&reader.message().unwrap().unwrap()).unwrap();
    assert!(first["event"].is_string(), "{first}");
}
