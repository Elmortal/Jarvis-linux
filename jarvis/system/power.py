"""Питание, блокировка, сеть, тема, уведомления."""

from __future__ import annotations

import os
from pathlib import Path

from . import Fail, dbus, demo, demo_log, desktop, has, need, run, spawn

_LOGIND = ("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager")


def power(kind: str) -> None:
    """PowerOff, Reboot, Suspend, Hibernate"""
    try:
        dbus.call(*_LOGIND, kind, "b", (True,), bus="SYSTEM")
    except Fail as exc:
        # Системы без logind (seatd, чистый runit): пробуем обычные команды
        cmd = {"PowerOff": "poweroff", "Reboot": "reboot", "Suspend": "suspend", "Hibernate": "hibernate"}[kind]
        if has("systemctl"):
            run("systemctl", cmd)
        elif has("loginctl"):
            run("loginctl", cmd)
        else:
            raise exc


def lock() -> None:
    for dest, path, iface in (
        ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", "org.freedesktop.ScreenSaver"),
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver", "org.gnome.ScreenSaver"),
        ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver", "org.cinnamon.ScreenSaver"),
        ("org.mate.ScreenSaver", "/org/mate/ScreenSaver", "org.mate.ScreenSaver"),
        ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver", "org.xfce.ScreenSaver"),
    ):
        if demo():
            demo_log.append("заблокировать экран")
            return
        if not dbus.available(dest):
            continue
        try:
            dbus.call(dest, path, iface, "Lock", *(("s", ("",)) if "cinnamon" in dest else (None, ())))
            return
        except Fail:
            continue
    for tool in ("hyprlock", "swaylock", "waylock", "i3lock", "xlock"):
        if has(tool):
            spawn([tool])
            return
    if has("loginctl"):
        run("loginctl", "lock-session")
        return
    raise Fail("Не нашёл, чем заблокировать экран")


def logout() -> None:
    de = desktop()
    if de == "kde":
        try:
            dbus.call("org.kde.Shutdown", "/Shutdown", "org.kde.Shutdown", "logout")
        except Fail:
            dbus.call("org.kde.ksmserver", "/KSMServer", "org.kde.KSMServerInterface", "logout", "iii", (0, 0, 0))
    elif de in ("gnome", "budgie"):
        dbus.call("org.gnome.SessionManager", "/org/gnome/SessionManager", "org.gnome.SessionManager", "Logout", "u", (1,))
    elif de == "xfce":
        run("xfce4-session-logout", "--logout")
    elif de == "hyprland":
        from .windows import hypr

        hypr("exit")
    elif de == "sway":
        run("swaymsg", "exit")
    elif de == "i3":
        run("i3-msg", "exit")
    elif has("loginctl"):
        run("loginctl", "terminate-session", os.environ.get("XDG_SESSION_ID", ""))
    else:
        raise Fail("Не знаю, как завершить сеанс в этом окружении")


# --- яркость ----------------------------------------------------------------


def _backlight() -> Path:
    found = sorted(Path("/sys/class/backlight").glob("*")) if Path("/sys/class/backlight").exists() else []
    if not found:
        raise Fail("У этого экрана нельзя менять яркость программно: обычно это доступно только на ноутбуках")
    return found[0]


def brightness() -> int:
    dev = _backlight()
    return round(int((dev / "brightness").read_text()) / int((dev / "max_brightness").read_text()) * 100)


def set_brightness(value: int) -> int:
    value = max(1, min(100, int(value)))
    if demo():
        demo_log.append(f"яркость {value}%")
        return value
    dev = _backlight()
    raw = max(1, round(int((dev / "max_brightness").read_text()) * value / 100))
    try:  # logind меняет яркость без прав root и без сторонних программ
        dbus.call(
            "org.freedesktop.login1", "/org/freedesktop/login1/session/auto", "org.freedesktop.login1.Session",
            "SetBrightness", "ssu", ("backlight", dev.name, raw), bus="SYSTEM",
        )
    except Fail:
        tool = need("brightnessctl", "light", what="Яркость экрана")
        run(*([tool, "set", f"{value}%"] if tool == "brightnessctl" else [tool, "-S", str(value)]))
    return value


# --- сеть -------------------------------------------------------------------


def wifi(on: bool) -> None:
    if has("nmcli") or demo():
        run("nmcli", "radio", "wifi", "on" if on else "off")
    elif has("rfkill"):
        run("rfkill", "unblock" if on else "block", "wifi")
    else:
        need("nmcli", what="Управление Wi-Fi")


