//! Питание, блокировка, сеть, тема, уведомления.

use std::path::PathBuf;
use std::sync::Mutex;

use crate::dbus::{self, Arg, Bus, Conn, Place};
use crate::sys::{Fail, Res, demo, demo_note, desktop, env, fail, has, need, quiet, run, spawn};

const LOGIND: Place = ("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager");
const NOTIFY: Place = ("org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications");

fn launch(argv: &[&str]) -> Res<()> {
    spawn(&argv.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

/// PowerOff, Reboot, Suspend, Hibernate
pub fn power(kind: &str) -> Res<()> {
    let Err(problem) = dbus::call_on(Bus::System, LOGIND, kind, &[true.into()], dbus::WAIT) else { return Ok(()) };
    // Системы без logind (seatd, чистый runit): пробуем обычные команды
    let command = kind.to_lowercase();
    match ["systemctl", "loginctl"].into_iter().find(|t| has(t)) {
        Some(tool) => run(&[tool, &command]).map(drop),
        None => Err(problem),
    }
}

pub fn lock() -> Res<()> {
    if demo() {
        demo_note("заблокировать экран".into());
        return Ok(());
    }
    let running = dbus::names();
    for (service, path) in [
        ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver"),
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
        ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
        ("org.mate.ScreenSaver", "/org/mate/ScreenSaver"),
        ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver"),
    ] {
        let args: &[Arg] = if service.contains("cinnamon") { &["".into()] } else { &[] };
        if running.iter().any(|n| n == service) && dbus::call((service, path, service), "Lock", args).is_ok() {
            return Ok(());
        }
    }
    if let Some(tool) = ["hyprlock", "swaylock", "waylock", "i3lock", "xlock"].into_iter().find(|t| has(t)) {
        return launch(&[tool]);
    }
    if has("loginctl") {
        return run(&["loginctl", "lock-session"]).map(drop);
    }
    fail("Не нашёл, чем заблокировать экран")
}

pub fn logout() -> Res<()> {
    match desktop() {
        "kde" => dbus::call(("org.kde.Shutdown", "/Shutdown", "org.kde.Shutdown"), "logout", &[]).or_else(|_| {
            dbus::call(("org.kde.ksmserver", "/KSMServer", "org.kde.KSMServerInterface"), "logout", &[0.into(), 0.into(), 0.into()])
        })?,
        "gnome" | "budgie" => {
            let place = ("org.gnome.SessionManager", "/org/gnome/SessionManager", "org.gnome.SessionManager");
            dbus::call(place, "Logout", &[1u32.into()])?
        }
        "xfce" => return run(&["xfce4-session-logout", "--logout"]).map(drop),
        "hyprland" => return super::windows::hypr("exit", ""),
        "sway" => return run(&["swaymsg", "exit"]).map(drop),
        "i3" => return run(&["i3-msg", "exit"]).map(drop),
        _ if has("loginctl") => return run(&["loginctl", "terminate-session", &env("XDG_SESSION_ID").unwrap_or_default()]).map(drop),
        _ => return fail("Не знаю, как завершить сеанс в этом окружении"),
    };
    Ok(())
}

// --- яркость ----------------------------------------------------------------

struct Backlight {
    dir: PathBuf,
    max: f64,
}

fn backlight() -> Res<Backlight> {
    let mut found: Vec<PathBuf> = std::fs::read_dir("/sys/class/backlight").into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    let number = |dir: &PathBuf| std::fs::read_to_string(dir.join("max_brightness")).ok()?.trim().parse().ok();
    found
        .into_iter()
        .find_map(|dir| Some(Backlight { max: number(&dir)?, dir }))
        .ok_or_else(|| Fail("У этого экрана нельзя менять яркость программно: обычно это доступно только на ноутбуках".into()))
}

pub fn brightness() -> Res<i64> {
    let dev = backlight()?;
    let now: f64 = std::fs::read_to_string(dev.dir.join("brightness")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0.0);
    Ok((now / dev.max.max(1.0) * 100.0).round() as i64)
}

pub fn set_brightness(value: i64) -> Res<i64> {
    let value = value.clamp(1, 100);
    if demo() {
        demo_note(format!("яркость {value}%"));
        return Ok(value);
    }
    let dev = backlight()?;
    let raw = (dev.max * value as f64 / 100.0).round().max(1.0) as u32;
    let name = dev.dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // logind меняет яркость без прав root и без сторонних программ
    let session = ("org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session");
    if dbus::call_on(Bus::System, session, "SetBrightness", &["backlight".into(), name.as_str().into(), raw.into()], dbus::WAIT).is_err() {
        match need(&["brightnessctl", "light"], "Яркость экрана")? {
            "brightnessctl" => run(&["brightnessctl", "set", &format!("{value}%")])?,
            tool => run(&[tool, "-S", &value.to_string()])?,
        };
    }
    Ok(value)
}

// --- сеть -------------------------------------------------------------------

fn rfkill(on: bool) -> &'static str {
    if on { "unblock" } else { "block" }
}

fn onoff(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

pub fn wifi(on: bool) -> Res<()> {
    if has("nmcli") || demo() {
        run(&["nmcli", "radio", "wifi", onoff(on)])?;
    } else if has("rfkill") {
        run(&["rfkill", rfkill(on), "wifi"])?;
    } else {
        need(&["nmcli"], "Управление Wi-Fi")?;
    }
    Ok(())
}

pub fn bluetooth(on: bool) -> Res<()> {
    if has("rfkill") || demo() {
        run(&["rfkill", rfkill(on), "bluetooth"])?;
        if on && has("bluetoothctl") {
            quiet(&["bluetoothctl", "power", "on"]);
        }
        return Ok(());
    }
    need(&["bluetoothctl"], "Управление Bluetooth")?;
    run(&["bluetoothctl", "power", onoff(on)]).map(drop)
}

pub fn airplane(on: bool) -> Res<()> {
    if has("nmcli") || demo() {
        return run(&["nmcli", "radio", "all", onoff(!on)]).map(drop);
    }
    need(&["rfkill"], "Режим полёта")?;
    run(&["rfkill", rfkill(!on), "all"]).map(drop)
}

// --- внешний вид и уведомления ----------------------------------------------

pub fn theme(dark: bool) -> Res<()> {
    if desktop() == "kde" {
        need(&["plasma-apply-colorscheme"], "Смена темы")?;
        return run(&["plasma-apply-colorscheme", if dark { "BreezeDark" } else { "BreezeLight" }]).map(drop);
    }
    let scheme = if dark { "prefer-dark" } else { "prefer-light" };
    need(&["gsettings"], "Смена темы")?;
    run(&["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", scheme])?;
    if desktop() == "cinnamon" {
        quiet(&["gsettings", "set", "org.x.apps.portal", "color-scheme", scheme]);
    }
    Ok(())
}

pub fn night_light(on: bool) -> Res<()> {
    let de = desktop();
    if demo() {
        demo_note(format!("ночной свет {}", if on { "вкл" } else { "выкл" }));
        return Ok(());
    }
    if de == "kde" {
        return super::windows::kwin_shortcut("Toggle Night Color");
    }
    if matches!(de, "gnome" | "budgie" | "cinnamon") && has("gsettings") {
        let schema =
            if de == "cinnamon" { "org.cinnamon.settings-daemon.plugins.color" } else { "org.gnome.settings-daemon.plugins.color" };
        return run(&["gsettings", "set", schema, "night-light-enabled", if on { "true" } else { "false" }]).map(drop);
    }
    if de == "hyprland" && has("hyprsunset") {
        quiet(&["pkill", "-x", "hyprsunset"]);
        return if on { launch(&["hyprsunset", "-t", "4000"]) } else { Ok(()) };
    }
    let tool = need(&["gammastep", "redshift"], "Ночной свет")?;
    let argv: &[&str] = if on { &[tool, "-P", "-O", "4000"] } else { &[tool, "-x"] };
    run(argv).map(drop)
}

/// Держит запрет уведомлений в Plasma: он снимается, как только закрылось соединение, которое его поставило.
static KDE_SILENCE: Mutex<Option<Conn>> = Mutex::new(None);

pub fn do_not_disturb(on: bool) -> Res<()> {
    if demo() {
        demo_note(format!("не беспокоить {}", if on { "вкл" } else { "выкл" }));
        return Ok(());
    }
    let (yes, no) = if on { ("true", "false") } else { ("false", "true") };
    let server = dbus::call(NOTIFY, "GetServerInformation", &[]).ok().and_then(|b| Some(b.first()?.str().to_lowercase())).unwrap_or_default();
    let is = |name: &str, tool: &str| server.contains(name) && has(tool);
    if is("dunst", "dunstctl") {
        run(&["dunstctl", "set-paused", yes])?;
    } else if is("swaync", "swaync-client") {
        run(&["swaync-client", if on { "--dnd-on" } else { "--dnd-off" }])?;
    } else if is("mako", "makoctl") {
        run(&["makoctl", "mode", if on { "-a" } else { "-r" }, "dnd"])?;
    } else {
        match desktop() {
            "gnome" | "budgie" => run(&["gsettings", "set", "org.gnome.desktop.notifications", "show-banners", no])?,
            "cinnamon" => run(&["gsettings", "set", "org.cinnamon.desktop.notifications", "display-notifications", no])?,
            "xfce" => run(&["xfconf-query", "-c", "xfce4-notifyd", "-p", "/do-not-disturb", "-n", "-t", "bool", "-s", yes])?,
            "kde" => return kde_silence(on),
            _ => return fail("В этом окружении не умею управлять режимом «Не беспокоить»"),
        };
    }
    Ok(())
}

fn kde_silence(on: bool) -> Res<()> {
    let mut held = KDE_SILENCE.lock().unwrap();
    if !on {
        *held = None;
    } else if held.is_none() {
        let mut conn = Conn::open(Bus::Session)?;
        conn.call(NOTIFY, "Inhibit", &["jarvis-linux".into(), "Не беспокоить".into(), Arg::dict([])], dbus::WAIT)?;
        *held = Some(conn);
    }
    Ok(())
}

pub fn notify(title: &str, body: &str, urgent: bool) -> Res<()> {
    let hints = Arg::dict([("urgency", Arg::Byte(if urgent { 2 } else { 1 })), ("desktop-entry", "jarvis-linux".into())]);
    let args = [
        "Jarvis".into(),
        0u32.into(),
        "jarvis-linux".into(),
        title.into(),
        body.into(),
        Arg::strings([]),
        hints,
        if urgent { 0 } else { -1 }.into(),
    ];
    dbus::call(NOTIFY, "Notify", &args).map(drop)
}
