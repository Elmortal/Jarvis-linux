"""Громкость, микрофон, проигрыватели (MPRIS), воспроизведение звуков."""

from __future__ import annotations

import re

from . import Fail, dbus, demo, has, need, run, spawn


def _tool() -> str:
    return need("wpctl", "pactl", "amixer", what="Управление громкостью")


def _pct(value: int) -> int:
    return max(0, min(100, int(value)))


def volume(kind: str = "sink") -> tuple[int, bool]:
    """Текущая громкость в процентах и выключен ли звук."""
    tool = _tool()
    if tool == "wpctl":
        node = "@DEFAULT_AUDIO_SINK@" if kind == "sink" else "@DEFAULT_AUDIO_SOURCE@"
        out = run("wpctl", "get-volume", node)
        m = re.search(r"([\d.]+)", out)
        return round(float(m[1]) * 100) if m else 0, "MUTED" in out
    if tool == "pactl":
        node = f"@DEFAULT_{kind.upper()}@"
        out = run("pactl", f"get-{kind}-volume", node)
        muted = run("pactl", f"get-{kind}-mute", node)
        m = re.search(r"(\d+)%", out)
        # Вывод pactl переводится, поэтому смотрим на оба варианта
        return int(m[1]) if m else 0, bool(re.search(r":\s*(yes|да)\b", muted, re.I))
    out = run("amixer", "sget", "Master" if kind == "sink" else "Capture")
    m = re.search(r"\[(\d+)%\]", out)
    return int(m[1]) if m else 0, "[off]" in out


def set_volume(value: int, kind: str = "sink") -> int:
    value = _pct(value)
    tool = _tool()
    if tool == "wpctl":
        node = "@DEFAULT_AUDIO_SINK@" if kind == "sink" else "@DEFAULT_AUDIO_SOURCE@"
        run("wpctl", "set-volume", node, f"{value / 100:.2f}")
    elif tool == "pactl":
        run("pactl", f"set-{kind}-volume", f"@DEFAULT_{kind.upper()}@", f"{value}%")
    else:
        run("amixer", "-q", "sset", "Master" if kind == "sink" else "Capture", f"{value}%")
    return value


def change_volume(delta: int) -> int:
    return set_volume(volume()[0] + delta)


def mute(state: str, kind: str = "sink") -> None:
    """state: on, off или toggle"""
    tool = _tool()
    arg = {"on": "1", "off": "0", "toggle": "toggle"}[state]
    if tool == "wpctl":
        run("wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@" if kind == "sink" else "@DEFAULT_AUDIO_SOURCE@", arg)
    elif tool == "pactl":
        run("pactl", f"set-{kind}-mute", f"@DEFAULT_{kind.upper()}@", arg)
    else:
        word = {"on": "mute" if kind == "sink" else "nocap", "off": "unmute" if kind == "sink" else "cap",
                "toggle": "toggle"}[state]
        run("amixer", "-q", "sset", "Master" if kind == "sink" else "Capture", word)


# --- MPRIS ------------------------------------------------------------------

_MP = "org.mpris.MediaPlayer2"
_PATH = "/org/mpris/MediaPlayer2"


def players() -> list[str]:
    try:
        return [n for n in dbus.names() if n.startswith(_MP + ".") and "playerctld" not in n]
    except Fail:
        return []


def active_player() -> str | None:
    """Играющий плеер, а если все на паузе — первый попавшийся."""
    found = players()
    for name in found:
        try:
            if dbus.get(name, _PATH, _MP + ".Player", "PlaybackStatus") == "Playing":
                return name
        except Fail:
            continue
    return found[0] if found else None


def media(method: str) -> None:
    """Play, Pause, PlayPause, Next, Previous, Stop"""
    if demo():
        dbus.call(_MP, _PATH, _MP + ".Player", method)
        return
    name = active_player()
    if not name:
        raise Fail("Сейчас ничего не играет")
    dbus.call(name, _PATH, _MP + ".Player", method)


def seek(seconds: int) -> None:
    if demo():
        dbus.call(_MP, _PATH, _MP + ".Player", "Seek", "x", (seconds,))
        return
    name = active_player()
    if not name:
        raise Fail("Сейчас ничего не играет")
    dbus.call(name, _PATH, _MP + ".Player", "Seek", "x", (seconds * 1_000_000,))


def now_playing() -> dict | None:
    name = active_player()
    if not name:
        return None
    try:
        meta = dbus.get(name, _PATH, _MP + ".Player", "Metadata") or {}
        status = dbus.get(name, _PATH, _MP + ".Player", "PlaybackStatus")
    except Fail:
        return None
    value = lambda key: meta.get(key, (None, None))[1]
    artist = value("xesam:artist")
    return {
        "player": name[len(_MP) + 1 :].split(".")[0],
        "title": value("xesam:title") or "",
        "artist": ", ".join(artist) if isinstance(artist, list) else (artist or ""),
        "status": status,
    }


# --- звуковые файлы ---------------------------------------------------------


def play_command(path: str) -> list[str] | None:
    for argv in (
        ["paplay", path], ["pw-play", path], ["aplay", "-q", path],
        ["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", path], ["mpv", "--no-video", "--really-quiet", path],
    ):
        # paplay и aplay не умеют mp3 и ogg одинаково хорошо, поэтому не-wav отдаём ffplay/mpv
        if not path.lower().endswith(".wav") and argv[0] in ("paplay", "aplay", "pw-play"):
            continue
        if has(argv[0]):
            return argv
    return None


def play_file(path: str) -> None:
    argv = play_command(path)
    if argv is None:
        need("paplay" if path.lower().endswith(".wav") else "ffplay", what="Воспроизведение звука")
    spawn(argv or ["paplay", path])
