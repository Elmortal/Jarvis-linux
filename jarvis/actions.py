"""Действия — то, из чего собраны все команды: встроенные, пользовательские и вызываемые ИИ.

В наборах команд и сценариях действие записывается строкой «имя аргумент»,
например «volume.set 30» или «open app:firefox».
"""

from __future__ import annotations

import ast
import operator
import random
import re
import time
import urllib.parse
from dataclasses import dataclass
from datetime import datetime, timedelta
from pathlib import Path
from typing import TYPE_CHECKING, Callable

from . import docs, info, obs
from .nlu import Phrase
from .system import Fail, clipboard, demo, keys, power, run, screen, sound, spawn, windows

if TYPE_CHECKING:
    from .engine import Assistant


@dataclass
class Action:
    name: str
    title: str
    group: str
    arg: str  # подсказка для поля аргумента; пусто — аргумент не нужен
    fn: Callable
    editor: bool  # показывать в редакторе сценариев


ACTIONS: dict[str, Action] = {}


def action(name: str, title: str, group: str, arg: str = "", editor: bool = True):
    def wrap(fn):
        ACTIONS[name] = Action(name, title, group, arg, fn, editor)
        return fn

    return wrap


def _int(arg: str, default: int | None = None) -> int:
    m = re.search(r"-?\d+", arg or "")
    if m:
        return int(m[0])
    if default is None:
        raise Fail("Нужно число")
    return default


# --- открыть и закрыть ------------------------------------------------------


@action("open", "Открыть программу, сайт, игру или папку", "Запуск", "название или адрес")
def _open(a: Assistant, arg: str):
    a.catalog.open(a.item(arg))


@action("close", "Закрыть программу", "Запуск", "название программы")
def _close(a: Assistant, arg: str):
    a.catalog.close(a.item(arg, "app", "game"))


@action("url", "Открыть адрес", "Запуск", "https://…")
def _url(a: Assistant, arg: str):
    if not re.match(r"[a-z][a-z0-9+.-]*:", arg):
        arg = "https://" + arg
    spawn(["xdg-open", arg])


@action("shell", "Выполнить команду в терминале", "Запуск", "команда оболочки")
def _shell(a: Assistant, arg: str):
    spawn(["sh", "-c", arg])


@action("shell.say", "Выполнить команду и прочитать вывод", "Запуск", "команда оболочки")
def _shell_say(a: Assistant, arg: str):
    return run("sh", "-c", arg, timeout=30).strip()[:500] or "Команда ничего не вывела"


@action("path", "Открыть файл или папку", "Запуск", "путь")
def _path(a: Assistant, arg: str):
    path = Path(arg).expanduser()
    if not demo() and not path.exists():
        raise Fail(f"Нет такого файла: {arg}")
    screen.open_path(str(path))


_SEARCH = {
    "yandex": "https://yandex.ru/search/?text=", "google": "https://www.google.com/search?q=",
    "duckduckgo": "https://duckduckgo.com/?q=", "youtube": "https://www.youtube.com/results?search_query=",
    "wikipedia": "https://ru.wikipedia.org/w/index.php?search=", "github": "https://github.com/search?q=",
    "maps": "https://yandex.ru/maps/?text=", "images": "https://yandex.ru/images/search?text=",
    "ozon": "https://www.ozon.ru/search/?text=", "wildberries": "https://www.wildberries.ru/catalog/0/search.aspx?search=",
    "translate": "https://translate.yandex.ru/?text=", "kinopoisk": "https://www.kinopoisk.ru/index.php?kp_query=",
    "archwiki": "https://wiki.archlinux.org/index.php?search=", "route": "https://yandex.ru/maps/?rtext=~",
}


def _find(a: Assistant, engine: str, text: str) -> None:
    spawn(["xdg-open", _SEARCH[engine] + urllib.parse.quote(text)])


