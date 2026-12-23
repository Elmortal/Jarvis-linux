//! Связь с KDE Plasma: скрипты внутри KWin и сообщения от него по D-Bus.

use std::time::Duration;

use serde_json::json;

use crate::dbus::{self, Arg, Kind, Listener, Place};
use crate::sys::{Fail, Res, demo, demo_note};

const PATH: &str = "/jarvis";
const IFACE: &str = "org.jarvis.Linux";
const SCRIPTING: Place = ("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting");

/// Запускает скрипт внутри KWin. Он работает, пока его не выгрузят.
pub fn load_script(name: &str, code: &str) -> Res<()> {
    if demo() {
        demo_note(format!("скрипт KWin {name}"));
        return Ok(());
    }
    unload_script(name)?;
    let file = std::env::temp_dir().join(format!("{name}-{}.js", std::process::id()));
    std::fs::write(&file, code).map_err(|e| Fail(e.to_string()))?;
    let done = start(&file.to_string_lossy(), name);
    std::thread::sleep(Duration::from_millis(200)); // KWin читает файл в фоне уже после ответа
    let _ = std::fs::remove_file(&file);
    done
}

fn start(file: &str, name: &str) -> Res<()> {
    let id = dbus::call(SCRIPTING, "loadScript", &[file.into(), name.into()])?.first().map_or(0, Arg::int);
    // Plasma 6 и Plasma 5
    let run = |path: String| dbus::call((SCRIPTING.0, &path, "org.kde.kwin.Script"), "run", &[]).map(drop);
    run(format!("/Scripting/Script{id}")).or_else(|_| run(format!("/{id}")))
}

pub fn unload_script(name: &str) -> Res<()> {
    dbus::call(SCRIPTING, "unloadScript", &[name.into()]).map(drop)
}

/// Своё соединение с шиной: сюда шлют сообщения скрипты KWin, сюда приходят сигналы.
/// `handle(имя, аргументы)` вызывается в потоке соединения.
pub fn listen(signals: &[String], mut handle: impl FnMut(&str, &[Arg]) + Send + 'static) -> Res<Listener> {
    Listener::start(
        signals,
        Box::new(move |msg| {
            if msg.kind == Kind::Call && msg.iface != IFACE {
                return None;
            }
            handle(&msg.member, &msg.body);
            Some(Vec::new())
        }),
    )
}

/// Вызов слушателя с этим адресом из скрипта KWin.
pub fn js(address: &str, method: &str, args: &[&str]) -> String {
    let fixed = [address, PATH, IFACE, method].map(|s| json!(s).to_string());
    format!("callDBus({});", fixed.iter().map(String::as_str).chain(args.iter().copied()).collect::<Vec<_>>().join(", "))
}
