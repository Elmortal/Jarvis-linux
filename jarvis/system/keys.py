"""Нажатия клавиш и мышь.

Основной способ — /dev/uinput: виртуальная клавиатура на уровне ядра. Он одинаково
работает в X11 и в любом Wayland-окружении, но требует доступа к устройству (его выдаёт
правило udev из установщика). Если доступа нет, в X11 используем расширение XTEST.
"""

from __future__ import annotations

import fcntl
import os
import struct
import threading
import time

from . import Fail, clipboard, demo, demo_log, has, run, x11

KEYS = {
    "esc": 1, "1": 2, "2": 3, "3": 4, "4": 5, "5": 6, "6": 7, "7": 8, "8": 9, "9": 10, "0": 11,
    "minus": 12, "equal": 13, "plus": 13, "backspace": 14, "tab": 15, "q": 16, "w": 17, "e": 18, "r": 19, "t": 20,
    "y": 21, "u": 22, "i": 23, "o": 24, "p": 25, "[": 26, "]": 27, "enter": 28, "ctrl": 29, "a": 30,
    "s": 31, "d": 32, "f": 33, "g": 34, "h": 35, "j": 36, "k": 37, "l": 38, ";": 39, "'": 40, "`": 41,
    "shift": 42, "\\": 43, "z": 44, "x": 45, "c": 46, "v": 47, "b": 48, "n": 49, "m": 50, ",": 51,
    ".": 52, "/": 53, "alt": 56, "space": 57, "capslock": 58, "f1": 59, "f2": 60, "f3": 61, "f4": 62,
    "f5": 63, "f6": 64, "f7": 65, "f8": 66, "f9": 67, "f10": 68, "f11": 87, "f12": 88, "home": 102,
    "up": 103, "pageup": 104, "left": 105, "right": 106, "end": 107, "down": 108, "pagedown": 109,
    "insert": 110, "delete": 111, "mute": 113, "volumedown": 114, "volumeup": 115, "super": 125,
    "win": 125, "menu": 127, "playpause": 164, "next": 163, "prev": 165, "print": 99,
}
_BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112}
_EV_SYN, _EV_KEY, _EV_REL = 0, 1, 2
_REL_WHEEL = 8


def parse(combo: str) -> list[int]:
    codes = []
    for part in combo.lower().replace(" ", "").split("+"):
        part = {"control": "ctrl", "meta": "super", "return": "enter", "escape": "esc", "del": "delete",
                "pgup": "pageup", "pgdn": "pagedown", "": "plus"}.get(part, part)
        if part not in KEYS:
            raise Fail(f"Не знаю клавишу «{part}»")
        if KEYS[part] not in codes:
            codes.append(KEYS[part])
    return codes


class _Uinput:
    def __init__(self):
        fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
        try:
            fcntl.ioctl(fd, 0x40045564, _EV_KEY)
            fcntl.ioctl(fd, 0x40045564, _EV_REL)
            for code in (*set(KEYS.values()), *_BUTTONS.values()):
                fcntl.ioctl(fd, 0x40045565, code)
            for rel in (0, 1, _REL_WHEEL):
                fcntl.ioctl(fd, 0x40045566, rel)
            os.write(fd, struct.pack("80sHHHHi", b"Jarvis virtual keyboard", 3, 0x1D6B, 0x0104, 1, 0) + bytes(1024))
            fcntl.ioctl(fd, 0x5501)
        except BaseException:
            os.close(fd)
            raise
        self.fd = fd
        time.sleep(0.4)  # композитору нужно время, чтобы заметить новую клавиатуру

    def emit(self, kind: int, code: int, value: int) -> None:
        os.write(self.fd, struct.pack("llHHi", 0, 0, kind, code, value))
        os.write(self.fd, struct.pack("llHHi", 0, 0, _EV_SYN, 0, 0))

    def key(self, code: int, down: bool) -> None:
        self.emit(_EV_KEY, code, int(down))

    def scroll(self, clicks: int) -> None:
        for _ in range(abs(clicks)):
            self.emit(_EV_REL, _REL_WHEEL, 1 if clicks > 0 else -1)
            time.sleep(0.01)


class _XTest:
    def __init__(self):
        from Xlib import X
        from Xlib.display import Display
        from Xlib.ext import xtest

        self.X, self.xtest, self.display = X, xtest, Display()

    def key(self, code: int, down: bool) -> None:
        if code >= 0x110:
            button = {0x110: 1, 0x111: 3, 0x112: 2}[code]
            self.xtest.fake_input(self.display, self.X.ButtonPress if down else self.X.ButtonRelease, button)
        else:  # коды X11 — это коды ядра плюс 8
            self.xtest.fake_input(self.display, self.X.KeyPress if down else self.X.KeyRelease, code + 8)
        self.display.sync()

    def scroll(self, clicks: int) -> None:
        button = 4 if clicks > 0 else 5
        for _ in range(abs(clicks)):
            self.xtest.fake_input(self.display, self.X.ButtonPress, button)
            self.xtest.fake_input(self.display, self.X.ButtonRelease, button)
        self.display.sync()


_device: _Uinput | _XTest | None = None
_lock = threading.Lock()


def method() -> str:
    if os.access("/dev/uinput", os.W_OK):
        return "uinput"
    return "xtest" if x11() else ""


def _open():
    global _device
    if _device is None:
        kind = method()
        if not kind:
            raise Fail(
                "Нет доступа к виртуальной клавиатуре. Выполните «jarvis setup-keys» и войдите в систему заново"
            )
        try:
            _device = _Uinput() if kind == "uinput" else _XTest()
        except Exception as exc:
            raise Fail(f"Не удалось создать виртуальную клавиатуру: {exc}") from exc
    return _device


def press(combo: str, times: int = 1) -> None:
    codes = parse(combo)
    if demo():
        demo_log.append(f"клавиши {combo}" + (f" ×{times}" if times > 1 else ""))
        return
    with _lock:
        dev = _open()
        for _ in range(max(1, min(times, 50))):
            for code in codes:
                dev.key(code, True)
            time.sleep(0.03)
            for code in reversed(codes):
                dev.key(code, False)
            time.sleep(0.03)


def click(button: str = "left") -> None:
    if demo():
        demo_log.append(f"мышь {button}")
        return
    with _lock:
        dev = _open()
        dev.key(_BUTTONS[button], True)
        time.sleep(0.03)
        dev.key(_BUTTONS[button], False)


def scroll(clicks: int) -> None:
    if demo():
        demo_log.append(f"прокрутка {clicks}")
        return
    with _lock:
        _open().scroll(clicks)


def type_text(text: str) -> None:
    """Печатает текст в активное окно."""
    if demo():
        demo_log.append(f"напечатать «{text}»")
        return
    if x11() and has("xdotool"):
        run("xdotool", "type", "--clearmodifiers", "--delay", "8", "--", text, timeout=60)
        return
    if not x11() and has("wtype"):
        try:
            run("wtype", "--", text, timeout=60)
            return
        except Fail:
            pass  # GNOME и KDE не поддерживают протокол wtype — вставим через буфер
    # Универсальный путь: буфер обмена и Ctrl+V. Прежнее содержимое возвращаем.
    try:
        old = clipboard.read()
    except Fail:
        old = ""
    clipboard.write(text)
    time.sleep(0.15)
    press("ctrl+v")
    if old:
        time.sleep(0.4)
        clipboard.write(old)
