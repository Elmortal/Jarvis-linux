"""Пути XDG и настройки пользователя."""

from __future__ import annotations

import copy
import json
import os
import secrets
import tempfile
import threading
from pathlib import Path
from typing import Any

APP = "jarvis-linux"


def _xdg(var: str, default: str) -> Path:
    value = os.environ.get(var)
    base = Path(value) if value else Path.home() / default
    return base / APP


CONFIG_DIR = _xdg("XDG_CONFIG_HOME", ".config")
DATA_DIR = _xdg("XDG_DATA_HOME", ".local/share")
CACHE_DIR = _xdg("XDG_CACHE_HOME", ".cache")
MODELS_DIR = Path(os.environ.get("JARVIS_MODELS") or DATA_DIR / "models")
PACKS_DIR = CONFIG_DIR / "packs"  # свои TOML-наборы команд



def _default_stt() -> str:
    """Точная модель понимает заметно больше, но ей нужны процессор и память."""
    try:
        memory = os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES")
    except (ValueError, OSError):
        memory = 0
    return "gigaam-v3-ru" if (os.cpu_count() or 1) >= 4 and memory > 3.5e9 else "vosk-small-ru"


DEFAULTS: dict[str, Any] = {
    "assistant": {
        "name": "Джарвис",
        "wake_words": ["джарвис"],
        "heard_as": [],  # как распознаётся имя именно у этого пользователя
        "address": "сэр",  # как ассистент обращается к пользователю
        "follow_up_seconds": 6,  # сколько ждать следующую команду без имени
        "replies": "all",  # all | answers | off
    },
    "voice": {
        "enabled": True,
        "stt": _default_stt(),
        "tts": "piper-dmitri",
        "speed": 1.0,
        "volume": 1.0,
        "sensitivity": 0.5,
        "input_device": "",
        "chime": True,
        "push_to_talk": False,  # слушать только по «jarvis listen»
        "clap": "",  # фраза, которую выполнит двойной хлопок
    },
    "ai": {
        "enabled": False,
        "provider": "ollama",
        "base_url": "",
        "model": "",
        "keys": {},
        "role": "short",
        "roles": {},  # свои тексты ролей: {"short": "…"}
        "allow_commands": True,
    },
    "general": {
        "city": "",
        "music_url": "https://music.yandex.ru",
        "search": "yandex",
        "screenshots_dir": "",
        "autostart": False,
        "confirm_power": True,
    },
    "appearance": {"theme": "dark", "accent": "#e8b04a", "background": "", "background_dim": 0.6},
    "clipboard": {"enabled": True, "keep": False, "limit": 100},  # keep — помнить историю после перезапуска
    "sound": {"names": {}},  # {"id устройства": "как его называют"}
    "remote": {"enabled": False, "port": 8765, "token": ""},
    "obs": {"host": "127.0.0.1", "port": 4455, "password": ""},
    "contacts": [],  # [{"name": "Петя", "telegram": "username или +7…"}]
    "app_aliases": {},  # {"id приложения": ["моё название"]}
    "disabled_commands": [],
    "extra_phrases": {},  # {"id команды": ["своя фраза"]}
    "favorites": ["открой ютуб", "включи музыку", "сделай скриншот", "какая погода"],
    "setup_done": False,
}


def merge(base: dict, patch: dict) -> dict:
    """Рекурсивно накладывает patch на base (списки заменяются целиком)."""
    for key, value in patch.items():
        # Словари с произвольными ключами заменяем целиком, иначе из них нельзя удалять.
        if isinstance(value, dict) and isinstance(base.get(key), dict) and key not in ("app_aliases", "extra_phrases", "roles", "names"):
            merge(base[key], value)
        else:
            base[key] = value
    return base


def write_json(path: Path, data: Any, private: bool = False) -> None:
    """Атомарная запись: при сбое старый файл остаётся целым."""
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            json.dump(data, fh, ensure_ascii=False, indent=2)
        os.chmod(tmp, 0o600 if private else 0o644)
        os.replace(tmp, path)
    except BaseException:
        Path(tmp).unlink(missing_ok=True)
        raise


def read_json(path: Path, default: Any) -> Any:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError:
        return default
    except (json.JSONDecodeError, UnicodeDecodeError):
        # Повреждённый файл не теряем молча: откладываем рядом и начинаем с чистого.
        path.replace(path.with_suffix(path.suffix + ".broken"))
        return default


class Settings:
    def __init__(self, path: Path | None = None):
        self.path = path or CONFIG_DIR / "settings.json"
        self._lock = threading.RLock()
        self.data = merge(copy.deepcopy(DEFAULTS), read_json(self.path, {}))

    def get(self, dotted: str, default: Any = None) -> Any:
        node: Any = self.data
        for part in dotted.split("."):
            if not isinstance(node, dict) or part not in node:
                return default
            node = node[part]
        return node

    def update(self, patch: dict) -> None:
        with self._lock:
            merge(self.data, patch)
            self.save()

    def save(self) -> None:
        write_json(self.path, self.data, private=True)

    def public(self) -> dict:
        """Копия для интерфейса: вместо ключей и паролей — только признак, что они есть."""
        out = copy.deepcopy(self.data)
        out["ai"]["keys"] = {k: bool(v) for k, v in out["ai"]["keys"].items()}
        out["obs"]["password"] = bool(out["obs"]["password"])
        out["remote"].pop("token", None)
        return out


def server_token() -> str:
    """Постоянный секрет, которым интерфейс доказывает, что его открыл пользователь."""
    path = CONFIG_DIR / "token"
    try:
        token = path.read_text().strip()
        if len(token) >= 32:
            return token
    except FileNotFoundError:
        pass
    token = secrets.token_urlsafe(32)
    path.parent.mkdir(parents=True, exist_ok=True)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as fh:
        fh.write(token)
    return token
