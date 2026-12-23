"""Буфер обмена в X11 и Wayland."""

from __future__ import annotations

import logging
import select
import socket
import subprocess
import threading
import time
from typing import Callable

from . import Fail, child_env, dbus, demo, demo_log, desktop, has, need, run, wayland, x11

log = logging.getLogger("jarvis")
SECRET = "x-kde-passwordManagerHint"  # так менеджеры паролей помечают скопированный пароль
KLIPPER = ("org.kde.klipper", "/klipper", "org.kde.klipper.klipper")
_passing: dict[str, float] = {}  # свои временные записи, которым не место в истории


def read() -> str:
    if wayland() and has("wl-paste"):
        return run("wl-paste", "--no-newline", "--type", "text", check=False)
    if has("xclip"):
        return run("xclip", "-selection", "clipboard", "-o", check=False)
    if has("xsel"):
        return run("xsel", "--clipboard", "--output", check=False)
    try:
        body = dbus.call(*KLIPPER, "getClipboardContents")
        return body[0] if body else ""
    except Fail:
        need("wl-paste" if wayland() else "xclip", what="Буфер обмена")
    return ""


def write(text: str, passing: bool = False) -> None:
    """passing — запись нужна на мгновение, чтобы вставить текст, в историю она не попадёт."""
    if passing:
        _passing[text] = time.monotonic() + 3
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
            dbus.call(*KLIPPER, "setClipboardContents", "s", (text,))
            return
        except Fail:
            need("wl-copy" if wayland() else "xclip", what="Буфер обмена")
    # Эти программы остаются в фоне, чтобы отдавать содержимое, поэтому ждать их вывода нельзя.
    proc = subprocess.Popen(
        argv, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=child_env(),
        start_new_session=True,
    )
    proc.communicate(text.encode(), timeout=5)


# --- наблюдение -------------------------------------------------------------


def watch(on_text: Callable[[str], None]) -> tuple[str, Callable[[], None]]:
    """Сообщает о каждом скопированном тексте. Возвращает, откуда он берётся, и как прекратить."""

    def got(text: str) -> None:
        now = time.monotonic()
        for old in [t for t, until in _passing.items() if until < now]:
            del _passing[old]
        if text and text not in _passing:
            on_text(text)

    if desktop() == "kde" and _klipper_tells():
        return KLIPPER[0], _watch_klipper(got)
    if wayland():
        if desktop() == "gnome":
            raise Fail("GNOME не показывает программам чужой буфер обмена, поэтому историю вести не получится")
        need("wl-paste", what="История буфера")
        return "wl-paste", _watch_wl(got)
    if x11():
        return "X11", _watch_x11(got)
    raise Fail("Нет графического сеанса")


def _klipper_tells() -> bool:
    """Сообщает ли Klipper об изменениях. В Plasma 5 не сообщал. Если он ещё не запустился, то дождёмся его."""
    try:
        return "clipboardHistoryUpdated" in dbus.call(KLIPPER[0], KLIPPER[1], "org.freedesktop.DBus.Introspectable", "Introspect")[0]
    except Fail:
        return True


def trouble(source: str) -> str:
    """Почему история может не пополняться, хотя наблюдение включено."""
    if source == KLIPPER[0] and not dbus.available(source):
        return "Виджет «Буфер обмена» в системном лотке KDE выключен, поэтому история не пополняется. Включите его в настройках лотка."
    return ""


def _watch_klipper(got: Callable[[str], None]) -> Callable[[], None]:
    """Klipper сам пропускает пароли из менеджеров паролей."""
    from jeepney import MatchRule

    from .kwin import Listener

    def signal(name: str, body: tuple) -> None:
        if name != "clipboardHistoryUpdated":
            return
        try:
            reply = dbus.call(*KLIPPER, "getClipboardContents")
        except Fail as exc:
            log.debug("буфер не прочитан: %s", exc)
            return
        if reply and not reply[0].startswith("▨ "):  # так Klipper подписывает картинки
            got(reply[0])

    rule = MatchRule(type="signal", sender="org.kde.klipper", interface="org.kde.klipper.klipper", member="clipboardHistoryUpdated")
    return Listener(signal, rule).close


def _watch_wl(got: Callable[[str], None]) -> Callable[[], None]:
    proc = subprocess.Popen(["wl-paste", "--watch", "echo"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=child_env())
    time.sleep(0.3)
    if proc.poll() is not None:
        raise Fail("Окружение не показывает программам чужой буфер обмена: " + (proc.stderr.read().strip().splitlines() or ["wl-paste завершился"])[-1])

    def loop() -> None:
        for _ in proc.stdout:
            try:
                types = run("wl-paste", "--list-types", check=False)
                if "text" in types and SECRET not in types:
                    got(run("wl-paste", "--no-newline", "--type", "text", check=False))
            except Fail as exc:
                log.debug("буфер не прочитан: %s", exc)

    threading.Thread(target=loop, name="clipboard", daemon=True).start()
    return proc.terminate


def _watch_x11(got: Callable[[str], None]) -> Callable[[], None]:
    from Xlib import X
    from Xlib.display import Display
    from Xlib.ext import xfixes

    display = Display()
    if not display.has_extension("XFIXES"):
        raise Fail("У X-сервера нет расширения XFIXES")
    display.xfixes_query_version()
    window = display.screen().root.create_window(0, 0, 1, 1, 0, X.CopyFromParent, event_mask=X.PropertyChangeMask)
    board, targets, utf8, secret, incr, place = (
        display.intern_atom(n) for n in ("CLIPBOARD", "TARGETS", "UTF8_STRING", SECRET, "INCR", "JARVIS_CLIPBOARD")
    )
    display.xfixes_select_selection_input(window, board, xfixes.XFixesSetSelectionOwnerNotifyMask)
    display.flush()
    wake, woken = socket.socketpair()

    def loop() -> None:
        while True:
            if not display.pending_events():
                if woken in select.select([display, woken], [], [])[0]:
                    display.close()
                    return
                continue
            event = display.next_event()
            if event.type == display.extension_event.SetSelectionOwnerNotify[0]:
                if event.owner.id if hasattr(event.owner, "id") else event.owner:
                    window.convert_selection(board, targets, place, X.CurrentTime)
            elif event.type == X.SelectionNotify and event.property != X.NONE:
                prop = window.get_full_property(event.property, X.AnyPropertyType)
                window.delete_property(event.property)
                if prop and event.target == targets:
                    if utf8 in prop.value and secret not in prop.value:
                        window.convert_selection(board, utf8, place, X.CurrentTime)
                elif prop and prop.property_type != incr:  # INCR — очень длинный текст, такой не храним
                    got(bytes(prop.value).decode(errors="replace") if not isinstance(prop.value, str) else prop.value)
            display.flush()

    def guarded() -> None:
        try:
            loop()
        except Exception:
            log.warning("наблюдение за буфером обмена прервалось", exc_info=True)

    threading.Thread(target=guarded, name="clipboard", daemon=True).start()
    return lambda: wake.send(b"1")
