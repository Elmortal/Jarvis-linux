"""Сведения: погода, курсы, состояние компьютера, место на диске, поиск файлов."""

from __future__ import annotations

import json
import os
import re
import shutil
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from .system import Fail

UA = {"User-Agent": "jarvis-linux/0.1 (+https://github.com/Elmortal/Jarvis-linux)"}
_cache: dict[str, tuple[float, object]] = {}


def fetch(url: str, ttl: float = 600, headers: dict | None = None, raw: bool = False):
    hit = _cache.get(url)
    if hit and time.monotonic() - hit[0] < ttl:
        return hit[1]
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers={**UA, **(headers or {})}), timeout=10) as r:
            body = r.read().decode("utf-8", "replace")
    except (urllib.error.URLError, OSError) as exc:
        if hit:
            return hit[1]  # лучше чуть устаревшие данные, чем ничего
        raise Fail("Нет связи с интернетом") from exc
    data = body if raw else json.loads(body)
    _cache[url] = (time.monotonic(), data)
    return data


def plural(n: float, one: str, few: str, many: str) -> str:
    if n != int(n):
        return few
    n = abs(int(n))
    if n % 10 == 1 and n % 100 != 11:
        return one
    if 2 <= n % 10 <= 4 and not 12 <= n % 100 <= 14:
        return few
    return many


# --- погода -----------------------------------------------------------------

_WMO = {
    0: "ясно", 1: "малооблачно", 2: "переменная облачность", 3: "пасмурно", 45: "туман", 48: "туман с изморозью",
    51: "лёгкая морось", 53: "морось", 55: "сильная морось", 56: "ледяная морось", 57: "ледяная морось",
    61: "небольшой дождь", 63: "дождь", 65: "сильный дождь", 66: "ледяной дождь", 67: "ледяной дождь",
    71: "небольшой снег", 73: "снег", 75: "сильный снег", 77: "снежная крупа", 80: "кратковременный дождь",
    81: "ливень", 82: "сильный ливень", 85: "снегопад", 86: "сильный снегопад", 95: "гроза", 96: "гроза с градом",
    99: "сильная гроза с градом",
}


def _place(city: str) -> dict:
    # «в Москве» → пробуем как есть, затем с типичными окончаниями именительного падежа
    variants = [city]
    if re.search(r"[а-я]$", city, re.I):
        stem = city[:-1]
        if city[-1] in "еи":
            variants += [stem + "а", stem, stem + "ь", stem + "я"]
        elif city[-1] in "у":
            variants += [stem + "а", stem]
    for name in variants:
        url = "https://geocoding-api.open-meteo.com/v1/search?" + urllib.parse.urlencode(
            {"name": name, "count": 1, "language": "ru"}
        )
        found = fetch(url, ttl=86400).get("results")
        if found:
            return found[0]
    raise Fail(f"Не нашёл город {city}")


def weather(city: str, day: int = 0) -> dict:
    if not city:
        raise Fail("Укажите город в настройках или скажите: погода в Москве")
    place = _place(city)
    url = "https://api.open-meteo.com/v1/forecast?" + urllib.parse.urlencode({
        "latitude": place["latitude"], "longitude": place["longitude"], "timezone": "auto", "forecast_days": 3,
        "current": "temperature_2m,apparent_temperature,weather_code,wind_speed_10m",
        "daily": "weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max",
        "wind_speed_unit": "ms",
    })
    data = fetch(url, ttl=900)
    now, daily = data["current"], data["daily"]
    out = {
        "city": place["name"], "temp": round(now["temperature_2m"]), "feels": round(now["apparent_temperature"]),
        "sky": _WMO.get(now["weather_code"], ""), "wind": round(now["wind_speed_10m"]),
        "max": round(daily["temperature_2m_max"][day]), "min": round(daily["temperature_2m_min"][day]),
        "rain": daily["precipitation_probability_max"][day] or 0, "day_sky": _WMO.get(daily["weather_code"][day], ""),
    }
    deg = lambda t: f"{t} {plural(t, 'градус', 'градуса', 'градусов')}"
    if day:
        when = {1: "Завтра", 2: "Послезавтра"}[day]
        out["text"] = f"{when}, {out['city']}: {out['day_sky']}, от {out['min']} до {deg(out['max'])}"
    else:
        out["text"] = f"{out['city']}: {deg(out['temp'])}, {out['sky']}, ветер {out['wind']} метров в секунду"
        if abs(out["feels"] - out["temp"]) >= 3:
            out["text"] += f", ощущается как {out['feels']}"
    if out["rain"] >= 50:
        out["text"] += f". Вероятность осадков {out['rain']} процентов"
    return out


# --- курсы ------------------------------------------------------------------