@action("search", "Найти в интернете", "Запуск", "что искать")
def _search(a: Assistant, arg: str):
    _find(a, a.settings.get("general.search", "yandex"), arg)


for _name in _SEARCH:
    action(f"search.{_name}", f"Найти: {_name}", "Запуск", "что искать", editor=False)(
        lambda a, arg, engine=_name: _find(a, engine, arg)
    )


@action("youtube.play", "Включить видео на YouTube", "Музыка и видео", "название")
def _yt_play(a: Assistant, arg: str):
    a.videos = [] if demo() else info.youtube_search(arg)
    if not a.videos:  # разметка страницы могла поменяться — хотя бы откроем поиск
        _find(a, "youtube", arg)
        return None
    spawn(["xdg-open", a.videos[0]["url"]])
    return f"Включаю: {a.videos[0]['title']}"


@action("youtube.pick", "Включить видео из найденных", "Музыка и видео", "номер", editor=False)
def _yt_pick(a: Assistant, arg: str):
    n = _int(arg)
    if not a.videos:
        raise Fail("Сначала скажите: включи на ютубе — и название")
    if not 1 <= n <= len(a.videos):
        raise Fail(f"Нашлось только {len(a.videos)}")
    spawn(["xdg-open", a.videos[n - 1]["url"]])
    return f"Включаю: {a.videos[n - 1]['title']}"


# --- звук -------------------------------------------------------------------


@action("volume.set", "Установить громкость", "Звук", "0–100")
def _vol(a, arg):
    return f"Громкость {sound.set_volume(_int(arg))}"


@action("volume.up", "Громче", "Звук", "на сколько")
def _vol_up(a, arg):
    return f"Громкость {sound.change_volume(_int(arg, 10))}"


@action("volume.down", "Тише", "Звук", "на сколько")
def _vol_down(a, arg):
    return f"Громкость {sound.change_volume(-_int(arg, 10))}"


@action("volume.mute", "Выключить звук", "Звук")
def _mute(a, arg):
    sound.mute("on")


@action("volume.unmute", "Включить звук", "Звук")
def _unmute(a, arg):
    sound.mute("off")


@action("volume.get", "Сказать громкость", "Звук", editor=False)
def _vol_get(a, arg):
    value, muted = sound.volume()
    return f"Громкость {value}" + (", звук выключен" if muted else "")


@action("mic.mute", "Выключить микрофон для всех программ", "Звук")
def _mic_off(a, arg):
    sound.mute("on", "source")
    return "Микрофон выключен. Включить его голосом не получится: я тоже не услышу"


@action("mic.unmute", "Включить микрофон", "Звук")
def _mic_on(a, arg):
    sound.mute("off", "source")


@action("sound.output", "Направить звук", "Звук", "наушники, колонки или название; пусто — следующее")
def _output(a: Assistant, arg):
    return a.outputs.switch(arg)


@action("sound.outputs", "Назвать устройства звука", "Звук", editor=False)
def _outputs(a: Assistant, arg):
    return a.outputs.tell()


@action("sound", "Проиграть звуковой файл", "Звук", "путь к wav, mp3 или ogg")
def _sound(a, arg):
    sound.play_file(str(Path(arg).expanduser()))


# --- проигрыватель ----------------------------------------------------------

for _name, _title, _method in (
    ("play", "Продолжить", "Play"), ("pause", "Пауза", "Pause"), ("toggle", "Пауза или продолжить", "PlayPause"),
    ("next", "Следующий трек", "Next"), ("prev", "Предыдущий трек", "Previous"), ("stop", "Остановить", "Stop"),
):
    action(f"media.{_name}", _title, "Музыка и видео")(lambda a, arg, m=_method: sound.media(m))


@action("media.seek", "Перемотать", "Музыка и видео", "секунды, можно с минусом")
def _seek(a, arg):
    sound.seek(_int(arg))


