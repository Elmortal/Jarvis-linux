"""Макросы, горячие клавиши, история буфера и выбор устройства звука."""

import json
import subprocess
import time

import pytest

from jarvis import macros, system
from jarvis.hotkeys import DEFAULT, clean, matches
from jarvis.system import Fail, clipboard, keys, record, shortcuts, sound

LMB, CTRL, C, SUPER, F9 = 0x110, 29, 46, 125, 67


def presses(*events):
    """(код, значение) через 100 мс друг за другом."""
    return [(100 + i / 10, code, value) for i, (code, value) in enumerate(events)]


# --- запись


def test_record_drops_the_keys_that_stopped_it():
    events = presses((28, 0), (CTRL, 1), (C, 1), (C, 0), (CTRL, 0), (SUPER, 1), (F9, 1))
    assert [s[1:] for s in record.build(events, [])] == [["down", CTRL], ["down", C], ["up", C], ["up", CTRL]]


def test_record_drops_the_click_on_the_stop_button_only():
    events = presses((LMB, 1), (LMB, 0), (30, 1), (30, 0), (LMB, 1), (LMB, 0))
    steps = [s[1:] for s in record.build(events, [(100.0, 10, 20), (100.4, 500, 600)], by_click=True)]
    assert steps == [["move", 10, 20], ["down", LMB], ["up", LMB], ["down", 30], ["up", 30]]


def test_record_ignores_autorepeat():
    held = [(1.0, 17, 1), (1.5, 17, 0), (1.5005, 17, 1), (1.53, 17, 0), (1.5304, 17, 1), (2.0, 17, 0)]  # так повторяет X11
    steps = record.build(held, [])
    assert [s[1:] for s in steps] == [["down", 17], ["up", 17]] and sum(s[0] for s in steps) == 1000
    assert record.describe(steps) == ["W, держать 1,0 с"]


def test_record_keeps_the_path_only_while_dragging():
    track = [(1.0 + i / 50, i * 10, 0) for i in range(50)]
    steps = record.build([(1.2, LMB, 1), (1.6, LMB, 0)], track)
    moves = [s for s in steps if s[1] == "move"]
    assert 5 < len(moves) < 25 and steps[0][1] == "move" and steps[-1][1:] == ["up", LMB]


def test_macro_is_told_in_words():
    steps = [[0, "down", CTRL], [50, "down", C], [50, "up", C], [50, "up", CTRL], [2000, "move", 5, 6], [0, "down", LMB], [50, "up", LMB], [50, "wheel", -1], [50, "wheel", -1]]
    assert record.describe(steps) == ["Ctrl + C", "пауза 2,0 с", "левая кнопка мыши в точке 5, 6", "колесо вниз, щелчков: 2"]


# --- макросы


@pytest.fixture
def played(a, monkeypatch):
    """Макросы выполняются по-настоящему, но клавиши складываются в список."""
    out = []
    monkeypatch.setattr(macros, "demo", lambda: False)
    monkeypatch.setattr(keys, "send", lambda kind, *value, screen=None: out.append((kind, *value)))
    return out


def add(a, **over):
    a.macro.merge([{"id": "m1", "title": "Вход в игру", "steps": [[0, "down", 30], [20, "up", 30]], **over}])
    a.reload()


def test_macro_by_voice(a, played):
    add(a, repeat=2)
    assert a.handle("выполни макрос вход в игру") == ""
    assert played == [("down", 30), ("up", 30)] * 2


def test_endless_macro_stops_and_releases_keys(a, played):
    add(a, repeat=0, steps=[[0, "down", 17], [60_000, "up", 17]])
    assert "стоп макрос" in a.handle("выполни макрос вход в игру")
    for _ in range(100):
        if played:
            break
        time.sleep(0.01)
    assert a.macro.playing == "m1"
    a.handle("стоп")
    assert not a.macro.playing and played == [("down", 17), ("up", 17)]


def test_long_macro_is_stopped_while_it_blocks_other_commands(a, played):
    add(a, steps=[[0, "down", 17], [60_000, "up", 17]])
    a.submit("выполни макрос вход в игру")
    for _ in range(200):
        if a.macro.playing:
            break
        time.sleep(0.01)
    began = time.monotonic()
    a.handle("стоп макрос")
    assert not a.macro.playing and time.monotonic() - began < 2 and played[-1] == ("up", 17)


def test_same_hotkey_starts_and_stops(a, played):
    add(a, repeat=0, gap=60)
    a.hotkey("macro.play", "m1")
    for _ in range(200):
        if len(played) == 2:
            break
        time.sleep(0.01)
    a.hotkey("macro.play", "m1")
    assert not a.macro.playing and len(played) == 2


def test_recording_by_voice(a, tmp_path):
    a.handle("запиши макрос копировать всё")
    for _ in range(100):
        if a.macro.state == "recording":
            break
        time.sleep(0.01)
    assert "записан" in a.handle("останови запись")  # без имени: OBS тут ни при чём
    assert a.macro.items[-1]["title"] == "Копировать всё"
    assert oct((tmp_path / "config/macros.json").stat().st_mode)[-3:] == "600"
    assert "не идёт" in a.handle("стоп запись")