FIAT = {
    "USD": ("доллар", ["доллар", "доллара", "бакс", "бакса"]), "EUR": ("евро", ["евро"]),
    "CNY": ("юань", ["юань", "юаня"]), "GBP": ("фунт", ["фунт", "фунта"]), "KZT": ("тенге", ["тенге"]),
    "BYN": ("белорусский рубль", ["белорусского рубля", "белорусский рубль"]), "TRY": ("лира", ["лира", "лиры"]),
    "UAH": ("гривна", ["гривна", "гривны"]), "JPY": ("иена", ["иена", "иены", "йены"]),
}
CRYPTO = {
    "bitcoin": ("биткоин", ["биткоин", "биткоина", "биток", "битка", "btc", "биткойна", "биткойн"]),
    "ethereum": ("эфир", ["эфир", "эфира", "эфириум", "эфириума", "eth"]),
    "tether": ("USDT", ["usdt", "тезер", "тезера", "юсдт", "юэсдэтэ"]),
    "the-open-network": ("тон", ["тон", "тона", "тонкоин", "тонкоина", "ton"]),
    "solana": ("солана", ["солана", "соланы", "сол", "sol"]), "dogecoin": ("доги", ["доги", "догикоин", "догикоина"]),
}


def currency(name: str) -> bool:
    word = name.lower().strip()
    return any(word == code.lower() or word in words for code, (_, words) in [*FIAT.items(), *CRYPTO.items()])


def rate(name: str) -> str:
    word = name.lower().strip()
    for code, (title, words) in FIAT.items():
        if word in words or word == code.lower():
            v = fetch("https://www.cbr-xml-daily.ru/daily_json.js", ttl=3600)["Valute"][code]
            value, old = v["Value"] / v["Nominal"], v["Previous"] / v["Nominal"]
            trend = "вырос" if value > old else "снизился" if value < old else "не изменился"
            return f"{title.capitalize()} по курсу ЦБ — {money(value)} ({trend})"
    for coin, (title, words) in CRYPTO.items():
        if word in words:
            data = fetch(
                f"https://api.coingecko.com/api/v3/simple/price?ids={coin}&vs_currencies=usd,rub&include_24hr_change=true",
                ttl=120,
            )[coin]
            change = data.get("usd_24h_change") or 0
            return f"{title[0].upper() + title[1:]}: {number(data['usd'])} $, {number(data['rub'])} ₽, за сутки {change:+.1f}%"
    raise Fail(f"Не знаю курс «{name}»")


def number(value: float) -> str:
    digits = 0 if value >= 1000 else 2
    return f"{value:,.{digits}f}".replace(",", " ").replace(".", ",")


def money(rub: float) -> str:
    return f"{number(rub)} ₽"


def rates_brief() -> list[dict]:
    valute = fetch("https://www.cbr-xml-daily.ru/daily_json.js", ttl=3600)["Valute"]
    out = [
        {"code": c, "value": valute[c]["Value"] / valute[c]["Nominal"],
         "delta": valute[c]["Value"] / valute[c]["Nominal"] - valute[c]["Previous"] / valute[c]["Nominal"]}
        for c in ("USD", "EUR", "CNY")
    ]
    return out


# --- компьютер --------------------------------------------------------------


def _meminfo() -> dict[str, int]:
    return {k: int(v.split()[0]) * 1024 for k, v in (l.split(":") for l in Path("/proc/meminfo").read_text().splitlines())}


_cpu_last: tuple[float, float] | None = None


def cpu_percent() -> float:
    """Загрузка с прошлого вызова."""
    global _cpu_last
    parts = [float(x) for x in Path("/proc/stat").read_text().split("\n", 1)[0].split()[1:]]
    idle, total = parts[3] + parts[4], sum(parts[:8])
    last, _cpu_last = _cpu_last, (idle, total)
    if not last or total == last[1]:
        return 0.0
    return max(0.0, min(100.0, 100 * (1 - (idle - last[0]) / (total - last[1]))))


def temperature() -> float | None:
    best = None
    for hw in Path("/sys/class/hwmon").glob("hwmon*") if Path("/sys/class/hwmon").exists() else []:
        try:
            if (hw / "name").read_text().strip() in ("coretemp", "k10temp", "zenpower", "cpu_thermal"):
                best = max([best or 0, *(int(f.read_text()) / 1000 for f in hw.glob("temp*_input"))])
        except (OSError, ValueError):
            continue
    return best


def battery() -> dict | None:
    root = Path("/sys/class/power_supply")
    for bat in root.glob("BAT*") if root.exists() else []:
        try:
            return {
                "percent": int((bat / "capacity").read_text()),
                "charging": (bat / "status").read_text().strip() in ("Charging", "Full"),
            }
        except (OSError, ValueError):
            continue
    return None


def system() -> dict:
    mem = _meminfo()
    disk = shutil.disk_usage(Path.home())
    return {
        "cpu": round(cpu_percent()), "mem": round(100 * (1 - mem["MemAvailable"] / mem["MemTotal"])),
        "mem_total": mem["MemTotal"], "mem_used": mem["MemTotal"] - mem["MemAvailable"],
        "disk": round(100 * disk.used / disk.total), "disk_free": disk.free, "disk_total": disk.total,
        "temp": temperature(), "battery": battery(), "uptime": float(Path("/proc/uptime").read_text().split()[0]),
    }


