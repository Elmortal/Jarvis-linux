"""Что можно открыть: установленные программы, игры, сайты, папки."""

from __future__ import annotations

import configparser
import os
import re
import shlex
import sqlite3
import subprocess
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

from .nlu import Phrase, name_score
from .system import Fail, has, spawn

THRESHOLD = 0.8


@dataclass
class Item:
    kind: str  # app | game | site | folder
    id: str
    title: str
    target: str  # команда, адрес или путь
    names: list[str] = field(default_factory=list)
    icon: str = ""
    terminal: bool = False
    process: str = ""
    categories: str = ""

    def score(self, query: str) -> float:
        best = 0.0
        for name in self.names:
            s = name_score(query, name)
            if s > best:
                best = s
                if best == 1.0:
                    break
        return best

    def public(self) -> dict:
        return {"kind": self.kind, "id": self.id, "title": self.title, "names": self.names[:6], "icon": self.icon}


# --- программы --------------------------------------------------------------


def data_dirs() -> list[Path]:
    home = Path(os.environ.get("XDG_DATA_HOME") or Path.home() / ".local/share")
    system = os.environ.get("XDG_DATA_DIRS") or "/usr/local/share:/usr/share"
    extra = [
        home / "flatpak/exports/share", Path("/var/lib/flatpak/exports/share"),
        Path("/var/lib/snapd/desktop"), Path.home() / ".nix-profile/share", Path("/run/current-system/sw/share"),
    ]
    out: list[Path] = []
    for p in [home, *map(Path, system.split(":")), *extra]:
        if p not in out:
            out.append(p)
    return out


def _clean_exec(line: str) -> str:
    return re.sub(r"\s*%[a-zA-Z]", "", line).replace("%%", "%").strip()


def parse_desktop(path: Path, app_id: str, spoken: dict[str, list[str]]) -> Item | None:
    parser = configparser.ConfigParser(interpolation=None, strict=False)
    parser.optionxform = str  # type: ignore[assignment]
    try:
        parser.read(path, encoding="utf-8")
        entry = parser["Desktop Entry"]
    except (configparser.Error, KeyError, UnicodeDecodeError, OSError):
        return None
    if entry.get("Type", "Application") != "Application" or "Exec" not in entry:
        return None
    if entry.get("NoDisplay", "").lower() == "true" or entry.get("Hidden", "").lower() == "true":
        return None
    title = entry.get("Name[ru]") or entry.get("Name") or app_id
    names = [title]
    for key in ("Name", "GenericName[ru]", "StartupWMClass"):
        if entry.get(key):
            names.append(entry[key])
    low = app_id.lower()
    for key, words in spoken.items():
        # «code» не должен цепляться к «vscode-insiders» посреди слова
        if re.search(rf"(^|[._-]){re.escape(key.lower())}($|[._-])", low):
            names += words
    categories = entry.get("Categories", "")
    command = _clean_exec(entry["Exec"])
    try:
        argv = shlex.split(command)
    except ValueError:
        return None
    process = next((Path(a).name for a in argv if "=" not in a and Path(a).name not in ("env", "sh")), "")
    if "flatpak" in process:
        process = ""
    return Item(
        "game" if "Game" in categories.split(";") else "app", app_id, title, command,
        list(dict.fromkeys(n for n in names if n)), entry.get("Icon", ""), entry.get("Terminal", "").lower() == "true",
        process, categories,
    )


def find_apps(spoken: dict[str, list[str]]) -> dict[str, Item]:
    apps: dict[str, Item] = {}
    for base in data_dirs():
        folder = base / "applications"
        if not folder.is_dir():
            continue
        for path in sorted(folder.rglob("*.desktop")):
            app_id = str(path.relative_to(folder)).replace("/", "-")[: -len(".desktop")]
            if app_id in apps:
                continue  # файл пользователя важнее системного
            item = parse_desktop(path, app_id, spoken)
            if item:
                apps[app_id] = item
    return apps


