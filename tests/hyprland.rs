//! Строки, которые программа даёт Hyprland, проверяет он сам. Для запуска видеокарта не нужна.
//!
//!     XDG_CURRENT_DESKTOP=Hyprland cargo test --test hyprland -- --ignored

use std::process::Command;

use jarvis::autostart;
use jarvis::desk::windows::HYPR;

/// Подходит ли Hyprland такая настройка; иначе — что он ответил.
fn accepted(config: &str) -> Result<(), String> {
    let path = std::env::temp_dir().join(format!("jarvis-{}.lua", std::process::id()));
    std::fs::write(&path, config).unwrap();
    let out = Command::new("Hyprland").arg("--verify-config").arg("--config").arg(&path).output().expect("нужен Hyprland");
    let _ = std::fs::remove_file(path);
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()) }
}

#[test]
#[ignore = "нужен Hyprland"]
fn commands_are_known_to_hyprland() {
    let after_colon = |hint: String| hint.split_once(": ").unwrap().1.to_string();
    let binds = HYPR.iter().enumerate().map(|(i, (_, lua, _))| format!("hl.bind(\"SUPER + F{}\", {})", i + 1, lua.replace("%s", "0x1")));
    let lines: Vec<String> = [after_colon(autostart::manual_hint()), after_colon(autostart::listen_hint())].into_iter().chain(binds).collect();
    accepted(&(lines.join("\n") + "\n")).unwrap();
    assert!(accepted("hl.bind(\"SUPER + F1\", hl.dsp.window.nonsense({}))\n").is_err(), "проверка пропускает ошибки");
}
