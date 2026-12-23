"""Ассистент целиком: понимает фразу, выполняет действия, отвечает."""

from __future__ import annotations

import logging
import random
import re
import shlex
import threading
import time
import uuid
from collections import deque
from dataclasses import dataclass, field
from datetime import datetime
from importlib import resources
from pathlib import Path
from typing import Callable

try:
    import tomllib
except ModuleNotFoundError:  # Python 3.9–3.10
    import tomli as tomllib

from . import config, info
from .actions import ACTIONS, human_time, resolve_expr
from .ai import AI, speakable
from .catalog import Catalog, Item
from .clips import Clips
from .hotkeys import Hotkeys
from .macros import Macros
from .nlu import Match, Matcher, Phrase, TemplateError, compile_template, like_wake, name_score, split_wake
from .outputs import Outputs
from .planner import Planner
from .system import Fail, power

log = logging.getLogger("jarvis")

YES = {"да", "ага", "подтверждаю", "давай", "конечно", "выполняй", "угу", "точно", "делай", "yes", "ок", "окей"}
NO = {"нет", "отмена", "не", "отставить", "стоп", "неа", "отмени", "no"}
SPOKEN = ("Сведения", "Разговор", "Файлы", "Время", "Заметки")  # ради ответа этих действий команду и дают
AT_ONCE = ("Макросы и клавиши", "Клавиатура", "Звук", "Музыка и видео", "Окна")
_SLOT = re.compile(r"\{([a-z]+)(?:\|([^}]*))?\}")


@dataclass
class Command:
    id: str
    title: str
    group: str
    phrases: list[str]
    steps: list[str]
    replies: list[str] | None = None  # None — короткое «Готово», [] — молчим
    confirm: str = ""
    early: bool = False  # ответить до выполнения, а не после
    own: bool = False
    enabled: bool = True
    priority: int = 0
    slots: set[str] = field(default_factory=set)

    def public(self) -> dict:
        return {
            "id": self.id, "title": self.title, "group": self.group, "phrases": self.phrases, "own": self.own,
            "enabled": self.enabled, "example": example(self.phrases[0]) if self.phrases else "",
        }


_EXAMPLES = {
    "n": "30", "ord": "второй", "duration": "10 минут", "time": "завтра в 9", "wake": "завтра в 7", "text": "…", "app": "файрфокс", "game": "доту",
    "site": "ютуб", "folder": "загрузки", "target": "ютуб", "city": "Москве", "currency": "доллара", "contact": "Пете",
    "expr": "15 умножить на 4", "word": "…", "macro": "вход в игру", "sound": "наушники", "ears": "наушники",
}


def example(template: str) -> str:
    """Шаблон → живая фраза для подсказки: первый вариант из скобок, без необязательных частей."""
    macros = Assistant.macros
    for _ in range(5):
        template = re.sub(r"<([a-z_]+)>", lambda m: "(" + macros.get(m[1], "") + ")", template)
    while "[" in template:
        reduced = re.sub(r"\[[^\[\]]*\]", " ", template)
        if reduced == template:
            break
        template = reduced
    while "(" in template:
        reduced = re.sub(r"\(([^()]*)\)", lambda m: m[1].split("|")[0], template)
        if reduced == template:
            break
        template = reduced
    text = re.sub(r"\{([a-z]+)\}", lambda m: _EXAMPLES.get(m[1], "…"), template)
    return re.sub(r"\s+", " ", text).strip()