# Общие слова → категория из меню и известные программы на случай, если категории не указаны
_GENERIC = (
    (["браузер", "интернет", "браузера"], "WebBrowser", ""),
    (["терминал", "консоль", "командную строку", "терминала"], "TerminalEmulator", ""),
    (["проводник", "файлы", "файловый менеджер", "проводника"], "FileManager", ""),
    (["настройки", "параметры", "настройки системы", "панель управления"], "", r"(org\.gnome\.Settings|gnome-control-center|systemsettings|cinnamon-settings|xfce-settings-manager|mate-control-center|lxqt-config|cosmic.*settings)$"),
    (["почту", "почта", "почтовый клиент"], "Email", ""),
)


def name_defaults(apps: dict[str, Item]) -> None:
    """«Открой браузер» — это браузер по умолчанию, а не слово из названия."""
    default = ""
    if has("xdg-settings"):
        try:
            done = subprocess.run(["xdg-settings", "get", "default-web-browser"], capture_output=True, text=True, timeout=3)
            default = done.stdout.strip().removesuffix(".desktop")
        except (subprocess.TimeoutExpired, OSError):
            pass
    for words, category, pattern in _GENERIC:
        fits = [
            i for i in apps.values()
            if (category and category in i.categories.split(";")) or (pattern and re.search(pattern, i.id))
        ]
        fits.sort(key=lambda i: (i.id != default, len(i.title)))
        if fits:
            fits[0].names += words


def icon_file(name: str) -> Path | None:
    """Ищет картинку значка в темах; размер и формат — что подойдёт браузеру."""
    if not name:
        return None
    if name.startswith("/"):
        path = Path(name)
        return path if path.suffix in (".png", ".svg") and path.is_file() else None
    sizes = ("scalable", "128x128", "96x96", "64x64", "48x48", "256x256", "512x512", "32x32")
    for base in data_dirs():
        for size in sizes:
            for ext in (".svg", ".png"):
                path = base / "icons/hicolor" / size / "apps" / f"{name}{ext}"
                if path.is_file():
                    return path
        for ext in (".svg", ".png"):
            path = base / "pixmaps" / f"{name}{ext}"
            if path.is_file():
                return path
    return None


# --- игры -------------------------------------------------------------------

_ROMAN = {"ii": "2", "iii": "3", "iv": "4", "v": "5", "vi": "6", "vii": "7", "viii": "8"}

# Как произносят популярные игры. Ключ ищется в названии игры в нижнем регистре.
GAME_NAMES = {
    "counter-strike 2": ["кс", "кс 2", "контра", "каэс", "контер страйк", "кс го"],
    "counter-strike": ["контра", "контер страйк"],
    "dota 2": ["дота", "дота 2", "доту", "доту 2"],
    "grand theft auto": ["гта", "гта 5", "джи ти эй"],
    "cyberpunk": ["киберпанк"], "witcher 3": ["ведьмак", "ведьмак 3", "ведьмака"],
    "stalker": ["сталкер"], "s.t.a.l.k.e.r.": ["сталкер", "сталкера"], "elden ring": ["элден ринг"],
    "baldur's gate 3": ["балдурс гейт", "врата балдура"], "red dead": ["рдр", "ред дед", "рдр 2"],
    "terraria": ["террария", "террарию"], "stardew": ["стардью", "стардью вэлли"], "rust": ["раст"],
    "pubg": ["пабг", "пубг"], "apex": ["апекс"], "team fortress": ["тимка", "тим фортресс"],
    "left 4 dead": ["лефт фо дед", "лефт 4 дед"], "garry's mod": ["гаррис мод", "гмод"],
    "portal": ["портал"], "half-life": ["халва", "халф лайф"], "hollow knight": ["холлоу найт"],
    "euro truck": ["евро трак", "етс", "дальнобойщики"], "factorio": ["факторио"], "rimworld": ["римворлд"],
    "civilization": ["цивилизация", "цива", "цивилизацию"], "warframe": ["варфрейм"], "war thunder": ["вар тандер", "тундра"],
    "helldivers": ["хеллдайверс"], "skyrim": ["скайрим"], "fallout": ["фоллаут", "фолаут"],
    "the sims": ["симс", "симсы"], "forza": ["форза"], "phasmophobia": ["фазмофобия", "фазма"],
    "dead by daylight": ["дбд", "дед бай дейлайт"], "overwatch": ["овервотч"], "hades": ["хейдес", "аид"],
    "resident evil": ["резидент", "резидент ивел"], "metro": ["метро"], "subnautica": ["сабнатика"],
    "valheim": ["вальхейм"], "no man's sky": ["ноу мэнс скай"], "sekiro": ["секиро"], "dark souls": ["дарк соулс", "дарк соулз"],
    "minecraft": ["майнкрафт", "майн"], "rocket league": ["рокет лига", "рокет лиг"], "among us": ["амонг ас"],
    "path of exile": ["пое", "пас оф экзайл"], "world of tanks": ["танки"], "deep rock": ["дип рок", "дип рок галактик"],
}


