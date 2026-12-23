"""Макросы: запись клавиш и мыши, хранение и повтор."""

from __future__ import annotations

import logging
import threading
import time
import uuid
from datetime import datetime
from pathlib import Path
from typing import TYPE_CHECKING

from . import config
from .nlu import Phrase, name_score
from .system import Fail, demo, demo_log, keys, power, record, x11

if TYPE_CHECKING:
    from .engine import Assistant

log = logging.getLogger("jarvis")
LIMIT = 20000  # событий в одном макросе
_KINDS = {"down": 1, "up": 1, "move": 2, "wheel": 1}


def clean(raw: dict) -> dict:
    """Проверяет макрос из файла или интерфейса."""
    steps = []
    for step in raw["steps"]:
        pause, kind, *value = step
        if len(value) != _KINDS[kind] or len(steps) >= LIMIT:
            raise ValueError("неверный шаг макроса")
        steps.append([max(0, min(600_000, int(pause))), kind, *(int(v) for v in value)])
    screen = raw.get("screen")
    return {
        "id": str(raw.get("id") or uuid.uuid4().hex[:8]), "title": str(raw.get("title") or "").strip()[:80] or "Макрос",
        "steps": steps, "screen": [int(v) for v in screen][:4] if screen and len(screen) == 4 else None,
        "speed": max(0.0, min(20.0, float(raw.get("speed", 1)))),  # 0 — без пауз
        "repeat": max(0, min(100_000, int(raw.get("repeat", 1)))),  # 0 — пока не остановят
        "gap": max(0.0, min(3600.0, float(raw.get("gap", 0)))),  # секунд между повторами
        "at": str(raw.get("at") or datetime.now().isoformat(timespec="seconds")),
    }


