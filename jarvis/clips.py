"""История буфера обмена. По умолчанию живёт до выхода из программы, на диск попадает только закреплённое."""

from __future__ import annotations

import logging
import threading
import time
import uuid
from pathlib import Path
from typing import TYPE_CHECKING, Callable

from . import config
from .system import Fail, clipboard, demo

if TYPE_CHECKING:
    from .engine import Assistant

log = logging.getLogger("jarvis")
MAX_TEXT = 200_000  # более длинное не храним


class Clips:
    def __init__(self, assistant: Assistant, path: Path):
        self.a, self.path = assistant, path
        self.items: list[dict] = [
            {"id": str(i["id"]), "text": str(i["text"]), "at": float(i["at"]), "pin": bool(i.get("pin"))}
            for i in config.read_json(path, []) or [] if isinstance(i, dict) and {"id", "text", "at"} <= i.keys()
        ]
        self.note = ""
        self.source = ""
        self._stop: Callable[[], None] | None = None
        self._lock = threading.RLock()

    def start(self) -> None:
        """Включает или выключает наблюдение по настройкам."""
        want = bool(self.a.settings.get("clipboard.enabled")) and not demo()
        if want == bool(self._stop):
            return
        if not want:
            self._stop()
            self._stop, self.source = None, ""
            return
        try:
            self.source, self._stop = clipboard.watch(self.add)
            self.note = ""
        except Fail as exc:
            self.note = str(exc)
        except Exception as exc:
            log.exception("история буфера недоступна")
            self.note = f"История не ведётся: {exc}"

    def add(self, text: str) -> None:
        if not text.strip() or len(text) > MAX_TEXT:
            return
        with self._lock:
            old = next((i for i in self.items if i["text"] == text), None)
            if old and old is self.items[0]:
                return
            self.items = [{"id": uuid.uuid4().hex[:8], "pin": False, "text": text, **(old or {}), "at": time.time()},
                          *(i for i in self.items if i is not old)]
            limit, kept = int(self.a.settings.get("clipboard.limit") or 100), []
            for item in self.items:  # закреплённое в счёт не идёт
                if item["pin"] or limit > 0:
                    kept.append(item)
                    limit -= not item["pin"]
            self.items = kept
        self.save()

    def save(self) -> None:
        keep = bool(self.a.settings.get("clipboard.keep"))
        with self._lock:
            stored = [i for i in self.items if keep or i["pin"]]
            if stored or self.path.exists():
                config.write_json(self.path, stored, private=True)
        self.a.emit("clips", {})

    def get(self, cid: str) -> dict:
        found = next((i for i in self.items if i["id"] == cid), None)
        if not found:
            raise Fail("Этой записи уже нет")
        return found

    def nth(self, n: int) -> str:
        """n-е скопированное: 1 — последнее, 2 — то, что было перед ним."""
        if not self.a.settings.get("clipboard.enabled"):
            raise Fail("История буфера выключена в настройках")
        if not 1 <= n <= len(self.items):
            raise Fail(self.note or ("История буфера пуста" if not self.items else f"В истории только {len(self.items)}"))
        return self.items[n - 1]["text"]

    def pin(self, cid: str, on: bool) -> None:
        self.get(cid)["pin"] = on
        self.save()

    def remove(self, cid: str) -> None:
        item = self.get(cid)
        with self._lock:
            self.items = [i for i in self.items if i is not item]
        self.save()

    def clear(self) -> int:
        """Стирает всё, кроме закреплённого."""
        with self._lock:
            count = sum(not i["pin"] for i in self.items)
            self.items = [i for i in self.items if i["pin"]]
        self.save()
        return count

    def close(self) -> None:
        if self._stop:
            self._stop()
            self._stop = None
