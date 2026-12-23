"""Клавиши, которые работают в любом окне, и наблюдение за тем, какое окно сейчас активно.

KDE: kglobalaccel и скрипт KWin (одинаково в Wayland и X11). Остальные окружения в X11: XGrabKey.
В прочих окружениях на Wayland программа не может занять клавишу сама, open_backend() вернёт None.
"""

from __future__ import annotations

import logging
import select
import socket
import threading
import time
from typing import Callable

from jeepney import MatchRule

from . import Fail, dbus, demo, desktop, keys, kwin, x11

log = logging.getLogger("jarvis")
OnPress = Callable[[str], None]
OnWindow = Callable[[str, str], None]

# --- KDE --------------------------------------------------------------------

_MODS = {29: 0x04000000, 42: 0x02000000, 56: 0x08000000, 125: 0x10000000}
_KEYPAD = 0x20000000
_QT = {
    "esc": 0x01000000, "tab": 0x01000001, "backspace": 0x01000003, "enter": 0x01000004, "insert": 0x01000006, "delete": 0x01000007,
    "pause": 0x01000008, "print": 0x01000009, "home": 0x01000010, "end": 0x01000011, "left": 0x01000012, "up": 0x01000013,
    "right": 0x01000014, "down": 0x01000015, "pageup": 0x01000016, "pagedown": 0x01000017, "capslock": 0x01000024, "numlock": 0x01000025,
    "scrolllock": 0x01000026, "menu": 0x01000055, "space": 0x20, "volumedown": 0x01000070, "mute": 0x01000071, "volumeup": 0x01000072,
    "prev": 0x01000082, "next": 0x01000083, "playpause": 0x01000086, "minus": 0x2D, "equal": 0x3D,
    **{f"f{n}": 0x01000030 + n - 1 for n in range(1, 25)},
}
_NUMPAD = {**{f"num{n}": 0x30 + n for n in range(10)}, "num.": 0x2E, "num/": 0x2F, "num*": 0x2A, "numminus": 0x2D, "numplus": 0x2B, "numenter": 0x01000005}
# С Shift клавиша даёт другой знак, а в русской раскладке без Ctrl — другую букву. KWin сравнивает
# именно знаки, поэтому одному сочетанию отвечает несколько записей.
_SHIFT = dict(zip("1234567890-=[];',./\\`", "!@#$%^&*()_+{}:\"<>?|~"))
_SHIFT_RU = dict(zip("1234567890", "!\"№;%:?*()"))
_RU = dict(zip("qwertyuiop[]asdfghjkl;'zxcvbnm,.`", "ЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮЁ"))


def qt_codes(combo: str) -> list[int]:
    codes = keys.parse(combo)
    mods = sum(_MODS[c] for c in codes if c in _MODS)
    name = combo.rsplit("+", 1)[-1]
    if name in _NUMPAD:
        return [mods | _KEYPAD | _NUMPAD[name]]
    if name in _QT and name not in ("minus", "equal"):
        return [mods | _QT[name]]
    char = {"minus": "-", "equal": "="}.get(name, name)
    out = [mods | ord(char.upper())]
    shift, ctrl = mods & _MODS[42], mods & _MODS[29]
    if shift:
        out += [(mods & ~_MODS[42]) | ord(table[char]) for table in (_SHIFT, _SHIFT_RU) if char in table]
    if not ctrl and char in _RU:
        out.append(mods | ord(_RU[char]))
    return list(dict.fromkeys(out))