def test_broken_macros_do_not_prevent_start(a, tmp_path):
    path = tmp_path / "broken.json"
    path.write_text(json.dumps([{"title": "x"}, 5, {"steps": [[0, "shell", "rm"]]}, {"title": "ок", "steps": [[5, "down", 30]]}]))
    assert [m["title"] for m in macros.Macros(a, path).items] == ["ок"]


# --- клавиши


@pytest.mark.parametrize("rule, cls, title, want", [
    ("steam_app_730", "steam_app_730 steam_app_730", "", True), ("steam_app_730", "steam_app_7300", "", False),
    ("firefox", "org.mozilla.firefox", "", True), ("title:minecraft", "java", "Minecraft* 1.21", True), ("minecraft", "java", "Minecraft", False),
])
def test_profile_matches_window(rule, cls, title, want):
    assert matches(rule, cls, title) is want


def test_combos_are_normalized_and_checked():
    actions = {"listen": 1}
    got = clean([{"keys": [{"key": "Shift + CTRL + t", "do": "listen"}]}], actions)
    assert got[0]["keys"][0]["key"] == "ctrl+shift+t" and got[0]["id"] == "all"
    for bad in ({"keys": [{"key": "ctrl+shift", "do": "listen"}]}, {"keys": [{"key": "f5", "do": "нет"}]},
                {"keys": [{"key": "f5", "do": "listen"}, {"key": "F5", "do": "listen"}]}):
        with pytest.raises(Fail):
            clean([bad], actions)
    with pytest.raises(Fail):  # набор без игры подменил бы клавиши везде
        clean([DEFAULT[0], {"title": "Игра", "keys": []}], actions)


def test_game_profile_takes_over_and_gives_back(a, monkeypatch):
    class Backend:
        held = {}

        def set(self, wanted):
            self.held = dict(wanted)
            return {"f7": "занято"} if "f7" in wanted else {}

        def close(self):
            self.held = {}

    backend = Backend()
    monkeypatch.setattr(shortcuts, "open_backend", lambda press, window: backend)
    monkeypatch.setattr("jarvis.hotkeys.demo", lambda: False)
    ran = []
    monkeypatch.setattr(a, "hotkey", lambda name, arg: ran.append((name, arg)))

    def settle(check):
        for _ in range(200):
            if check():
                return True
            time.sleep(0.01)
        return False

    a.hotkeys.save([
        {"keys": [{"key": "f6", "do": "listen"}, {"key": "super+f9", "do": "macro.record"}]},
        {"title": "CS", "match": ["steam_app_730"], "keys": [{"key": "f6", "do": "command", "arg": "громкость 30"}, {"key": "f7", "do": "cancel"}]},
    ])
    a.hotkeys.start()
    assert settle(lambda: set(backend.held) == {"f6", "super+f9"})
    a.hotkeys._pressed("f6")
    assert settle(lambda: ran == [("listen", "")])
    a.hotkeys._window("steam_app_730", "Counter-Strike 2")
    assert settle(lambda: set(backend.held) == {"f6", "f7", "super+f9"} and a.hotkeys.problems == {"f7": "занято"})
    a.hotkeys._pressed("f6")
    assert settle(lambda: ran[-1] == ("command", "громкость 30"))
    a.hotkeys.pause(True)
    assert settle(lambda: not backend.held)
    a.hotkeys.pause(False)
    a.hotkeys._window("firefox", "")
    assert settle(lambda: set(backend.held) == {"f6", "super+f9"})
    assert a.hotkeys.public()["windows"][0]["cls"] == "firefox"


def test_hotkey_says_nothing_but_errors(a):
    a.hotkey("volume.up", "")
    assert not a.log or not a.log[-1].get("error")
    a.hotkey("macro.play", "нет такого")
    assert a.log[-1]["error"]


def test_press_command_runs_a_binding(a, did):
    a.hotkeys.save([{"keys": [{"key": "f8", "do": "clipboard.copy", "arg": "привет"}]}])
    a.hotkeys.press("F8")
    for _ in range(100):
        if did:
            break
        time.sleep(0.01)
    assert did == ["скопировать «привет»"]
    with pytest.raises(Fail):
        a.hotkeys.press("f5")


def test_letters_work_in_both_layouts():
    assert shortcuts.qt_codes("alt+z") == [0x08000000 | ord("Z"), 0x08000000 | ord("Я")]
    assert shortcuts.qt_codes("ctrl+alt+z") == [0x0C000000 | ord("Z")]
    assert shortcuts.qt_codes("f13") == [0x01000030 + 12]


# --- буфер обмена


