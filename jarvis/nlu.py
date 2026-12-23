"""Разбор русских фраз: нормализация, числа, шаблоны команд, исправление ошибок распознавания.

Шаблоны пишутся так:
    (сделай|поставь) громкость [на] {n}
где (a|b) — варианты, [x] — необязательная часть, {n} — слот, <open> — макрос из набора команд.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from datetime import datetime, timedelta
from difflib import SequenceMatcher
from functools import lru_cache
from typing import Callable

# --- нормализация -----------------------------------------------------------

FILLERS = {
    "пожалуйста", "плиз", "будь", "добр", "добра", "любезен", "ка", "ну", "эй", "слушай",
    "короче", "давай", "сэр", "типа", "а", "и",
}
POLITE = {"пожалуйста", "плиз", "пожалуй"}  # выбрасываем и из середины фразы

_TOKEN = re.compile(r"[a-zа-я0-9+#]+(?:[.:/@_-][a-zа-я0-9+#]+)*%?", re.I)


@dataclass
class Token:
    word: str  # нормализованное слово или число
    start: int  # позиция в исходной строке
    end: int


def tokenize(text: str) -> list[Token]:
    low = text.lower().replace("ё", "е")
    out = []
    for m in _TOKEN.finditer(low):
        word = m.group()
        if re.fullmatch(r"[а-я]+-[а-я]+", word):  # «открой-ка», «кое-что»
            head, tail = word.split("-", 1)
            out.append(Token(head, m.start(), m.start() + len(head)))
            if tail != "ка":
                out.append(Token(tail, m.start() + len(head) + 1, m.end()))
            continue
        if word.endswith("%"):
            out.append(Token(word[:-1], m.start(), m.end()))
            out.append(Token("процентов", m.end(), m.end()))
            continue
        out.append(Token(word, m.start(), m.end()))
    return out


UNITS = {
    "ноль": 0, "один": 1, "одну": 1, "одна": 1, "одно": 1, "два": 2, "две": 2, "три": 3,
    "четыре": 4, "пять": 5, "шесть": 6, "семь": 7, "восемь": 8, "девять": 9, "десять": 10,
    "одиннадцать": 11, "двенадцать": 12, "тринадцать": 13, "четырнадцать": 14,
    "пятнадцать": 15, "шестнадцать": 16, "семнадцать": 17, "восемнадцать": 18,
    "девятнадцать": 19,
}
TENS = {
    "двадцать": 20, "тридцать": 30, "сорок": 40, "пятьдесят": 50, "шестьдесят": 60,
    "семьдесят": 70, "восемьдесят": 80, "девяносто": 90,
}
HUNDREDS = {
    "сто": 100, "двести": 200, "триста": 300, "четыреста": 400, "пятьсот": 500,
    "шестьсот": 600, "семьсот": 700, "восемьсот": 800, "девятьсот": 900,
}
THOUSAND = {"тысяча", "тысячу", "тысячи", "тысяч"}
ORDINALS = {
    "перв": 1, "втор": 2, "трет": 3, "четверт": 4, "пят": 5, "шест": 6, "седьм": 7,
    "восьм": 8, "девят": 9, "десят": 10,
}
_ORD_END = re.compile(r"(ый|ой|ий|ая|ое|ье|ья|ую|ью|ого|его|ом|ем|ые)$")


def ordinal(word: str) -> int | None:
    if word.isdigit():
        return int(word)
    stem = _ORD_END.sub("", word)
    return ORDINALS.get(stem) if stem != word else None


def digitize(tokens: list[Token]) -> list[Token]:
    """«две тысячи тридцать пять» → 2035, позиции в исходном тексте сохраняются."""
    out: list[Token] = []
    i = 0
    while i < len(tokens):
        total = current = 0
        level = 5  # 4 — тысячи, 3 — сотни, 2 — десятки, 1 — единицы
        j = i
        used_thousand = False
        while j < len(tokens):
            w = tokens[j].word
            if w in HUNDREDS and level > 3:
                current += HUNDREDS[w]
                level = 3
            elif w in TENS and level > 2:
                current += TENS[w]
                level = 2
            elif w in UNITS and level > 1:
                if UNITS[w] >= 10 and level == 2:
                    break
                current += UNITS[w]
                level = 1
            elif w in THOUSAND and not used_thousand:
                total += (current or 1) * 1000
                current = 0
                level = 4
                used_thousand = True
            else:
                break
            j += 1
        if j > i:
            out.append(Token(str(total + current), tokens[i].start, tokens[j - 1].end))
            i = j
        else:
            out.append(tokens[i])
            i += 1
    return out


# --- похожесть слов ---------------------------------------------------------

_LAT = {
    "а": "a", "б": "b", "в": "v", "г": "g", "д": "d", "е": "e", "ж": "zh", "з": "z",
    "и": "i", "й": "y", "к": "k", "л": "l", "м": "m", "н": "n", "о": "o", "п": "p",
    "р": "r", "с": "s", "т": "t", "у": "u", "ф": "f", "х": "h", "ц": "c", "ч": "ch",
    "ш": "sh", "щ": "sh", "ъ": "", "ы": "i", "ь": "", "э": "e", "ю": "yu", "я": "ya",
}


@lru_cache(maxsize=8192)
def sound_key(text: str) -> str:
    """Грубый «звуковой» ключ, чтобы сравнивать «дискорд» и Discord."""
    s = "".join(_LAT.get(ch, ch) for ch in text.lower().replace("ё", "е"))
    for a, b in (
        ("sch", "sh"), ("ck", "k"), ("ph", "f"), ("qu", "kv"), ("x", "ks"), ("w", "v"),
        ("th", "t"), ("oo", "u"), ("ee", "i"), ("ea", "i"), ("dzh", "j"), ("c", "k"),
        ("kh", "ch"), ("ya", "a"), ("yu", "u"), ("y", "i"), ("j", "zh"),
    ):
        s = s.replace(a, b)
    s = re.sub(r"[^a-z0-9]+", "", s)
    return re.sub(r"(.)\1+", r"\1", s)


@lru_cache(maxsize=65536)
def similar(a: str, b: str) -> float:
    if a == b:
        return 1.0
    if not a or not b:
        return 0.0
    return SequenceMatcher(None, a, b, autojunk=False).ratio()


def name_score(query: str, name: str) -> float:
    """Насколько произнесённое похоже на название: 0…1."""
    q, n = query.lower().replace("ё", "е"), name.lower().replace("ё", "е")
    if q == n:
        return 1.0
    kq, kn = sound_key(q), sound_key(n)
    if kq and kq == kn:
        return 0.97
    if len(kq) < 3:
        return 0.0
    # Падежи: «открой музыку» → «музыка»
    if len(q) > 4 and len(n) > 4 and abs(len(q) - len(n)) <= 2:
        stem = min(len(q), len(n)) - 1
        if q[:stem] == n[:stem]:
            return 0.93
    return similar(kq, kn) * 0.96


@lru_cache(maxsize=65536)
def distance(a: str, b: str) -> int:
    """Расстояние Левенштейна."""
    if abs(len(a) - len(b)) > 3:
        return 9
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i]
        for j, cb in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[-1] + 1, prev[j - 1] + (ca != cb)))
        prev = cur
    return prev[-1]


def _prefix(a: str, b: str) -> int:
    n = 0
    while n < min(len(a), len(b)) and a[n] == b[n]:
        n += 1
    return n


# --- имя ассистента ---------------------------------------------------------

# Так маленькая модель реально слышит «Джарвис» — собрано на прогонах распознавания.
WAKE_VARIANTS = {
    "джарвис": {
        "жарвис", "жарвиз", "жарвес", "джарвес", "джарвиз", "джервис", "чарвис", "шарвис",
        "жаррис", "жарлис", "чарлис", "чарлиз", "джарис", "джарви", "жарви", "jarvis",
        "джарвич", "жарвич", "джарльс", "жарльс", "чарльс", "чарльз", "чарлз", "джарльз", "жарльз",
    },
}


def is_wake(word: str, wake_words: list[str]) -> bool:
    for wake in wake_words:
        wake = wake.lower().replace("ё", "е").strip()
        if not wake:
            continue
        if word == wake or word in WAKE_VARIANTS.get(wake, ()):
            return True
        # Одна-две ошибки, но только если слово длинное и «скелет» согласных совпал.
        limit = 1 if len(wake) < 6 else 2
        if len(word) >= 5 and distance(word, wake) <= limit:
            skeleton = lambda w: re.sub(r"[аеиоуыэюяьъй]", "", w)
            if distance(skeleton(word), skeleton(wake)) <= 1:
                return True
    return False


def split_wake(text: str, wake_words: list[str]) -> tuple[bool, str]:
    """Возвращает (обратились ли к ассистенту, остаток фразы)."""
    tokens = tokenize(text)
    for i, tok in enumerate(tokens[:4]):
        if is_wake(tok.word, wake_words):
            rest = text[tokens[i + 1].start:] if i + 1 < len(tokens) else ""
            return True, rest.strip()
        if i + 1 < len(tokens) and is_wake(tok.word + tokens[i + 1].word, wake_words):  # «джар вис»
            return True, text[tokens[i + 2].start:].strip() if i + 2 < len(tokens) else ""
    if len(tokens) > 1 and is_wake(tokens[-1].word, wake_words):
        return True, text[: tokens[-1].start].strip(" ,.")
    return False, text


_SOUNDS = str.maketrans({
    "ч": "ж", "ш": "ж", "щ": "ж", "е": "а", "э": "а", "я": "а", "ы": "и", "й": "и", "ф": "в", "з": "с", "ц": "с",
    "ю": "у", "т": "д", "п": "б", "к": "г", "х": "г", "ь": None, "ъ": None,
})


def _sound(word: str) -> str:
    """Как слово слышится: похожие звуки сводятся к одному, повторы убираются."""
    return re.sub(r"(.)\1+", r"\1", word.lower().replace("ё", "е").replace("дж", "ж").translate(_SOUNDS))


def like_wake(text: str, wake_words: list[str]) -> str | None:
    """Первое слово отдалённо похоже на имя: «шервис», «джарлиз», «жарри». Возвращает остаток фразы.

    Одного сходства мало: вызывающий принимает его, только если дальше идёт понятная команда.
    """
    tokens = tokenize(text)
    if len(tokens) < 2 or len(tokens[0].word) < 4:
        return None
    heard = _sound(tokens[0].word)
    for wake in wake_words:
        name = _sound(wake)
        # «д» вместо «дж» тоже бывает, но так начинаются обычные имена: Денис, Давид — поэтому строже
        limit = len(name) // 2 if heard[:1] == name[0] else 2 if {heard[:1], name[0]} == {"ж", "д"} else -1
        if len(name) >= 5 and distance(heard, name) <= limit:
            return text[tokens[1].start:].strip()
    return None


# --- время и длительность ---------------------------------------------------

_DUR = {
    "секунд": 1, "минут": 60, "час": 3600, "ден": 86400, "дн": 86400, "сут": 86400,
}


def parse_duration(words: list[str]) -> int | None:
    """«1 час 30 минут», «полчаса», «полтора часа», «минуту» → секунды."""
    total = 0.0
    pending: float | None = None
    found = False
    for w in words:
        if w in ("и", "на", "через"):
            continue
        if w == "полчаса":
            total += 1800
            found = True
        elif w in ("полтора", "полторы"):
            pending = 1.5
        elif w in ("пол", "половину", "половина"):
            pending = 0.5
        elif w == "пару":
            pending = 2
        elif re.fullmatch(r"\d+", w):
            if pending is not None:
                return None
            pending = float(w)
        else:
            unit = next((v for k, v in _DUR.items() if w.startswith(k)), None)
            if unit is None:
                return None
            total += (1 if pending is None else pending) * unit
            pending = None
            found = True
    if not found or pending is not None:
        return None
    return int(total)


WEEKDAYS = {
    "понедельник": 0, "вторник": 1, "среду": 2, "среда": 2, "четверг": 3, "пятницу": 4, "пятница": 4,
    "субботу": 5, "суббота": 5, "воскресенье": 6,
}


def parse_time(words: list[str], now: datetime | None = None, exact: bool = False) -> datetime | None:
    """«в 7 30», «завтра в 9 утра», «в 19:45», «в 8 вечера» → ближайший момент.

    exact: понимать час буквально — будильник «на 7» ставят на утро, а не на 19:00.
    """
    now = now or datetime.now()
    day = 0
    explicit_day = False
    default = None
    nums: list[int] = []
    part = ""
    for w in words:
        if w in ("в", "во", "на", "к", "час", "часа", "часов", "минут", "минуты", "ровно", "00"):
            continue
        if w == "сегодня":
            explicit_day = True
        elif w == "завтра":
            day, explicit_day = 1, True
        elif w == "послезавтра":
            day, explicit_day = 2, True
        elif w in ("утра", "утром"):
            part, default = "am", 9
        elif w in ("дня", "днем", "вечера", "вечером"):
            part, default = "pm", 14 if w[0] == "д" else 19
        elif w in ("ночи", "ночью"):
            part, default = "night", 23
        elif w in WEEKDAYS:
            day, explicit_day = (WEEKDAYS[w] - now.weekday()) % 7 or 7, True
        elif w in ("полдень", "полудень"):
            nums = [12]
        elif w == "полночь":
            nums, part = [0], ""
        elif m := re.fullmatch(r"(\d{1,2})[:.](\d{2})", w):
            nums = [int(m[1]), int(m[2])]
        elif w.isdigit():
            nums.append(int(w))
        else:
            return None
    if len(nums) == 3 and nums[1] == 0:  # «семь ноль пять»
        nums = [nums[0], nums[2]]
    if not nums and (explicit_day or default):
        nums, part = [default or 9], ""
    if not nums or len(nums) > 2:
        return None
    hour, minute = nums[0], nums[1] if len(nums) == 2 else 0
    if part == "pm" and hour < 12:
        hour += 12
    if part == "night" and hour == 12:
        hour = 0
    if hour > 23 or minute > 59:
        return None
    when = now.replace(hour=hour, minute=minute, second=0, microsecond=0) + timedelta(days=day)
    if when <= now and not explicit_day:
        # «в 8» в три часа дня — это 20:00, а не завтрашнее утро
        if not exact and not part and hour < 12 and when + timedelta(hours=12) > now:
            when += timedelta(hours=12)
        else:
            when += timedelta(days=1)
    return when if when > now else None


# --- шаблоны ----------------------------------------------------------------

SLOT_ANY = r"((?: [^ ]+)+?)"
_DAY = "сегодня|завтра|послезавтра|" + "|".join(WEEKDAYS)
_PART = "утра|утром|дня|днем|вечера|вечером|ночи|ночью|полдень|полночь"
_CLOCK = r"\d{1,2}(?:[:.]\d\d)?(?: час(?:а|ов)?)?(?: 0)?(?: \d{1,2})?(?: минут[а-я]?)?(?: ровно)?"
SLOTS: dict[str, str] = {
    # У времени и длительности своя грамматика: за ними обычно сразу идёт свободный текст
    "duration": r"((?:(?: и)?(?: (?:\d+|полтора|полторы|пол|пару|половину))?"
                r" (?:полчаса|секунд[а-я]?|минут[а-я]?|час(?:а|ов|ик)?|день|дня|дней|сутки|суток)(?![^ ]))+)",
    "time": rf"((?:(?: (?:в|во|на|к))?(?: ровно)? (?:{_DAY}|{_PART}|{_CLOCK})(?![^ ]))+)",
    "wake": rf"((?:(?: (?:в|во|на|к))?(?: ровно)? (?:{_DAY}|{_PART}|{_CLOCK})(?![^ ]))+)",
    "contact": r"((?: [^ ]+){%d})",
    "n": r"((?: \d+)(?: процент[а-я]*)?)",
    "ord": r"((?: [^ ]+))",
    "word": r"((?: [^ ]+))",
}


class TemplateError(ValueError):
    pass


@dataclass
class Template:
    source: str
    regexes: list[re.Pattern]
    slots: list[str]
    literals: frozenset[str]
    weight: int  # сколько букв задано буквально — чем больше, тем точнее шаблон


def _expand(source: str, macros: dict[str, str], depth: int = 0) -> str:
    if depth > 5:
        raise TemplateError(f"зацикленный макрос: {source}")

    def repl(m: re.Match) -> str:
        if m[1] not in macros:
            raise TemplateError(f"неизвестный макрос <{m[1]}>")
        return "(" + _expand(macros[m[1]], macros, depth + 1) + ")"

    return re.sub(r"<([a-z_]+)>", repl, source)


def compile_template(source: str, macros: dict[str, str] | None = None) -> Template:
    text = _expand(source.lower().replace("ё", "е"), macros or {})
    parts = re.findall(r"\{[a-z]+\}|[()\[\]|]|[^\s()\[\]|{}]+", text)
    if "".join(parts) != re.sub(r"\s+", "", text):
        raise TemplateError(f"не могу разобрать шаблон: {source}")
    pos = 0
    slots: list[str] = []
    literals: set[str] = set()

    def alternatives(closer: str | None) -> tuple[str, int]:
        nonlocal pos
        options: list[tuple[str, int]] = []
        seq, weight = "", 0
        while pos < len(parts):
            p = parts[pos]
            pos += 1
            if p == "(":
                rx, w = alternatives(")")
                seq += rx
                weight += w
            elif p == "[":
                rx, _ = alternatives("]")
                seq += rx + "?"
            elif p == "|":
                options.append((seq, weight))
                seq, weight = "", 0
            elif p in ")]":
                if p != closer:
                    raise TemplateError(f"лишняя скобка в «{source}»")
                options.append((seq, weight))
                return "(?:" + "|".join(o for o, _ in options) + ")", max(w for _, w in options)
            elif p.startswith("{"):
                name = p[1:-1]
                seq += SLOTS.get(name, SLOT_ANY)
                slots.append(name)
            else:
                literals.add(p)
                seq += " " + re.escape(p)
                weight += len(p)
        if closer:
            raise TemplateError(f"не закрыта скобка в «{source}»")
        options.append((seq, weight))
        return "(?:" + "|".join(o for o, _ in options) + ")", max(w for _, w in options)

    regex, weight = alternatives(None)
    if len(set(slots)) != len(slots):
        raise TemplateError(f"слот повторяется в «{source}»")
    if not literals and not slots:
        raise TemplateError("пустая фраза")
    # Имя из одного, двух или трёх слов — отдельные варианты, иначе не понять, где кончается имя и начинается текст
    regexes = [re.compile(regex.replace("{%d}", "{%d}" % n)) for n in ((1, 2, 3) if "contact" in slots else (1,))]
    return Template(source, regexes, slots, frozenset(literals), weight)


@dataclass
class Match:
    command: object
    slots: dict[str, object]
    score: float
    template: str


@dataclass
class Phrase:
    """Разобранный ввод: слова для сопоставления и их место в исходном тексте."""

    text: str
    tokens: list[Token]
    words: list[str] = field(init=False)

    def __post_init__(self):
        self.words = [t.word for t in self.tokens]

    @classmethod
    def parse(cls, text: str) -> "Phrase":
        tokens = digitize([t for t in tokenize(text) if t.word not in POLITE])
        # Слова-паразиты убираем только по краям, чтобы не портить свободный текст.
        while tokens and tokens[0].word in FILLERS:
            tokens = tokens[1:]
        while tokens and tokens[-1].word in FILLERS:
            tokens = tokens[:-1]
        return cls(text, tokens)

    def part(self, i: int, j: int) -> "Phrase":
        return Phrase(self.text, self.tokens[i:j])

    def raw(self, i: int, j: int) -> str:
        """Исходный текст слов i..j вместе с регистром и пунктуацией."""
        if i >= j:
            return ""
        end = self.tokens[j - 1].end
        tail = re.match(r"[!?.…)»\"]+", self.text[end:])
        return self.text[self.tokens[i].start : end + (tail.end() if tail else 0)]


Resolver = Callable[[Phrase], "tuple[object, float] | None"]


def resolve_n(p: Phrase):
    return (int(p.words[0]), 1.0) if p.words[0].isdigit() else None


def resolve_ord(p: Phrase):
    value = ordinal(p.words[0])
    return (value, 1.0) if value else None


def resolve_duration(p: Phrase):
    value = parse_duration(p.words)
    return (value, 1.0) if value else None


def resolve_time(p: Phrase):
    value = parse_time(p.words)
    return (value, 1.0) if value else None


def resolve_wake_time(p: Phrase):
    value = parse_time(p.words, exact=True)
    return (value, 1.0) if value else None


def resolve_text(p: Phrase):
    raw = p.raw(0, len(p.tokens)).strip()
    return (raw, 0.75) if raw else None


BASE_RESOLVERS: dict[str, Resolver] = {
    "n": resolve_n, "ord": resolve_ord, "duration": resolve_duration, "time": resolve_time, "wake": resolve_wake_time,
    "text": resolve_text, "word": resolve_text, "city": resolve_text,
}

# «скажи, какая погода», «можешь открыть ютуб»: без вступления это обычная команда
LEAD_IN = {"скажи", "подскажи", "можешь", "можно", "хочу", "я", "мне", "надо", "нужно", "ты", "бы", "теперь", "еще", "сейчас", "быстро", "срочно", "тогда"}

CONNECTORS = ("а затем", "и затем", "а потом", "и потом", "после этого", "затем", "потом", "и", "а также")


class Matcher:
    def __init__(self, resolvers: dict[str, Resolver] | None = None):
        self.resolvers = {**BASE_RESOLVERS, **(resolvers or {})}
        self.entries: list[tuple[Template, object, re.Pattern]] = []
        self.vocab: set[str] = set()

    def add(self, template: Template, command: object) -> None:
        unknown = [s for s in template.slots if s not in self.resolvers]
        if unknown:
            raise TemplateError(f"неизвестный слот {{{unknown[0]}}} в «{template.source}»")
        self.entries += [(template, command, rx) for rx in template.regexes]
        self.vocab |= {w for w in template.literals if len(w) > 3}

    # Сопоставление одной команды

    def _match(self, phrase: Phrase, words: list[str]) -> Match | None:
        if not words:
            return None
        line = "".join(" " + w for w in words)
        # Позиции пробелов → номера слов
        starts = {}
        at = 0
        for idx, w in enumerate(words):
            starts[at] = idx
            at += len(w) + 1
        starts[at] = len(words)
        best: Match | None = None
        for template, command, regex in self.entries:
            m = regex.fullmatch(line)
            if not m:
                continue
            values: dict[str, object] = {}
            quality = 1.0
            for name, group in zip(template.slots, range(1, len(template.slots) + 1)):
                if m.start(group) < 0:
                    continue  # слот внутри необязательной части
                i, j = starts[m.start(group)], starts[m.end(group)]
                got = self.resolvers[name](phrase.part(i, j))
                if got is None:
                    break
                values[name] = got[0]
                quality = min(quality, got[1])
            else:
                score = quality * 100 + min(template.weight, 60) + getattr(command, "priority", 0)
                if best is None or score > best.score:
                    best = Match(command, values, score, template.source)
        return best

    def match(self, phrase: Phrase, fuzzy: bool = True) -> Match | None:
        found = self._match(phrase, phrase.words)
        if found or not fuzzy:
            return found
        fixed = self._correct(phrase.words)
        return self._match(phrase, fixed) if fixed != phrase.words else None

    def _correct(self, words: list[str]) -> list[str]:
        """Подтягивает расслышанное с ошибкой слово к ближайшему из словаря команд."""
        out = []
        for w in words:
            if w in self.vocab or len(w) < 4 or w.isdigit():
                out.append(w)
                continue
            limit = 1 if len(w) < 6 else 2
            best = min(self.vocab, key=lambda v: (distance(w, v), -_prefix(w, v), v), default=w)
            out.append(best if distance(w, best) <= limit else w)
        return out

    # Несколько команд в одной фразе

    def _cuts(self, words: list[str]) -> list[tuple[int, int]]:
        cuts = []
        i = 0
        while i < len(words):
            for c in CONNECTORS:
                cw = c.split()
                if words[i : i + len(cw)] == cw:
                    cuts.append((i, i + len(cw)))
                    i += len(cw) - 1
                    break
            i += 1
        return cuts

    def parse(self, phrase: Phrase, fuzzy: bool = True) -> list[Match]:
        """Одна или несколько команд; пустой список — ничего не поняли."""
        cuts = self._cuts(phrase.words)
        whole = self.match(phrase, fuzzy=False)
        if whole and ("text" not in whole.slots or not cuts):
            return [whole]
        # «напечатай привет и пока»: разделить не выйдет, и весь хвост останется текстом.
        split = self._split(phrase, cuts, fuzzy) if cuts else None
        if split:
            return split
        if whole is None and fuzzy:
            whole = self.match(phrase)
        if whole is None and len(phrase.words) > 1 and phrase.words[0] in LEAD_IN:
            return self.parse(phrase.part(1, len(phrase.words)), fuzzy)
        return [whole] if whole else []

    def _split(self, phrase: Phrase, cuts: list[tuple[int, int]], fuzzy: bool) -> list[Match] | None:
        n = len(phrase.words)

        @lru_cache(maxsize=None)
        def solve(start: int, verb: str) -> tuple[Match, ...] | None:
            ends = [c for c in cuts if c[0] > start] + [(n, n)]
            for end, nxt in ends:
                part = phrase.part(start, end)
                if not part.words:
                    continue
                m = self.match(part, fuzzy)
                if m is None and verb:
                    # «открой телеграм и ютуб» — глагол переносим на вторую часть
                    carried = Phrase(phrase.text, [Token(verb, 0, 0), *part.tokens])
                    m = self.match(carried, fuzzy)
                if m is None:
                    continue
                if "text" in m.slots and nxt < n:
                    continue
                if end == n:
                    return (m,)
                rest = solve(nxt, part.words[0] if m.slots else verb)
                if rest:
                    return (m, *rest)
            return None

        got = solve(0, "")
        return list(got) if got and len(got) > 1 else None
