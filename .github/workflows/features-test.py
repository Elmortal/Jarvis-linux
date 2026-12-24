"""Макросы, клавиши, буфер обмена и выбор устройства звука в настоящем сеансе. Jarvis уже запущен.

Запуск: features-test.py kde|x11, когда активно окно терминала, который ждёт строку для /tmp/played.
Проверяет снаружи, через тот же HTTP, что и интерфейс; нужен только обычный Python.
"""

import fcntl
import json
import os
import struct
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

KDE = sys.argv[1] == "kde"
TERM = "foot" if KDE else "xterm"
KEY = {"a": 30, "b": 48, "c": 46, "enter": 28}
CTRL, SHIFT, SUPER, LMB = 29, 42, 125, 0x110
CORNER = (1270, 790)  # здесь нет окон

RUN = json.loads(Path("~/.cache/jarvis-linux/run.json").expanduser().read_text())
TOKEN = Path("~/.config/jarvis-linux/token").expanduser().read_text().strip()


def call(path, body=None, method=None, timeout=20):
    request = urllib.request.Request(f"http://127.0.0.1:{RUN['port']}{path}", method=method, headers={"Authorization": f"Bearer {TOKEN}", "Content-Type": "application/json"},
                                     data=None if body is None else json.dumps(body).encode())
    try:
        with urllib.request.urlopen(request, timeout=timeout) as reply:
            return json.load(reply)
    except urllib.error.HTTPError as e:
        sys.exit(f"✗ {path}: {e.code} {e.read().decode()}")


def run(*argv, **options):
    return subprocess.run(argv, capture_output=True, text=True, check=False, **options).stdout


def do(action, arg=""):
    call("/api/scenarios/test", {"steps": [{"do": action, "arg": arg}]})


