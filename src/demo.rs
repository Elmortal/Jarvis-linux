//! Наполнение для «jarvis demo»: выдуманные программы и данные, команды ничего не запускают.

use std::sync::Arc;

use chrono::{Duration, NaiveTime};
use serde_json::{Value as Json, json};

use crate::desk::keys;
use crate::engine::Assistant;
use crate::planner::now;

/// id, название
pub const APPS: &[(&str, &str)] = &[
    ("firefox", "Firefox"), ("org.telegram.desktop", "Telegram"), ("discord", "Discord"), ("steam", "Steam"), ("spotify", "Spotify"),
    ("code", "Visual Studio Code"), ("com.obsproject.Studio", "OBS Studio"), ("org.gnome.Nautilus", "Файлы"),
    ("org.gnome.Calculator", "Калькулятор"), ("libreoffice-writer", "LibreOffice Writer"), ("gimp", "GIMP"), ("vlc", "VLC"),
    ("org.kde.konsole", "Konsole"), ("org.gnome.Settings", "Настройки"),
];
pub const GAMES: &[(&str, &str)] =
    &[("570", "Dota 2"), ("730", "Counter-Strike 2"), ("105600", "Terraria"), ("292030", "The Witcher 3: Wild Hunt"), ("413150", "Stardew Valley")];
pub const FOLDERS: &[(&str, &str, &[&str])] = &[
    ("download", "Загрузки", &["загрузки", "загрузок"]),
    ("documents", "Документы", &["документы"]),
    ("pictures", "Изображения", &["картинки", "фото"]),
];

fn typed(combo: &str) -> Vec<Json> {
    let codes = keys::parse(combo).expect("сочетания в этом файле верные");
    codes.iter().map(|c| json!([120, "down", c])).chain(codes.iter().rev().map(|c| json!([60, "up", c]))).collect()
}

/// Настройки, макросы, клавиши, история буфера, планы.
pub fn fill(a: &Arc<Assistant>) {
    a.catalog.scan();
    a.update_settings(json!({"general": {"city": "Москва"}, "contacts": [{"name": "Петя", "telegram": "petya"}], "setup_done": true, "home": {"url": "http://homeassistant.local:8123"}}));
    let click = || vec![json!([400, "down", 0x110]), json!([70, "up", 0x110])];
    let buy = [typed("b"), vec![json!([300, "move", 1240, 610])], click(), vec![json!([250, "move", 1240, 660])], click(), typed("esc")].concat();
    let farm = json!([[0, "down", 17], [900, "up", 17], [100, "down", 0x110], [2600, "up", 0x110]]);
    let _ = a.macros.merge(a, &[
        json!({"id": "buy", "title": "Закупка", "screen": [0, 0, 1920, 1080], "steps": buy}),
        json!({"id": "farm", "title": "Рубить дерево", "repeat": 0, "gap": 0.5, "steps": farm}),
    ]);
    let _ = a.hotkeys.save(&json!([
        {"id": "all", "title": "Везде", "keys": [{"key": "super+z", "do": "listen"}, {"key": "super+alt+z", "do": "macro.record"}, {"key": "super+alt+x", "do": "sound.output"}]},
        {"id": "cs", "title": "Counter-Strike 2", "match": ["steam_app_730"], "keys": [{"key": "f6", "do": "macro.play", "arg": "buy"}, {"key": "f7", "do": "command", "arg": "громкость 30"}]},
        {"id": "terraria", "title": "Terraria", "match": ["steam_app_105600"], "keys": [{"key": "f6", "do": "macro.play", "arg": "farm"}]},
    ]));
    a.clips.add(a, "ул. Садовая, 14, подъезд 2, домофон 45");
    let _ = a.clips.pin(a, a.clips.public()["items"][0]["id"].as_str().unwrap_or_default(), true);
    for text in ["https://wiki.archlinux.org/title/KDE", "sudo pacman -Syu", "Встреча переносится на пятницу, 17:00. Захвати, пожалуйста, договор."] {
        a.clips.add(a, text);
    }
    a.reload();
    a.planner.add("reminder", now() + Duration::hours(3), "Забрать посылку", "");
    let morning = (now().date() + Duration::days(1)).and_time(NaiveTime::from_hms_opt(8, 0, 0).unwrap());
    a.planner.add("command", morning, "доброе утро", "weekdays");
    a.planner.add_note("Купить кабель для монитора: DisplayPort, 2 метра");
}
