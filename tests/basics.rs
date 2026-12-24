//! Настройки, ярлыки программ, запуск чужих команд.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use jarvis::catalog::{Kind, Spoken, parse_desktop};
use jarvis::config::{Settings, new_secret, read_json, server_token, write_json};
use jarvis::sys::{desktop_by_names, finish, package, run, split_command};
use serde_json::{Value, json};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let path = std::env::temp_dir().join(format!("jarvis-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Dir(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn patch(value: Value) -> serde_json::Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().unwrap().permissions().mode() & 0o777
}

#[test]
fn settings_are_kept_and_secrets_are_hidden() {
    let dir = Dir::new("settings");
    let path = dir.0.join("deep/settings.json");
    let settings = Settings::load(path.clone());
    assert_eq!(settings.text("assistant.name"), "Джарвис");
    assert_eq!(settings.get("нет.такого"), Value::Null);
    settings.update(patch(json!({"ai": {"keys": {"openai": "sk-1", "groq": ""}}, "app_aliases": {"a": ["б"]}, "remote": {"token": "тайна"}}))).unwrap();
    settings.update(patch(json!({"app_aliases": {"c": ["д"]}, "voice": {"speed": 1.2}, "obs": {"password": "п"}}))).unwrap();

    let again = Settings::load(path.clone());
    assert_eq!(again.get("app_aliases"), json!({"c": ["д"]}), "свои названия заменяются целиком");
    assert_eq!(again.number("voice.speed"), 1.2);
    assert_eq!(again.text("voice.tts"), "piper-dmitri", "остальное в разделе не пропало");
    assert_eq!(again.text("ai.keys.openai"), "sk-1");
    assert_eq!(mode(&path), 0o600);

    let public = again.public();
    assert_eq!(public["ai"]["keys"], json!({"openai": true, "groq": false}));
    assert_eq!(public["obs"]["password"], json!(true));
    assert!(public["remote"].get("token").is_none());
}

#[test]
fn broken_file_is_put_aside() {
    let dir = Dir::new("broken");
    let path = dir.0.join("a.json");
    std::fs::write(&path, "{\"a\": ").unwrap();
    assert_eq!(read_json(&path), None);
    assert!(!path.exists() && dir.0.join("a.json.broken").exists());
    write_json(&path, &json!(["я"]), false).unwrap();
    assert_eq!(read_json(&path), Some(json!(["я"])));
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2, "временных файлов не осталось");
}

#[test]
fn token_is_permanent_and_private() {
    let dir = Dir::new("token");
    let token = server_token(&dir.0).unwrap();
    assert_eq!(token.len(), 43);
    assert_eq!(server_token(&dir.0).unwrap(), token);
    assert_eq!(mode(&dir.0.join("token")), 0o600);
    assert_ne!(new_secret().unwrap(), new_secret().unwrap());
}

#[test]
fn desktop_entry() {
    let dir = Dir::new("entry");
    let file = dir.0.join("org.app.desktop");
    let entry = "# комментарий\n[Desktop Entry]\nType=Application\nName=Files\nName[ru]=Файлы\nExec=env A=1 /usr/bin/my-files --new \"два слова\" %U\n\
                 Categories=System;FileManager;\nIcon=files\n\n[Desktop Action new]\nName=Новое окно\nExec=другое\n";
    std::fs::write(&file, entry).unwrap();
    let spoken = Spoken::from([("app".into(), vec!["приложение".into()]), ("ap".into(), vec!["не то".into()])]);
    let item = parse_desktop(&file, "org.app", &spoken).unwrap();
    assert_eq!((item.kind, item.title.as_str(), item.process.as_str()), (Kind::App, "Файлы", "my-files"));
    assert_eq!(item.target, "env A=1 /usr/bin/my-files --new \"два слова\"");
    assert_eq!(item.names.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(), ["Файлы", "Files", "приложение"]);

    for hidden in ["NoDisplay=true", "Hidden=True", "Type=Link"] {
        std::fs::write(&file, format!("[Desktop Entry]\nName=X\nExec=x\n{hidden}\n")).unwrap();
        assert!(parse_desktop(&file, "x", &spoken).is_none(), "{hidden}");
    }
}

#[test]
fn programs() {
    assert_eq!(run(&["echo", "привет"]).unwrap(), "привет\n");
    assert_eq!(run(&["нет-такой-программы"]).unwrap_err().0, "Не найдена программа нет-такой-программы");
    assert_eq!(run(&["sh", "-c", "echo раз >&2; echo два >&2; exit 3"]).unwrap_err().0, "sh: два");
    // Больше, чем помещается в канал: без отдельных потоков программа и мы ждали бы друг друга
    let long = "я".repeat(300_000);
    assert_eq!(finish(&["cat"], Some(&long), Duration::from_secs(5)).unwrap().out, long);
    let started = Instant::now();
    assert!(finish(&["sleep", "5"], None, Duration::from_millis(100)).is_err());
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn command_line_is_split_like_in_shell() {
    assert_eq!(split_command(r#"a "b c" 'd "e"' f\ g "" "\"x\n""#).unwrap(), ["a", "b c", "d \"e\"", "f g", "", "\"x\\n"]);
    assert_eq!(split_command("a 'b"), None);
}

#[test]
fn environment() {
    assert_eq!(desktop_by_names("KDE:plasma"), "kde");
    assert_eq!(desktop_by_names("ubuntu:GNOME"), "gnome");
    assert_eq!(desktop_by_names("неизвестно"), "");
    assert_eq!(package("wpctl", "pacman"), "wireplumber");
    assert_eq!(package("nmcli", "rpm-ostree"), "NetworkManager");
    assert_eq!(package("что-то", ""), "что-то");
}

/// Интерфейс и программа меняются порознь: опечатка в имени настройки или значка видна только на странице.
#[test]
fn pages_name_real_settings_and_icons() {
    let web = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("web");
    let read = |name: &str| std::fs::read_to_string(web.join(name)).unwrap();
    let mut code = read("remote.html");
    for file in std::fs::read_dir(&web).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "js")) {
        code += &std::fs::read_to_string(file.path()).unwrap();
    }
    let found = |rule: &str, text: &str| -> Vec<String> { regex::Regex::new(rule).unwrap().captures_iter(text).map(|c| c[1].to_string()).collect() };

    let dir = Dir::new("pages");
    let settings = Settings::load(dir.0.join("settings.json"));
    let used = found(r#"\b(?:sw|txt|sel|range|choice|put|val)\("([a-z_]+\.[a-z_.]+)""#, &code);
    assert!(used.len() > 15, "{used:?}");
    let unknown: Vec<_> = used.iter().filter(|name| settings.get(name).is_null()).collect();
    assert!(unknown.is_empty(), "{unknown:?}");

    let have = found(r#"id="([a-z0-9-]+)""#, &read("icons.svg"));
    let used = [found(r#"\b(?:icon|iconBtn)\("([a-z0-9-]+)""#, &code), found(r#"icons\.svg#([a-z0-9-]+)"#, &code), found(r#"\bicon: "([a-z0-9-]+)""#, &code)].concat();
    let unknown: Vec<_> = used.iter().filter(|name| !have.contains(name)).collect();
    assert!(used.len() > 30 && unknown.is_empty(), "{} {unknown:?}", used.len());
}
