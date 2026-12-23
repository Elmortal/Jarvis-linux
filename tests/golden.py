"""Записывает, как версия на Python понимает фразы: с этим сверяется версия на Rust (tests/phrases.rs).

python tests/golden.py [сколько случайных фраз] [куда записать]
"""

import json
import random
import re
import sys
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT), str(ROOT / "tests")]

import conftest  # noqa: E402,F401
import test_phrases  # noqa: E402

from jarvis import config, demo, engine, nlu, system  # noqa: E402
from jarvis.catalog import Item  # noqa: E402

count = int(sys.argv[1]) if len(sys.argv) > 1 else 1200
target = Path(sys.argv[2]) if len(sys.argv) > 2 else ROOT / "tests/data/phrases.json"
rnd = random.Random(7)
system.DEMO = True


class Now(datetime):
    @classmethod
    def now(cls, tz=None):
        return datetime(2026, 12, 23, 17, 0)


nlu.datetime = Now
home = Path(conftest._home)
a = engine.Assistant(config.Settings(home / "settings.json"), home / "data", home / "config")
demo.fill(a)
a.catalog.scan()
a.catalog.apps["steam"] = Item("app", "steam", "Steam", "steam", ["Steam", "стим"])
a.settings.update({
    "contacts": [{"name": "Петя", "telegram": "petya"}, {"name": "Мама", "telegram": "+79001234567"}, {"name": "Анна Петровна", "telegram": "anna"}],
    "sound": {"names": {"x": "Большие уши"}},
})
a.reload()

SLOTS = {
    "n": ["5", "тридцать", "сто двадцать", "40 процентов", "15%"], "ord": ["второй", "третье", "5", "седьмую", "другой"],
    "duration": ["10 минут", "полчаса", "полтора часа", "час и двадцать минут", "2 дня", "минуту", "пару секунд"],
    "time": ["завтра в 9", "в семь вечера", "в 19:45", "в пятницу утром", "в полночь", "в 8", "к десяти"],
    "wake": ["завтра в 7", "на 7 30", "в шесть утра", "на девять"],
    "text": ["купить молоко и хлеб", "Привет, как дела?", "рецепт борща", "Кино 2026 года!", "выключить духовку"],
    "word": ["котики", "Alice"], "app": ["файрфокс", "телеграм", "дискорд", "стим", "code", "фаерфокс"], "game": ["доту", "контру", "ведьмака", "киберпанк"],
    "site": ["ютуб", "вк", "гитхаб", "авито", "яндекс почту"], "folder": ["загрузки", "документы", "фото"],
    "target": ["ютуб", "телеграм", "доту 2", "загрузки", "браузер", "терминал", "контакт", "чатгпт"], "city": ["Москве", "нижнем новгороде"],
    "currency": ["доллара", "биткоина", "евро", "тона"], "contact": ["Пете", "маме", "анне петровне"],
    "expr": ["15 умножить на 4", "20 процентов от 3500", "сто разделить на семь", "корень из 81", "2,5 + 2,5"],
    "macro": ["вход в игру", "непонятный макрос"], "sound": ["наушники", "колонки", "большие уши", "телевизор"], "ears": ["наушники", "большие уши"],
}


def expand(template: str) -> str:
    """Случайная фраза по шаблону: любые варианты из скобок и любые необязательные части."""
    for _ in range(5):
        template = re.sub(r"<([a-z_]+)>", lambda m: "(" + engine.Assistant.macros[m[1]] + ")", template)
    while re.search(r"[(\[]", template):
        template = re.sub(r"\[([^()\[\]]*)\]", lambda m: rnd.choice([" ", " " + rnd.choice(m[1].split("|")) + " "]), template)
        template = re.sub(r"\(([^()\[\]]*)\)", lambda m: " " + rnd.choice(m[1].split("|")) + " ", template)
    return " ".join(re.sub(r"\{([a-z]+)\}", lambda m: rnd.choice(SLOTS[m[1]]), template).split())


def typo(text: str) -> str:
    """Одна ошибка, как при плохом распознавании."""
    i = rnd.randrange(len(text))
    return rnd.choice([text[:i] + text[i + 1:], text[:i] + rnd.choice("аеиостр") + text[i + 1:], text[:i] + text[i] + text[i:]])


def value(v):
    return f"{v.kind}:{v.id}" if isinstance(v, Item) else v.isoformat(timespec="seconds") if isinstance(v, datetime) else v


templates = [p for c in a.commands.values() for p in c.phrases]
phrases = [line.partition(" =")[0] for line in test_phrases.PHRASES.splitlines() if line]
phrases += [engine.example(p) for p in templates]
while len(phrases) < count:
    one = expand(rnd.choice(templates))
    kind = rnd.random()
    if kind < 0.2:
        one += rnd.choice([" и ", " потом ", " а затем ", ", и "]) + expand(rnd.choice(templates))
    elif kind < 0.45:
        one = typo(one)
    elif kind < 0.55:
        one = rnd.choice(["Пожалуйста, ", "скажи ", "Можешь ", "ну ", "я хочу "]) + one + rnd.choice(["", ".", "?", " пожалуйста"])
    elif kind < 0.6:
        words = one.split()
        rnd.shuffle(words)
        one = " ".join(words)
    phrases.append(one)
phrases = list(dict.fromkeys(p for p in phrases if p.strip()))

mark = next(m for m in test_phrases.test_name_heard_badly_works_with_a_command.pytestmark if m.name == "parametrize")
names = [f"{heard} {rest}" for heard in mark.args[1] for rest in ("сделай погромче", "пойдём гулять в парк")]
for test in (test_phrases.test_wake, test_phrases.test_not_wake, test_phrases.test_talk_with_people_is_not_for_us):
    names += [x if isinstance(x, str) else x[0] for m in test.pytestmark for x in m.args[1]]
names += ["открой ютуб, джарвис.", "джар вис открой ютуб", "Эй, Джарвис!  Который час?", "ну что джарвис как дела"]

out = {
    "contacts": [c["name"] for c in a.settings.get("contacts")],
    "macros": [m["title"] for m in a.macro.items],
    "sound_names": list(a.outputs.names.values()),
    "sound_titles": [i["title"] for i in a.outputs.list()],
    "scenarios": a.scenarios,
    "items": [{"kind": i.kind, "id": i.id, "title": i.title, "target": i.target, "names": i.names} for i in a.catalog.items()],
    "examples": {c.id: engine.example(c.phrases[0]) for c in a.commands.values()},
    "wake": [[text, a.addressed(text)] for text in names],
    "cases": [
        [text, [[m.command.id, {k: value(v) for k, v in m.slots.items()}] for m in a.matcher.parse(nlu.Phrase.parse(text))]]
        for text in phrases
    ],
}
target.parent.mkdir(parents=True, exist_ok=True)
rows = lambda items: "[\n" + ",\n".join(json.dumps(i, ensure_ascii=False) for i in items) + "\n]"
target.write_text("{\n" + ",\n".join(f"{json.dumps(k)}: {rows(v) if isinstance(v, list) else json.dumps(v, ensure_ascii=False)}" for k, v in out.items()) + "\n}\n")
understood = sum(bool(c[1]) for c in out["cases"])
print(f"{target}: фраз {len(phrases)}, поняты {understood}, имя {len(names)}")
