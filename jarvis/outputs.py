"""Переключение звука между наушниками, колонками и телевизором."""

from __future__ import annotations

import time
from typing import TYPE_CHECKING

from .nlu import Phrase, name_score
from .system import Fail, sound

if TYPE_CHECKING:
    from .engine import Assistant

WORDS = {
    "headphones": ("наушники", "наушник", "уши", "гарнитура", "гарнитуру"),
    "speakers": ("колонки", "колонка", "колонку", "динамики", "динамик", "акустика", "акустику"),
    "tv": ("телевизор", "телек", "телик", "монитор", "экран"),
}
WHERE = {"headphones": "в наушниках", "speakers": "в колонках", "tv": "на телевизоре или мониторе"}


def _kind(said: str) -> str:
    return next((kind for kind, words in WORDS.items() if said in words), "")


class Outputs:
    def __init__(self, assistant: Assistant):
        self.a = assistant
        self._seen: tuple[float, list[dict]] = (0.0, [])

    @property
    def names(self) -> dict[str, str]:
        return self.a.settings.get("sound.names") or {}

    def list(self) -> list[dict]:
        items = [{**i, "name": self.names.get(i["id"], "")} for i in sound.outputs()]
        self._seen = (time.monotonic(), items)
        return items

    # --- о каком устройстве речь

    def resolve_known(self, phrase: Phrase):
        """«Включи наушники» — только явные слова и названия, которые дал пользователь."""
        said = " ".join(phrase.words)
        if _kind(said) and said not in ("монитор", "экран"):
            return said, 1.0
        best = max(self.names.values(), key=lambda n: name_score(said, n), default="")
        return (best, 1.0) if best and name_score(said, best) >= 0.8 else None

    def resolve(self, phrase: Phrase):
        """«Переключи звук на …» — ещё и настоящее название устройства."""
        said = " ".join(phrase.words)
        known = (said, 1.0) if _kind(said) else self.resolve_known(phrase)
        if known or len(phrase.words) > 5:
            return known
        if time.monotonic() - self._seen[0] > 10:
            try:
                self.list()
            except Fail:
                return None
        found = self._by_title(said, self._seen[1])
        return (found["title"], 0.95) if found else None

    @staticmethod
    def _by_title(said: str, items: list[dict]) -> dict | None:
        """Название целиком или одно слово из него: «сони» → «Sony WH-1000XM5»."""
        def score(item: dict) -> float:
            parts = [w for w in item["title"].replace("(", " ").replace(")", " ").split() if len(w) > 2]
            return max(name_score(said, item["title"]), max((name_score(said, w) for w in parts), default=0) - 0.05)

        best = max(items, key=score, default=None)
        return best if best and score(best) >= 0.72 else None

    def find(self, said: str, items: list[dict]) -> dict | None:
        said = said.strip().lower().replace("ё", "е")
        exact = next((i for i in items if said in (i["id"].lower(), i["title"].lower())), None)
        named = max((i for i in items if i["name"]), key=lambda i: name_score(said, i["name"]), default=None)
        if exact or named and name_score(said, named["name"]) >= 0.8:
            return exact or named
        kind = _kind(said)
        if not kind:
            return self._by_title(said, items)
        fit = [i for i in items if i["kind"] == kind]
        if not fit and kind != "tv":  # звуковая карта на USB не всегда говорит, что она такое
            fit = [i for i in items if not i["kind"]]
        # Из нескольких подходящих нужнее то, на котором звука сейчас нет
        return next((i for i in fit if not i["active"]), fit[0] if fit else None)

    # --- переключение

    def switch(self, said: str = "") -> str:
        items = self.list()
        if not said:  # следующее по кругу
            if len(items) < 2:
                raise Fail("Переключать не на что: устройство для звука одно")
            now = next((n for n, i in enumerate(items) if i["active"]), -1)
            return self._set(items[(now + 1) % len(items)])
        item = self.find(said, items) or self._connect(said)
        if not item:
            have = ", ".join(self.title(i) for i in items) or "ничего"
            raise Fail(f"Не нашёл «{said}». Сейчас доступно: {have}. Своё название устройству можно дать в настройках звука")
        return self._set(item)

    def _connect(self, said: str) -> dict | None:
        """Наушники Bluetooth сопряжены, но не подключены: подключаем и ждём, пока появятся в списке."""
        kind, idle = _kind(said), sound.bluetooth_audio()
        fit = [d for d in idle if d["kind"] == kind] if kind else [d for d in idle if name_score(said, d["title"]) >= 0.72]
        problem = None
        for device in fit:
            before = {i["id"] for i in sound.outputs()}
            self.a.say(f"Подключаю {device['title']}", brief=True)
            try:
                sound.bluetooth_connect(device["path"])
            except Fail as exc:
                problem = exc
                continue
            for _ in range(20):
                time.sleep(0.4)
                fresh = next((i for i in self.list() if i["id"] not in before), None)
                if fresh:
                    return fresh
        if problem:
            raise Fail("Не удалось подключить по Bluetooth. Проверьте, что устройство включено и рядом")
        return None

    def _set(self, item: dict) -> str:
        sound.set_output(item)
        self.a.emit("outputs", {})
        return f"Звук {WHERE[item['kind']]}" if item["kind"] and not item.get("name") else f"Звук: {self.title(item)}"

    @staticmethod
    def title(item: dict) -> str:
        return item.get("name") or item["title"]

    def tell(self) -> str:
        items = self.list()
        now = next((i for i in items if i["active"]), None)
        rest = [self.title(i) for i in items if not i["active"]]
        return (f"Сейчас звук идёт в {self.title(now)}" if now else "Устройство для звука не выбрано") + (f". Ещё есть: {', '.join(rest)}" if rest else "")
