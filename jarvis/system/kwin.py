"""Связь с KDE Plasma: скрипты внутри KWin и сообщения от него по D-Bus."""

from __future__ import annotations

import json
import logging
import tempfile
import threading
import time
from pathlib import Path
from typing import Callable

from jeepney import HeaderFields, MatchRule, MessageFlag, MessageType, new_error, new_method_return
from jeepney.bus_messages import message_bus

from . import Fail, dbus

log = logging.getLogger("jarvis")
PATH, IFACE = "/jarvis", "org.jarvis.Linux"
_SCRIPTING = ("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting")


def load_script(name: str, code: str) -> None:
    """Запускает скрипт внутри KWin. Он работает, пока его не выгрузят."""
    unload_script(name)
    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as fh:
        fh.write(code)
    try:
        body = dbus.call(*_SCRIPTING, "loadScript", "ss", (fh.name, name))
        if not body:
            return
        for path in (f"/Scripting/Script{body[0]}", f"/{body[0]}"):  # Plasma 6 и Plasma 5
            try:
                dbus.call("org.kde.KWin", path, "org.kde.kwin.Script", "run")
                return
            except Fail as exc:
                problem = exc
        raise problem
    finally:
        time.sleep(0.2)  # KWin читает файл в фоне уже после ответа
        Path(fh.name).unlink(missing_ok=True)


def unload_script(name: str) -> None:
    dbus.call(*_SCRIPTING, "unloadScript", "s", (name,))


class Listener:
    """Своё соединение с шиной: сюда шлют сообщения скрипты KWin, сюда приходят сигналы.

    handle(имя, аргументы) вызывается в потоке соединения.
    """

    def __init__(self, handle: Callable[[str, tuple], None], *signals: MatchRule):
        self.handle = handle
        self.conn = dbus.connect()
        self.address = self.conn.unique_name
        self._closed = False
        for rule in signals:
            self.conn.send_and_get_reply(message_bus.AddMatch(rule), timeout=4)
        self._thread = threading.Thread(target=self._loop, name="dbus", daemon=True)
        self._thread.start()

    def js(self, method: str, *args: str) -> str:
        """Вызов этого соединения из скрипта KWin."""
        return f"callDBus({', '.join([*map(json.dumps, (self.address, PATH, IFACE, method)), *args])});"

    def _loop(self) -> None:
        while not self._closed:
            try:
                msg = self.conn.receive(timeout=2)
            except TimeoutError:
                continue
            except (OSError, ValueError, EOFError):
                break
            fields = msg.header.fields
            kind, member = msg.header.message_type, fields.get(HeaderFields.member, "")
            try:
                if kind == MessageType.method_call:
                    known = fields.get(HeaderFields.interface) == IFACE
                    if not msg.header.flags & MessageFlag.no_reply_expected:
                        self.conn.send(new_method_return(msg) if known else new_error(msg, "org.freedesktop.DBus.Error.UnknownMethod"))
                    if not known:
                        continue
                elif kind != MessageType.signal:
                    continue
                self.handle(member, msg.body)
            except OSError:
                break
            except Exception:
                log.exception("сбой при обработке сообщения %s", member)

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        try:
            self.conn.sock.shutdown(2)
        except OSError:
            pass
        if threading.current_thread() is not self._thread:
            self._thread.join(3)
        self.conn.close()


def owner_changed(name: str) -> MatchRule:
    """Сигнал о том, что служба на шине появилась или пропала."""
    rule = MatchRule(type="signal", sender="org.freedesktop.DBus", interface="org.freedesktop.DBus", member="NameOwnerChanged")
    rule.add_arg_condition(0, name)
    return rule
