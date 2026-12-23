"""Таймеры, напоминания, будильники, расписание и заметки. Переживают перезапуск."""

from __future__ import annotations

import threading
import uuid
from datetime import datetime, timedelta
from pathlib import Path
from typing import Callable

from .config import DATA_DIR, read_json, write_json

REPEATS = ("", "daily", "weekdays", "weekends", "weekly")
# Просроченные команды не выполняем: иначе «выключи через час» сработает на следующее утро.
LATE_COMMAND = timedelta(minutes=2)


def next_time(at: datetime, repeat: str, now: datetime) -> datetime:
    step = timedelta(days=7 if repeat == "weekly" else 1)
    while at <= now or (repeat == "weekdays" and at.weekday() > 4) or (repeat == "weekends" and at.weekday() < 5):
        at += step
    return at


class Planner:
    def __init__(self, on_due: Callable[[dict, bool], None], path: Path | None = None):
        self.path = path or DATA_DIR / "planner.json"
        data = read_json(self.path, {})
        self.items: list[dict] = data.get("items", [])
        self.notes: list[dict] = data.get("notes", [])
        self.on_due = on_due
        self.on_change: Callable[[], None] = lambda: None
        self._cond = threading.Condition(threading.RLock())
        self._stop = False
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        self._thread = threading.Thread(target=self._loop, name="planner", daemon=True)
        self._thread.start()

    def close(self) -> None:
        with self._cond:
            self._stop = True
            self._cond.notify_all()

    def _save(self) -> None:
        write_json(self.path, {"items": self.items, "notes": self.notes}, private=True)
        self._cond.notify_all()
        self.on_change()

    # --- расписание

    def add(self, kind: str, at: datetime, text: str = "", repeat: str = "") -> dict:
        if repeat not in REPEATS:
            raise ValueError(f"неизвестный повтор: {repeat}")
        if repeat:
            at = next_time(at, repeat, datetime.now())
        item = {
            "id": uuid.uuid4().hex[:8], "kind": kind, "at": at.isoformat(timespec="seconds"), "text": text,
            "repeat": repeat, "created": datetime.now().isoformat(timespec="seconds"),
        }
        with self._cond:
            self.items.append(item)
            self._save()
        return item

    def remove(self, item_id: str) -> bool:
        with self._cond:
            before = len(self.items)
            self.items = [i for i in self.items if i["id"] != item_id]
            if len(self.items) == before:
                return False
            self._save()
        return True

    def clear(self, kind: str) -> int:
        """Отмена голосом. Разовые отложенные команды отменяются вместе с таймерами, расписание остаётся."""
        def gone(i: dict) -> bool:
            return i["kind"] == kind or (kind == "timer" and i["kind"] == "command" and not i["repeat"])

        with self._cond:
            n = sum(map(gone, self.items))
            if n:
                self.items = [i for i in self.items if not gone(i)]
                self._save()
        return n

    def upcoming(self) -> list[dict]:
        with self._cond:
            return sorted(self.items, key=lambda i: i["at"])

    def _loop(self) -> None:
        with self._cond:
            while not self._stop:
                now = datetime.now()
                due = [i for i in self.items if datetime.fromisoformat(i["at"]) <= now]
                if due:
                    fire = []
                    for item in due:
                        late = now - datetime.fromisoformat(item["at"])
                        if item["repeat"]:
                            item["at"] = next_time(datetime.fromisoformat(item["at"]), item["repeat"], now).isoformat(timespec="seconds")
                        else:
                            self.items.remove(item)
                        if item["kind"] != "command" or late < LATE_COMMAND:
                            fire.append((dict(item), late > timedelta(minutes=2)))
                    self._save()
                    self._cond.release()
                    try:
                        for item, late in fire:
                            self.on_due(item, late)
                    finally:
                        self._cond.acquire()
                    continue
                times = [datetime.fromisoformat(i["at"]) for i in self.items]
                # Не спим дольше 20 секунд: после сна компьютера и перевода часов время прыгает.
                wait = min([20.0, *((t - now).total_seconds() for t in times)])
                self._cond.wait(max(0.05, wait))

    # --- заметки

    def add_note(self, text: str) -> dict:
        note = {"id": uuid.uuid4().hex[:8], "text": text.strip(), "at": datetime.now().isoformat(timespec="seconds")}
        with self._cond:
            self.notes.insert(0, note)
            self._save()
        return note

    def edit_note(self, note_id: str, text: str) -> bool:
        with self._cond:
            for note in self.notes:
                if note["id"] == note_id:
                    note["text"] = text.strip()
                    self._save()
                    return True
        return False

    def remove_note(self, note_id: str) -> bool:
        with self._cond:
            before = len(self.notes)
            self.notes = [n for n in self.notes if n["id"] != note_id]
            if len(self.notes) == before:
                return False
            self._save()
        return True
