//! Окна и рабочие столы: X11, KDE, Hyprland, Sway, i3, niri, а в остальных — горячие клавиши.

use serde_json::{Value as Json, json};

use super::x11::Display;
use super::{keys, kwin};
use crate::dbus;
use crate::sys::{Res, demo, demo_note, desktop, fail, has, quiet, run, wayland, x11};

type Table = &'static [(&'static str, &'static str)];

fn look(table: Table, name: &str) -> Option<&'static str> {
    table.iter().find(|(key, _)| *key == name).map(|(_, value)| *value)
}

const KWIN: Table = &[
    ("close", "Window Close"),
    ("minimize", "Window Minimize"),
    ("maximize", "Window Maximize"),
    ("fullscreen", "Window Fullscreen"),
    ("show_desktop", "Show Desktop"),
    ("left", "Window Quick Tile Left"),
    ("right", "Window Quick Tile Right"),
    ("next_window", "Walk Through Windows"),
    ("overview", "Overview"),
    ("desktop_next", "Switch to Next Desktop"),
    ("desktop_prev", "Switch to Previous Desktop"),
    ("to_next_desktop", "Window to Next Desktop"),
    ("on_top", "Window Above Other Windows"),
];

pub fn kwin_shortcut(name: &str) -> Res<()> {
    let place = ("org.kde.kglobalaccel", "/component/kwin", "org.kde.kglobalaccel.Component");
    dbus::call(place, "invokeShortcut", &[name.into()]).map(drop)
}

/// Ищет окно по названию программы и активирует или закрывает его.
fn kwin_find(query: &str, close: bool) -> Res<()> {
    let act = if close {
        "w.closeWindow();"
    } else {
        r#"w.minimized = false; if ("activeWindow" in workspace) workspace.activeWindow = w; else workspace.activeClient = w; break;"#
    };
    let code = format!(
        r#"
const q = {};
const list = workspace.windowList ? workspace.windowList() : workspace.clientList();
for (const w of list) {{
  if (!w.normalWindow) continue;
  const id = (w.resourceClass + " " + w.resourceName + " " + (w.desktopFileName || "")).toLowerCase();
  if (id.includes(q)) {{ {act} }}
}}"#,
        json!(query)
    );
    let name = format!("jarvis-{}", chrono::Local::now().timestamp_millis());
    kwin::load_script(&name, &code)?;
    kwin::unload_script(&name)
}

