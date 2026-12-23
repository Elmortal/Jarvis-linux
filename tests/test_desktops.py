"""Команды и подсказки для разных окружений."""

import pytest

from jarvis import autostart, server
from jarvis.system import Fail, windows


KIND = {}


@pytest.fixture
def hyprctl(monkeypatch):
    """Подменный hyprctl: new — версия 0.57 с Lua, old — прежние."""
    calls = []

    def run(*argv, check=True, **_):
        calls.append(argv[2:])
        lua = argv[2].startswith("hl.")
        if KIND["now"] == "old":
            return "Invalid dispatcher" if lua else "ok"
        return "ok" if lua else "[string]:1: syntax error\n\n → Note: dispatch in lua is a shorthand"

    KIND["now"] = "new"
    monkeypatch.setattr(windows, "run", run)
    monkeypatch.setattr(windows, "has", lambda _: True)
    monkeypatch.setattr(windows, "demo", lambda: False)
    monkeypatch.setattr(windows, "desktop", lambda: "hyprland")
    return calls


def test_new_hyprland_gets_lua_only(hyprctl):
    windows.act("desktop", 3)
    windows.act("close")
    windows.hypr("focus_window", "0x55d1")
    assert hyprctl == [
        ('hl.dsp.focus({ workspace = "3" })',), ("hl.dsp.window.close({})",), ('hl.dsp.focus({ window = "address:0x55d1" })',),
    ]


def test_old_hyprland_still_works(hyprctl):
    KIND["now"] = "old"
    windows.act("minimize")
    windows.act("desktop", 2)
    assert hyprctl[1::2] == [("movetoworkspacesilent", "special:minimized"), ("workspace", "2")]


def test_hyprland_refusal_is_reported(monkeypatch, hyprctl):
    monkeypatch.setattr(windows, "run", lambda *a, **k: "window not found\n")
    with pytest.raises(Fail, match="window not found"):
        windows.act("close")


@pytest.mark.parametrize("files, want", [(["hyprland.conf"], "hyprland.conf: exec-once"), (["hyprland.conf", "hyprland.lua"], "hyprland.lua: hl.on"), ([], "hyprland.lua: hl.on")])
def test_autostart_line_matches_the_config_in_use(tmp_path, monkeypatch, files, want):
    (tmp_path / "hypr").mkdir()
    for name in files:
        (tmp_path / "hypr" / name).touch()
    monkeypatch.setenv("XDG_CONFIG_HOME", str(tmp_path))
    monkeypatch.setattr(autostart, "desktop", lambda: "hyprland")
    assert want in autostart.manual_hint()


@pytest.mark.parametrize("de", sorted(set(autostart.LISTEN) - {"hyprland-lua"}))
def test_every_hint_is_filled_in(monkeypatch, de):
    monkeypatch.setattr(autostart, "desktop", lambda: de)
    monkeypatch.setattr(autostart, "launcher", lambda: ["/home/a b/jarvis"])
    for hint in (autostart.manual_hint(), autostart.listen_hint()):
        assert "/home/a b/jarvis" in hint and "{cmd}" not in hint and "{{" not in hint


def test_firewall_command_only_when_ufw_is_on(tmp_path, monkeypatch):
    monkeypatch.setattr(server, "run", lambda *a, **k: "2: wlan0    inet 192.168.1.23/22 brd 192.168.3.255 scope global")
    conf = tmp_path / "ufw.conf"
    assert server.firewall_hint("192.168.1.23", 8765, str(conf)) == ""
    conf.write_text("# ENABLED=yes\nENABLED=no\n")
    assert server.firewall_hint("192.168.1.23", 8765, str(conf)) == ""
    conf.write_text("ENABLED=yes\nLOGLEVEL=low\n")
    assert server.firewall_hint("192.168.1.23", 8765, str(conf)) == "sudo ufw allow from 192.168.0.0/22 to any port 8765 proto tcp"
