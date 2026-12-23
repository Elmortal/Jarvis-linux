"""Настоящая шина D-Bus и поддельные службы: проигрыватель, уведомления, logind."""

import shutil
import socket
import subprocess
import threading
import time

import pytest
from jeepney import HeaderFields, MessageType, new_error, new_method_return
from jeepney.bus_messages import message_bus
from jeepney.io.blocking import open_dbus_connection

from jarvis import system
from jarvis.system import dbus, power, sound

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


def service(name, answers):
    """Служба, которая запоминает вызовы. answers: метод → (сигнатура, значения)."""
    calls = []
    conn = open_dbus_connection()
    conn.send_and_get_reply(message_bus.RequestName(name))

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
