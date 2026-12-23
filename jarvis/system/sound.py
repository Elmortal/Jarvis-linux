"""Громкость, микрофон, проигрыватели (MPRIS), воспроизведение звуков."""

from __future__ import annotations

import json
import re
import time

from . import Fail, dbus, demo, demo_log, has, need, run, spawn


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


# --- куда идёт звук ---------------------------------------------------------

KINDS = {"headphones": "Наушники", "speakers": "Колонки", "tv": "Телевизор или монитор", "": "Звуковое устройство"}


def _kind(text: str, bluetooth: bool = False) -> str:
    text = text.lower()
    if re.search(r"headphone|headset|earbud|earphone|hands-free|airpod|\bbuds|наушник|гарнитур", text):
        return "headphones"
    if re.search(r"hdmi|displayport|\btv\b", text):
        return "tv"
    if re.search(r"speaker|lineout|line out|колонк|динамик", text):
        return "speakers"
    return "headphones" if bluetooth else ""


def _pactl(*args: str) -> str:
    return run("env", "LC_ALL=C", "pactl", *args)  # вывод pactl переводится


def _sinks() -> list[dict]:
    """Устройства с портами. Старый pactl не умеет JSON, тогда разбираем его обычный вывод."""
    try:
        raw = json.loads(_pactl("--format=json", "list", "sinks"))
        return [{
            "name": s["name"], "title": s.get("description") or s["name"], "props": s.get("properties") or {}, "port": s.get("active_port") or "",
            "ports": [{"name": p["name"], "title": p.get("description") or p["name"], "type": p.get("type") or "", "off": p.get("availability") == "not available"}
                      for p in s.get("ports") or []],
        } for s in raw]
    except (Fail, ValueError, KeyError, TypeError):
        pass
    out: list[dict] = []
    for block in re.split(r"^Sink #", _pactl("list", "sinks"), flags=re.M)[1:]:
        def field(name: str, text: str = block) -> str:
            found = re.search(rf"^\t{name}: (.*)$", text, re.M)
            return found[1].strip() if found else ""

        ports = re.search(r"^\tPorts:\n((?:\t\t.*\n?)+)", block, re.M)
        out.append({
            "name": field("Name"), "title": field("Description") or field("Name"), "port": field("Active Port"),
            "props": dict(re.findall(r'^\t\t([\w.-]+) = "(.*)"$', block, re.M)),
            "ports": [{"name": m[1], "title": m[2], "type": m[2], "off": "not available" in m[3]}
                      for m in re.finditer(r"^\t\t(\S+): (.*?) \((.*)\)$", ports[1] if ports else "", re.M)],
        })
    return out


def outputs() -> list[dict]:
    """Куда можно направить звук: id, название, вид и какое устройство выбрано сейчас."""
    if demo():
        return [
            {"id": "speakers", "title": "Встроенный звук", "kind": "speakers", "active": demo_state["output"] == "speakers"},
            {"id": "buds", "title": "Sony WH-1000XM5", "kind": "headphones", "active": demo_state["output"] == "buds"},
            {"id": "hdmi", "title": "LG TV", "kind": "tv", "active": demo_state["output"] == "hdmi"},
        ]
    if has("pactl"):
        try:
            current = _pactl("get-default-sink").strip()
        except Fail:
            current = (re.search(r"^Default Sink: (.*)$", _pactl("info"), re.M) or ["", ""])[1]
        out = []
        for sink in _sinks():
            props = sink["props"]
            about = " ".join((sink["name"], sink["title"], props.get("device.form_factor", ""), props.get("device.icon_name", "")))
            bluetooth = props.get("device.api") == "bluez5" or sink["name"].startswith("bluez_")
            ports = [p for p in sink["ports"] if not p["off"]]
            if len(ports) > 1:  # например, колонки и наушники в разных гнёздах одной карты
                out += [{
                    "id": f"{sink['name']}|{p['name']}", "title": f"{p['title']} ({sink['title']})", "kind": _kind(f"{p['name']} {p['title']} {p['type']}") or _kind(about),
                    "active": sink["name"] == current and p["name"] == sink["port"],
                } for p in ports]
                continue
            port = f"{ports[0]['name']} {ports[0]['title']} {ports[0]['type']}" if ports else ""
            out.append({"id": sink["name"], "title": sink["title"], "kind": _kind(f"{about} {port}", bluetooth), "active": sink["name"] == current})
        return out
    if has("wpctl"):
        part = re.search(r"Sinks:\n(.*?)\n[^\n\d]*\n", run("wpctl", "status"), re.S)
        return [{"id": m[2], "title": m[3].strip(), "kind": _kind(m[3]), "active": bool(m[1])}
                for m in re.finditer(r"^\W*?(\*)?\s*(\d+)\. (.*?)(?:\s*\[vol:.*)?$", part[1] if part else "", re.M)]
    need("pactl", "wpctl", what="Выбор устройства звука")
    return []


def set_output(item: dict) -> None:
    """Делает устройство основным и переводит на него то, что уже играет."""
    if demo():
        demo_state["output"] = item["id"]
        demo_log.append(f"звук в {item['title']}")
        return
    if not has("pactl"):
        run("wpctl", "set-default", item["id"])
        return
    sink, _, port = item["id"].partition("|")
    _pactl("set-default-sink", sink)
    if port:
        _pactl("set-sink-port", sink, port)
    time.sleep(0.3)  # обычно программы переходят сами, вручную переводим только отставших
    index = next((line.split("\t")[0] for line in _pactl("list", "short", "sinks").splitlines() if line.split("\t")[1:2] == [sink]), "")
    for line in _pactl("list", "short", "sink-inputs").splitlines():
        stream, where = line.split("\t")[:2]
        if index and where != index:
            try:
                _pactl("move-sink-input", stream, sink)
            except Fail:
                continue  # поток успел закончиться или привязан к своему устройству


demo_state = {"output": "speakers"}


def bluetooth_audio() -> list[dict]:
    """Сопряжённые, но не подключённые наушники и колонки Bluetooth."""
    if demo():
        return []
    try:
        objects = dbus.call("org.bluez", "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", bus="SYSTEM")[0]
    except (Fail, IndexError):
        return []
    out = []
    for path, faces in objects.items():
        about = {k: v[1] for k, v in faces.get("org.bluez.Device1", {}).items()}
        if about.get("Paired") and not about.get("Connected") and str(about.get("Icon", "")).startswith("audio-"):
            title = about.get("Alias") or about.get("Name") or "Bluetooth"
            out.append({"path": path, "title": title, "kind": _kind(f"{about['Icon']} {title}", True)})
    return out


def bluetooth_connect(path: str) -> None:
    dbus.call("org.bluez", path, "org.bluez.Device1", "Connect", bus="SYSTEM", timeout=20)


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