@action("media.music", "Включить музыку", "Музыка и видео")
def _music(a: Assistant, arg):
    if sound.players():
        sound.media("Play")
    else:
        spawn(["xdg-open", a.settings.get("general.music_url")])


@action("media.what", "Что играет", "Музыка и видео", editor=False)
def _playing(a, arg):
    now = sound.now_playing()
    if not now or not now["title"]:
        return "Сейчас ничего не играет"
    return f"{now['artist']} — {now['title']}" if now["artist"] else now["title"]


# --- окна, клавиши, текст ---------------------------------------------------

for _name, _title in (
    ("close", "Закрыть окно"), ("minimize", "Свернуть окно"), ("maximize", "Развернуть окно"),
    ("fullscreen", "На весь экран"), ("show_desktop", "Показать рабочий стол"), ("left", "Окно влево"),
    ("right", "Окно вправо"), ("next_window", "Следующее окно"), ("overview", "Обзор окон"),
    ("desktop_next", "Следующий рабочий стол"), ("desktop_prev", "Предыдущий рабочий стол"),
    ("to_next_desktop", "Окно на следующий стол"), ("on_top", "Поверх всех окон"), ("float", "Плавающее окно"),
):
    action(f"window.{_name}", _title, "Окна")(lambda a, arg, n=_name: windows.act(n))


@action("window.desktop", "Рабочий стол по номеру", "Окна", "номер")
def _desk(a, arg):
    windows.act("desktop", _int(arg))


@action("window.focus", "Переключиться на программу", "Окна", "название программы")
def _focus(a: Assistant, arg: str):
    item = a.item(arg, "app", "game")
    for query in filter(None, (item.id.split(".")[-1], item.process)):
        if windows.by_app(query, "focus"):
            return
    a.catalog.open(item)  # не открыта или окружение не пускает: запуск обычно поднимает окно


@action("key", "Нажать клавиши", "Клавиатура", "например ctrl+shift+t")
def _key(a, arg):
    combo, _, times = arg.partition(" ")
    keys.press(combo, _int(times, 1))


@action("scroll", "Прокрутить", "Клавиатура", "щелчки колеса, вниз — с минусом")
def _scroll(a, arg):
    keys.scroll(_int(arg))


@action("click", "Щёлкнуть мышью", "Клавиатура", "left, right или middle")
def _click(a, arg):
    keys.click(arg or "left")


@action("type", "Напечатать текст", "Клавиатура", "текст")
def _type(a, arg):
    keys.type_text(arg)


@action("clipboard.copy", "Скопировать текст в буфер", "Клавиатура", "текст")
def _copy(a, arg):
    clipboard.write(arg)


@action("clipboard.say", "Прочитать буфер обмена вслух", "Клавиатура")
def _clip(a, arg):
    return clipboard.read().strip()[:600] or "Буфер обмена пуст"


@action("clipboard.paste", "Вставить из истории буфера", "Клавиатура", "номер: 1 — последнее, 2 — предыдущее")
def _paste(a: Assistant, arg):
    n = _int(arg, 1)
    text = a.clips.nth(n)
    if n > 1:
        clipboard.write(text)
        time.sleep(0 if demo() else 0.15)
    keys.press("ctrl+v")


@action("clipboard.history", "Открыть историю буфера", "Клавиатура")
def _clip_page(a: Assistant, arg):
    a.open_page("clips")


@action("page", "Открыть раздел программы", "Разговор", "macros, keys, clips, plans…", editor=False)
def _page(a: Assistant, arg):
    a.open_page(arg)


@action("clipboard.clear", "Очистить историю буфера", "Клавиатура")
def _clip_clear(a: Assistant, arg):
    a.clips.clear()
    return "История буфера очищена" + (", закреплённое осталось" if a.clips.items else "")


# --- макросы ----------------------------------------------------------------


@action("macro.play", "Выполнить макрос", "Макросы и клавиши", "название; пусто — последний")
def _macro(a: Assistant, arg):
    return a.macro.play(arg)


