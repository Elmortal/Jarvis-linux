"""Настоящая шина D-Bus и поддельные службы: проигрыватель, уведомления, logind, KDE."""

import shutil
import socket
import subprocess
import threading
import time

import pytest
from jeepney import DBusAddress, HeaderFields, MessageType, new_error, new_method_call, new_method_return, new_signal
from jeepney.bus_messages import message_bus
from jeepney.io.blocking import open_dbus_connection

from jarvis import system
from jarvis.system import clipboard, dbus, kwin, power, record, shortcuts, sound

pytestmark = pytest.mark.skipif(not shutil.which("dbus-daemon"), reason="нет dbus-daemon")

CONF = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path=%s</listen><auth>EXTERNAL</auth>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"""


@pytest.fixture
def bus(tmp_path, monkeypatch):
    path = tmp_path / "bus"
    (tmp_path / "bus.conf").write_text(CONF % path)
    daemon = subprocess.Popen(["dbus-daemon", f"--config-file={tmp_path}/bus.conf", "--nofork"])
    for _ in range(100):  # файл появляется раньше, чем демон начинает отвечать
        with socket.socket(socket.AF_UNIX) as probe:
            if probe.connect_ex(str(path)) == 0:
                break
        time.sleep(0.05)
    monkeypatch.setenv("DBUS_SESSION_BUS_ADDRESS", f"unix:path={path}")
    monkeypatch.setenv("DBUS_SYSTEM_BUS_ADDRESS", f"unix:path={path}")
    monkeypatch.setattr(dbus, "_local", threading.local())
    system.DEMO = False
    yield
    daemon.kill()
    daemon.wait()


SERVICES = {}


def service(name, answers):
    """Служба, которая запоминает вызовы. answers: метод → (сигнатура, значения)."""
    calls = []
    conn = open_dbus_connection()
    conn.send_and_get_reply(message_bus.RequestName(name))
    SERVICES[name] = conn

    def loop():
        while True:
            try:
                msg = conn.receive()
            except Exception:
                return
            fields = msg.header.fields
            if msg.header.message_type != MessageType.method_call:
                continue
            method = fields[HeaderFields.member]
            calls.append((method, msg.body, fields[HeaderFields.sender]))
            reply = answers.get(method, (None, ()))
            reply = reply(msg.body) if callable(reply) else reply
            conn.send(new_error(msg, "org.test.Error", "s", (reply,)) if isinstance(reply, str) else new_method_return(msg, *reply))

    threading.Thread(target=loop, daemon=True).start()
    return calls


def player(status, title="Песня"):
    props = {"PlaybackStatus": ("v", (("s", status),)), "Metadata": ("v", (("a{sv}", {"xesam:title": ("s", title), "xesam:artist": ("as", ["Группа"])}),))}
    return {"Get": lambda body: props[body[1]]}


def test_controls_the_player_that_plays(bus):
    idle = service("org.mpris.MediaPlayer2.vlc", player("Paused"))
    busy = service("org.mpris.MediaPlayer2.spotify", player("Playing"))
    sound.media("Next")
    sound.seek(-30)
    assert ("Next", ()) in [c[:2] for c in busy] and ("Seek", (-30_000_000,)) in [c[:2] for c in busy]
    assert not {"Next", "Seek"} & {c[0] for c in idle}
    assert "Песня" in str(sound.now_playing())


def test_no_player(bus):
    with pytest.raises(system.Fail, match="ничего не играет"):
        sound.media("Next")


def test_notification_and_power(bus):
    notes = service("org.freedesktop.Notifications", {"Notify": ("u", (1,))})
    logind = service("org.freedesktop.login1", {})
    power.notify("Таймер", "Время вышло", urgent=True)
    power.power("Suspend")
    assert notes[0][1][3:5] == ("Таймер", "Время вышло")
    assert logind[0][:2] == ("Suspend", (True,))


def test_error_text_reaches_the_user(bus):
    service("org.freedesktop.Notifications", {"Notify": "сервер занят"})
    with pytest.raises(system.Fail, match="сервер занят"):
        power.notify("a")


def test_kde_do_not_disturb_outlives_the_command_thread(bus, monkeypatch):
    calls = service("org.freedesktop.Notifications", {"Inhibit": ("u", (7,)), "GetServerInformation": ("ssss", ("Plasma", "KDE", "6", "1.2"))})
    monkeypatch.setattr(power, "desktop", lambda: "kde")
    worker = threading.Thread(target=power.do_not_disturb, args=(True,))
    worker.start()
    worker.join()
    owner = next(c[2] for c in calls if c[0] == "Inhibit")
    time.sleep(0.2)
    assert owner in dbus.names()  # соединение живо — Plasma держит режим
    power.do_not_disturb(False)
    time.sleep(0.2)
    assert owner not in dbus.names()


def test_no_bus_is_explained(monkeypatch):
    monkeypatch.setenv("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
    monkeypatch.setattr(dbus, "_local", threading.local())
    with pytest.raises(system.Fail, match="D-Bus"):
        dbus.call("a.b", "/", "a.b", "X")
    assert sound.players() == []


# --- KDE Plasma: клавиши, активное окно, буфер обмена


def emit(sender, path, iface, name, sig=None, body=()):
    sender.send(new_signal(DBusAddress(path, interface=iface), name, sig, body))


def settle(check):
    for _ in range(200):
        if check():
            return True
        time.sleep(0.02)
    return False


def test_kde_shortcuts(bus):
    codes = []

    def load(body):
        codes.append(open(body[0], encoding="utf-8").read())
        return "i", (7,)

    scripting = service("org.kde.KWin", {"loadScript": load, "unloadScript": ("b", (True,)), "run": (None, ())})
    accel = service("org.kde.kglobalaccel", {
        "shortcutNames": ("as", (["f12"],)), "globalShortcutAvailable": lambda body: ("b", (body[0][0][0] != 0x01000030 + 4,)),
        "setShortcutKeys": ("a(ai)", ([],)), "unregister": ("b", (True,)),
    })
    pressed, windows = [], []
    kde = shortcuts.Kde(pressed.append, lambda cls, title: windows.append((cls, title)))
    assert ("unregister", ("jarvis-linux", "f12")) in [c[:2] for c in accel]  # остаток прошлого запуска
    assert ("run", ()) in [c[:2] for c in scripting] and kde._listener.address in codes[0]

    assert kde.set({"super+f9": "Записать", "f5": "Занято"}) == {"f5": "сочетание занято системой или другой программой"}
    keys = next(c[1] for c in accel if c[0] == "setShortcutKeys")
    assert keys[0][:2] == ["jarvis-linux", "super+f9"] and keys[1] == [([0x10000000 | 0x01000038, 0, 0, 0],)] and keys[2] == 6

    # нажатие приходит сигналом, окно — вызовом из скрипта KWin
    sender = open_dbus_connection()
    emit(sender, "/component/jarvis_linux", "org.kde.kglobalaccel.Component", "globalShortcutPressed", "ssx", ("jarvis-linux", "super+f9", 1))
    sender.send(new_method_call(DBusAddress(kwin.PATH, bus_name=kde._listener.address, interface=kwin.IFACE), "window", "ss", ("steam_app_730", "CS")))
    assert settle(lambda: pressed == ["super+f9"] and windows == [("steam_app_730", "CS")])

    kde.set({})
    assert ("unregister", ("jarvis-linux", "super+f9")) in [c[:2] for c in accel]
    kde.close()
    assert scripting[-1][0] == "unloadScript"


def test_klipper_history(bus, monkeypatch):
    monkeypatch.setattr(clipboard, "desktop", lambda: "kde")
    now = ["первое"]
    seen = []
    source, stop = clipboard.watch(seen.append)  # Klipper ещё не запустился: вход в систему
    assert source == "org.kde.klipper" and "выключен" in clipboard.trouble(source)
    service("org.kde.klipper", {"getClipboardContents": lambda body: ("s", (now[0],)), "Introspect": ("s", ("clipboardHistoryUpdated",))})
    assert not clipboard.trouble(source)
    owner = SERVICES["org.kde.klipper"]
    for text in ("первое", "▨ 640x480", "второе"):
        now[0] = text
        emit(owner, "/klipper", "org.kde.klipper.klipper", "clipboardHistoryUpdated")
        time.sleep(0.15)
    assert settle(lambda: seen == ["первое", "второе"])
    stop()


def test_cursor_is_followed_while_recording(bus):
    service("org.kde.KWin", {"loadScript": ("i", (3,)), "unloadScript": ("b", (True,)), "run": (None, ())})
    recorder = record.Recorder(lambda: None, lambda why: None)
    recorder._follow_kwin()
    listener = recorder._undo[0].__self__
    sender = open_dbus_connection()
    sender.send(new_method_call(DBusAddress(kwin.PATH, bus_name=listener.address, interface=kwin.IFACE), "cursor", "iiiiii", (300, 200, 0, 0, 1920, 1080)))
    assert settle(lambda: recorder.track) and recorder.track[0][1:] == (300, 200) and recorder.screen == [0, 0, 1920, 1080]
    recorder.stop()
