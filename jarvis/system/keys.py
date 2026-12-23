"""Нажатия клавиш и мышь.

Основной способ — /dev/uinput: виртуальная клавиатура на уровне ядра. Он одинаково
работает в X11 и в любом Wayland-окружении, но требует доступа к устройству (его выдаёт
правило udev из установщика). В Plasma 6.8 и новее доступ не нужен: клавиши принимает
сам KWin. Если доступа нет, в X11 используем расширение XTEST.
"""

from __future__ import annotations

import fcntl
import os
import struct
import threading
import time
from typing import Callable

from . import Fail, clipboard, demo, demo_log, has, kwin_input, run, wayland, x11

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
    "numlock": 69, "scrolllock": 70, "pause": 119, "<": 86, "rightctrl": 97, "rightshift": 54, "altgr": 100, "rightsuper": 126,
    "num0": 82, "num1": 79, "num2": 80, "num3": 81, "num4": 75, "num5": 76, "num6": 77, "num7": 71, "num8": 72, "num9": 73,
    "num.": 83, "numenter": 96, "num/": 98, "num*": 55, "numminus": 74, "numplus": 78,
    **{f"f{n}": 170 + n for n in range(13, 25)},
}
_BUTTONS = {"left": 0x110, "right": 0x111, "middle": 0x112, "side": 0x113, "extra": 0x114}
_EV_SYN, _EV_KEY, _EV_REL, _EV_ABS = 0, 1, 2, 3
_REL_WHEEL = 8
_ABS_MAX = 65535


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


# Макрос может содержать любую клавишу, кроме тех, на которые systemd отвечает выключением и сном
_POWER = {116, 142, 143, 205}


class _Uinput:
    kind = "uinput"

    def __init__(self, tablet: bool = False):
        fd = os.open("/dev/uinput", os.O_WRONLY | os.O_NONBLOCK)
        limits = [0] * 256  # четыре таблицы по 64 оси: максимум, минимум и две погрешности
        try:
            fcntl.ioctl(fd, 0x40045564, _EV_KEY)
            if tablet:  # указатель с координатами, как в виртуальных машинах
                name, codes = b"Jarvis virtual pointer", _BUTTONS.values()
                fcntl.ioctl(fd, 0x40045564, _EV_ABS)
                for axis in (0, 1):
                    fcntl.ioctl(fd, 0x40045567, axis)
                    limits[axis] = _ABS_MAX
            else:
                name, codes = b"Jarvis virtual keyboard", [*(set(range(1, 249)) - _POWER), *_BUTTONS.values()]
                fcntl.ioctl(fd, 0x40045564, _EV_REL)
                for rel in (0, 1, _REL_WHEEL):
                    fcntl.ioctl(fd, 0x40045566, rel)
            for code in codes:
                fcntl.ioctl(fd, 0x40045565, code)
            os.write(fd, struct.pack("80sHHHHi256i", name, 3, 0x1D6B, 0x0105 if tablet else 0x0104, 1, 0, *limits))
            fcntl.ioctl(fd, 0x5501)
        except BaseException:
            os.close(fd)
            raise
        self.fd = fd
        self.tablet: _Uinput | None = None
        time.sleep(0.4)  # композитору нужно время, чтобы заметить новую клавиатуру

    def close(self) -> None:
        if self.tablet:
            self.tablet.close()
        os.close(self.fd)

    def emit(self, kind: int, code: int, value: int) -> None:
        os.write(self.fd, struct.pack("llHHi", 0, 0, kind, code, value))
        os.write(self.fd, struct.pack("llHHi", 0, 0, _EV_SYN, 0, 0))

    def key(self, code: int, down: bool) -> None:
        self.emit(_EV_KEY, code, int(down))

    def scroll(self, clicks: int) -> None:
        for _ in range(abs(clicks)):
            self.emit(_EV_REL, _REL_WHEEL, 1 if clicks > 0 else -1)
            time.sleep(0.01)

    def move(self, x: float, y: float, screen: list[int]) -> None:
        if self.tablet is None:
            self.tablet = _Uinput(tablet=True)
        left, top, width, height = screen
        for axis, value, start, size in ((0, x, left, width), (1, y, top, height)):
            pos = max(0, min(_ABS_MAX, round((value - start) / max(1, size) * _ABS_MAX)))
            os.write(self.tablet.fd, struct.pack("llHHi", 0, 0, _EV_ABS, axis, pos))
        os.write(self.tablet.fd, struct.pack("llHHi", 0, 0, _EV_SYN, 0, 0))


class _XTest:
    kind = "xtest"

    def __init__(self):
        from Xlib import X
        from Xlib.display import Display
        from Xlib.ext import xtest

        self.X, self.xtest, self.display = X, xtest, Display()

    def key(self, code: int, down: bool) -> None:
        if code >= 0x110:
            button = {0x110: 1, 0x111: 3, 0x112: 2, 0x113: 8, 0x114: 9}.get(code, 1)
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

    def move(self, x: float, y: float, screen: list[int]) -> None:
        self.xtest.fake_input(self.display, self.X.MotionNotify, x=int(x), y=int(y))
        self.display.sync()

    def close(self) -> None:
        self.display.close()


_device: _Uinput | _XTest | kwin_input.FakeInput | None = None
_lock = threading.RLock()


def method() -> str:
    if wayland() and not demo():
        with _lock:
            if isinstance(_device, kwin_input.FakeInput) or _open_kwin():
                return "kwin"
    if os.access("/dev/uinput", os.W_OK):
        return "uinput"
    return "xtest" if x11() else ""


