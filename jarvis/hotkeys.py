"""Горячие клавиши: общие и свои для каждой игры или программы."""

from __future__ import annotations

import copy
import logging
import re
import threading
import uuid
from pathlib import Path
from typing import TYPE_CHECKING

from . import config
from .system import Fail, demo, desktop, keys, shortcuts

if TYPE_CHECKING:
    from .engine import Assistant

log = logging.getLogger("jarvis")
OWN = "jarvis-linux"  # класс нашего окна

# Plasma 6 сама занимает Meta с F1…F12, поэтому здесь буквы
DEFAULT = [{
    "id": "all", "title": "Везде", "match": [], "enabled": True,
    "keys": [{"key": "super+z", "do": "listen", "arg": ""}, {"key": "super+alt+z", "do": "macro.record", "arg": ""}],
}]


def clean(profiles: list, actions: dict) -> list[dict]:
    """Проверяет профили из файла или интерфейса. Первый — общий, он есть всегда."""
    out: list[dict] = []
    for i, raw in enumerate(profiles):
        title = str(raw.get("title") or "").strip()[:80] or ("Везде" if i == 0 else "Без названия")
        table, seen = [], set()
        for k in raw.get("keys") or []:
            combo = keys.combo(str(k["key"]))
            if k["do"] not in actions:
                raise Fail(f"Нет действия «{k['do']}»")
            if combo in seen:
                raise Fail(f"{title}: сочетание {combo} назначено дважды")
            seen.add(combo)
            table.append({"key": combo, "do": str(k["do"]), "arg": str(k.get("arg") or "").strip()[:2000]})
        match = [str(m).strip().lower()[:120] for m in raw.get("match") or [] if str(m).strip()] if i else []
        if i and not match:
            raise Fail(f"{title}: выберите игру или программу")
        out.append({"id": "all" if i == 0 else str(raw.get("id") or uuid.uuid4().hex[:8]), "title": title, "match": match,
                    "enabled": bool(raw.get("enabled", True)), "keys": table})
    return out or copy.deepcopy(DEFAULT)


def matches(rule: str, cls: str, title: str) -> bool:
    """steam_app_730 не должен совпасть с steam_app_7300. С «title:» сравнивается заголовок окна."""
    where, rule = (title, rule[6:].strip()) if rule.startswith("title:") else (cls, rule)
    return bool(rule) and re.search(rf"(?<!\w){re.escape(rule)}(?!\w)", where.lower()) is not None


class Hotkeys:
    def __init__(self, assistant: Assistant, path: Path, actions: dict):
        self.a, self.path, self.actions = assistant, path, actions
        saved = config.read_json(path, None)
        try:
            self.items = clean(saved, actions) if isinstance(saved, list) else copy.deepcopy(DEFAULT)
        except (Fail, KeyError, TypeError, AttributeError) as exc:
            log.warning("hotkeys.json не прочитан: %s", exc)
            self.items = copy.deepcopy(DEFAULT)
        self.backend: shortcuts.Kde | shortcuts.X11 | None = None
        self.note = ""  # почему клавиши не работают
        self.problems: dict[str, str] = {}
        self.window = ("", "")
        self.windows: list[tuple[str, str]] = []  # недавние, последнее первым
        self._table: dict[str, dict] = {}
        self._paused = False
        self._timer: threading.Timer | None = None
        self._changed = threading.Event()
        self._closed = False
        self._running = threading.BoundedSemaphore(4)

    def start(self) -> None:
        if not demo():
            threading.Thread(target=self._work, name="hotkeys", daemon=True).start()

    # --- какие клавиши нужны сейчас

    def active(self) -> list[dict]:
        cls, title = self.window
        return [p for i, p in enumerate(self.items) if p["enabled"] and (i == 0 or any(matches(m, cls, title) for m in p["match"]))]

    def _work(self) -> None:
        """Все обращения к системе — отсюда: ответ X-сервера нельзя ждать в потоке, который его читает."""
        try:
            self.backend = shortcuts.open_backend(self._pressed, self._window)
            if not self.backend:
                self.note = "В этом окружении программа не может занять клавишу сама. Назначьте команду из строки в настройках клавиш окружения."
        except Fail as exc:
            self.note = str(exc)
        except Exception as exc:
            log.exception("клавиши недоступны")
            self.note = f"Клавиши не работают: {exc}"
        self._changed.set()
        while self.backend:
            self._changed.wait()
            self._changed.clear()
            if self._closed:
                return
            table: dict[str, dict] = {}
            for profile in [] if self._paused else self.active():
                table.update({k["key"]: k for k in profile["keys"]})  # профиль игры важнее общего
            self._table = table
            try:
                problems = self.backend.set({key: self._title(k) for key, k in table.items()})
            except Fail as exc:
                log.warning("клавиши не назначены: %s", exc)
                problems = {key: str(exc) for key in table}
            if not self._paused:
                self.problems = problems
            self.a.emit("hotkeys", {})

    def _title(self, binding: dict) -> str:
        action = self.actions[binding["do"]]
        return f"{action.title}: {binding['arg']}"[:120] if binding["arg"] else action.title

    def _window(self, cls: str, title: str) -> None:
        if cls and OWN not in cls.lower().split():
            self.windows = [(cls, title), *(w for w in self.windows if w[0] != cls)][:12]
        before = [p["id"] for p in self.active()]
        self.window = (cls, title)
        if [p["id"] for p in self.active()] != before:
            self._changed.set()

    # --- нажатие

    def _pressed(self, key: str) -> None:
        binding = self._table.get(key)
        if binding:
            self._go(binding)

    def _go(self, binding: dict) -> None:
        if not self._running.acquire(blocking=False):
            return  # прошлые нажатия ещё выполняются

        def work() -> None:
            try:
                self.a.hotkey(binding["do"], binding["arg"])
            finally:
                self._running.release()

        threading.Thread(target=work, name="hotkey", daemon=True).start()

    def press(self, key: str) -> None:
        """Нажатие, о котором сообщило само окружение: команда jarvis press."""
        combo = keys.combo(key)
        found = [k for p in reversed(self.active()) for k in p["keys"] if k["key"] == combo] \
            or [k for p in self.items if p["enabled"] for k in p["keys"] if k["key"] == combo]
        if not found:
            raise Fail(f"Сочетание {combo} не назначено")
        self._go(found[0])

    # --- интерфейс

    def public(self) -> dict:
        return {
            "profiles": self.items, "problems": self.problems, "note": self.note, "ready": bool(self.backend) or demo(), "kde": desktop() == "kde",
            "windows": [{"cls": c, "title": t} for c, t in self.windows], "active": [p["id"] for p in self.active()],
        }

    def save(self, items: list) -> None:
        self.items = clean(items, self.actions)
        config.write_json(self.path, self.items, private=True)
        self._changed.set()

    def pause(self, on: bool) -> None:
        """Пока в окне выбирают сочетание, занятые клавиши должны дойти до него, а не сработать."""
        if self._timer:
            self._timer.cancel()
        self._paused = on
        self._changed.set()
        if on:  # окно могли закрыть, не закончив
            self._timer = threading.Timer(20, self.pause, (False,))
            self._timer.daemon = True
            self._timer.start()

    def close(self) -> None:
        self._closed = True
        self._changed.set()
        if self._timer:
            self._timer.cancel()
        if self.backend:
            try:
                self.backend.close()
            except Exception:
                log.debug("клавиши не освобождены", exc_info=True)