def _game_names(title: str) -> list[str]:
    low = title.lower()
    names = [title]
    words = [_ROMAN.get(w, w) for w in re.findall(r"[a-zа-я0-9]+", low.replace("'", ""))]
    names.append(" ".join(words))
    if ":" in title:
        names.append(title.split(":")[0])
    for key, spoken in GAME_NAMES.items():
        if key in low:
            names += spoken
    return list(dict.fromkeys(names))


def steam_roots() -> list[Path]:
    home = Path.home()
    return [
        p for p in (
            home / ".steam/steam", home / ".local/share/Steam",
            home / ".var/app/com.valvesoftware.Steam/.local/share/Steam",
            home / "snap/steam/common/.local/share/Steam",
        ) if p.is_dir()
    ]


def find_games() -> dict[str, Item]:
    games: dict[str, Item] = {}
    seen: set[Path] = set()
    for root in steam_roots():
        libraries = [root]
        try:
            text = (root / "steamapps/libraryfolders.vdf").read_text(errors="replace")
            libraries += [Path(m) for m in re.findall(r'"path"\s+"([^"]+)"', text)]
        except OSError:
            pass
        for lib in libraries:
            apps = (lib / "steamapps").resolve()
            if apps in seen or not apps.is_dir():
                continue
            seen.add(apps)
            for manifest in apps.glob("appmanifest_*.acf"):
                try:
                    text = manifest.read_text(errors="replace")
                except OSError:
                    continue
                appid, name = re.search(r'"appid"\s+"(\d+)"', text), re.search(r'"name"\s+"([^"]+)"', text)
                if not appid or not name:
                    continue
                if re.match(r"(Proton|Steam Linux Runtime|Steamworks|SteamVR)", name[1]):
                    continue
                key = f"steam-{appid[1]}"
                games[key] = Item("game", key, name[1], f"steam://rungameid/{appid[1]}", _game_names(name[1]))
    db = Path.home() / ".local/share/lutris/pga.db"
    if db.is_file():
        try:
            with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as conn:
                for gid, name in conn.execute("SELECT id, name FROM games WHERE installed = 1"):
                    if name:
                        games[f"lutris-{gid}"] = Item("game", f"lutris-{gid}", name, f"lutris:rungameid/{gid}", _game_names(name))
        except sqlite3.Error:
            pass
    return games


# --- папки ------------------------------------------------------------------

_FOLDERS = {
    "DOWNLOAD": ("Загрузки", "Downloads", ["загрузки", "папку загрузки", "скачанное", "загрузок"]),
    "DOCUMENTS": ("Документы", "Documents", ["документы", "папку документы", "документов"]),
    "PICTURES": ("Изображения", "Pictures", ["изображения", "картинки", "фотографии", "фото"]),
    "MUSIC": ("Папка с музыкой", "Music", ["папку с музыкой", "папку музыка"]),
    "VIDEOS": ("Видео", "Videos", ["папку с видео", "папку видео"]),
    "DESKTOP": ("Рабочий стол", "Desktop", ["папку рабочий стол", "папку рабочего стола"]),
}


def find_folders() -> dict[str, Item]:
    home = Path.home()
    out = {"home": Item("folder", "home", "Домашняя папка", str(home), ["домашнюю папку", "домашняя папка", "мои файлы"])}
    dirs: dict[str, str] = {}
    try:
        text = (Path(os.environ.get("XDG_CONFIG_HOME") or home / ".config") / "user-dirs.dirs").read_text()
        dirs = dict(re.findall(r'^XDG_(\w+)_DIR="([^"]+)"', text, re.M))
    except OSError:
        pass
    for key, (title, default, names) in _FOLDERS.items():
        path = Path(dirs.get(key, f"$HOME/{default}").replace("$HOME", str(home)))
        if path != home and path.is_dir():
            out[key.lower()] = Item("folder", key.lower(), title, str(path), names)
    return out