/// Действие → команда на Lua и она же в прежнем виде. С версии 0.57 Hyprland понимает только Lua.
pub const HYPR: &[(&str, &str, &[&str])] = &[
    ("close", "hl.dsp.window.close({})", &["killactive"]),
    ("fullscreen", r#"hl.dsp.window.fullscreen({ mode = "fullscreen" })"#, &["fullscreen", "0"]),
    ("maximize", r#"hl.dsp.window.fullscreen({ mode = "maximized" })"#, &["fullscreen", "1"]),
    ("minimize", r#"hl.dsp.window.move({ workspace = "special:minimized", follow = false })"#, &["movetoworkspacesilent", "special:minimized"]),
    ("next_window", "hl.dsp.window.cycle_next({})", &["cyclenext"]),
    ("desktop_next", r#"hl.dsp.focus({ workspace = "e+1" })"#, &["workspace", "e+1"]),
    ("desktop_prev", r#"hl.dsp.focus({ workspace = "e-1" })"#, &["workspace", "e-1"]),
    ("left", r#"hl.dsp.window.move({ direction = "left" })"#, &["movewindow", "l"]),
    ("right", r#"hl.dsp.window.move({ direction = "right" })"#, &["movewindow", "r"]),
    ("on_top", "hl.dsp.window.pin({})", &["pin"]),
    ("float", "hl.dsp.window.float({})", &["togglefloating"]),
    ("to_next_desktop", r#"hl.dsp.window.move({ workspace = "r+1" })"#, &["movetoworkspace", "r+1"]),
    ("desktop", r#"hl.dsp.focus({ workspace = "%s" })"#, &["workspace", "%s"]),
    ("close_window", r#"hl.dsp.window.close({ window = "address:%s" })"#, &["closewindow", "address:%s"]),
    ("focus_window", r#"hl.dsp.focus({ window = "address:%s" })"#, &["focuswindow", "address:%s"]),
    ("exit", "hl.dsp.exit()", &["exit"]),
];

pub fn hypr(name: &str, arg: &str) -> Res<()> {
    let Some((_, lua, old)) = HYPR.iter().find(|(key, ..)| *key == name) else { return fail("Hyprland так не умеет") };
    let mut reply = quiet(&["hyprctl", "dispatch", &lua.replace("%s", arg)]);
    if reply.to_lowercase().contains("invalid dispatcher") {
        // Настройки ещё в старом формате
        let old: Vec<String> = old.iter().map(|p| p.replace("%s", arg)).collect();
        reply = quiet(&[&["hyprctl", "dispatch"], old.iter().map(String::as_str).collect::<Vec<_>>().as_slice()].concat());
    }
    if reply.trim().starts_with("ok") || demo() {
        return Ok(());
    }
    fail(format!("Hyprland не выполнил команду: {}", reply.trim().lines().next().unwrap_or("нет ответа")))
}

const SWAY: Table = &[
    ("close", "kill"),
    ("fullscreen", "fullscreen toggle"),
    ("minimize", "move scratchpad"),
    ("next_window", "focus next"),
    ("desktop_next", "workspace next"),
    ("desktop_prev", "workspace prev"),
    ("left", "move left"),
    ("right", "move right"),
    ("on_top", "sticky toggle"),
    ("float", "floating toggle"),
    ("maximize", "fullscreen toggle"),
];

const NIRI: Table = &[
    ("close", "close-window"),
    ("fullscreen", "fullscreen-window"),
    ("maximize", "maximize-column"),
    ("desktop_next", "focus-workspace-down"),
    ("desktop_prev", "focus-workspace-up"),
    ("left", "move-column-left"),
    ("right", "move-column-right"),
    ("next_window", "focus-column-right"),
    ("overview", "toggle-overview"),
    ("to_next_desktop", "move-window-to-workspace-down"),
];

/// Стандартные сочетания GNOME, Cinnamon, COSMIC и большинства остальных.
const HOTKEYS: Table = &[
    ("close", "alt+f4"),
    ("minimize", "super+h"),
    ("maximize", "super+up"),
    ("fullscreen", "f11"),
    ("show_desktop", "super+d"),
    ("left", "super+left"),
    ("right", "super+right"),
    ("next_window", "alt+tab"),
    ("overview", "super"),
    ("desktop_next", "super+pagedown"),
    ("desktop_prev", "super+pageup"),
    ("to_next_desktop", "super+shift+pagedown"),
];

/// Действие с активным окном или рабочим столом.
pub fn act(name: &str, arg: i64) -> Res<()> {
    if demo() {
        demo_note(if arg == 0 { format!("окно: {name}") } else { format!("окно: {name} {arg}") });
        return Ok(());
    }
    let de = desktop();
    let number = arg.to_string();
    if de == "hyprland" && has("hyprctl") && HYPR.iter().any(|(key, ..)| *key == name) {
        return hypr(name, &number);
    }
    if matches!(de, "sway" | "i3") {
        let line = if name == "desktop" { Some(format!("workspace number {arg}")) } else { look(SWAY, name).map(String::from) };
        if let Some(line) = line {
            return run(&[if de == "sway" { "swaymsg" } else { "i3-msg" }, &line]).map(drop);
        }
    }
    if de == "niri" {
        if name == "desktop" {
            return run(&["niri", "msg", "action", "focus-workspace", &number]).map(drop);
        }
        if let Some(action) = look(NIRI, name) {
            return run(&["niri", "msg", "action", action]).map(drop);
        }
    }
    if de == "kde" {
        if name == "desktop" {
            return kwin_shortcut(&format!("Switch to Desktop {arg}"));
        }
        if let Some(shortcut) = look(KWIN, name) {
            return kwin_shortcut(shortcut);
        }
    }
    if x11() && Display::open()?.act(name, arg)? {
        return Ok(());
    }
    if name == "desktop" {
        return keys::press(&if (1..=9).contains(&arg) { format!("super+{arg}") } else { "super".into() }, 1);
    }
    match look(HOTKEYS, name) {
        Some(combo) => keys::press(combo, 1),
        None => fail("В этом окружении так управлять окнами нельзя"),
    }
}

/// Активирует или закрывает окно программы. `false` — окружение не даёт доступа к чужим окнам или окна нет.
pub fn by_app(query: &str, close: bool) -> Res<bool> {
    if demo() {
        demo_note(format!("окно «{query}»: {}", if close { "close" } else { "focus" }));
        return Ok(true);
    }
    let q = query.to_lowercase();
    match desktop() {
        "hyprland" => {
            let clients: Vec<Json> = serde_json::from_str(&run(&["hyprctl", "-j", "clients"])?).unwrap_or_default();
            let word = |c: &Json, key: &str| c[key].as_str().unwrap_or_default().to_lowercase();
            let hits: Vec<&Json> = clients.iter().filter(|c| word(c, "class").contains(&q) || word(c, "initialClass").contains(&q)).collect();
            for c in hits.iter().take(if close { usize::MAX } else { 1 }) {
                hypr(if close { "close_window" } else { "focus_window" }, c["address"].as_str().unwrap_or_default())?;
            }
            Ok(!hits.is_empty())
        }
        de @ ("sway" | "i3") => {
            let (tool, attrs): (_, &[&str]) = if de == "sway" { ("swaymsg", &["app_id", "class"]) } else { ("i3-msg", &["class"]) };
            let verb = if close { "kill" } else { "focus" };
            let done = attrs.iter().filter(|attr| run(&[tool, &format!(r#"[{attr}="(?i){}"] {verb}"#, regex::escape(&q))]).is_ok()).count();
            Ok(done > 0)
        }
        "kde" => kwin_find(&q, close).map(|()| true),
        _ if x11() => {
            let display = Display::open()?;
            let hits: Vec<u32> = display.windows().into_iter().filter(|(_, name)| name.contains(&q)).map(|(w, _)| w).collect();
            for window in hits.iter().take(if close { usize::MAX } else { 1 }) {
                if close { display.close(*window)? } else { display.focus(*window)? }
            }
            Ok(!hits.is_empty())
        }
        _ => Ok(false),
    }
}

/// Для проверки системы: как управляются окна.
pub fn support() -> (bool, String) {
    let de = desktop();
    if matches!(de, "hyprland" | "sway" | "i3" | "niri" | "kde") {
        return (true, format!("напрямую через {de}"));
    }
    if x11() {
        return (true, "через X11".into());
    }
    if wayland() && !keys::method().is_empty() {
        return (true, "горячими клавишами (окружение не даёт программам управлять чужими окнами)".into());
    }
    (false, "нужен доступ к виртуальной клавиатуре".into())
}