def _open_kwin() -> bool:
    global _device
    device = kwin_input.open_input()
    if device:
        _device = device
    return device is not None


def _retry(fn: Callable[[], None]) -> None:
    """После перезапуска KWin прежнее соединение мертво: подключаемся ещё раз."""
    global _device
    with _lock:
        try:
            fn()
        except OSError:
            if _device:
                _device.close()
            _device = None
            try:
                fn()
            except OSError as exc:
                raise Fail(f"Виртуальная клавиатура не отвечает: {exc}") from exc


def _open():
    global _device
    if _device is None:
        kind = method()
        if not kind:
            raise Fail(
                "Нет доступа к виртуальной клавиатуре. Выполните «jarvis setup-keys» и войдите в систему заново"
            )
        try:
            if kind != "kwin":  # соединение с KWin уже открыто проверкой
                _device = _Uinput() if kind == "uinput" else _XTest()
        except Exception as exc:
            raise Fail(f"Не удалось создать виртуальную клавиатуру: {exc}") from exc
    return _device


_CODES = {code: name for name, code in reversed(list(KEYS.items())) if name != "plus"}
_SHOWN = {
    "esc": "Esc", "ctrl": "Ctrl", "shift": "Shift", "alt": "Alt", "super": "Meta", "enter": "Enter", "space": "Пробел", "tab": "Tab",
    "backspace": "Backspace", "delete": "Delete", "insert": "Insert", "capslock": "Caps Lock", "up": "↑", "down": "↓", "left": "←", "right": "→",
    "pageup": "Page Up", "pagedown": "Page Down", "home": "Home", "end": "End", "print": "Print Screen", "pause": "Pause", "menu": "Menu",
    "minus": "−", "equal": "=", "numminus": "Num −", "numplus": "Num +", "rightctrl": "Ctrl", "rightshift": "Shift", "rightsuper": "Meta", "altgr": "Alt Gr",
    "playpause": "Пауза", "next": "Следующий трек", "prev": "Предыдущий трек", "mute": "Без звука", "volumeup": "Громче", "volumedown": "Тише",
}
_MOUSE = {0x110: "левая кнопка мыши", 0x111: "правая кнопка мыши", 0x112: "колёсико", 0x113: "боковая кнопка мыши", 0x114: "вторая боковая кнопка"}
MODIFIERS = {29, 42, 56, 125, 97, 54, 100, 126}


def shown(code: int) -> str:
    """Подпись клавиши или кнопки для людей."""
    if code in _MOUSE:
        return _MOUSE[code]
    name = _CODES.get(code)
    if name is None:
        return f"клавиша {code}"
    return _SHOWN.get(name) or (f"Num {name[3:].title()}" if name.startswith("num") and name != "numlock" else name.upper() if len(name) < 4 else name.title())


def combo(text: str) -> str:
    """Приводит сочетание к одному виду: «Shift + CTRL + t» → «ctrl+shift+t»."""
    codes = parse(text)
    order = [29, 97, 56, 100, 42, 54, 125, 126]
    main = [c for c in codes if c not in MODIFIERS]
    if len(main) != 1:
        raise Fail("В сочетании должна быть одна обычная клавиша, например ctrl+alt+k или f6")
    same = {97: 29, 54: 42, 126: 125}
    mods = sorted({same.get(c, c) for c in codes if c in MODIFIERS}, key=order.index)
    return "+".join(_CODES[c] for c in (*mods, main[0]))


def press(combo: str, times: int = 1) -> None:
    codes = parse(combo)
    if demo():
        demo_log.append(f"клавиши {combo}" + (f" ×{times}" if times > 1 else ""))
        return

    def go() -> None:
        dev = _open()
        for _ in range(max(1, min(times, 50))):
            for code in codes:
                dev.key(code, True)
            time.sleep(0.03)
            for code in reversed(codes):
                dev.key(code, False)
            time.sleep(0.03)

    _retry(go)


def click(button: str = "left") -> None:
    if demo():
        demo_log.append(f"мышь {button}")
        return
    if button not in _BUTTONS:
        raise Fail(f"Не знаю кнопку мыши «{button}»")

    def go() -> None:
        dev = _open()
        dev.key(_BUTTONS[button], True)
        time.sleep(0.03)
        dev.key(_BUTTONS[button], False)

    _retry(go)


def scroll(clicks: int) -> None:
    if demo():
        demo_log.append(f"прокрутка {clicks}")
        return
    _retry(lambda: _open().scroll(clicks))


def send(kind: str, *value, screen: list[int] | None = None) -> None:
    """Одно событие макроса: down и up с кодом клавиши, move с координатами, wheel со щелчками."""
    if demo():
        return

    def go() -> None:
        dev = _open()
        if kind == "move":
            dev.move(*value, *([screen or [0, 0, 1920, 1080]] if dev.kind != "kwin" else []))
        elif kind == "wheel":
            dev.scroll(value[0])
        else:
            dev.key(value[0], kind == "down")

    _retry(go)


def type_text(text: str) -> None:
    """Печатает текст в активное окно."""
    if demo():
        demo_log.append(f"напечатать «{text}»")
        return
    if x11() and has("xdotool"):
        run("xdotool", "type", "--clearmodifiers", "--delay", "8", "--", text, timeout=60)
        return
    if method() == "kwin" and _device and _device.can_type:
        _retry(lambda: _open().text(text))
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
    clipboard.write(text, passing=True)
    time.sleep(0.15)
    press("ctrl+v")
    if old:
        time.sleep(0.4)
        clipboard.write(old, passing=True)
