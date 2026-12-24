//! Проверка: что из возможностей работает на этом компьютере и как починить остальное.

use serde_json::{Value as Json, json};

use crate::config::Settings;
use crate::desk::{keys, record, sound, windows};
use crate::sys::{demo, desktop, distro, has, install_hint, package, package_manager, wayland, x11};
use crate::{dbus, models, net, speech, window};

fn check(title: &str, ok: bool, detail: impl Into<String>, fix: impl Into<String>) -> Json {
    let detail: String = detail.into();
    json!({"title": title, "ok": ok, "detail": detail, "fix": if ok { String::new() } else { fix.into() }, "need": true})
}

/// Без этого программа работает, просто чего-то не умеет.
fn extra(title: &str, ok: bool, detail: impl Into<String>, fix: impl Into<String>) -> Json {
    let mut out = check(title, ok, detail, fix);
    out["need"] = false.into();
    out
}

fn first(tools: &[&'static str]) -> Option<&'static str> {
    tools.iter().copied().find(|t| has(t))
}

pub fn session() -> String {
    let place = match desktop() {
        "gnome" => "GNOME",
        "kde" => "KDE Plasma",
        "hyprland" => "Hyprland",
        "sway" => "Sway",
        "xfce" => "Xfce",
        "cinnamon" => "Cinnamon",
        "mate" => "MATE",
        "lxqt" => "LXQt",
        "cosmic" => "COSMIC",
        "budgie" => "Budgie",
        "deepin" => "Deepin",
        "qtile" => "Qtile",
        "" => "окружение не определено",
        other => other,
    };
    format!("{place}, {}", if wayland() { "Wayland" } else if x11() { "X11" } else { "без графического сеанса" })
}

pub fn report(settings: &Settings) -> Vec<Json> {
    let mut out = Vec::new();
    let mut models_fix = "jarvis models install".to_string();
    out.push(match speech::version() {
        Ok(version) => check("Движок речи", true, format!("sherpa-onnx {version}"), ""),
        Err(e) => check("Движок речи", false, e.0, models_fix.clone()),
    });
    for (key, title) in [("stt", "Модель распознавания"), ("tts", "Голос")] {
        let chosen = settings.text(&format!("voice.{key}"));
        let ready = models::installed(&chosen) && (key == "tts" || models::installed("silero-vad"));
        let name = models::get(&chosen).map_or(chosen.as_str(), |m| m.title);
        models_fix = format!("jarvis models install {chosen}");
        out.push(check(title, ready, if ready { name.into() } else { format!("{name}: не скачано") }, models_fix.clone()));
    }
    let tool = first(&["parec", "pw-record", "arecord"]);
    out.push(check("Запись с микрофона", tool.is_some(), tool.unwrap_or("нет программы для записи"), install_hint("parec")));
    let tool = first(&["paplay", "pw-play", "aplay"]);
    out.push(check("Вывод звука", tool.is_some(), tool.unwrap_or("нет программы для вывода"), install_hint("paplay")));
    out.push(match sound::volume(sound::Side::Out) {
        Ok((level, _)) => check("Громкость", true, format!("сейчас {level}%"), ""),
        Err(e) => check("Громкость", false, e.0, install_hint("wpctl")),
    });
    let method = keys::method();
    let how = match method {
        "kwin" => "через KWin",
        "uinput" => "через /dev/uinput",
        "xtest" => "через XTEST",
        _ => "нет доступа к /dev/uinput",
    };
    out.push(check("Нажатие клавиш и печать", !method.is_empty(), how, "jarvis setup-keys"));
    let (ok, detail) = windows::support();
    out.push(check("Управление окнами", ok, detail, "jarvis setup-keys"));
    if (wayland() || x11()) && !demo() {
        let (ok, detail) = window::support();
        out.push(extra("Своё окно", ok, detail, window::install_hint()));
    }
    let (ok, detail, fix) = record::support();
    out.push(extra("Запись макросов", ok, detail, fix));
    let own = desktop() == "kde" || x11();
    let detail = if own { "назначаются в самой программе" } else { "только через настройки окружения" };
    out.push(extra("Горячие клавиши", own, detail, "Назначьте команду из раздела «Клавиши» в настройках клавиш окружения"));
    let clip: &[&'static str] = if wayland() { &["wl-copy"] } else { &["xclip", "xsel"] };
    let tool = first(clip).or_else(|| dbus::available("org.kde.klipper").then_some("Klipper"));
    out.push(extra("Буфер обмена", tool.is_some(), tool.unwrap_or("нет программы"), install_hint(clip[0])));
    let open = has("xdg-open");
    out.push(check("Открытие ссылок", open, if open { "xdg-open" } else { "нет xdg-open" }, install_hint("xdg-open")));
    let secure = net::tls_ready();
    out.push(check("Защищённая связь", secure.is_ok(), secure.err().unwrap_or("OpenSSL".into()), "Поставьте пакет openssl из вашего дистрибутива"));
    let tool = first(&["nmcli", "rfkill"]);
    out.push(extra("Wi-Fi", tool.is_some(), tool.unwrap_or("не найден NetworkManager"), install_hint("nmcli")));
    out
}

/// Чего не хватает в системе: имена пакетов для установщика.
pub fn packages(voice: bool, own_window: bool) -> Vec<&'static str> {
    let screen: &[&'static str] = if wayland() { &["wl-copy"] } else if x11() { &["xclip", "xsel"] } else { &[] };
    let sound: [&[&'static str]; 2] = if voice { [&["parec", "pw-record", "arecord"], &["paplay", "pw-play", "aplay"]] } else { [&[], &[]] };
    let tools = [&["xdg-open"], screen, sound[0], sound[1]].into_iter().filter(|any| !any.is_empty() && first(any).is_none());
    let mut out: Vec<_> = tools.map(|any| package(any[0], package_manager())).collect();
    if net::tls_ready().is_err() {
        out.push("openssl");
    }
    if own_window && !window::support().0 {
        out.push(window::package());
    }
    out.retain(|name| !name.is_empty());
    out.dedup();
    out
}

pub fn text(settings: &Settings) -> String {
    let name = distro("PRETTY_NAME");
    let version = env!("CARGO_PKG_VERSION");
    let mut out = format!("Jarvis {version} · {} · {} · {}\n\n", if name.is_empty() { "Linux" } else { &name }, session(), std::env::consts::ARCH);
    for c in report(settings) {
        let mark = if c["ok"] == true { '✓' } else if c["need"] == true { '✗' } else { '–' };
        out += &format!(" {mark} {}: {}\n", c["title"].as_str().unwrap_or_default(), c["detail"].as_str().unwrap_or_default());
        if let Some(fix) = c["fix"].as_str().filter(|f| !f.is_empty()) {
            out += &format!("     починить: {fix}\n");
        }
    }
    out
}
