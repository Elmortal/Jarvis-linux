"""Клавиши и мышь через сам KWin: протокол org_kde_kwin_fake_input, без пароля и /dev/uinput.

С Plasma 6.8 он открыт обычным программам. В прежних версиях KWin его просто не показывает,
тогда open_input() возвращает None и работает /dev/uinput. Библиотека Wayland не нужна:
из протокола требуются только подключение, список объектов и сами нажатия.
"""

from __future__ import annotations

import os
import select
import socket
import struct
import time
from pathlib import Path

INTERFACE = "org_kde_kwin_fake_input"
# Номера запросов в порядке их описания в fake-input.xml
AUTH, BUTTON, AXIS, MOVE_TO, KEY, KEYSYM = 0, 2, 3, 9, 10, 12
WHEEL = 15.0  # один щелчок колеса в единицах Wayland


def _string(text: str) -> bytes:
    raw = text.encode() + b"\0"
    return struct.pack("=I", len(raw)) + raw + b"\0" * (-len(raw) % 4)


def _fixed(value: float) -> bytes:
    return struct.pack("=i", round(value * 256))


def socket_path() -> Path | None:
    name = os.environ.get("WAYLAND_DISPLAY") or "wayland-0"
    base = os.environ.get("XDG_RUNTIME_DIR")
    path = Path(name) if name.startswith("/") else Path(base) / name if base else None
    return path if path and path.exists() else None


class FakeInput:
    kind = "kwin"

    def __init__(self, path: Path):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(3)
        self.sock.connect(str(path))
        self.data = b""
        self.last_id = 1  # 1 — сам дисплей
        self.version = 0
        try:
            registry = self._id()
            self._send(1, 1, struct.pack("=I", registry))
            found = {}
            for obj, op, body in self._sync():
                if obj == registry and op == 0:
                    name, size = struct.unpack_from("=II", body)
                    if body[8 : 8 + size - 1].decode(errors="replace") == INTERFACE:
                        found = {"name": name, "version": struct.unpack_from("=I", body, 8 + size + (-size % 4))[0]}
            if found and found["version"] >= 4:  # раньше не было клавиатуры
                self.version = min(found["version"], 6)
                self.device = self._id()
                self._send(registry, 0, struct.pack("=I", found["name"]) + _string(INTERFACE) + struct.pack("=II", self.version, self.device))
                self._send(self.device, AUTH, _string("Jarvis") + _string("Печать, клавиши и мышь по команде пользователя"))
                self._sync()
        except BaseException:
            self.close()
            raise
        if not self.version:
            self.close()

    def close(self) -> None:
        self.sock.close()

    def _id(self) -> int:
        self.last_id += 1
        return self.last_id

    def _send(self, obj: int, op: int, body: bytes = b"") -> None:
        self.sock.sendall(struct.pack("=II", obj, (8 + len(body)) << 16 | op) + body)

    def _events(self):
        while len(self.data) >= 8:
            obj, head = struct.unpack_from("=II", self.data)
            size = head >> 16
            if size < 8 or len(self.data) < size:
                break
            body, self.data = self.data[8:size], self.data[size:]
            if obj == 1 and head & 0xFFFF == 0:
                raise OSError("KWin отказал: " + body[12:].split(b"\0")[0].decode(errors="replace"))
            yield obj, head & 0xFFFF, body

    def _read(self) -> None:
        got = self.sock.recv(65536)
        if not got:
            raise OSError("KWin закрыл соединение")
        self.data += got

    def _sync(self) -> list:
        """Ждёт, пока KWin обработает всё отправленное."""
        done = self._id()
        self._send(1, 0, struct.pack("=I", done))
        out = []
        while True:
            for event in self._events():
                if event[0] == done:
                    return out
                out.append(event)
            self._read()

    def _request(self, op: int, body: bytes) -> None:
        # Входящие события не нужны, но если их не забирать, KWin отключит нас за переполнение
        while select.select([self.sock], [], [], 0)[0]:
            self._read()
        for _ in self._events():
            pass
        self._send(self.device, op, body)

    # --- то же, что умеют остальные устройства в keys.py

    def key(self, code: int, down: bool) -> None:
        self._request(BUTTON if code >= 0x110 else KEY, struct.pack("=II", code, int(down)))

    def move(self, x: float, y: float) -> None:
        self._request(MOVE_TO, _fixed(x) + _fixed(y))

    def scroll(self, clicks: int) -> None:
        for _ in range(abs(clicks)):
            self._request(AXIS, struct.pack("=I", 0) + _fixed(-WHEEL if clicks > 0 else WHEEL))
            time.sleep(0.01)

    @property
    def can_type(self) -> bool:
        return self.version >= 6

    def text(self, text: str) -> None:
        """Печатает любые буквы, какой бы ни была раскладка."""
        for char in text:
            sym = {"\n": 0xFF0D, "\t": 0xFF09}.get(char) or (ord(char) if 0x20 <= ord(char) < 0x100 else 0x01000000 | ord(char))
            sym = _CYRILLIC.get(char, sym)
            self._request(KEYSYM, struct.pack("=II", sym, 1))
            self._request(KEYSYM, struct.pack("=II", sym, 0))
            time.sleep(0.008)
        self._sync()


# У русских букв в раскладках свои коды (KOI8-R + 0x600), по ним KWin находит клавишу
_CYRILLIC = {}
for _code in [*range(0xC0, 0x100), 0xA3, 0xB3]:
    _CYRILLIC[bytes([_code]).decode("koi8-r")] = 0x600 + _code


def open_input() -> FakeInput | None:
    path = socket_path()
    if path is None:
        return None
    try:
        device = FakeInput(path)
    except (OSError, struct.error, ValueError):
        return None
    return device if device.version else None
