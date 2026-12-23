"""Наполнение для «jarvis demo»: выдуманные программы и данные, команды ничего не запускают."""

from __future__ import annotations

from datetime import datetime, timedelta

from . import info
from .catalog import Item, _game_names
from .engine import Assistant
from .system import sound

APPS = {
    "firefox": "Firefox", "org.telegram.desktop": "Telegram", "discord": "Discord", "steam": "Steam", "spotify": "Spotify", "code": "Visual Studio Code",
    "com.obsproject.Studio": "OBS Studio", "org.gnome.Nautilus": "Файлы", "org.gnome.Calculator": "Калькулятор", "libreoffice-writer": "LibreOffice Writer",
    "gimp": "GIMP", "vlc": "VLC", "org.kde.konsole": "Konsole", "org.gnome.Settings": "Настройки",
}
GAMES = {"570": "Dota 2", "730": "Counter-Strike 2", "105600": "Terraria", "292030": "The Witcher 3: Wild Hunt", "413150": "Stardew Valley"}


def fill(a: Assistant) -> None:
    def scan() -> None:
        spoken = a.catalog.spoken
        apps = {}
        for app_id, title in APPS.items():
            names = [title] + [w for key, words in spoken.items() if key.lower() in app_id.lower() for w in words]
            apps[app_id] = Item("app", app_id, title, app_id, [*(a.catalog.aliases.get(app_id) or []), *dict.fromkeys(names)], process=app_id)
        apps["firefox"].names += ["браузер"]
        a.catalog.apps = apps
        a.catalog.games = {
            f"steam-{gid}": Item("game", f"steam-{gid}", title, f"steam://rungameid/{gid}", _game_names(title)) for gid, title in GAMES.items()
        }
        a.catalog.folders = {
            key: Item("folder", key, title, f"~/{title}", names) for key, title, names in (
                ("download", "Загрузки", ["загрузки", "загрузок"]), ("documents", "Документы", ["документы"]), ("pictures", "Изображения", ["картинки", "фото"]),
            )
        }

    a.catalog.scan = scan
    a.settings.update({"general": {"city": "Москва"}, "contacts": [{"name": "Петя", "telegram": "petya"}], "setup_done": True})
    info.weather = lambda city, day=0: {
        "city": city or "Москва", "temp": -4, "feels": -9, "sky": "небольшой снег", "wind": 4, "max": -2, "min": -8, "rain": 60, "day_sky": "снег",
        "text": f"{city or 'Москва'}: -4 градуса, небольшой снег, ветер 4 метра в секунду, ощущается как -9",
    }
    info.rates_brief = lambda: [{"code": "USD", "value": 78.4, "delta": 0.32}, {"code": "EUR", "value": 91.7, "delta": -0.18}, {"code": "CNY", "value": 11.1, "delta": 0.04}]
    info.rate = lambda name: "Доллар по курсу ЦБ — 78,40 ₽ (вырос)"
    sound.volume = lambda kind="sink": (40, False)
    info.find_files = lambda query, **_: [
        {"name": f"{query} — черновик.odt", "path": "/home/demo/Документы/a.odt", "mtime": 0, "bytes": 18_000, "dir": False},
        {"name": f"{query}.pdf", "path": "/home/demo/Загрузки/b.pdf", "mtime": 0, "bytes": 240_000, "dir": False},
    ]


def after_start(a: Assistant) -> None:
    morning = (datetime.now() + timedelta(days=1)).replace(hour=8, minute=0, second=0)
    a.planner.add("reminder", datetime.now() + timedelta(hours=3), "Забрать посылку")
    a.planner.add("command", morning, "доброе утро", "weekdays")
    a.planner.add_note("Купить кабель для монитора: DisplayPort, 2 метра")
