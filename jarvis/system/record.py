"""Запись клавиш и мыши для макросов.

В X11 события отдаёт расширение RECORD. В Wayland программам чужие клавиши не видны, поэтому
читаем /dev/input: если у пользователя нет доступа, система на время записи спрашивает пароль,
и устройства открывает отдельный маленький процесс. Постоянный доступ не выдаётся.
"""

from __future__ import annotations

import os
import subprocess
import sys
import threading
import time
from typing import Callable

from . import Fail, child_env, demo, desktop, has, keys, kwin, x11

MOUSE = range(0x110, 0x118)
WHEEL = -1  # вместо кода клавиши
LAG = 0.035  # на столько позже нажатия может прийти положение указателя

# Выполняется отдельно, возможно с правами администратора: только открыть устройства и печатать события.
# Свои виртуальные устройства пропускаем, иначе макрос запишет сам себя.
READER = r"""
import glob, os, select, struct, sys
size, files = struct.calcsize("llHHi"), {}
for path in glob.glob("/dev/input/event*"):
    about = "/sys/class/input/" + os.path.basename(path) + "/device/"
    try:
        name = open(about + "name").read()
        buttons = open(about + "capabilities/key").read().strip()
    except OSError:
        name = buttons = ""
    if name.startswith("Jarvis") or buttons == "0":
        continue
    try:
        files[os.open(path, os.O_RDONLY | os.O_NONBLOCK)] = path
    except OSError:
        pass
print("ready", len(files), flush=True)
while files:
    ready = select.select([0, *files], [], [])[0]
    if 0 in ready:
        break
    out = []
    for fd in ready:
        try:
            data = os.read(fd, size * 64)
        except OSError:
            files.pop(fd)
            continue
        for at in range(0, len(data) - size + 1, size):
            sec, usec, kind, code, value = struct.unpack_from("llHHi", data, at)
            if kind == 1 and value < 2 and (code < 0x100 or 0x110 <= code < 0x118) or kind == 2 and code == 8:
                out.append("%d.%06d %d %d %d" % (sec, usec, kind, code, value))
    if out:
        print("\n".join(out), flush=True)
"""


def readable() -> bool:
    """Открываются ли устройства ввода без пароля."""
    try:
        names = [n for n in os.listdir("/dev/input") if n.startswith("event")]
    except OSError:
        return False
    return bool(names) and any(os.access(f"/dev/input/{n}", os.R_OK) for n in names)


def support() -> tuple[bool, str, str]:
    """Для проверки системы: можно ли записывать, как и что делать, если нельзя."""
    if x11():
        return True, "через X11", ""
    if readable():
        return True, "напрямую", ""
    if has("pkexec"):
        return True, "с паролем: система спросит его в начале записи", ""
    return False, "нет доступа к /dev/input", "sudo usermod -aG input $USER, затем войдите в систему заново"


