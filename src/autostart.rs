//! Запуск вместе с сеансом и доступ к /dev/uinput.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::sys::{Fail, Res, desktop, distro, env, fail, has, home, join, quote};

pub const ENTRY: &str = "jarvis-linux.desktop";

/// Файл настроек и строка для него.
type Place = (&'static str, &'static str);

/// Окружение, куда вписать запуск вместе с сеансом, и куда — клавишу «Говорить».
/// Эти окружения не читают ~/.config/autostart. Super+J в большинстве из них уже занята.
#[rustfmt::skip]
const MANUAL: &[(&str, Place, Place)] = &[
    ("hyprland", ("~/.config/hypr/hyprland.conf", "exec-once = {cmd}"), ("~/.config/hypr/hyprland.conf", "bind = SUPER, Z, exec, {cmd}")),
    ("hyprland-lua", ("~/.config/hypr/hyprland.lua", r#"hl.on("hyprland.start", function() hl.exec_cmd({quoted}) end)"#),
        ("~/.config/hypr/hyprland.lua", r#"hl.bind("SUPER + Z", hl.dsp.exec_cmd({quoted}))"#)),
    ("sway", ("~/.config/sway/config", "exec {cmd}"), ("~/.config/sway/config", "bindsym Mod4+z exec {cmd}")),
    ("i3", ("~/.config/i3/config", "exec --no-startup-id {cmd}"), ("~/.config/i3/config", "bindsym Mod4+z exec --no-startup-id {cmd}")),
    ("niri", ("~/.config/niri/config.kdl", "spawn-at-startup {args}"), ("~/.config/niri/config.kdl, в разделе binds", "Super+Z { spawn {args}; }")),
    ("bspwm", ("~/.config/bspwm/bspwmrc", "{cmd} &"), ("~/.config/sxhkd/sxhkdrc, две строки", "\nsuper + z\n    {cmd}")),
    ("awesome", ("~/.config/awesome/rc.lua", r#"require("awful").spawn.once({quoted})"#),
        ("~/.config/awesome/rc.lua, в списке globalkeys", r#"awful.key({ "Mod4" }, "z", function() awful.spawn({quoted}) end),"#)),
    ("qtile", ("~/.config/qtile/config.py", "import subprocess; from libqtile import hook; hook.subscribe.startup_once(lambda: subprocess.Popen({list}))"),
        ("~/.config/qtile/config.py", r#"keys.append(Key(["mod4"], "z", lazy.spawn({quoted})))"#)),
];

fn config_home() -> PathBuf {
    env("XDG_CONFIG_HOME").map_or_else(|| home().join(".config"), PathBuf::from)
}

/// Окружение, а для Hyprland ещё и формат настроек: с версии 0.57 читается только hyprland.lua.
fn config_kind() -> &'static str {
    let folder = config_home().join("hypr");
    match desktop() {
        "hyprland" if folder.join("hyprland.lua").exists() || !folder.join("hyprland.conf").exists() => "hyprland-lua",
        other => other,
    }
}

fn filled(line: &str, argv: &[String]) -> String {
    let json = |v: &serde_json::Value| v.to_string();
    let cmd = join(argv);
    let args: Vec<String> = argv.iter().map(|a| json(&a.as_str().into())).collect();
    line.replace("{quoted}", &json(&cmd.as_str().into())).replace("{args}", &args.join(" ")).replace("{list}", &format!("[{}]", args.join(", "))).replace("{cmd}", &cmd)
}

/// Как запустить эту программу: по имени, если она есть в PATH, иначе полным путём.
pub fn launcher() -> String {
    let dirs = env("PATH").unwrap_or_default();
    let found = dirs.split(':').map(|d| Path::new(d).join("jarvis")).find(|p| p.is_file());
    let own = std::env::current_exe().ok();
    found.or(own).map_or("jarvis".into(), |p| p.to_string_lossy().into_owned())
}

fn argv(words: &[&str]) -> Vec<String> {
    std::iter::once(launcher()).chain(words.iter().map(|w| w.to_string())).collect()
}

pub fn set(on: bool) -> Res<()> {
    let folder = config_home().join("autostart");
    let path = folder.join(ENTRY);
    if !on {
        let _ = std::fs::remove_file(path);
        return Ok(());
    }
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Jarvis\nComment=Голосовой ассистент\nExec={}\nIcon=jarvis-linux\nX-GNOME-Autostart-enabled=true\n",
        join(&argv(&["start", "--hidden"]))
    );
    std::fs::create_dir_all(folder).and_then(|()| std::fs::write(path, entry)).map_err(|e| Fail(format!("Автозапуск не настроился: {e}")))
}

/// Для оконных менеджеров без автозапуска: что и куда вписать.
pub fn manual_hint() -> String {
    let kind = config_kind();
    MANUAL.iter().find(|m| m.0 == kind).map_or(String::new(), |(_, (file, line), _)| format!("{file}: {}", filled(line, &argv(&["start", "--hidden"]))))
}

/// Как повесить «Говорить» на клавишу там, где программы не могут перехватывать клавиши сами.
pub fn listen_hint() -> String {
    let (kind, argv) = (config_kind(), argv(&["listen"]));
    if let Some((_, _, (file, line))) = MANUAL.iter().find(|m| m.0 == kind) {
        return format!("{file}: {}", filled(line, &argv));
    }
    let place = match kind {
        "gnome" => "Настройки → Клавиатура → Комбинации клавиш → Дополнительные комбинации",
        "kde" => "Параметры системы → Комбинации клавиш → Добавить → Команда",
        _ => "Настройки клавиатуры → свои сочетания клавиш",
    };
    format!("{place}. Команда: {}", join(&argv))
}

const RULE: &str = "KERNEL==\"uinput\", SUBSYSTEM==\"misc\", MODE=\"0660\", GROUP=\"input\", TAG+=\"uaccess\", OPTIONS+=\"static_node=uinput\"\n";

fn can_type() -> bool {
    std::fs::OpenOptions::new().write(true).open("/dev/uinput").is_ok()
}

/// Разрешает пользователю нажимать клавиши через /dev/uinput. Нужен пароль администратора.
pub fn setup_keys() -> Res<String> {
    if can_type() {
        return Ok("Доступ к клавиатуре уже есть, ничего менять не нужно.".into());
    }
    if distro("ID") == "nixos" {
        return Ok(format!(
            "В NixOS добавьте в configuration.nix и выполните nixos-rebuild switch:\n  hardware.uinput.enable = true;\n  users.users.{}.extraGroups = [ \"uinput\" ];",
            env("USER").unwrap_or("имя".into())
        ));
    }
    // SAFETY: getuid только читает
    let uid = unsafe { libc::getuid() };
    let user = env("SUDO_USER").or_else(|| env("USER")).unwrap_or_else(|| uid.to_string());
    let script = format!(
        "set -e
getent group input >/dev/null || groupadd -r input
mkdir -p /etc/udev/rules.d /etc/modules-load.d
printf '%s' {} > /etc/udev/rules.d/70-jarvis-uinput.rules
echo uinput > /etc/modules-load.d/jarvis-uinput.conf
modprobe uinput || true
udevadm control --reload-rules
udevadm trigger --name-match=uinput || udevadm trigger
udevadm settle || true
# Без systemd-logind метка uaccess не работает, там доступ даёт группа
if ! [ -d /run/systemd/seats ]; then usermod -aG input {}; fi
",
        quote(RULE),
        quote(&user)
    );
    let mut command = if uid == 0 {
        Command::new("sh")
    } else {
        let Some(root) = ["sudo", "doas", "pkexec"].into_iter().find(|t| has(t)) else {
            return fail("Нужны права администратора: не нашёл sudo, doas или pkexec");
        };
        let mut command = Command::new(root);
        command.arg("sh");
        command
    };
    if !command.args(["-c", &script]).status().is_ok_and(|s| s.success()) {
        return fail("Не получилось настроить доступ к клавиатуре");
    }
    Ok(if can_type() {
        "Готово: ассистент может нажимать клавиши и печатать текст."
    } else {
        "Правило добавлено. Выйдите из сеанса и войдите снова, чтобы оно подействовало."
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_for_configs() {
        let argv = ["/opt/мой jarvis".to_string(), "listen".into()];
        let line = |kind: &str| filled(MANUAL.iter().find(|m| m.0 == kind).unwrap().2.1, &argv);
        assert_eq!(line("sway"), "bindsym Mod4+z exec '/opt/мой jarvis' listen");
        assert_eq!(line("niri"), r#"Super+Z { spawn "/opt/мой jarvis" "listen"; }"#);
        assert_eq!(line("hyprland-lua"), r#"hl.bind("SUPER + Z", hl.dsp.exec_cmd("'/opt/мой jarvis' listen"))"#);
    }
}