def bluetooth(on: bool) -> None:
    if has("rfkill") or demo():
        run("rfkill", "unblock" if on else "block", "bluetooth")
        if on and has("bluetoothctl"):
            run("bluetoothctl", "power", "on", check=False)
    else:
        need("bluetoothctl", what="Управление Bluetooth")
        run("bluetoothctl", "power", "on" if on else "off")


def airplane(on: bool) -> None:
    if has("nmcli") or demo():
        run("nmcli", "radio", "all", "off" if on else "on")
    else:
        need("rfkill", what="Режим полёта")
        run("rfkill", "block" if on else "unblock", "all")


# --- внешний вид и уведомления ----------------------------------------------


def theme(dark: bool) -> None:
    de = desktop()
    if de == "kde":
        need("plasma-apply-colorscheme", what="Смена темы")
        run("plasma-apply-colorscheme", "BreezeDark" if dark else "BreezeLight")
        return
    need("gsettings", what="Смена темы")
    run("gsettings", "set", "org.gnome.desktop.interface", "color-scheme", "prefer-dark" if dark else "prefer-light")
    if de == "cinnamon":
        run("gsettings", "set", "org.x.apps.portal", "color-scheme", "prefer-dark" if dark else "prefer-light", check=False)


def night_light(on: bool) -> None:
    de = desktop()
    if demo():
        demo_log.append(f"ночной свет {'вкл' if on else 'выкл'}")
        return
    if de == "kde":
        dbus.call(
            "org.kde.kglobalaccel", "/component/kwin", "org.kde.kglobalaccel.Component", "invokeShortcut", "s",
            ("Toggle Night Color",),
        )
    elif de in ("gnome", "budgie", "cinnamon") and has("gsettings"):
        schema = "org.cinnamon.settings-daemon.plugins.color" if de == "cinnamon" else "org.gnome.settings-daemon.plugins.color"
        run("gsettings", "set", schema, "night-light-enabled", "true" if on else "false")
    elif has("hyprsunset") and de == "hyprland":
        run("pkill", "-x", "hyprsunset", check=False)
        if on:
            spawn(["hyprsunset", "-t", "4000"])
    elif has("gammastep") or has("redshift"):
        tool = "gammastep" if has("gammastep") else "redshift"
        run(tool, *(["-P", "-O", "4000"] if on else ["-x"]))
    else:
        need("gammastep", what="Ночной свет")


def do_not_disturb(on: bool) -> None:
    de = desktop()
    if demo():
        demo_log.append(f"не беспокоить {'вкл' if on else 'выкл'}")
        return
    if has("dunstctl") and dbus_owner_is("dunst"):
        run("dunstctl", "set-paused", "true" if on else "false")
    elif has("swaync-client") and dbus_owner_is("swaync"):
        run("swaync-client", "--dnd-on" if on else "--dnd-off")
    elif has("makoctl") and dbus_owner_is("mako"):
        run("makoctl", "mode", "-a" if on else "-r", "dnd")
    elif de in ("gnome", "budgie"):
        run("gsettings", "set", "org.gnome.desktop.notifications", "show-banners", "false" if on else "true")
    elif de == "cinnamon":
        run("gsettings", "set", "org.cinnamon.desktop.notifications", "display-notifications", "false" if on else "true")
    elif de == "xfce":
        run("xfconf-query", "-c", "xfce4-notifyd", "-p", "/do-not-disturb", "-n", "-t", "bool", "-s", "true" if on else "false")
    elif de == "kde":
        _kde_dnd(on)
    else:
        raise Fail("В этом окружении не умею управлять режимом «Не беспокоить»")


def dbus_owner_is(name: str) -> bool:
    try:
        info = dbus.call(
            "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications",
            "GetServerInformation",
        )
        return name in str(info[0]).lower()
    except Fail:
        return False


_kde_dnd_conn = None


def _kde_dnd(on: bool) -> None:
    """Plasma снимает запрет уведомлений, как только закрылось соединение, которое его поставило."""
    global _kde_dnd_conn
    if on and _kde_dnd_conn is None:
        conn = dbus.connect()
        try:
            dbus.call(
                "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications",
                "Inhibit", "ssa{sv}", ("jarvis-linux", "Не беспокоить", {}), conn=conn,
            )
        except Fail:
            conn.close()
            raise
        _kde_dnd_conn = conn
    elif not on and _kde_dnd_conn is not None:
        _kde_dnd_conn.close()
        _kde_dnd_conn = None


def notify(title: str, body: str = "", urgent: bool = False) -> None:
    hints = {"urgency": ("y", 2 if urgent else 1), "desktop-entry": ("s", "jarvis-linux")}
    dbus.call(
        "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications", "Notify",
        "susssasa{sv}i", ("Jarvis", 0, "jarvis-linux", title, body, [], hints, 0 if urgent else -1),
    )
