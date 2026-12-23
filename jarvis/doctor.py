"""Проверка: что из возможностей работает на этом компьютере и как починить остальное."""

from __future__ import annotations

import os
import sys

from . import models, window
from .config import Settings
from .system import desktop, distro, has, install_hint, wayland, x11


def _check(title: str, ok: bool, detail: str, fix: str = "", need: bool = True) -> dict:
    return {"title": title, "ok": ok, "detail": detail, "fix": "" if ok else fix, "need": need}


def session() -> str:
    names = {
        "gnome": "GNOME", "kde": "KDE Plasma", "hyprland": "Hyprland", "sway": "Sway", "xfce": "Xfce", "cinnamon": "Cinnamon",
        "mate": "MATE", "lxqt": "LXQt", "niri": "niri", "i3": "i3", "cosmic": "COSMIC", "budgie": "Budgie",
        "deepin": "Deepin", "bspwm": "bspwm", "awesome": "awesome", "qtile": "Qtile",
    }
    where = names.get(desktop(), desktop() or "окружение не определено")
    return f"{where}, {'Wayland' if wayland() else 'X11' if x11() else 'без графического сеанса'}"


def report(settings: Settings) -> list[dict]:
    from .system import dbus, keys, record, sound, windows

    out = []
    try:
        import sherpa_onnx

        out.append(_check("Голосовые библиотеки", True, f"sherpa-onnx {sherpa_onnx.__version__}"))
    except ImportError as exc:
        out.append(_check("Голосовые библиотеки", False, str(exc), "Запустите install.sh ещё раз без ключа --no-voice"))
    for key, title in (("stt", "Модель распознавания"), ("tts", "Голос")):
        chosen = settings.get(f"voice.{key}")
        ready = models.installed(chosen) and (key == "tts" or models.installed("silero-vad"))
        name = models.MODELS[chosen].title if chosen in models.MODELS else chosen
        out.append(_check(title, ready, name if ready else f"{name}: не скачано", f"jarvis models install {chosen}"))
    tool = next((t for t in ("parec", "pw-record", "arecord") if has(t)), "")
    out.append(_check("Запись с микрофона", bool(tool), tool or "нет программы для записи", install_hint("parec")))
    tool = next((t for t in ("paplay", "pw-play", "aplay") if has(t)), "")
    out.append(_check("Вывод звука", bool(tool), tool or "нет программы для вывода", install_hint("paplay")))
    try:
        level, _ = sound.volume()
        out.append(_check("Громкость", True, f"сейчас {level}%"))
    except Exception as exc:
        out.append(_check("Громкость", False, str(exc), install_hint("wpctl")))
    method = keys.method()
    out.append(_check(
        "Нажатие клавиш и печать", bool(method), {"kwin": "через KWin", "uinput": "через /dev/uinput", "xtest": "через XTEST"}.get(method, "нет доступа к /dev/uinput"),
        "jarvis setup-keys",
    ))
    ok, detail = windows.support()
    out.append(_check("Управление окнами", ok, detail, "jarvis setup-keys"))
    if wayland() or x11():
        problem = window.qt_problem()
        out.append(_check("Своё окно", not problem, problem or "открывается", "Запустите install.sh ещё раз, без ключа --no-window; пока интерфейс открывается в браузере",
                          need=window.qt_installed()))
    ok, detail, fix = record.support()
    out.append(_check("Запись макросов", ok, detail, fix, need=False))
    own = desktop() == "kde" or x11()
    out.append(_check("Горячие клавиши", own, "назначаются в самой программе" if own else "только через настройки окружения",
                      "Назначьте команду из раздела «Клавиши» в настройках клавиш окружения", need=False))
    clip = ("wl-copy",) if wayland() else ("xclip", "xsel")
    tool = next((t for t in clip if has(t)), "") or ("Klipper" if dbus.available("org.kde.klipper") else "")
    out.append(_check("Буфер обмена", bool(tool), tool or "нет программы", install_hint(clip[0]), need=False))
    out.append(_check("Открытие ссылок", has("xdg-open"), "xdg-open" if has("xdg-open") else "нет xdg-open", install_hint("xdg-open")))
    out.append(_check("Wi-Fi", has("nmcli") or has("rfkill"), "nmcli" if has("nmcli") else "rfkill" if has("rfkill") else "не найден NetworkManager",
                      install_hint("nmcli"), need=False))
    return out


def text(settings: Settings) -> str:
    lines = [f"{distro().get('PRETTY_NAME', 'Linux')} · {session()} · Python {sys.version.split()[0]} · {os.uname().machine}", ""]
    for c in report(settings):
        mark = "✓" if c["ok"] else ("✗" if c["need"] else "–")
        lines.append(f" {mark} {c['title']}: {c['detail']}")
        if c["fix"]:
            lines.append(f"     починить: {c['fix']}")
    return "\n".join(lines)