def size(n: float) -> str:
    for unit in ("Б", "КБ", "МБ", "ГБ", "ТБ"):
        if n < 1024 or unit == "ТБ":
            return f"{n:.0f} {unit}" if n >= 10 or unit == "Б" else f"{n:.1f} {unit}".replace(".", ",")
        n /= 1024
    return ""


def span(seconds: float) -> str:
    """90 → «1 минута 30 секунд»"""
    seconds = int(seconds)
    parts = []
    for unit, words in (
        (86400, ("день", "дня", "дней")), (3600, ("час", "часа", "часов")), (60, ("минута", "минуты", "минут")),
        (1, ("секунда", "секунды", "секунд")),
    ):
        count, seconds = divmod(seconds, unit)
        if count:
            parts.append(f"{count} {plural(count, *words)}")
    return " ".join(parts[:2]) or "0 секунд"


def top_processes(limit: int = 5) -> list[dict]:
    page = os.sysconf("SC_PAGE_SIZE")
    totals: dict[str, int] = {}
    for proc in Path("/proc").iterdir():
        if proc.name.isdigit():
            try:
                name = (proc / "comm").read_text().strip()
                # shared вычитаем, иначе браузер из 30 процессов «съест» больше памяти, чем есть
                rss, shared = (int(x) * page for x in (proc / "statm").read_text().split()[1:3])
            except (OSError, ValueError):
                continue
            totals[name] = totals.get(name, 0) + rss - shared
    top = sorted(totals.items(), key=lambda kv: -kv[1])[:limit]
    return [{"name": n, "bytes": b} for n, b in top]


def disk_report(root: Path | None = None, limit: int = 12, budget: float = 20) -> dict:
    """Самые большие папки внутри домашней (скрытые тоже)."""
    root = root or Path.home()
    device = root.stat().st_dev
    deadline = time.monotonic() + budget
    sizes: list[dict] = []
    complete = True

    def measure(path: str) -> int:
        nonlocal complete
        total = 0
        stack = [path]
        while stack:
            if time.monotonic() > deadline:
                complete = False
                return total
            try:
                with os.scandir(stack.pop()) as entries:
                    for e in entries:
                        try:
                            st = e.stat(follow_symlinks=False)
                        except OSError:
                            continue
                        if e.is_dir(follow_symlinks=False):
                            if st.st_dev == device:
                                stack.append(e.path)
                        else:
                            total += st.st_blocks * 512
            except OSError:
                continue
        return total

    for entry in os.scandir(root):
        if entry.is_symlink():
            continue
        total = measure(entry.path) if entry.is_dir() else entry.stat().st_blocks * 512
        sizes.append({"path": entry.path, "name": entry.name, "bytes": total})
    sizes.sort(key=lambda s: -s["bytes"])
    usage = shutil.disk_usage(root)
    return {"items": sizes[:limit], "complete": complete, "free": usage.free, "total": usage.total}


_SKIP = {"node_modules", "__pycache__", ".git", ".cache", "Trash", ".venv", "venv", "site-packages", "steamapps"}


def find_files(query: str, root: Path | None = None, limit: int = 30, budget: float = 6) -> list[dict]:
    """Ищет файлы по названию в домашней папке: сначала точные и свежие."""
    words = [w for w in re.findall(r"[\w.]+", query.lower().replace("ё", "е")) if w]
    if not words:
        return []
    root = root or Path.home()
    deadline = time.monotonic() + budget
    found = []
    for folder, dirs, files in os.walk(root):
        depth = folder.count(os.sep) - str(root).count(os.sep)
        dirs[:] = [d for d in dirs if d not in _SKIP and not d.startswith(".")] if depth < 10 else []
        for name in (*files, *dirs):
            low = name.lower().replace("ё", "е")
            if all(w in low for w in words):
                path = os.path.join(folder, name)
                try:
                    st = os.stat(path)
                except OSError:
                    continue
                found.append({"path": path, "name": name, "mtime": st.st_mtime, "bytes": st.st_size, "dir": name in dirs})
        if time.monotonic() > deadline or len(found) > 400:
            break
    found.sort(key=lambda f: (-f["mtime"]))
    return found[:limit]


# --- YouTube ----------------------------------------------------------------


def youtube_search(query: str) -> list[dict]:
    """Список роликов без ключа API. Пустой список — страница изменилась или недоступна."""
    url = "https://www.youtube.com/results?" + urllib.parse.urlencode({"search_query": query, "hl": "ru"})
    # Cookie нужна в странах ЕС: без неё вместо поиска отдают страницу согласия
    page = fetch(url, ttl=300, headers={"Cookie": "SOCS=CAI", "User-Agent": "Mozilla/5.0 (X11; Linux x86_64)"}, raw=True)
    out, seen = [], set()
    for vid, title in re.findall(r'"videoRenderer":\{"videoId":"([\w-]{11})".*?"title":\{"runs":\[\{"text":"((?:[^"\\]|\\.)*)"', page):
        if vid not in seen:
            seen.add(vid)
            out.append({"id": vid, "title": json.loads(f'"{title}"'), "url": f"https://www.youtube.com/watch?v={vid}"})
    return out[:15]