class Assistant:
    macros: dict[str, str] = {}

    def __init__(self, settings: config.Settings | None = None, data_dir: Path | None = None, config_dir: Path | None = None):
        self.settings = settings or config.Settings()
        self.config_dir = config_dir or config.CONFIG_DIR
        self.data_dir = data_dir or config.DATA_DIR
        packs = resources.files("jarvis") / "packs"
        names = tomllib.loads((packs / "sites.toml").read_text(encoding="utf-8"))
        self.builtin = tomllib.loads((packs / "commands.toml").read_text(encoding="utf-8"))
        Assistant.macros = dict(self.builtin["macros"])
        self.catalog = Catalog(names["sites"], names["app_names"], self.settings.get("app_aliases"))
        self.ai = AI(self.settings)
        self.planner = Planner(self._due, self.data_dir / "planner.json")
        self.planner.on_change = lambda: self.emit("planner", {})
        saved = config.read_json(self.config_dir / "scenarios.json", None)
        self.scenarios: list[dict] = saved if isinstance(saved, list) else default_scenarios()
        self.macro = Macros(self, self.config_dir / "macros.json")
        self.clips = Clips(self, self.data_dir / "clipboard.json")
        self.hotkeys = Hotkeys(self, self.config_dir / "hotkeys.json", ACTIONS)
        self.outputs = Outputs(self)
        self.voice = None  # подключается отдельно: без микрофона всё остальное работает
        self.commands: dict[str, Command] = {}
        self.problems: list[str] = []
        self.videos: list[dict] = []
        self.files: list[dict] = []
        self.stopwatch: float | None = None
        self.cancelled = threading.Event()
        self.log: deque[dict] = deque(maxlen=300)
        self.stats: dict[str, int] = config.read_json(self.data_dir / "stats.json", {})
        self.listeners: list[Callable[[str, dict], None]] = []
        self.on_show: Callable[[], None] = lambda: None  # поднять окно программы
        self._pending: tuple[list[Match], float] | None = None
        self._busy = threading.RLock()
        self._depth = 0
        self._local = threading.local()
        self.matcher = Matcher()
        self.reload()

    # --- события для интерфейса

    def emit(self, kind: str, data: dict) -> None:
        for listener in list(self.listeners):
            try:
                listener(kind, data)
            except Exception:
                log.exception("сбой подписчика")

    def message(self, role: str, text: str, **extra) -> dict:
        entry = {"id": uuid.uuid4().hex[:10], "role": role, "text": text, "at": datetime.now().isoformat(timespec="seconds"), **extra}
        self.log.append(entry)
        self.emit("message", entry)
        return entry

    # --- набор команд

    def reload(self) -> None:
        """Собирает команды заново: встроенные, наборы пользователя, сценарии."""
        self.problems = []
        self.catalog.aliases = self.settings.get("app_aliases") or {}
        kinds = {"target": (), "app": ("app",), "game": ("game",), "site": ("site",), "folder": ("folder",)}
        matcher = Matcher({
            **{slot: self.catalog.resolver(*k) for slot, k in kinds.items()},
            "contact": self._resolve_contact, "expr": resolve_expr, "currency": _resolve_currency,
            "macro": self.macro.resolve, "sound": self.outputs.resolve, "ears": self.outputs.resolve_known,
        })
        macros = dict(self.builtin["macros"])
        table: dict[str, Command] = {}
        disabled = set(self.settings.get("disabled_commands") or [])
        extra = self.settings.get("extra_phrases") or {}

        def add(raw: dict, own: bool, where: str) -> None:
            steps = raw.get("do", [])
            reply = raw.get("reply")
            cmd = Command(
                raw["id"], raw.get("title") or raw["id"], raw.get("group") or "Мои команды", list(raw.get("phrases") or []),
                [steps] if isinstance(steps, str) else list(steps),
                None if reply is None else [r for r in ([reply] if isinstance(reply, str) else reply) if r],
                raw.get("confirm", ""), bool(raw.get("early")), own, raw["id"] not in disabled and raw.get("enabled", True),
                100 if own else 0,
            )
            templates = []
            for phrase in cmd.phrases + list(extra.get(cmd.id) or []):
                if own and not re.search(r"[(\[{<|]", phrase):
                    phrase = f"[<on>|выполни] {phrase}"  # «включи игровой режим» и просто «игровой режим»
                try:
                    t = compile_template(phrase, macros)
                    templates.append(t)
                    cmd.slots |= set(t.slots)
                except TemplateError as exc:
                    self.problems.append(f"{where}, «{cmd.title}»: {exc}")
            for step in cmd.steps:
                name = step.lstrip("?").split(" ", 1)[0]
                if name not in ACTIONS:
                    self.problems.append(f"{where}, «{cmd.title}»: нет действия «{name}»")
            table[cmd.id] = cmd
            if cmd.enabled:
                for t in templates:
                    try:
                        matcher.add(t, cmd)
                    except TemplateError as exc:
                        self.problems.append(f"{where}, «{cmd.title}»: {exc}")

        for raw in self.builtin["command"]:
            add(raw, False, "встроенные команды")
        for path in sorted((self.config_dir / "packs").glob("*.toml")):
            try:
                pack = tomllib.loads(path.read_text(encoding="utf-8"))
                macros.update(pack.get("macros") or {})
                for raw in pack.get("command") or []:
                    add(raw, True, path.name)
            except (tomllib.TOMLDecodeError, UnicodeDecodeError, OSError, KeyError, TypeError, AttributeError) as exc:
                self.problems.append(f"{path.name}: {exc}")
        for sc in self.scenarios:
            try:
                steps = [f"{s['do']} {s.get('arg', '')}".strip() for s in sc.get("steps") or []]
                add({**sc, "do": steps, "group": "Мои команды", "reply": sc.get("reply") or None}, True, "сценарии")
            except (KeyError, TypeError, AttributeError) as exc:  # файл правили руками
                self.problems.append(f"scenarios.json: сценарий пропущен, {exc!r}")
        self.commands, self.matcher = table, matcher
        for problem in self.problems:
            log.warning(problem)
        self.emit("commands", {})

    def save_scenarios(self, items: list[dict]) -> None:
        self.scenarios = items
        config.write_json(self.config_dir / "scenarios.json", items, private=True)
        self.reload()

    def update_settings(self, patch: dict) -> None:
        self.settings.update(patch)
        if patch.keys() & {"app_aliases", "disabled_commands", "extra_phrases", "contacts"}:
            self.reload()
            if "app_aliases" in patch:
                self.catalog.scan()
        if "clipboard" in patch:
            self.clips.start()
            self.clips.save()  # «помнить после перезапуска» могли выключить: файл надо очистить
        self.emit("settings", {})

    def wake_words(self) -> list[str]:
        """Имя ассистента и то, как его слышит модель у этого пользователя."""
        return [*self.settings.get("assistant.wake_words"), *(self.settings.get("assistant.heard_as") or [])]

    # --- поиск объектов

    def addressed(self, text: str) -> tuple[bool, str]:
        """Обратились ли к ассистенту, и что сказали после имени."""
        woke, rest = split_wake(text, self.wake_words())
        if woke:
            return True, rest
        rest = like_wake(text, self.wake_words())
        if rest and self.matcher.parse(Phrase.parse(rest)):
            return True, rest
        return False, text

    def item(self, arg: str, *kinds: str) -> Item:
        """«app:firefox» из редактора или название голосом."""
        kind, _, key = arg.partition(":")
        tables = {"app": self.catalog.apps, "game": self.catalog.games, "site": self.catalog.sites, "folder": self.catalog.folders}
        if kind in tables and key:
            if key in tables[kind]:
                return tables[kind][key]
            raise Fail(f"Не нашёл «{key}»: возможно, программу удалили")
        if re.match(r"https?://", arg):
            return Item("site", arg, arg, arg)
        found = self.catalog.find(arg, *kinds)
        if not found:
            raise Fail(f"Не нашёл «{arg}»")
        return found[0]

    def contact(self, name: str) -> dict | None:
        best = max(self.settings.get("contacts") or [], key=lambda c: name_score(name, c["name"]), default=None)
        return best if best and name_score(name, best["name"]) >= 0.65 else None

    def _resolve_contact(self, phrase: Phrase):
        if len(phrase.words) > 3:
            return None
        found = self.contact(" ".join(phrase.words))
        return (found["name"], 1.0) if found else None

    # --- главный вход

    def submit(self, text: str, source: str = "text") -> None:
        threading.Thread(target=self.handle, args=(text, source), name="command", daemon=True).start()

    def handle(self, text: str, source: str = "text") -> str:
        """Выполняет фразу целиком и возвращает ответ. source: text | voice | follow | remote."""
        text = text.strip()
        if not text:
            return ""
        if source != "voice":
            text = split_wake(text, self.wake_words())[1] or text
        phrase = Phrase.parse(text)
        matches = self.matcher.parse(phrase)
        if source == "follow" and not matches and not self._pending and not self.ai.enabled:
            return ""  # без имени и не команда: скорее всего, говорят не с нами
        self.message("user", text, source=source)
        if any(m.command.id == "cancel" or m.command.id == "macro.stop" and self.macro.playing for m in matches):
            self._pending = None
            self.stop_everything()
            return ""
        with self._busy:
            self.cancelled.clear()
            self.emit("state", {"state": "thinking"})
            answers: list[str] = []
            self._local.answers = answers
            try:
                self._answer(phrase, text, matches)
            except Fail as exc:
                self.say(str(exc), error=True)
            except Exception:
                log.exception("сбой при выполнении «%s»", text)
                self.say("Внутренняя ошибка. Подробности — в журнале", error=True)
            finally:
                self._local.answers = None
                self.emit("state", {"state": "idle"})
        return " ".join(answers)

    def _answer(self, phrase: Phrase, text: str, matches: list[Match]) -> None:
        if self._pending:
            waiting, until = self._pending
            self._pending = None
            words = set(phrase.words)
            if time.monotonic() < until:
                if words & NO:
                    return self.say("Отменил")
                if words & YES:
                    return self._run(waiting, confirmed=True)
        if matches:
            return self._run(matches)
        if self.ai.enabled:
            return self._ask_ai(text)
        self.say(random.choice(("Не понял команду", "Такого я пока не умею", "Повторите, пожалуйста")), error=True)

    def _run(self, matches: list[Match], confirmed: bool = False) -> None:
        for i, match in enumerate(matches):
            command: Command = match.command
            if command.confirm and self.settings.get("general.confirm_power") and not (confirmed and i == 0):
                self._pending = (matches[i:], time.monotonic() + 20)
                self.say(command.confirm + " Скажите да или нет", confirm=True)
                return
            self.execute(command, match.slots)
            if self.cancelled.is_set():
                return

    def execute(self, command: Command, slots: dict | None = None) -> None:
        slots = slots or {}
        if command.id == "obs.record_stop" and self.macro.state != "idle":
            command = self.commands["macro.finish"]  # «останови запись» — о том, что записывается сейчас
        self.stats[command.id] = self.stats.get(command.id, 0) + 1
        try:
            config.write_json(self.data_dir / "stats.json", self.stats)
        except OSError:
            log.warning("не сохранилась статистика")
        self.emit("command", {"id": command.id, "title": command.title})
        reply = self._fill(random.choice(command.replies), slots) if command.replies else None
        if command.early and reply:
            self.say(reply, brief=True)
        spoken = False
        for step in command.steps:
            if self.cancelled.is_set():
                return
            name, _, arg = step.lstrip("?").partition(" ")
            try:
                result = self.run_action(name, _fill_step(arg, slots, shell=name.startswith("shell")))
            except Fail:
                if step.startswith("?"):
                    continue
                raise
            if result and not (command.own and name not in ("say", "ai.ask", "shell.say") and not name.startswith("info.")):
                self.say(result, brief=ACTIONS[name].group not in SPOKEN)
                spoken = True
        if command.early or spoken:
            return
        if reply:
            self.say(reply, brief=bool(command.steps))
        elif command.replies is None and command.steps:
            self.say("Готово", brief=True)

    def run_action(self, name: str, arg: str = "") -> str | None:
        if name not in ACTIONS:
            raise Fail(f"Нет действия «{name}»")
        return ACTIONS[name].fn(self, arg.strip())

    def hotkey(self, name: str, arg: str) -> None:
        """Действие по горячей клавише. Клавиши, макросы и звук не ждут, пока договорит ИИ или закончится сценарий."""
        self._local.quiet = True  # «Готово» после каждого нажатия только мешает
        try:
            if name == "macro.play" and self.macro.playing and self.macro.playing == self.macro.get(arg)["id"]:
                self.macro.stop()  # та же клавиша запускает и останавливает
            elif name in ("cancel", "listen", "page") or ACTIONS[name].group in AT_ONCE:
                self._result(name, self.run_action(name, arg))
            else:
                with self._busy:
                    self.cancelled.clear()
                    self._result(name, self.run_action(name, arg))
        except Fail as exc:
            self.say(str(exc), error=True)
        except Exception:
            log.exception("сбой по горячей клавише: %s %s", name, arg)
            self.say("Внутренняя ошибка. Подробности — в журнале", error=True)
        finally:
            self._local.quiet = False

    def _result(self, name: str, text: str | None) -> None:
        if text:
            self.say(text, brief=ACTIONS[name].group not in SPOKEN)

    def open_page(self, page: str) -> None:
        """Показывает раздел в окне программы."""
        self.on_show()
        self.emit("page", {"page": page})

    def listen(self) -> None:
        """Слушать одну фразу без имени: кнопка, клавиша или «jarvis listen»."""
        if not self.voice:
            raise Fail("Голос выключен: приложение запущено без микрофона")
        if not self.voice.status()["stt_ready"]:
            raise Fail("Сначала скачайте модель распознавания в настройках голоса")
        if not self.settings.get("voice.enabled"):
            raise Fail("Микрофон выключен в настройках")
        self.voice.listen_once()

    def run_phrase(self, text: str) -> None:
        """Команда из другой команды, расписания или ответа ИИ."""
        self._depth += 1
        try:
            if self._depth > 5:
                raise Fail("Команды вызывают друг друга по кругу")
            matches = self.matcher.parse(Phrase.parse(text))
            if not matches:
                raise Fail(f"Не понял команду «{text}»")
            self._run(matches)
        finally:
            self._depth -= 1

    def _fill(self, template: str, slots: dict) -> str:
        shown = {k: _shown(k, v) for k, v in slots.items()}
        shown |= {"address": self.settings.get("assistant.address"), "name": self.settings.get("assistant.name")}
        text = _SLOT.sub(lambda m: str(shown.get(m[1], m[2] or "")), template)
        return re.sub(r",\s*(?=$|[.!?])", "", text).strip()

    # --- ИИ

    def _ask_ai(self, text: str) -> None:
        entry = {"id": uuid.uuid4().hex[:10], "role": "assistant", "text": "", "at": datetime.now().isoformat(timespec="seconds"), "ai": True}
        self.emit("stream", {"id": entry["id"], "text": ""})
        buffer = ""

        def on_text(piece: str) -> None:
            nonlocal buffer
            if self.cancelled.is_set():
                self.ai.stop()
                return
            entry["text"] += piece
            buffer += piece
            self.emit("stream", {"id": entry["id"], "text": entry["text"]})
            # Говорим по предложениям, не дожидаясь конца ответа
            while m := re.search(r"(?<=[.!?…])\s+|\n+", buffer):
                if buffer.count("```") % 2:
                    break
                sentence, buffer = buffer[: m.start()], buffer[m.end():]
                self._speak(speakable(sentence))

        try:
            clean, commands = self.ai.chat(text, on_text)
        except Fail:
            self.emit("stream", {"id": entry["id"], "text": None})
            raise
        if self.cancelled.is_set() and not clean:
            self.emit("stream", {"id": entry["id"], "text": None})
            return
        self._speak(speakable(buffer))
        if clean:
            entry["text"] = clean
            self.log.append(entry)
            self.emit("message", entry)
            if self._local.answers is not None:
                self._local.answers.append(clean)
        else:
            self.emit("stream", {"id": entry["id"], "text": None})
            if not commands:
                raise Fail("ИИ ничего не ответил. Попробуйте другую модель")
        for phrase in commands:
            if self.cancelled.is_set():
                return
            self.run_phrase(phrase)

    # --- ответы

    def say(self, text: str, brief: bool = False, error: bool = False, confirm: bool = False) -> None:
        """Показывает и произносит. brief — служебное «готово», его можно отключить в настройках."""
        text = text.strip()
        if not text:
            return
        self.message("assistant", text, error=error, confirm=confirm)
        answers = getattr(self._local, "answers", None)
        if answers is not None:
            answers.append(text)
        if brief and not error and getattr(self._local, "quiet", False):
            return
        mode = self.settings.get("assistant.replies")
        if confirm or mode == "all" or (mode == "answers" and not brief):
            self._speak(speakable(text))
        elif self.voice and mode != "off":
            self.voice.chime("done")

    def _speak(self, text: str) -> None:
        if text and self.voice and self.settings.get("assistant.replies") != "off":
            self.voice.say(text)

    def stop_everything(self) -> None:
        self.cancelled.set()
        self.macro.stop()
        self.ai.stop()
        if self.voice:
            self.voice.silence()
        self.emit("state", {"state": "idle"})

    # --- сработало расписание

    def _due(self, item: dict, late: bool) -> None:
        kind, text = item["kind"], item["text"]
        if kind == "command":
            threading.Thread(target=self._scheduled, args=(text,), daemon=True).start()
            return
        spoken = {"timer": f"Время вышло{': ' + text if text else ''}", "alarm": "Пора вставать"}.get(kind, f"Напоминаю: {text}")
        if late:
            at = human_time(datetime.fromisoformat(item["at"]))
            spoken = f"Пропущено, пока я не работал: {text or 'таймер'}, {at}"
        try:
            power.notify({"timer": "Таймер", "alarm": "Будильник"}.get(kind, "Напоминание"), spoken, urgent=True)
        except Fail as exc:
            log.warning("уведомление не показано: %s", exc)
        self.emit("due", {"kind": kind, "text": spoken})
        self.message("assistant", spoken, due=kind)
        if self.voice:
            self.voice.ring(spoken, times=8 if kind == "alarm" and not late else 1)

    def _scheduled(self, phrase: str) -> None:
        with self._busy:
            self.cancelled.clear()
            try:
                self.run_phrase(phrase)
            except Fail as exc:
                self.say(str(exc), error=True)

    def start(self) -> None:
        self.catalog.scan()
        self.planner.start()
        self.hotkeys.start()
        self.clips.start()

    def close(self) -> None:
        self.stop_everything()
        self.hotkeys.close()
        self.macro.close()
        self.clips.close()
        self.planner.close()
        if self.voice:
            self.voice.close()