class Recorder:
    """События складываются как (время, код, значение), положения указателя — отдельно."""

    def __init__(self, on_ready: Callable[[], None], on_fail: Callable[[str], None]):
        self.on_ready, self.on_fail = on_ready, on_fail
        self.events: list[tuple[float, int, int]] = []
        self.track: list[tuple[float, int, int]] = []
        self.screen: list[int] | None = None
        self.stopped = threading.Event()
        self.until = 0.0  # когда попросили остановить
        self._undo: list[Callable[[], None]] = []
        self._thread = threading.Thread(target=self._run, name="record", daemon=True)

    def start(self) -> None:
        self._thread.start()

    def stop(self) -> None:
        if self.stopped.is_set():
            return
        self.until = time.time()
        time.sleep(LAG + 0.03)  # дожидаемся положения указателя для последнего щелчка
        self.stopped.set()
        for undo in reversed(self._undo):
            try:
                undo()
            except Exception:
                pass
        if self._thread.is_alive() and threading.current_thread() is not self._thread:
            self._thread.join(3)

    def _run(self) -> None:
        try:
            if demo():
                self.on_ready()
            elif x11():
                self._x11()
            else:
                self._evdev()
        except Fail as exc:
            self.stopped.set()
            self.on_fail(str(exc))
        except Exception as exc:
            self.stopped.set()
            self.on_fail(f"Запись не удалась: {exc}")

    # --- /dev/input

    def _evdev(self) -> None:
        argv = [os.path.realpath(sys.executable), "-I", "-c", READER]
        ask = not readable()
        if ask:
            if not has("pkexec"):
                raise Fail(f"Не вижу клавиатуру: {support()[1]}. Выполните: {support()[2]}")
            if os.access("/usr/bin/python3", os.X_OK):  # системный Python не может подменить сам пользователь
                argv[0] = "/usr/bin/python3"
            argv.insert(0, "pkexec")
        proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=child_env())
        self._undo.append(lambda: proc.stdin.close())
        first = proc.stdout.readline().split()
        if not first or first[0] != "ready":
            proc.wait(5)
            if self.stopped.is_set():
                return
            detail = (proc.stderr.read().strip().splitlines() or [""])[-1]
            raise Fail("Запись отменена: пароль не введён" if ask and proc.returncode in (126, 127) else f"Не удалось открыть клавиатуру: {detail}")
        if first[1] == "0":
            raise Fail("Клавиатура и мышь не найдены в /dev/input")
        if desktop() == "kde":
            try:
                self._follow_kwin()
            except Fail:
                pass  # щелчки запишутся без координат
        if self.stopped.is_set():
            return
        self.on_ready()
        for line in proc.stdout:
            at, kind, code, value = line.split()
            self.events.append((float(at), WHEEL if kind == "2" else int(code), int(value)))
        if not self.stopped.is_set():
            raise Fail("Запись прервалась")

    def _follow_kwin(self) -> None:
        """Скрипт в KWin сообщает, где указатель: из /dev/input это не узнать."""

        def moved(name: str, body: tuple) -> None:
            if name == "cursor":
                x, y, *screen = (round(float(v)) for v in body)
                self.track.append((time.time(), x, y))
                self.screen = screen

        listener = kwin.Listener(moved)
        self._undo.append(listener.close)
        call = listener.js("cursor", "x", "y", "g.x", "g.y", "g.width", "g.height")
        kwin.load_script("jarvis-cursor", f"""
let x = null, y = null;
const timer = new QTimer();
timer.interval = 25;
timer.timeout.connect(() => {{
  const p = workspace.cursorPos, g = workspace.virtualScreenGeometry;
  if (Math.round(p.x) === x && Math.round(p.y) === y) return;
  x = Math.round(p.x); y = Math.round(p.y);
  {call}
}});
timer.start();
""")
        self._undo.append(lambda: kwin.unload_script("jarvis-cursor"))

    # --- X11

    def _x11(self) -> None:
        from Xlib import X
        from Xlib.display import Display
        from Xlib.ext import record
        from Xlib.protocol import rq

        control, data = Display(), Display()
        if not data.has_extension("RECORD"):
            raise Fail("У X-сервера нет расширения RECORD, запись невозможна")
        root = data.screen().root.get_geometry()
        self.screen = [0, 0, root.width, root.height]
        start = [0.0]
        parser = rq.EventField(None)
        buttons = {1: 0x110, 2: 0x112, 3: 0x111, 8: 0x113, 9: 0x114}

        def got(reply) -> None:
            if reply.category != record.FromServer or reply.client_swapped:
                return
            rest = reply.data
            while len(rest):
                event, rest = parser.parse_binary_value(rest, data.display, None, None)
                start[0] = start[0] or time.time() - event.time / 1000
                at = start[0] + event.time / 1000
                if event.type in (X.KeyPress, X.KeyRelease):
                    self.events.append((at, event.detail - 8, int(event.type == X.KeyPress)))
                    continue
                self.track.append((at, event.root_x, event.root_y))
                if event.type == X.ButtonPress and event.detail in (4, 5):
                    self.events.append((at, WHEEL, 1 if event.detail == 4 else -1))
                elif event.type in (X.ButtonPress, X.ButtonRelease) and event.detail in buttons:
                    self.events.append((at, buttons[event.detail], int(event.type == X.ButtonPress)))

        nothing = {"core_requests": (0, 0), "core_replies": (0, 0), "ext_requests": (0, 0, 0, 0), "ext_replies": (0, 0, 0, 0),
                   "delivered_events": (0, 0), "errors": (0, 0), "client_started": False, "client_died": False}
        context = data.record_create_context(0, [record.AllClients], [{**nothing, "device_events": (X.KeyPress, X.MotionNotify)}])

        def undo() -> None:
            control.record_disable_context(context)
            control.flush()

        self._undo.append(undo)
        self.on_ready()
        data.record_enable_context(context, got)  # возвращается после undo()
        data.record_free_context(context)
        data.close()
        control.close()