@action("macro.record", "Начать или закончить запись макроса", "Макросы и клавиши", editor=True)
def _macro_toggle(a: Assistant, arg):
    return a.macro.finish() if a.macro.state != "idle" else a.macro.record()


@action("macro.start", "Записать макрос", "Макросы и клавиши", "название", editor=False)
def _macro_start(a: Assistant, arg):
    return a.macro.record(arg)


@action("macro.finish", "Закончить запись макроса", "Макросы и клавиши", editor=False)
def _macro_finish(a: Assistant, arg):
    return a.macro.finish()


@action("macro.stop", "Остановить макрос", "Макросы и клавиши")
def _macro_stop(a: Assistant, arg):
    if not a.macro.stop():
        return "Ни один макрос не выполняется"


@action("macro.list", "Назвать макросы", "Макросы и клавиши", editor=False)
def _macro_list(a: Assistant, arg):
    names = [m["title"] for m in a.macro.items]
    return "Макросы: " + ", ".join(names) if names else "Макросов пока нет. Скажите «запиши макрос»"


# --- система ----------------------------------------------------------------


@action("power.off", "Выключить компьютер", "Система")
def _off(a, arg):
    power.power("PowerOff")


@action("power.reboot", "Перезагрузить", "Система")
def _reboot(a, arg):
    power.power("Reboot")


@action("power.suspend", "Спящий режим", "Система")
def _suspend(a, arg):
    power.power("Suspend")


@action("power.hibernate", "Гибернация", "Система")
def _hibernate(a, arg):
    power.power("Hibernate")


@action("power.lock", "Заблокировать экран", "Система")
def _lock(a, arg):
    power.lock()


@action("power.logout", "Выйти из сеанса", "Система")
def _logout(a, arg):
    power.logout()


@action("brightness.set", "Яркость экрана", "Система", "0–100")
def _bright(a, arg):
    return f"Яркость {power.set_brightness(_int(arg))}"


@action("brightness.up", "Ярче", "Система", "на сколько")
def _bright_up(a, arg):
    return f"Яркость {power.set_brightness((50 if demo() else power.brightness()) + _int(arg, 10))}"


@action("brightness.down", "Темнее", "Система", "на сколько")
def _bright_down(a, arg):
    return f"Яркость {power.set_brightness((50 if demo() else power.brightness()) - _int(arg, 10))}"


for _name, _on_title, _off_title, _fn in (
    ("wifi", "Включить Wi-Fi", "Выключить Wi-Fi", power.wifi),
    ("bluetooth", "Включить Bluetooth", "Выключить Bluetooth", power.bluetooth),
    ("airplane", "Включить режим полёта", "Выключить режим полёта", power.airplane),
    ("night", "Включить ночной свет", "Выключить ночной свет", power.night_light),
    ("dnd", "Включить «Не беспокоить»", "Выключить «Не беспокоить»", power.do_not_disturb),
):
    action(f"{_name}.on", _on_title, "Система")(lambda a, arg, f=_fn: f(True))
    action(f"{_name}.off", _off_title, "Система")(lambda a, arg, f=_fn: f(False))


@action("theme.dark", "Тёмная тема", "Система")
def _dark(a, arg):
    power.theme(True)


@action("theme.light", "Светлая тема", "Система")
def _light(a, arg):
    power.theme(False)


@action("screenshot", "Снимок экрана", "Система")
def _shot(a: Assistant, arg):
    return f"Снимок сохранён: {screen.screenshot(a.settings.get('general.screenshots_dir', '')).name}"


@action("screenshot.area", "Снимок области", "Система")
def _shot_area(a: Assistant, arg):
    return f"Снимок сохранён: {screen.screenshot(a.settings.get('general.screenshots_dir', ''), area=True).name}"


@action("notify", "Показать уведомление", "Система", "текст")
def _notify(a, arg):
    power.notify("Jarvis", arg)