class Macros:
    def __init__(self, assistant: Assistant, path: Path):
        self.a, self.path = assistant, path
        self.items: list[dict] = []
        for raw in config.read_json(path, []) or []:
            try:
                self.items.append(clean(raw))
            except (KeyError, TypeError, ValueError, AttributeError) as exc:
                log.warning("macros.json: макрос пропущен, %r", exc)
        self.recorder: record.Recorder | None = None
        self.state = "idle"  # idle | asking | recording
        self.title = ""
        self.since = 0.0
        self.playing = ""  # id
        self._stop = threading.Event()
        self._lock = threading.RLock()
        self._player = threading.Lock()

    # --- хранение

    def _changed(self) -> None:
        self.a.emit("macros", self.status())

    def status(self) -> dict:
        return {"state": self.state, "playing": self.playing, "since": self.since}

    def public(self) -> list[dict]:
        out = []
        for m in self.items:
            lines = record.describe(m["steps"])
            out.append({
                **{k: v for k, v in m.items() if k != "steps"}, "lines": lines[:200], "count": len(lines),
                "seconds": round(sum(s[0] for s in m["steps"]) / 1000, 1), "places": any(s[1] == "move" for s in m["steps"]),
                "clicks": any(s[1] == "down" and s[2] in record.MOUSE for s in m["steps"]),
            })
        return out

    def save(self) -> None:
        config.write_json(self.path, self.items, private=True)  # в макросе может оказаться напечатанное
        self._changed()

    def edit(self, mid: str, patch: dict) -> None:
        old = self.get(mid)
        new = clean({**old, **{k: v for k, v in patch.items() if k in ("title", "speed", "repeat", "gap")}})
        self.items = [new if m is old else m for m in self.items]
        self.save()

    def merge(self, items: list) -> None:
        """Из резервной копии: одноимённые заменяются, остальные остаются."""
        fresh = [clean(m) for m in items]
        self.items = [m for m in self.items if not any(m["id"] == n["id"] or m["title"] == n["title"] for n in fresh)] + fresh
        self.save()

    def remove(self, mid: str) -> None:
        old = self.get(mid)
        if self.playing == mid:
            self.stop()
        self.items = [m for m in self.items if m is not old]
        self.save()

    def get(self, name: str) -> dict:
        """По id или названию; пусто — последний записанный."""
        if not self.items:
            raise Fail("Макросов пока нет. Скажите «запиши макрос»")
        if not name:
            return max(self.items, key=lambda m: m["at"])
        found = next((m for m in self.items if m["id"] == name), None) or self.find(name)
        if not found:
            raise Fail(f"Нет макроса «{name}»")
        return found

    def find(self, name: str) -> dict | None:
        best = max(self.items, key=lambda m: name_score(name, m["title"]), default=None)
        return best if best and name_score(name, best["title"]) >= 0.65 else None

    def resolve(self, phrase: Phrase):
        found = self.find(" ".join(phrase.words)) if len(phrase.words) <= 5 else None
        return (found["title"], 1.0) if found else None

    # --- запись

    def record(self, title: str = "") -> str | None:
        with self._lock:
            if self.state != "idle":
                raise Fail("Запись уже идёт")
            if self.playing:
                self.stop()
            self.title, self.state = title, "asking"
            self.recorder = record.Recorder(self._ready, self._failed)
        self._changed()
        self.recorder.start()
        return "Введите пароль, и запись начнётся" if not demo() and not x11() and not record.readable() else "Начинаю запись"

    def _ready(self) -> None:
        with self._lock:
            if self.state != "asking":
                return
            self.state, self.since = "recording", time.time()
        self._changed()
        self._tell("Запись пошла", "Чтобы закончить, скажите «стоп запись»")

    def _failed(self, why: str) -> None:
        with self._lock:
            self.state, self.recorder = "idle", None
        self._changed()
        self.a.say(why, error=True)

    def _tell(self, title: str, text: str) -> None:
        def show() -> None:
            try:
                power.notify(title, text)
            except Fail as exc:
                log.warning("уведомление не показано: %s", exc)

        threading.Thread(target=show, daemon=True).start()  # без службы уведомлений ответа можно ждать несколько секунд
        if self.a.voice:
            self.a.voice.chime("done")

    def finish(self, by_click: bool = False) -> str:
        with self._lock:
            recorder, state = self.recorder, self.state
            self.recorder, self.state = None, "idle"
        if not recorder:
            raise Fail("Запись не идёт")
        recorder.stop()
        # Клавишу, которой остановили запись, могли уже отпустить: без отсечки она попала бы в макрос
        events = [e for e in recorder.events if not recorder.until or e[0] <= recorder.until]
        steps = record.build(events, recorder.track, by_click)
        if demo() and not steps:
            steps = [[0, "down", 29], [60, "down", 30], [70, "up", 30], [40, "down", 46], [70, "up", 46], [50, "up", 29]]
        if state == "asking" or not steps:
            self._changed()
            raise Fail("Запись остановлена: ни одной клавиши не нажато")
        used = {m["title"] for m in self.items}
        title = self.title or next(t for t in (f"Макрос {n}" for n in range(1, 10_000)) if t not in used)
        title = title[:1].upper() + title[1:]
        self.items = [m for m in self.items if m["title"] != title]  # записали заново под тем же именем
        item = clean({"title": title, "steps": steps[:LIMIT], "screen": recorder.screen})
        self.items.append(item)
        self.save()
        self.a.emit("macro", {"id": item["id"]})
        self._tell("Макрос записан", f"{item['title']}. Действий: {len(record.describe(item['steps']))}")
        return f"Макрос «{item['title']}» записан"

    # --- повтор

    def play(self, name: str = "") -> str | None:
        macro = self.get(name)
        if self.state != "idle":
            raise Fail("Сначала закончите запись")
        self.stop()
        if demo():
            demo_log.append(f"макрос {macro['title']}")
            return None
        self._stop.clear()
        if macro["repeat"] == 0:  # до остановки: другие команды при этом должны работать
            threading.Thread(target=self._endless, args=(macro,), name="macro", daemon=True).start()
            return "Повторяю, пока не скажете «стоп макрос»"
        self._play(macro)
        return None

    def _endless(self, macro: dict) -> None:
        try:
            self._play(macro)
        except Fail as exc:
            self.a.say(str(exc), error=True)
        except Exception:
            log.exception("сбой при повторе макроса")

    def _play(self, macro: dict) -> None:
        with self._player:
            self.playing = macro["id"]
            self._changed()
            held: set[int] = set()
            try:
                count = 0
                while not self._stop.is_set() and (macro["repeat"] == 0 or count < macro["repeat"]):
                    if count:
                        # Без паузы бесконечный повтор завесил бы программу, в которую печатает
                        self._stop.wait(max(macro["gap"], 0.05))
                    self._once(macro, held)
                    count += 1
            finally:
                for code in held:  # остановили на середине — ничего не должно остаться зажатым
                    try:
                        keys.send("up", code)
                    except Fail:
                        break
                self.playing = ""
                self._changed()

    def _once(self, macro: dict, held: set[int]) -> None:
        speed, due = macro["speed"], time.monotonic()
        for i, (pause, kind, *value) in enumerate(macro["steps"]):
            wait = pause / 1000 / speed if speed else min(pause / 1000, 0.012)
            due += min(wait, 0.05) if i == 0 else wait
            if self._stop.wait(max(0.0, due - time.monotonic())):
                return
            keys.send(kind, *value, screen=macro["screen"])
            if kind == "down":
                held.add(value[0])
            elif kind == "up":
                held.discard(value[0])

    def stop(self) -> bool:
        """Прерывает повтор. Возвращает, было ли что прерывать."""
        was = bool(self.playing)
        self._stop.set()
        if was:
            with self._player:
                pass
        return was

    def close(self) -> None:
        self._stop.set()
        if self.recorder:
            self.recorder.stop()
