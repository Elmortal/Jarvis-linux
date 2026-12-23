"""Тонкая обёртка над jeepney: D-Bus без системных библиотек."""

from __future__ import annotations

import threading
from typing import Any

from jeepney import DBusAddress, MessageType, new_method_call
from jeepney.io.blocking import open_dbus_connection

from . import Fail, demo, demo_log

_local = threading.local()


def connect(bus: str = "SESSION"):
    """Отдельное соединение. Нужно там, где запрос действует, пока жив тот, кто его сделал."""
    try:
        return open_dbus_connection(bus=bus, enable_fds=False)
    except Exception as exc:  # нет шины: нет сеанса, контейнер, чистая консоль
        raise Fail(f"Нет связи с D-Bus ({'системной' if bus == 'SYSTEM' else 'пользовательской'} шиной)") from exc


def _connection(bus: str):
    conn = getattr(_local, bus, None)
    if conn is None:
        conn = connect(bus)
        setattr(_local, bus, conn)
    return conn


def call(
    dest: str, path: str, iface: str, method: str, sig: str | None = None, args: tuple = (),
    bus: str = "SESSION", timeout: float = 4, conn: Any = None,
) -> tuple:
    if demo():
        demo_log.append(f"dbus {dest} {iface}.{method} {args if args else ''}".strip())
        return ()
    conn = conn or _connection(bus)
    msg = new_method_call(DBusAddress(path, bus_name=dest, interface=iface), method, sig, args)
    try:
        reply = conn.send_and_get_reply(msg, timeout=timeout)
    except TimeoutError:
        raise Fail(f"{dest} не отвечает") from None
    except (OSError, EOFError) as exc:
        setattr(_local, bus, None)  # шина перезапустилась — подключимся заново в следующий раз
        raise Fail("Связь с D-Bus прервалась") from exc
    if reply.header.message_type == MessageType.error:
        name = reply.header.fields.get(4, "")
        detail = reply.body[0] if reply.body and isinstance(reply.body[0], str) else name
        raise Fail(f"{dest}: {detail}")
    return reply.body


def get(dest: str, path: str, iface: str, prop: str, bus: str = "SESSION") -> Any:
    body = call(dest, path, "org.freedesktop.DBus.Properties", "Get", "ss", (iface, prop), bus)
    return body[0][1] if body else None


def names(bus: str = "SESSION") -> list[str]:
    body = call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", bus=bus)
    return list(body[0]) if body else []


def available(dest: str, bus: str = "SESSION") -> bool:
    try:
        return dest in names(bus)
    except Fail:
        return False