class Kde:
    title = "KDE Plasma"
    COMPONENT = "jarvis-linux"

    def __init__(self, on_press: OnPress, on_window: OnWindow):
        self.on_press, self.on_window = on_press, on_window
        self.keys: dict[str, str] = {}
        self._lock = threading.RLock()
        self._listener: kwin.Listener | None = None
        rule = MatchRule(type="signal", interface="org.kde.kglobalaccel.Component", member="globalShortcutPressed",
                         path="/component/jarvis_linux")
        self._listener = kwin.Listener(self._got, rule, kwin.owner_changed("org.kde.KWin"), kwin.owner_changed("org.kde.kglobalaccel"))
        try:
            self._forget()
            self._watch()
        except Fail:
            self._listener.close()
            raise

    def _call(self, method: str, sig: str, args: tuple) -> tuple:
        return dbus.call("org.kde.kglobalaccel", "/kglobalaccel", "org.kde.KGlobalAccel", method, sig, args)

    def _forget(self) -> None:
        """Убирает клавиши, оставшиеся от прошлого запуска, если он закончился сбоем."""
        try:
            names = dbus.call("org.kde.kglobalaccel", "/component/jarvis_linux", "org.kde.kglobalaccel.Component", "shortcutNames")[0]
        except Fail:
            return  # такой записи ещё не было
        for name in names:
            self._call("unregister", "ss", (self.COMPONENT, name))

    def _watch(self) -> None:
        tell = self._listener.js("window", 'w ? String(w.resourceClass) : ""', 'w ? String(w.caption) : ""')
        kwin.load_script("jarvis-window", f"""
function tell(w) {{ {tell} }}
(workspace.windowActivated || workspace.clientActivated).connect(tell);
tell("activeWindow" in workspace ? workspace.activeWindow : workspace.activeClient);
""")

    def _got(self, name: str, body: tuple) -> None:
        if name == "window":
            self.on_window(str(body[0]), str(body[1]))
        elif name == "globalShortcutPressed":
            if body[0] == self.COMPONENT and body[1] in self.keys:
                self.on_press(body[1])
        elif name == "NameOwnerChanged" and body[2] and not body[1]:
            threading.Thread(target=self._again, args=(body[0],), daemon=True).start()

    def _again(self, service: str) -> None:
        """KWin или служба клавиш перезапустились и всё забыли."""
        time.sleep(1.5)
        try:
            if service == "org.kde.KWin":
                self._watch()
            with self._lock:
                wanted, self.keys = self.keys, {}
                self.set(wanted)
        except Fail as exc:
            log.warning("клавиши не восстановлены: %s", exc)

    def set(self, wanted: dict[str, str]) -> dict[str, str]:
        """Оставляет занятыми ровно эти сочетания. Возвращает, какие не удалось занять и почему."""
        problems = {}
        with self._lock:
            for combo in [c for c in self.keys if c not in wanted]:
                self._call("unregister", "ss", (self.COMPONENT, combo))
                del self.keys[combo]
            for combo, title in wanted.items():
                if combo in self.keys:
                    continue
                sequences = [([code, 0, 0, 0],) for code in qt_codes(combo)]
                if not self._call("globalShortcutAvailable", "(ai)s", (sequences[0], self.COMPONENT))[0]:
                    problems[combo] = "сочетание занято системой или другой программой"
                    continue
                action = [self.COMPONENT, combo, "Jarvis", title or combo]
                self._call("doRegister", "as", (action,))
                self._call("setShortcutKeys", "asa(ai)u", (action, sequences, 2 | 4))  # сразу включить, не читая старое
                self.keys[combo] = title
        return problems

    def close(self) -> None:
        try:
            self.set({})
            kwin.unload_script("jarvis-window")
        except Fail as exc:
            log.debug("клавиши не освобождены: %s", exc)
        self._listener.close()


# --- X11 --------------------------------------------------------------------