def build(events: list[tuple[float, int, int]], track: list[tuple[float, int, int]], by_click: bool = False) -> list[list]:
    """Сырые события → шаги [пауза в мс, что, …]: down и up с кодом, move с координатами, wheel со щелчками.

    Лишнее по краям убирается: недожатые клавиши, которыми запись остановили, и, если остановили
    кнопкой в окне (by_click), сам этот щелчок.
    """
    events = sorted(events, key=lambda e: e[0])
    clean: list[tuple[float, int, int]] = []
    held: dict[int, int] = {}
    for event in events:
        at, code, value = event
        if code != WHEEL:
            if value and code in held or not value and code not in held:
                continue  # автоповтор или клавиша, нажатая ещё до записи
            if value and clean and clean[-1][1:] == (code, 0) and at - clean[-1][0] < 0.002:
                clean.pop()  # X11 повторяет зажатую клавишу парами «отпущена, нажата»
                held[code] = next(i for i in range(len(clean) - 1, -1, -1) if clean[i][1:] == (code, 1))
                continue
            if value:
                held[code] = len(clean)
            else:
                del held[code]
        clean.append(event)
    drop = set(held.values())
    if by_click:
        last = next((i for i in range(len(clean) - 1, -1, -1) if clean[i][1:] == (0x110, 1)), None)
        if last is not None and all(e[1] == 0x110 for e in clean[last:]):
            drop |= set(range(last, len(clean)))
    clean = [e for i, e in enumerate(clean) if i not in drop]
    if not clean:
        return []

    track = sorted(track, key=lambda p: p[0])
    out: list[list] = []
    now, where, seen, dragging = clean[0][0], None, 0, 0

    def add(at: float, *step) -> None:
        nonlocal now
        out.append([max(0, round((at - now) * 1000)), *step])
        now = max(now, at)

    for at, code, value in clean:
        while seen < len(track) and track[seen][0] <= at + LAG:
            pos = track[seen][1:]
            if dragging and track[seen][0] < at and pos != where:  # путь важен, только когда что-то тащат
                add(track[seen][0], "move", *pos)
                where = pos
            seen += 1
        pos = track[seen - 1][1:] if seen else None
        if (code == WHEEL or code in MOUSE) and pos and pos != where:
            add(max(now, at - 0.02), "move", *pos)
            where = pos
        if code == WHEEL:
            add(at, "wheel", value)
        else:
            add(at, "down" if value else "up", code)
            if code in MOUSE:
                dragging += 1 if value else -1
    return out


def _seconds(ms: float) -> str:
    return f"{ms / 1000:.1f}".replace(".", ",") + " с"


def describe(steps: list[list]) -> list[str]:
    """Макрос словами: по строке на действие."""
    lines: list[str] = []
    mods: list[int] = []  # зажатые клавиши-модификаторы
    alone: set[int] = set()  # из них те, с которыми ещё ничего не нажали
    typed: list[str] = []
    pressed: dict[int, tuple[int, int]] = {}  # код → когда нажат, номер строки
    now, where, wheel = 0, "", 0

    def flush() -> None:
        nonlocal wheel
        if typed:
            lines.append(" ".join(typed))
            typed.clear()
        if wheel:
            lines.append(f"колесо {'вверх' if wheel > 0 else 'вниз'}, щелчков: {abs(wheel)}")
            wheel = 0

    for pause, kind, *value in steps:
        now += pause
        if pause >= 1000 and not pressed and not mods:
            flush()
            lines.append(f"пауза {_seconds(pause)}")
        if kind == "move":
            where = f" в точке {value[0]}, {value[1]}"
            continue
        if kind == "wheel":
            if typed or wheel * value[0] < 0:
                flush()
            wheel += value[0]
            continue
        code = value[0]
        if kind == "down":
            if code in keys.MODIFIERS:
                mods.append(code)
                alone.add(code)
                continue
            alone.clear()
            name = " + ".join([*(keys.shown(m) for m in mods), keys.shown(code)])
            if code in MOUSE or mods:
                flush()
                lines.append(name + (where if code in MOUSE else ""))
                pressed[code] = (now, len(lines) - 1)
            else:
                if wheel:
                    flush()
                typed.append(name)
                pressed[code] = (now, -1)
            continue
        if code in mods:
            mods.remove(code)
            if code in alone:
                alone.discard(code)
                flush()
                lines.append(keys.shown(code))
            continue
        since, line = pressed.pop(code, (now, -1))
        if now - since >= 500:
            if line >= 0:
                lines[line] += f", держать {_seconds(now - since)}"
            elif typed and typed[-1] == keys.shown(code):
                typed.pop()
                flush()
                lines.append(f"{keys.shown(code)}, держать {_seconds(now - since)}")
    flush()
    return lines