def test_history_remembers_pins_and_forgets(a, tmp_path):
    for text in ("раз", "два", "три", "раз", "  "):
        a.clips.add(text)
    assert [i["text"] for i in a.clips.items] == ["раз", "три", "два"]
    path = tmp_path / "data/clipboard.json"
    assert not path.exists()  # без спроса на диск ничего не пишем
    a.clips.pin(a.clips.items[2]["id"], True)
    assert [i["text"] for i in json.loads(path.read_text())] == ["два"] and oct(path.stat().st_mode)[-3:] == "600"
    a.update_settings({"clipboard": {"limit": 1}})
    a.clips.add("четыре")
    assert [i["text"] for i in a.clips.items] == ["четыре", "два"]
    assert "закреплённое осталось" in a.handle("очисти историю буфера")
    assert [i["text"] for i in a.clips.items] == ["два"]


def test_history_on_disk_only_while_allowed(a, tmp_path):
    a.clips.add("секрет")
    a.update_settings({"clipboard": {"keep": True}})
    path = tmp_path / "data/clipboard.json"
    assert "секрет" in path.read_text()
    a.update_settings({"clipboard": {"keep": False}})
    assert "секрет" not in path.read_text()


def test_paste_previous(a, did):
    a.clips.add("первое")
    a.clips.add("второе")
    a.handle("вставь предыдущее")
    assert did[-2:] == ["скопировать «первое»", "клавиши ctrl+v"]
    assert "только 2" in a.handle("вставь пятое из буфера")


def test_own_temporary_text_stays_out_of_history(monkeypatch):
    seen, tell = [], []
    monkeypatch.setattr(clipboard, "desktop", lambda: "sway")
    monkeypatch.setattr(clipboard, "wayland", lambda: True)
    monkeypatch.setattr(clipboard, "need", lambda *a, **k: None)
    monkeypatch.setattr(clipboard, "_watch_wl", lambda got: tell.append(got) or (lambda: None))
    monkeypatch.setattr(system, "DEMO", True)
    clipboard.watch(seen.append)
    clipboard.write("печатаю", passing=True)
    tell[0]("печатаю")
    tell[0]("скопировал сам")
    assert seen == ["скопировал сам"]


# --- звук

SINKS = [
    {"name": "alsa_output.pci-0000_00_1f.3.analog-stereo", "description": "Встроенное аудио", "active_port": "analog-output-lineout",
     "properties": {}, "ports": [
         {"name": "analog-output-lineout", "description": "Линейный выход", "type": "Line", "availability": "availability unknown"},
         {"name": "analog-output-headphones", "description": "Наушники", "type": "Headphones", "availability": "available"},
         {"name": "analog-output-extra", "description": "Лишний", "type": "Line", "availability": "not available"}]},
    {"name": "bluez_output.AA_BB.1", "description": "Galaxy Buds2", "active_port": "headset-output", "properties": {"device.api": "bluez5"},
     "ports": [{"name": "headset-output", "description": "Гарнитура", "type": "Headset", "availability": "available"}]},
    {"name": "alsa_output.pci-0000_01_00.1.hdmi-stereo", "description": "GP104 Digital Stereo (HDMI)", "active_port": None, "properties": {}, "ports": []},
]


@pytest.fixture
def pactl(monkeypatch):
    done = []

    def fake(*args):
        done.append(args)
        if args[0] == "get-default-sink":
            return SINKS[0]["name"] + "\n"
        if args[:3] == ("list", "short", "sinks"):
            return "".join(f"{i}\t{s['name']}\tPipeWire\n" for i, s in enumerate(SINKS))
        if args[:3] == ("list", "short", "sink-inputs"):
            return "55\t0\t3\tPipeWire\n"
        return json.dumps(SINKS) if "sinks" in args else ""

    system.DEMO = False
    monkeypatch.setattr(sound, "has", lambda name: name == "pactl")
    monkeypatch.setattr(sound, "_pactl", fake)
    monkeypatch.setattr(sound, "bluetooth_audio", lambda: [])
    monkeypatch.setattr(sound.time, "sleep", lambda s: None)
    return done


def test_outputs_are_told_apart(pactl):
    got = {i["id"]: (i["kind"], i["active"]) for i in sound.outputs()}
    front = SINKS[0]["name"]
    assert got == {f"{front}|analog-output-lineout": ("speakers", True), f"{front}|analog-output-headphones": ("headphones", False),
                   SINKS[1]["name"]: ("headphones", False), SINKS[2]["name"]: ("tv", False)}


def test_switching_moves_what_already_plays(a, pactl):
    a.outputs.switch("телевизор")
    assert ("set-default-sink", SINKS[2]["name"]) in pactl and ("move-sink-input", "55", SINKS[2]["name"]) in pactl


def test_named_device_wins_over_a_similar_one(a, pactl):
    a.settings.update({"sound": {"names": {SINKS[1]["name"]: "синие"}}})
    a.outputs.switch("синие")
    assert ("set-default-sink", SINKS[1]["name"]) in pactl
    with pytest.raises(Fail, match="Сейчас доступно"):
        a.outputs.switch("саундбар")


def test_reader_is_valid_for_any_python3():
    """Его выполняет системный Python, поэтому без новых возможностей языка и чужих модулей."""
    proc = subprocess.run(["/usr/bin/env", "python3", "-I", "-c", record.READER], input="", capture_output=True, text=True, timeout=10)
    assert proc.stdout.startswith("ready") and not proc.stderr