# --- сведения ---------------------------------------------------------------

_DAYS = ("понедельник", "вторник", "среда", "четверг", "пятница", "суббота", "воскресенье")
_MONTHS = ("января", "февраля", "марта", "апреля", "мая", "июня", "июля", "августа", "сентября", "октября", "ноября", "декабря")


@action("info.time", "Сказать время", "Сведения")
def _time(a, arg):
    return f"Сейчас {datetime.now():%H:%M}"


@action("info.date", "Сказать дату", "Сведения")
def _date(a, arg):
    now = datetime.now()
    return f"Сегодня {_DAYS[now.weekday()]}, {now.day} {_MONTHS[now.month - 1]}"


@action("info.weather", "Погода", "Сведения", "город; пусто — из настроек")
def _weather(a: Assistant, arg):
    return info.weather(arg or a.settings.get("general.city", ""))["text"]


@action("info.weather_tomorrow", "Погода на завтра", "Сведения", "город; пусто — из настроек")
def _weather2(a: Assistant, arg):
    return info.weather(arg or a.settings.get("general.city", ""), 1)["text"]


@action("info.rate", "Курс валюты", "Сведения", "доллар, евро, биткоин…")
def _rate(a, arg):
    return info.rate(arg or "доллар")


@action("info.system", "Состояние компьютера", "Сведения")
def _sys(a, arg):
    s = info.system()
    text = f"Процессор загружен на {s['cpu']} процентов, память на {s['mem']}, на диске свободно {info.size(s['disk_free'])}"
    if s["temp"]:
        text += f", температура {round(s['temp'])} {info.plural(round(s['temp']), 'градус', 'градуса', 'градусов')}"
    return text


@action("info.battery", "Заряд батареи", "Сведения")
def _battery(a, arg):
    b = info.battery()
    if not b:
        return "Батареи нет: компьютер работает от сети"
    return f"Заряд {b['percent']} процентов" + (", заряжается" if b["charging"] else "")


@action("info.disk", "Свободное место", "Сведения")
def _disk(a, arg):
    s = info.system()
    return f"Свободно {info.size(s['disk_free'])} из {info.size(s['disk_total'])}"


@action("info.disk_report", "Что занимает место", "Сведения")
def _disk_report(a: Assistant, arg):
    report = info.disk_report()
    a.emit("card", {"kind": "disk", **report})
    top = ", ".join(f"{i['name']} — {info.size(i['bytes'])}" for i in report["items"][:3])
    return f"Больше всего занимают: {top}"


@action("info.uptime", "Время работы", "Сведения")
def _uptime(a, arg):
    return f"Компьютер работает {info.span(info.system()['uptime'])}"


@action("info.memory", "Что занимает память", "Сведения")
def _memory(a, arg):
    return "Больше всего памяти занимают: " + ", ".join(
        f"{p['name']} — {info.size(p['bytes'])}" for p in info.top_processes(3)
    )


@action("info.ip", "IP-адрес", "Сведения")
def _ip(a, arg):
    from .server import lan_address

    return f"Адрес в локальной сети: {lan_address()}"


@action("file.find", "Найти файл", "Файлы", "часть названия")
def _file(a: Assistant, arg):
    found = info.find_files(arg)
    a.files = found
    a.emit("card", {"kind": "files", "query": arg, "items": found[:12]})
    if not found:
        return f"Не нашёл файлов со словами «{arg}»"
    if len(found) == 1:
        screen.open_path(found[0]["path"])
        return f"Нашёл и открываю: {found[0]['name']}"
    return f"Нашлось {len(found)}. Самый свежий — {found[0]['name']}. Скажите: открой первый"


@action("file.pick", "Открыть найденный файл", "Файлы", "номер", editor=False)
def _file_pick(a: Assistant, arg):
    n = _int(arg)
    if not 1 <= n <= len(a.files):
        raise Fail("Сначала скажите: найди файл — и часть названия")
    screen.open_path(a.files[n - 1]["path"])
    return a.files[n - 1]["name"]