# --- каталог ----------------------------------------------------------------


class Catalog:
    def __init__(self, sites: dict[str, list[str]], spoken: dict[str, list[str]], aliases: dict[str, list[str]] | None = None):
        self.sites = {
            title: Item("site", title, title, url, [title, *names]) for title, (url, *names) in sites.items()
        }
        self.spoken = spoken
        self.aliases = aliases or {}
        self.apps: dict[str, Item] = {}
        self.games: dict[str, Item] = {}
        self.folders: dict[str, Item] = {}
        self._lock = threading.Lock()
        self._scanned = 0.0

    def scan(self) -> None:
        apps, games, folders = find_apps(self.spoken), find_games(), find_folders()
        for item in list(apps.values()):
            if item.kind == "game":
                # Steam сам кладёт ярлыки игр в меню: оставляем один вариант
                if not re.search(r"steam://rungameid/", item.target):
                    item.names = list(dict.fromkeys(item.names + _game_names(item.title)))
                    games[item.id] = item
                del apps[item.id]
        name_defaults(apps)
        for table in (apps, games, folders, self.sites):
            for key, words in self.aliases.items():
                if key in table:
                    table[key].names = [*words, *(n for n in table[key].names if n not in words)]
        with self._lock:
            self.apps, self.games, self.folders = apps, games, folders
            self._scanned = time.monotonic()

    def refresh(self, max_age: float = 300) -> None:
        if time.monotonic() - self._scanned > max_age:
            self.scan()

    def items(self, *kinds: str) -> list[Item]:
        tables = {"app": self.apps, "game": self.games, "site": self.sites, "folder": self.folders}
        return [i for k in (kinds or tables) for i in tables[k].values()]

    def find(self, query: str, *kinds: str) -> tuple[Item, float] | None:
        query = query.strip().lower()
        # Программа важнее сайта с тем же названием, поэтому у видов разный вес
        bonus = {"app": 0.03, "folder": 0.02, "game": 0.02, "site": 0.0}
        best: tuple[Item, float, float] | None = None
        for item in self.items(*kinds):
            score = item.score(query)
            if score < THRESHOLD:
                continue
            rank = score + bonus[item.kind] - len(item.title) / 10000
            if best is None or rank > best[2]:
                best = (item, score, rank)
        return (best[0], best[1]) if best else None

    def resolver(self, *kinds: str):
        def resolve(phrase: Phrase):
            if len(phrase.words) > 5:
                return None
            return self.find(" ".join(phrase.words), *kinds)

        return resolve

    # запуск

    def open(self, item: Item) -> None:
        if item.kind in ("site", "folder"):
            spawn(["xdg-open", item.target])
        elif item.target.startswith("steam://"):
            spawn(["steam", item.target] if has("steam") else ["xdg-open", item.target])
        elif item.target.startswith("lutris:"):
            spawn(["lutris", item.target])
        elif item.terminal:
            spawn(terminal_command(shlex.split(item.target)))
        else:
            spawn(shlex.split(item.target))

    def close(self, item: Item) -> None:
        from .system import windows

        for query in filter(None, (item.id.split(".")[-1], item.process)):
            if windows.by_app(query, "close"):
                return
        if not item.process:
            raise Fail(f"Не получилось закрыть «{item.title}»")
        # Вежливое завершение: программа успеет спросить про несохранённые файлы
        done = subprocess.run(["pkill", "-TERM", "-u", str(os.getuid()), "-x", item.process[:15]], capture_output=True)
        if done.returncode:
            raise Fail(f"{item.title} не запущен")


def terminal_command(argv: list[str]) -> list[str]:
    for tool, flag in (
        ("xdg-terminal-exec", None), ("kitty", None), ("foot", None), ("alacritty", "-e"), ("ghostty", "-e"),
        ("ptyxis", "--"), ("kgx", "--"), ("gnome-terminal", "--"), ("konsole", "-e"), ("xfce4-terminal", "-x"),
        ("tilix", "-e"), ("wezterm", "start"), ("lxterminal", "-e"), ("x-terminal-emulator", "-e"), ("xterm", "-e"),
    ):
        if has(tool):
            return [tool, *([flag] if flag else []), *argv]
    raise Fail("Не нашёл терминал")