class X11:
    title = "X11"

    def __init__(self, on_press: OnPress, on_window: OnWindow):
        from Xlib import X
        from Xlib.display import Display

        self.on_press, self.on_window = on_press, on_window
        self.X, self.display = X, Display()
        self.root = self.display.screen().root
        self.active = self.display.intern_atom("_NET_ACTIVE_WINDOW")
        self.root.change_attributes(event_mask=X.PropertyChangeMask)
        self.keys: dict[str, tuple[int, int]] = {}
        self._jobs: list[tuple[dict, threading.Event, dict]] = []
        self._wake, self._woken = socket.socketpair()
        self._closed = False
        self._thread = threading.Thread(target=self._loop, name="shortcuts", daemon=True)
        self._thread.start()

    # Xlib не рассчитан на несколько потоков, поэтому всё делает один, остальные кладут ему задания

    def set(self, wanted: dict[str, str]) -> dict[str, str]:
        done, problems = threading.Event(), {}
        self._jobs.append((wanted, done, problems))
        self._wake.send(b"1")
        if not done.wait(5):
            raise Fail("X-сервер не ответил")
        return problems

    def _grab(self, wanted: dict[str, str], problems: dict[str, str]) -> None:
        from Xlib import error

        X = self.X
        locks = (0, X.LockMask, X.Mod2Mask, X.LockMask | X.Mod2Mask)  # Caps Lock и Num Lock не мешают
        for combo in [c for c in self.keys if c not in wanted]:
            code, mods = self.keys.pop(combo)
            for lock in locks:
                self.root.ungrab_key(code, mods | lock)
        for combo in wanted:
            if combo in self.keys:
                continue
            codes = keys.parse(combo)
            masks = {29: X.ControlMask, 42: X.ShiftMask, 56: X.Mod1Mask, 125: X.Mod4Mask}
            mods = sum(masks[c] for c in codes if c in masks)
            code = next(c for c in codes if c not in masks) + 8
            failed = error.CatchError(error.BadAccess)
            for lock in locks:
                self.root.grab_key(code, mods | lock, False, X.GrabModeAsync, X.GrabModeAsync, onerror=failed)
            self.display.sync()
            if failed.get_error():
                for lock in locks:
                    self.root.ungrab_key(code, mods | lock)
                problems[combo] = "сочетание занято другой программой"
            else:
                self.keys[combo] = (code, mods)
        self.display.sync()

    def _window(self) -> None:
        prop = self.root.get_full_property(self.active, self.X.AnyPropertyType)
        if not prop or not prop.value or not prop.value[0]:
            return self.on_window("", "")
        win = self.display.create_resource_object("window", prop.value[0])
        name = win.get_full_property(self.display.intern_atom("_NET_WM_NAME"), self.X.AnyPropertyType)
        title = name.value if name else win.get_wm_name() or ""
        self.on_window(" ".join(win.get_wm_class() or ()), title.decode(errors="replace") if isinstance(title, bytes) else str(title))

    def _loop(self) -> None:
        X, released = self.X, {}
        mask = X.ControlMask | X.ShiftMask | X.Mod1Mask | X.Mod4Mask
        try:
            self._window()
        except Exception:
            log.debug("активное окно не определилось", exc_info=True)
        while not self._closed:
            if not self.display.pending_events():
                if self._woken in select.select([self.display, self._woken], [], [])[0]:
                    self._woken.recv(64)
                    while self._jobs:
                        wanted, done, problems = self._jobs.pop(0)
                        try:
                            self._grab(wanted, problems)
                        except Exception:
                            log.exception("клавиши не заняты")
                        done.set()
                    continue
            try:
                for _ in range(self.display.pending_events()):
                    event = self.display.next_event()
                    if event.type == X.PropertyNotify and event.atom == self.active:
                        self._window()
                    elif event.type == X.KeyRelease:
                        released[event.detail] = event.time
                    elif event.type == X.KeyPress and event.time - released.get(event.detail, 0) > 2:  # не автоповтор
                        combo = next((c for c, k in self.keys.items() if k == (event.detail, event.state & mask)), None)
                        if combo:
                            self.on_press(combo)
            except Exception as exc:
                if self._closed:
                    return
                from Xlib import error

                if isinstance(exc, (error.ConnectionClosedError, OSError)):
                    log.warning("X-сервер закрыл соединение, клавиши не работают")
                    return
                log.debug("событие X11 пропущено", exc_info=True)  # окно успело закрыться

    def close(self) -> None:
        self.set({})
        self._closed = True
        self._wake.send(b"1")
        self._thread.join(3)
        self.display.close()


def open_backend(on_press: OnPress, on_window: OnWindow) -> Kde | X11 | None:
    if demo():
        return None
    if desktop() == "kde":
        return Kde(on_press, on_window)
    return X11(on_press, on_window) if x11() else None
