"""Снимки экрана: через программу окружения, а если её нет — через портал рабочего стола."""

from __future__ import annotations

import subprocess
import time
from datetime import datetime
from pathlib import Path
from urllib.parse import unquote, urlparse

from . import Fail, demo, demo_log, desktop, has, install_hint, run, spawn, x11


def pictures_dir() -> Path:
    if has("xdg-user-dir"):
        try:
            out = subprocess.run(["xdg-user-dir", "PICTURES"], capture_output=True, text=True, timeout=3).stdout.strip()
            if out and Path(out) != Path.home():
                return Path(out)
        except (OSError, subprocess.TimeoutExpired):
            pass
    return Path.home() / "Pictures"


def _portal(interactive: bool) -> str:
    """org.freedesktop.portal.Screenshot есть в GNOME, KDE, wlroots, COSMIC и внутри Flatpak."""
    from jeepney import DBusAddress, MatchRule, message_bus, new_method_call
    from jeepney.io.blocking import Proxy, open_dbus_connection

    try:
        conn = open_dbus_connection(bus="SESSION")
    except Exception as exc:
        raise Fail("Нет связи с D-Bus") from exc
    with conn:
        token = f"jarvis{int(time.time() * 1000)}"
        sender = conn.unique_name[1:].replace(".", "_")
        rule = MatchRule(
            type="signal", interface="org.freedesktop.portal.Request", member="Response",
            path=f"/org/freedesktop/portal/desktop/request/{sender}/{token}",
        )
        Proxy(message_bus, conn).AddMatch(rule)
        portal = DBusAddress(
            "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Desktop", "org.freedesktop.portal.Screenshot"
        )
        with conn.filter(rule) as responses:
            conn.send_and_get_reply(
                new_method_call(
                    portal, "Screenshot", "sa{sv}",
                    ("", {"handle_token": ("s", token), "interactive": ("b", interactive)}),
                ),
                timeout=5,
            )
            try:
                code, results = conn.recv_until_filtered(responses, timeout=60).body
            except TimeoutError:
                raise Fail("Окружение не ответило на запрос снимка") from None
    if code or "uri" not in results:
        raise Fail("Снимок отменён")
    return unquote(urlparse(results["uri"][1]).path)


def screenshot(folder: str = "", area: bool = False) -> Path:
    base = Path(folder).expanduser() if folder else pictures_dir() / "Screenshots"
    path = base / f"{datetime.now():%Y-%m-%d_%H-%M-%S}.png"
    if demo():
        demo_log.append(f"снимок {'области ' if area else ''}→ {path}")
        return path
    base.mkdir(parents=True, exist_ok=True)
    de = desktop()
    if de == "kde" and has("spectacle"):
        run("spectacle", "-b", "-n", "-r" if area else "-f", "-o", str(path), timeout=60)
    elif has("grim") and de in ("hyprland", "sway", "niri", "river", "wayfire"):
        if area:
            region = run("slurp", timeout=60).strip()
            run("grim", "-g", region, str(path))
        else:
            run("grim", str(path))
    elif x11() and has("maim"):
        run("maim", *(["-s"] if area else []), str(path), timeout=60)
    elif x11() and has("scrot"):
        run("scrot", *(["-s"] if area else []), str(path), timeout=60)
    elif de == "xfce" and has("xfce4-screenshooter"):
        run("xfce4-screenshooter", "-r" if area else "-f", "-s", str(path), timeout=60)
    else:
        try:
            got = Path(_portal(area))
            if got.exists() and got.parent != base:
                got.replace(path) if got.stat().st_dev == base.stat().st_dev else path.write_bytes(got.read_bytes())
            else:
                path = got
        except Fail:
            raise
        except Exception as exc:
            raise Fail(f"Не получилось сделать снимок. Поможет: {install_hint('scrot' if x11() else 'grim')}") from exc
    # Некоторые программы сохраняют файл уже после выхода
    for _ in range(20):
        if path.exists():
            return path
        time.sleep(0.1)
    raise Fail("Снимок не сохранился")


def open_path(path: str) -> None:
    spawn(["xdg-open", path])