@action("file.last_download", "Открыть последнюю загрузку", "Файлы")
def _last(a: Assistant, arg):
    folder = a.catalog.folders.get("download")
    files = [f for f in Path(folder.target).iterdir() if f.is_file() and f.suffix not in (".part", ".crdownload")] if folder else []
    if not files:
        raise Fail("В загрузках пусто")
    newest = max(files, key=lambda f: f.stat().st_mtime)
    screen.open_path(str(newest))
    return newest.name


@action("trash.empty", "Очистить корзину", "Файлы")
def _trash(a, arg):
    from .system import has

    if has("gio") or demo():
        run("gio", "trash", "--empty", timeout=60)
    elif has("trash-empty"):
        run("trash-empty", "-f", timeout=60)
    else:
        raise Fail("Не нашёл, чем очистить корзину: нужен пакет glib2 или trash-cli")


# --- время ------------------------------------------------------------------


@action("timer", "Запустить таймер", "Время", "секунды | подпись")
def _timer(a: Assistant, arg):
    seconds, _, text = arg.partition("|")
    secs = _int(seconds)
    a.planner.add("timer", datetime.now() + timedelta(seconds=secs), text.strip())
    return f"Таймер на {info.span(secs)}".replace("минута", "минуту").replace("секунда", "секунду")


@action("reminder", "Напомнить", "Время", "секунды или дата | текст")
def _reminder(a: Assistant, arg):
    when, _, text = arg.partition("|")
    when = when.strip()
    at = datetime.now() + timedelta(seconds=int(when)) if when.isdigit() else datetime.fromisoformat(when)
    a.planner.add("reminder", at, text.strip() or "Напоминание")
    return f"Напомню {human_time(at)}: {text.strip()}"


@action("alarm", "Поставить будильник", "Время", "дата и время")
def _alarm(a: Assistant, arg):
    at = datetime.fromisoformat(arg)
    a.planner.add("alarm", at, "Будильник")
    return f"Будильник {human_time(at)}"


@action("schedule.command", "Выполнить команду позже", "Время", "секунды | фраза", editor=False)
def _later(a: Assistant, arg):
    seconds, _, phrase = arg.partition("|")
    a.planner.add("command", datetime.now() + timedelta(seconds=_int(seconds)), phrase.strip())


@action("planner.list", "Перечислить напоминания", "Время", editor=False)
def _plans(a: Assistant, arg):
    items = a.planner.upcoming()
    if not items:
        return "Ничего не запланировано"
    return "; ".join(f"{human_time(datetime.fromisoformat(i['at']))} — {i['text'] or 'таймер'}" for i in items[:5])


@action("planner.clear", "Отменить таймеры", "Время", "timer, reminder или alarm", editor=False)
def _plans_clear(a: Assistant, arg):
    n = a.planner.clear(arg)
    return f"Отменено: {n}" if n else "Отменять нечего"


@action("stopwatch", "Секундомер", "Время", editor=False)
def _stopwatch(a: Assistant, arg):
    if a.stopwatch is None:
        a.stopwatch = time.monotonic()
        return "Секундомер запущен"
    spent, a.stopwatch = time.monotonic() - a.stopwatch, None
    return f"Прошло {info.span(spent)}"


@action("note.add", "Записать заметку", "Заметки", "текст")
def _note(a: Assistant, arg):
    a.planner.add_note(arg)
    return "Записал"


@action("note.list", "Прочитать заметки", "Заметки", editor=False)
def _notes(a: Assistant, arg):
    notes = a.planner.notes[:3]
    return "Последние заметки: " + "; ".join(n["text"] for n in notes) if notes else "Заметок нет"


