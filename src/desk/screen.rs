//! Снимки экрана: через программу окружения, а если её нет — через портал рабочего стола.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::dbus::{Arg, Bus, Conn, Kind};
use crate::sys::{Fail, Res, demo, demo_note, desktop, expand, fail, finish, has, home, install_hint, run_with, url_decode, x11};

const MINUTE: Duration = Duration::from_secs(60);

pub fn pictures_dir() -> PathBuf {
    if has("xdg-user-dir")
        && let Ok(done) = finish(&["xdg-user-dir", "PICTURES"], None, Duration::from_secs(3))
    {
        let path = PathBuf::from(done.out.trim());
        if path.is_absolute() && path != home() {
            return path;
        }
    }
    home().join("Pictures")
}

/// Папка для снимков из настроек или обычная.
pub fn folder(setting: &str) -> PathBuf {
    if setting.is_empty() { pictures_dir().join("Screenshots") } else { expand(setting) }
}

/// org.freedesktop.portal.Screenshot есть в GNOME, KDE, wlroots, COSMIC и внутри Flatpak.
fn portal(interactive: bool) -> Res<PathBuf> {
    let mut conn = Conn::open(Bus::Session)?;
    let token = format!("jarvis{}", chrono::Local::now().timestamp_millis());
    let sender = conn.name[1..].replace('.', "_");
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    conn.listen(&format!("type='signal',interface='org.freedesktop.portal.Request',member='Response',path='{path}'"))?;
    let place = ("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Screenshot");
    let options = Arg::dict([("handle_token", token.as_str().into()), ("interactive", interactive.into())]);
    conn.call(place, "Screenshot", &["".into(), options], Duration::from_secs(5))?;
    let until = Instant::now() + MINUTE;
    while let Some(msg) = conn.receive(until.saturating_duration_since(Instant::now()))? {
        if msg.kind == Kind::Signal && msg.member == "Response" {
            let uri = msg.body.get(1).and_then(|r| r.at("uri")).map(|u| u.str().to_string()).filter(|_| msg.body[0].int() == 0);
            let Some(uri) = uri else { return fail("Снимок отменён") };
            return Ok(url_decode(uri.strip_prefix("file://").unwrap_or(&uri)).into());
        }
    }
    fail("Окружение не ответило на запрос снимка")
}

pub fn screenshot(setting: &str, area: bool) -> Res<PathBuf> {
    let base = folder(setting);
    let path = base.join(format!("{}.png", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")));
    let name = path.to_string_lossy().into_owned();
    if demo() {
        demo_note(format!("снимок {}→ {name}", if area { "области " } else { "" }));
        return Ok(path);
    }
    std::fs::create_dir_all(&base).map_err(|e| Fail(format!("Не открылась папка {}: {e}", base.display())))?;
    let shoot = |argv: &[&str]| run_with(argv, None, MINUTE).map(drop);
    let picked = |tool: &str, flag: &str| if area { shoot(&[tool, flag, &name]) } else { shoot(&[tool, &name]) };
    let de = desktop();
    if de == "kde" && has("spectacle") {
        shoot(&["spectacle", "-b", "-n", if area { "-r" } else { "-f" }, "-o", &name])?;
    } else if has("grim") && matches!(de, "hyprland" | "sway" | "niri" | "river" | "wayfire") {
        if area {
            let region = run_with(&["slurp"], None, MINUTE)?;
            shoot(&["grim", "-g", region.trim(), &name])?;
        } else {
            shoot(&["grim", &name])?;
        }
    } else if x11() && has("maim") {
        picked("maim", "-s")?;
    } else if x11() && has("scrot") {
        picked("scrot", "-s")?;
    } else if de == "xfce" && has("xfce4-screenshooter") {
        shoot(&["xfce4-screenshooter", if area { "-r" } else { "-f" }, "-s", &name])?;
    } else {
        let got = portal(area).map_err(|e| {
            Fail(format!("Не получилось сделать снимок: {}. Поможет: {}", e.0, install_hint(if x11() { "scrot" } else { "grim" })))
        })?;
        if got.parent() == Some(&base) || !got.exists() {
            return saved(&got);
        }
        if std::fs::rename(&got, &path).is_err() {
            std::fs::copy(&got, &path).map_err(|e| Fail(format!("Снимок не сохранился: {e}")))?;
        }
    }
    saved(&path)
}

/// Некоторые программы сохраняют файл уже после выхода.
fn saved(path: &Path) -> Res<PathBuf> {
    for _ in 0..20 {
        if path.exists() {
            return Ok(path.into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    fail("Снимок не сохранился")
}
