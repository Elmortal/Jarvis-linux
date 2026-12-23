"""Работа с системой: у каждой функции несколько способов под разные дистрибутивы и окружения."""

from __future__ import annotations

import os
import shutil
import subprocess
from functools import lru_cache
from pathlib import Path


class SystemError_(RuntimeError):
    """Ошибка, текст которой можно показать и произнести пользователю."""


Fail = SystemError_

# В режиме демонстрации ничего не запускаем, только записываем, что выполнилось бы.
DEMO = False
demo_log: list[str] = []


def demo() -> bool:
    return DEMO


def has(tool: str) -> bool:
    return shutil.which(tool) is not None


def child_env() -> dict[str, str]:
    """Окружение для чужих программ: без следов нашего venv."""
    env = dict(os.environ)
    venv = env.pop("VIRTUAL_ENV", None)
    env.pop("PYTHONHOME", None)
    if venv:
        env["PATH"] = os.pathsep.join(p for p in env.get("PATH", "").split(os.pathsep) if not p.startswith(venv))
    return env


def run(*argv: str, timeout: float = 8, stdin: str | None = None, check: bool = True) -> str:
    """Запускает команду и ждёт результата."""
    if demo():
        demo_log.append(" ".join(argv))
        return ""
    try:
        done = subprocess.run(
            argv, input=stdin, capture_output=True, text=True, timeout=timeout, env=child_env(),
            errors="replace",
        )
    except FileNotFoundError:
        raise Fail(f"Не найдена программа {argv[0]}") from None
    except subprocess.TimeoutExpired:
        raise Fail(f"Программа {argv[0]} не ответила вовремя") from None
    if check and done.returncode:
        detail = (done.stderr or done.stdout).strip().splitlines()
        raise Fail(f"{argv[0]}: {detail[-1] if detail else f'код {done.returncode}'}")
    return done.stdout


def spawn(argv: list[str], cwd: str | None = None) -> None:
    """Запускает программу отдельно от ассистента: она переживёт его перезапуск."""
    if demo():
        demo_log.append(" ".join(argv))
        return
    if shutil.which(argv[0]) is None:
        raise Fail(f"Не найдена программа {argv[0]}")
    # Если ассистент запущен службой systemd, без отдельного scope программы умирали бы с ним.
    if os.environ.get("INVOCATION_ID") and has("systemd-run"):
        argv = ["systemd-run", "--user", "--scope", "--quiet", "--collect", *argv]
    subprocess.Popen(
        argv, cwd=cwd or str(Path.home()), env=child_env(), start_new_session=True,
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    )


# --- где мы работаем --------------------------------------------------------


@lru_cache
def distro() -> dict[str, str]:
    info: dict[str, str] = {}
    for path in ("/etc/os-release", "/usr/lib/os-release"):
        try:
            for line in Path(path).read_text().splitlines():
                key, _, value = line.partition("=")
                if value:
                    info[key] = value.strip().strip("\"'")
            break
        except OSError:
            continue
    return info


@lru_cache
def desktop() -> str:
    """gnome, kde, hyprland, sway, xfce, cinnamon, mate, lxqt, niri, i3, … или пустая строка."""
    names = ":".join(os.environ.get(k, "") for k in ("XDG_CURRENT_DESKTOP", "XDG_SESSION_DESKTOP", "DESKTOP_SESSION")).lower()
    if os.environ.get("HYPRLAND_INSTANCE_SIGNATURE"):
        return "hyprland"
    if os.environ.get("NIRI_SOCKET"):
        return "niri"
    if os.environ.get("SWAYSOCK"):
        return "sway"
    if os.environ.get("I3SOCK"):
        return "i3"
    for key in (
        "hyprland", "niri", "sway", "kde", "plasma", "cinnamon", "gnome", "unity", "budgie", "xfce", "mate",
        "lxqt", "lxde", "deepin", "pantheon", "cosmic", "i3", "wayfire", "river", "enlightenment",
        "bspwm", "awesome", "qtile",
    ):
        if key in names:
            return {"plasma": "kde", "unity": "gnome"}.get(key, key)
    return ""


def wayland() -> bool:
    return os.environ.get("XDG_SESSION_TYPE") == "wayland" or bool(os.environ.get("WAYLAND_DISPLAY"))


def x11() -> bool:
    return bool(os.environ.get("DISPLAY")) and not wayland()


# Пакеты по менеджерам. Порядок: apt, dnf, pacman, zypper, xbps, apk, emerge, eopkg
_PM = ("apt-get", "dnf", "pacman", "zypper", "xbps-install", "apk", "emerge", "eopkg")
_INSTALL = {
    "apt-get": "sudo apt-get install", "dnf": "sudo dnf install", "pacman": "sudo pacman -S",
    "zypper": "sudo zypper install", "xbps-install": "sudo xbps-install", "apk": "sudo apk add",
    "emerge": "sudo emerge", "eopkg": "sudo eopkg install", "rpm-ostree": "rpm-ostree install",
}
PACKAGES: dict[str, dict[str, str]] = {
    "parec": {"": "pulseaudio-utils", "pacman": "libpulse", "emerge": "media-libs/libpulse"},
    "arecord": {"": "alsa-utils", "emerge": "media-sound/alsa-utils"},
    "wl-copy": {"": "wl-clipboard", "emerge": "gui-apps/wl-clipboard"},
    "wl-paste": {"": "wl-clipboard", "emerge": "gui-apps/wl-clipboard"},
    "wpctl": {"": "wireplumber", "emerge": "media-video/wireplumber"},
    "paplay": {"": "pulseaudio-utils", "pacman": "libpulse", "emerge": "media-libs/libpulse"},
    "ffplay": {"": "ffmpeg", "emerge": "media-video/ffmpeg"},
    "xclip": {"": "xclip", "emerge": "x11-misc/xclip"},
    "xdg-open": {"": "xdg-utils", "emerge": "x11-misc/xdg-utils"},
    "nmcli": {"": "network-manager", "dnf": "NetworkManager", "pacman": "networkmanager",
              "zypper": "NetworkManager", "xbps-install": "NetworkManager", "apk": "networkmanager-cli",
              "emerge": "net-misc/networkmanager", "eopkg": "network-manager"},
    "grim": {"": "grim", "emerge": "gui-apps/grim"},
    "scrot": {"": "scrot", "emerge": "media-gfx/scrot"},
}


@lru_cache
def package_manager() -> str:
    if has("rpm-ostree"):
        return "rpm-ostree"
    return next((pm for pm in _PM if has(pm)), "")


def install_hint(tool: str) -> str:
    """Готовая команда установки для текущего дистрибутива."""
    names = PACKAGES.get(tool, {"": tool})
    pm = package_manager()
    package = names.get("dnf" if pm == "rpm-ostree" else pm, names[""])
    return f"{_INSTALL[pm]} {package}" if pm else f"установите пакет {package}"


def need(*tools: str, what: str) -> str:
    """Первая найденная программа из списка или понятная ошибка с командой установки."""
    if demo():
        return tools[0]
    for tool in tools:
        if has(tool):
            return tool
    raise Fail(f"{what}: не хватает программы. Поставьте её так: {install_hint(tools[0])}")