def human_time(at: datetime) -> str:
    days = (at.date() - datetime.now().date()).days
    prefix = {0: "сегодня", 1: "завтра", 2: "послезавтра"}.get(days, f"{at.day} {_MONTHS[at.month - 1]}")
    return f"{prefix} в {at:%H:%M}"


# --- сообщения и документы --------------------------------------------------


@action("telegram", "Написать в Telegram", "Сообщения", "имя из контактов | текст")
def _telegram(a: Assistant, arg):
    """Открывает чат с готовым черновиком. Отправляет только сам пользователь — голосом «отправь» или Enter."""
    name, _, text = arg.partition("|")
    contact = a.contact(name.strip())
    if not contact:
        raise Fail(f"Нет контакта «{name.strip()}». Добавьте его в настройках: имя и ник в Telegram")
    who = contact["telegram"].strip()
    digits = re.sub(r"\D", "", who)
    target = f"phone={digits}" if who.startswith("+") else f"domain={urllib.parse.quote(who.lstrip('@'))}"
    spawn(["xdg-open", f"tg://resolve?{target}&text={urllib.parse.quote(text.strip())}"])
    return f"Черновик для {contact['name']} готов. Скажите «отправь»"


@action("doc.text", "Составить документ с помощью ИИ", "Документы", "о чём документ")
def _doc(a: Assistant, arg):
    path = docs.make_text(a.ai.complete, arg)
    screen.open_path(str(path))
    return f"Документ готов: {path.name}"


@action("doc.table", "Составить таблицу с помощью ИИ", "Документы", "что в таблице")
def _table(a: Assistant, arg):
    path = docs.make_table(a.ai.complete, arg)
    screen.open_path(str(path))
    return f"Таблица готова: {path.name}"


# --- OBS --------------------------------------------------------------------

for _name, _title, _hint in (
    ("stream_start", "OBS: начать стрим", ""), ("stream_stop", "OBS: закончить стрим", ""),
    ("record_start", "OBS: начать запись", ""), ("record_stop", "OBS: остановить запись", ""),
    ("record_pause", "OBS: пауза записи", ""), ("replay_save", "OBS: сохранить клип", ""),
    ("scene", "OBS: сцена", "название сцены"), ("mute", "OBS: выключить микрофон", ""),
    ("unmute", "OBS: включить микрофон", ""),
):
    action(f"obs.{_name}", _title, "Стрим", _hint)(
        lambda a, arg, n=_name: obs.command(a.settings.get("obs"), n, arg)
    )


# --- разговор и прочее ------------------------------------------------------


@action("say", "Сказать фразу", "Разговор", "текст")
def _say(a, arg):
    return arg


@action("wait", "Подождать", "Разговор", "секунды")
def _wait(a: Assistant, arg):
    try:
        seconds = float(arg.replace(",", "."))
    except ValueError:
        raise Fail("Пауза задаётся в секундах") from None
    if not demo():
        a.cancelled.wait(min(seconds, 600))


@action("command", "Выполнить другую команду", "Разговор", "фраза, как голосом")
def _command(a: Assistant, arg):
    return a.run_phrase(arg)


@action("ai.ask", "Спросить ИИ", "Разговор", "вопрос")
def _ask(a: Assistant, arg):
    return a.ai.complete(arg)


@action("webhook", "Вызвать адрес (умный дом)", "Разговор", "https://… для POST-запроса")
def _webhook(a, arg):
    import urllib.error
    import urllib.request

    if demo():
        spawn(["POST", arg])
        return
    try:
        urllib.request.urlopen(urllib.request.Request(arg, data=b"", method="POST"), timeout=8).close()
    except (urllib.error.URLError, OSError, ValueError) as exc:
        raise Fail(f"Адрес не ответил: {getattr(exc, 'reason', exc)}") from exc


@action("coin", "Подбросить монетку", "Разговор", editor=False)
def _coin(a, arg):
    return random.choice(("Орёл", "Решка"))


