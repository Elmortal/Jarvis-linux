"""Буфер обмена в X11 и Wayland."""

from __future__ import annotations

import subprocess

from . import Fail, child_env, dbus, demo, demo_log, has, need, run, wayland


def read() -> str:
    if wayland() and has("wl-paste"):
        return run("wl-paste", "--no-newline", "--type", "text", check=False)
    if has("xclip"):
        return run("xclip", "-selection", "clipboard", "-o", check=False)
    if has("xsel"):
        return run("xsel", "--clipboard", "--output", check=False)
    try:
        body = dbus.call("org.kde.klipper", "/klipper", "org.kde.klipper.klipper", "getClipboardContents")
        return body[0] if body else ""
    except Fail:
        need("wl-paste" if wayland() else "xclip", what="Буфер обмена")
    return ""


def write(text: str) -> None:
    if demo():
        demo_log.append(f"скопировать «{text[:60]}»")
        return
    argv = None
    if wayland() and has("wl-copy"):
        argv = ["wl-copy"]
    elif has("xclip"):
        argv = ["xclip", "-selection", "clipboard", "-i"]
    elif has("xsel"):
        argv = ["xsel", "--clipboard", "--input"]
    if argv is None:
        try:
            dbus.call("org.kde.klipper", "/klipper", "org.kde.klipper.klipper", "setClipboardContents", "s", (text,))
            return
        except Fail:
            need("wl-copy" if wayland() else "xclip", what="Буфер обмена")
    # Эти программы остаются в фоне, чтобы отдавать содержимое, поэтому ждать их вывода нельзя.
    proc = subprocess.Popen(
        argv, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=child_env(),
        start_new_session=True,
    )
    proc.communicate(text.encode(), timeout=5)
