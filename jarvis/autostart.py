"""Запуск вместе с сеансом и доступ к /dev/uinput."""

from __future__ import annotations

import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from .system import Fail, desktop, distro, has

ENTRY = "jarvis-linux.desktop"
# Эти окружения не читают ~/.config/autostart, строку нужно добавить в их настройки
MANUAL = {
    "hyprland": ("~/.config/hypr/hyprland.conf", "exec-once = {cmd}"),
    "hyprland-lua": ("~/.config/hypr/hyprland.lua", 'hl.on("hyprland.start", function() hl.exec_cmd({quoted}) end)'),
    "sway": ("~/.config/sway/config", "exec {cmd}"),
    "i3": ("~/.config/i3/config", "exec --no-startup-id {cmd}"),
    "niri": ("~/.config/niri/config.kdl", "spawn-at-startup {args}"),
    "bspwm": ("~/.config/bspwm/bspwmrc", "{cmd} &"),
    "awesome": ("~/.config/awesome/rc.lua", 'require("awful").spawn.once({quoted})'),
    "qtile": ("~/.config/qtile/config.py", 'import subprocess; from libqtile import hook; hook.subscribe.startup_once(lambda: subprocess.Popen({list}))'),
}
# Клавиша «Говорить». Super+J в большинстве этих окружений уже занята
LISTEN = {
    "hyprland": ("~/.config/hypr/hyprland.conf", "bind = SUPER, Z, exec, {cmd}"),
    "hyprland-lua": ("~/.config/hypr/hyprland.lua", 'hl.bind("SUPER + Z", hl.dsp.exec_cmd({quoted}))'),
    "sway": ("~/.config/sway/config", "bindsym Mod4+z exec {cmd}"),
    "i3": ("~/.config/i3/config", "bindsym Mod4+z exec --no-startup-id {cmd}"),
    "niri": ("~/.config/niri/config.kdl, в разделе binds", "Super+Z {{ spawn {args}; }}"),
    "bspwm": ("~/.config/sxhkd/sxhkdrc, две строки", "\nsuper + z\n    {cmd}"),
    "awesome": ("~/.config/awesome/rc.lua, в списке globalkeys", 'awful.key({{ "Mod4" }}, "z", function() awful.spawn({quoted}) end),'),
    "qtile": ("~/.config/qtile/config.py", 'keys.append(Key(["mod4"], "z", lazy.spawn({quoted})))'),
}


def _config_kind() -> str:
    """Окружение, а для Hyprland ещё и формат настроек: с версии 0.57 читается только hyprland.lua."""
    de = desktop()
    if de == "hyprland":
        folder = Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "hypr"
        if (folder / "hyprland.lua").exists() or not (folder / "hyprland.conf").exists():
            return "hyprland-lua"
    return de


def _fill(line: str, argv: list[str]) -> str:
    cmd = shlex.join(argv)
    return line.format(cmd=cmd, quoted=json.dumps(cmd, ensure_ascii=False), args=" ".join(json.dumps(a, ensure_ascii=False) for a in argv),
                       list=json.dumps(argv, ensure_ascii=False))


def launcher() -> list[str]:
    path = shutil.which("jarvis")
    return [path] if path else [sys.executable, "-m", "jarvis"]


def autostart_file() -> Path:
    return Path(os.environ.get("XDG_CONFIG_HOME") or Path.home() / ".config") / "autostart" / ENTRY


def set_autostart(on: bool) -> None:
    path = autostart_file()
    if not on:
        path.unlink(missing_ok=True)
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    command = shlex.join([*launcher(), "start", "--hidden"])
    path.write_text(
        "[Desktop Entry]\nType=Application\nName=Jarvis\nComment=Голосовой ассистент\n"
        f"Exec={command}\nIcon=jarvis-linux\nX-GNOME-Autostart-enabled=true\n", encoding="utf-8",
    )


def manual_hint() -> str:
    """Для оконных менеджеров без автозапуска: что и куда вписать."""
    if _config_kind() not in MANUAL:
        return ""
    file, line = MANUAL[_config_kind()]
    return f"{file}: " + _fill(line, [*launcher(), "start", "--hidden"])


def listen_hint() -> str:
    """Как повесить «Говорить» на клавишу: в Wayland программы не могут перехватывать клавиши сами."""
    argv = [*launcher(), "listen"]
    if _config_kind() in LISTEN:
        file, line = LISTEN[_config_kind()]
        return f"{file}: " + _fill(line, argv)
    return {
        "gnome": "Настройки → Клавиатура → Комбинации клавиш → Дополнительные комбинации",
        "kde": "Параметры системы → Комбинации клавиш → Добавить → Команда",
    }.get(desktop(), "Настройки клавиатуры → свои сочетания клавиш") + f". Команда: {shlex.join(argv)}"


RULE = 'KERNEL=="uinput", SUBSYSTEM=="misc", MODE="0660", GROUP="input", TAG+="uaccess", OPTIONS+="static_node=uinput"\n'


def setup_keys() -> str:
    """Разрешает пользователю нажимать клавиши через /dev/uinput. Нужен пароль администратора."""
    if os.access("/dev/uinput", os.W_OK):
        return "Доступ к клавиатуре уже есть, ничего менять не нужно."
    if distro().get("ID") == "nixos":
        return (
            "В NixOS добавьте в configuration.nix и выполните nixos-rebuild switch:\n"
            f'  hardware.uinput.enable = true;\n  users.users.{os.environ.get("USER", "имя")}.extraGroups = [ "uinput" ];'
        )
    root = next((t for t in ("sudo", "doas", "pkexec") if has(t)), "") if os.getuid() else "-"
    if not root:
        raise Fail("Нужны права администратора: не нашёл sudo, doas или pkexec")
    user = os.environ.get("SUDO_USER") or os.environ.get("USER") or str(os.getuid())
    script = f"""set -e
getent group input >/dev/null || groupadd -r input
mkdir -p /etc/udev/rules.d /etc/modules-load.d
printf '%s' {shlex.quote(RULE)} > /etc/udev/rules.d/70-jarvis-uinput.rules
echo uinput > /etc/modules-load.d/jarvis-uinput.conf
modprobe uinput || true
udevadm control --reload-rules
udevadm trigger --name-match=uinput || udevadm trigger
udevadm settle || true
# Без systemd-logind метка uaccess не работает, там доступ даёт группа
if ! [ -d /run/systemd/seats ]; then usermod -aG input {shlex.quote(user)}; fi
"""
    with tempfile.NamedTemporaryFile("w", suffix=".sh", delete=False) as fh:
        fh.write(script)
    try:
        done = subprocess.run([*([] if root == "-" else [root]), "sh", fh.name])
    finally:
        os.unlink(fh.name)
    if done.returncode:
        raise Fail("Не получилось настроить доступ к клавиатуре")
    if os.access("/dev/uinput", os.W_OK):
        return "Готово: ассистент может нажимать клавиши и печатать текст."
    return "Правило добавлено. Выйдите из сеанса и войдите снова, чтобы оно подействовало."