@action("dice", "Случайное число", "Разговор", "от | до", editor=False)
def _dice(a, arg):
    low, _, high = arg.partition("|")
    lo, hi = sorted((_int(low, 1), _int(high, 6)))
    return str(random.randint(lo, hi))


@action("listen", "Слушать команду без имени", "Разговор")
def _listen(a: Assistant, arg):
    a.listen()


@action("listen.stop", "Перестать слушать", "Разговор", editor=False)
def _deaf(a: Assistant, arg):
    a.settings.update({"voice": {"enabled": False}})
    a.emit("settings", {})
    return "Хорошо, больше не слушаю. Включить можно в окне программы"


@action("cancel", "Остановить всё", "Разговор", editor=False)
def _cancel(a: Assistant, arg):
    a.stop_everything()


@action("help", "Что умеет ассистент", "Разговор", editor=False)
def _help(a: Assistant, arg):
    return (
        "Открываю программы, сайты и игры, управляю звуком, музыкой и окнами, ставлю таймеры и напоминания, "
        "говорю погоду и курсы, ищу файлы. Полный список — в разделе «Команды»"
    )


# --- калькулятор ------------------------------------------------------------

_OPS = {
    ast.Add: operator.add, ast.Sub: operator.sub, ast.Mult: operator.mul, ast.Div: operator.truediv,
    ast.Pow: operator.pow, ast.Mod: operator.mod, ast.USub: operator.neg, ast.UAdd: operator.pos,
}


def _calc(node: ast.AST) -> float:
    if isinstance(node, ast.Constant) and isinstance(node.value, (int, float)):
        return node.value
    if isinstance(node, ast.UnaryOp) and type(node.op) in _OPS:
        return _OPS[type(node.op)](_calc(node.operand))
    if isinstance(node, ast.BinOp) and type(node.op) in _OPS:
        left, right = _calc(node.left), _calc(node.right)
        if isinstance(node.op, ast.Pow) and (abs(right) > 100 or abs(left) > 1e6):
            raise ValueError("слишком большая степень")
        return _OPS[type(node.op)](left, right)
    raise ValueError("не выражение")


def calculate(text: str) -> float | None:
    """«2 плюс 2 умножить на 3», «15 процентов от 200», «корень из 81»."""
    s = " " + text.lower().replace("ё", "е") + " "
    s = re.sub(r"([\d.,]+)\s*процент\w*\s+от\s+([\d.,]+)", r"(\1/100*\2)", s)
    s = re.sub(r"кор(?:ень|ня)\s+(?:квадратный\s+)?из\s+([\d.,]+)", r"(\1**0.5)", s)
    for pattern, op in (
        (r"\bв квадрате\b", "**2"), (r"\bв кубе\b", "**3"), (r"\bв степени\b", "**"), (r"\bплюс\b", "+"),
        (r"\bминус\b", "-"), (r"\b(?:умножить|помножить|умноженное) на\b", "*"),
        (r"\b(?:разделить|поделить|делить|деленное) на\b", "/"), (r"[×х](?=\s*\d)", "*"), (r"÷|:", "/"), (r"\^", "**"),
        (r"(?<=\d),(?=\d)", "."),
    ):
        s = re.sub(pattern, op, s)
    if not re.fullmatch(r"[\d\s.+\-*/()%]+", s) or not re.search(r"[+\-*/%]", s) or not re.search(r"\d", s):
        return None
    try:
        return _calc(ast.parse(s.strip(), mode="eval").body)
    except (SyntaxError, ValueError, ZeroDivisionError, OverflowError):
        return None


def resolve_expr(phrase: Phrase):
    for text in (phrase.raw(0, len(phrase.tokens)), " ".join(phrase.words)):
        value = calculate(text)
        if value is not None:
            shown = f"{value:.6g}" if isinstance(value, float) and not float(value).is_integer() else str(int(value))
            return shown.replace(".", ","), 1.0
    return None