def copy(text):
    subprocess.run(["wl-copy"] if KDE else ["xclip", "-selection", "clipboard"], input=text.encode(), check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def pasted():
    return run("wl-paste", "-n") if KDE else run("xclip", "-o", "-selection", "clipboard")


def clips():
    return [c["text"] for c in call("/api/clips")["items"]]


def ok(text):
    print("✓", text, flush=True)


def wait(check, what, seconds=12):
    end = time.time() + seconds
    while time.time() < end:
        got = check()
        if got:
            return got
        time.sleep(0.3)
    print(f"✗ {what}\n  клавиши: {({k: v for k, v in call('/api/hotkeys').items() if k in ('note', 'problems', 'windows', 'window', 'active')})}", flush=True)
    if not KDE:
        print(run("sh", "-c", "xprop -root _NET_ACTIVE_WINDOW; wmctrl -lx; scrot -o /tmp/window.png"))
    print("  буфер:", clips()[:4])
    for name, sign in (("/tmp/jarvis.log", ""), ("/tmp/klipper.log", ""), ("/tmp/session.log", "Processed key")):
        if os.path.exists(name):
            lines = [line[:160] for line in Path(name).read_text(errors="replace").splitlines() if sign in line]
            print("---", name, *lines[-8 if sign else -4:], sep="\n", flush=True)
    subprocess.run(["jarvis", "press", "super+alt+x"], check=False)
    time.sleep(2)
    print("  после jarvis press:", clips()[:4])
    print("  источник:", run("sh", "-c", "pgrep -af 'wl-paste|wl-copy|klipper'; wl-paste -n; echo; busctl --user list 2>/dev/null | grep -i klipper"))
    sys.exit(1)


def tap(*names):
    return [[40, kind, KEY[n]] for n in names for kind in ("down", "up")]


# --- клавиши: общий набор, набор окна и макрос по клавише

call("/api/import", {
    "app": "jarvis-linux", "settings": {}, "macros": [
        {"id": "abc", "title": "Проверка", "steps": tap("a", "b", "c", "enter")},
        {"id": "corner", "title": "В угол", "steps": [[0, "move", 300, 200], [200, "move", *CORNER]]},
        {"id": "endless", "title": "Держать шифт", "repeat": 0, "steps": [[0, "down", SHIFT], [60_000, "up", SHIFT]]},
    ],
    "hotkeys": [
        {"title": "Везде", "keys": [{"key": "super+alt+x", "do": "clipboard.copy", "arg": "из клавиши"}, {"key": "super+alt+z", "do": "macro.record"},
                                    {"key": "super+z", "do": "listen"}, *([{"key": "super+w", "do": "listen"}] if KDE else [])]},
        {"title": "Терминал", "match": [TERM], "keys": [{"key": "f6", "do": "macro.play", "arg": "abc"}]},
        {"title": "Игра", "match": ["steam_app_730"], "keys": [{"key": "f6", "do": "volume.up"}]},
    ],
})
wait(lambda: (s := call("/api/hotkeys"))["ready"] and len(s["active"]) == 2, f"окно {TERM} не замечено")
time.sleep(1)
state = call("/api/hotkeys")
print("окна:", [w["cls"] for w in state["windows"]], "занято другими:", state["problems"])
assert set(state["problems"]) == ({"super+w"} if KDE else set())  # Meta+W в Plasma открывает обзор окон
do("key", "f6")
wait(lambda: Path("/tmp/played").exists() and Path("/tmp/played").read_text().strip() == "abc", "макрос по F6 не напечатал abc")
ok("клавиша из набора окна запустила макрос, он напечатал abc")

def playing():
    return call("/api/macros")["status"]["playing"]


do("macro.play", "endless")
wait(lambda: playing() == "endless", "бесконечный макрос не начался")
run("jarvis", "do", "стоп макрос")
wait(lambda: not playing(), "бесконечный макрос не остановился", 3)
ok("бесконечный макрос остановлен на середине")

# --- буфер обмена

wait(lambda: not call("/api/clips")["note"], "история буфера не ведётся", 20)
copy("первый текст")
wait(lambda: clips()[:1] == ["первый текст"], "скопированное не попало в историю")
do("key", "super+alt+x")
wait(lambda: clips()[:2] == ["из клавиши", "первый текст"], "общая клавиша не сработала")
ok("общая клавиша сработала, оба текста в истории буфера")
if KDE:  # у клавиши X в русской раскладке другой знак, а сочетание должно работать
    copy("первый текст")
    wait(lambda: clips()[0] == "первый текст", "повторно скопированное не поднялось в истории")
    layouts = ("busctl", "--user", "call", "org.kde.keyboard", "/Layouts", "org.kde.KeyboardLayouts")
    print("раскладки:", run(*layouts, "getLayoutsList").strip(), "русская:", run(*layouts, "setLayout", "u", "1").strip())
    do("key", "super+alt+x")
    wait(lambda: clips()[0] == "из клавиши", "в русской раскладке клавиша не сработала")
    ok("та же клавиша сработала в русской раскладке")
    run(*layouts, "setLayout", "u", "0")
call(f"/api/clips/{call('/api/clips')['items'][1]['id']}/copy", {})
wait(lambda: pasted() == "первый текст", "текст из истории не вернулся в буфер")
ok("текст из истории вернулся в буфер")

# --- запись макроса


class Device:
    """Клавиатура с мышью, которую Jarvis прочтёт из /dev/input."""

    def __init__(self):
        self.fd = os.open("/dev/uinput", os.O_WRONLY)
        for kind in (1, 2):
            fcntl.ioctl(self.fd, 0x40045564, kind)
        for code in (*range(1, 120), LMB, LMB + 1):
            fcntl.ioctl(self.fd, 0x40045565, code)
        for axis in (0, 1):
            fcntl.ioctl(self.fd, 0x40045566, axis)
        os.write(self.fd, struct.pack("80sHHHHi256i", b"Test keyboard", 3, 1, 2, 3, 0, *[0] * 256))
        fcntl.ioctl(self.fd, 0x5501)
        time.sleep(1)

    def send(self, kind, code):
        os.write(self.fd, struct.pack("llHHi", 0, 0, 1, code, int(kind == "down")) + struct.pack("llHHi", 0, 0, 0, 0, 0))


def x11_send(kind, code):
    if code == LMB:
        run("xdotool", "mouse" + kind, "1")
    else:
        run("xdotool", "key" + kind, {30: "a", 46: "c", 48: "b", CTRL: "Control_L", SUPER: "Super_L"}[code])


send = x11_send
if KDE:
    if not os.access("/dev/uinput", os.W_OK):
        print("– запись с клавиатуры не проверена: нет /dev/uinput")
        send = None
    else:
        send = Device().send
        subprocess.run("sudo chmod a+r /dev/input/event*", shell=True, check=True)
        print("устройства:", *(Path(p).read_text().strip() for p in sorted(map(str, Path("/sys/class/input").glob("event*/device/name")))), sep=" | ")
if send:
    do("macro.play", "В угол")
    time.sleep(2)
    call("/api/macros/record", {"title": "запись"})
    wait(lambda: call("/api/macros")["status"]["state"] == "recording", "запись не началась")
    time.sleep(1)
    for pause, kind, code in ([0, "down", LMB], [40, "up", LMB], [40, "down", CTRL], *tap("a", "c"), [0, "up", CTRL], *tap("b"), [0, "down", SUPER]):
        time.sleep(pause / 1000)
        send(kind, code)
    time.sleep(0.3)
    call("/api/macros/finish", {})
    send("up", SUPER)
    lines = next(m for m in call("/api/macros")["items"] if m["title"] == "Запись")["lines"]
    assert lines == [f"левая кнопка мыши в точке {CORNER[0]}, {CORNER[1]}", "Ctrl + A", "Ctrl + C", "B"], lines
    ok(f"записан макрос: {lines}")

# --- куда идёт звук

if KDE:
    run("pactl", "load-module", "module-null-sink", "sink_name=buds", "sink_properties=device.description=Наушники")
    time.sleep(1)
    Path("/tmp/long.raw").write_bytes(b"\0" * 44100 * 2 * 60)
    music = subprocess.Popen(["paplay", "--raw", "--rate=44100", "--channels=1", "--format=s16le", "/tmp/long.raw"])
    time.sleep(1)
    print("устройства звука:", [(o["title"], o["kind"], o["active"]) for o in call("/api/outputs")["items"]])
    print("ответ:", run("jarvis", "do", "переключи звук на наушники").strip())
    wait(lambda: run("pactl", "get-default-sink").strip() == "buds", "звук не переключился")
    index = next(line.split("\t")[0] for line in run("pactl", "list", "short", "sinks").splitlines() if "\tbuds\t" in line)
    wait(lambda: run("pactl", "list", "short", "sink-inputs").split("\t")[1] == index, "играющая музыка осталась на старом устройстве")
    music.kill()
    ok("звук и уже играющая музыка перешли в наушники")
    run("pactl", "set-default-sink", "out")

# --- после выхода из окна его клавиши свободны

if not KDE:
    subprocess.run(["wmctrl", "-a", "Проба"], check=False)
print("клавиши сейчас:", call("/api/hotkeys")["active"])