def _fill_step(template: str, slots: dict, shell: bool = False) -> str:
    if shell:
        # Сказанное попадает в команду оболочки одним аргументом и не может её изменить
        slots = {k: shlex.quote(v.title if isinstance(v, Item) else str(v)) for k, v in slots.items()}
        template = re.sub(r"""(["'])(\{[a-z]+(?:\|[^}"']*)?\})\1""", r"\2", template)

    def value(m: re.Match) -> str:
        v = slots.get(m[1])
        if v is None:
            return m[2] or ""
        if isinstance(v, Item):
            return f"{v.kind}:{v.id}" if v.kind != "site" or v.id != v.target else v.target
        return v.isoformat(timespec="seconds") if isinstance(v, datetime) else str(v)

    return _SLOT.sub(value, template).strip(" |") if template else ""


def _shown(name: str, value: object) -> str:
    if isinstance(value, Item):
        return value.title
    if isinstance(value, datetime):
        return human_time(value)
    return info.span(value) if name == "duration" else str(value)


def _resolve_currency(phrase: Phrase):
    text = " ".join(phrase.words)
    if len(phrase.words) > 2:
        return None
    return (text, 0.95) if info.currency(text) else None


def default_scenarios() -> list[dict]:
    """Два примера, которые пользователь настраивает под себя."""
    return [
        {
            "id": "game-mode", "title": "Игровой режим", "phrases": ["игровой режим", "режим игры", "хочу поиграть"], "enabled": True,
            "steps": [
                {"do": "dnd.on", "arg": ""}, {"do": "volume.set", "arg": "60"}, {"do": "open", "arg": "Discord"}, {"do": "open", "arg": "Steam"},
            ],
            "reply": "Игровой режим включён. Удачи, {address}",
        },
        {
            "id": "work-mode", "title": "Рабочий режим", "phrases": ["рабочий режим", "режим работы", "давай работать"], "enabled": True,
            "steps": [
                {"do": "dnd.on", "arg": ""}, {"do": "media.pause", "arg": ""}, {"do": "open", "arg": "https://mail.yandex.ru"},
                {"do": "wait", "arg": "1"}, {"do": "open", "arg": "https://calendar.yandex.ru"},
            ],
            "reply": "Рабочий режим. Не отвлекаю",
        },
    ]


