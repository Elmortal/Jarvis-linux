"""Модели распознавания и голоса: список, загрузка с проверкой контрольной суммы, распаковка."""

from __future__ import annotations

import hashlib
import os
import shutil
import socket
import tarfile
import tempfile
import threading
import urllib.error
import urllib.request
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

from . import config
from .system import Fail

_BASE = "https://github.com/k2-fsa/sherpa-onnx/releases/download/"


@dataclass(frozen=True)
class Model:
    id: str
    kind: str  # vad | stt | tts
    title: str
    note: str
    url: str
    bytes: int
    sha256: str
    license: str


def _voice(name: str, title: str, note: str, size: int, sha: str) -> Model:
    return Model(
        f"piper-{name}", "tts", title, note, f"{_BASE}tts-models/vits-piper-ru_RU-{name}-medium-int8.tar.bz2",
        size, sha, "Голос Piper, лицензия указана в архиве модели",
    )


MODELS = {m.id: m for m in (
    Model("silero-vad", "vad", "Silero VAD", "Находит речь в звуке", _BASE + "asr-models/silero_vad.onnx", 643854,
          "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6", "MIT"),
    Model("vosk-small-ru", "stt", "Быстрая", "24 МБ, для слабых компьютеров; имя и редкие слова слышит хуже",
          _BASE + "asr-models/sherpa-onnx-streaming-zipformer-small-ru-vosk-int8-2025-08-16.tar.bz2", 24110855,
          "6ba68a01ff3c5445aaf2d61e9b97b026f1149dcc9049d11af3f44f55176341d8", "Apache-2.0"),
    Model("gigaam-v3-ru", "stt", "Точная", "163 МБ, понимает заметно лучше; нужны 4 ядра и 4 ГБ памяти",
          _BASE + "asr-models/sherpa-onnx-nemo-ctc-giga-am-v3-russian-2025-12-16.tar.bz2", 163286197,
          "e1291d704460cab4a01716081170c86c12f6b15338a1534f71cc5956922adb52", "MIT"),
    _voice("dmitri", "Дмитрий", "мужской, спокойный", 21129441, "7636793307f634ce54c6e65528a91a61683114f1a6635a08caf64ba6c54e6a63"),
    _voice("ruslan", "Руслан", "мужской, низкий", 21127907, "93b9f8c7b34c1420bdc253a0ce5ab1cb6b6be2e8fa26c1f3b36c6189233c3e7e"),
    _voice("denis", "Денис", "мужской, живой", 21058905, "d710e29eb7854c42461d16d65d3cef753cc559639ca75806edc75ba71f23af66"),
    _voice("irina", "Ирина", "женский", 21149417, "b0000a509f7551a80742eed5c43b8eb03f469cb9f0a42f6feee96ce0da0ebab8"),
)}

_lock = threading.Lock()


def path(model_id: str) -> Path:
    return config.MODELS_DIR / model_id


def installed(model_id: str) -> bool:
    return (path(model_id) / ".ok").is_file()


def status() -> list[dict]:
    return [
        {"id": m.id, "kind": m.kind, "title": m.title, "note": m.note, "bytes": m.bytes, "installed": installed(m.id)}
        for m in MODELS.values()
    ]


def find(model_id: str, pattern: str) -> str:
    """Файл внутри модели; имена в архивах отличаются, поэтому ищем по образцу."""
    found = sorted(path(model_id).glob(pattern), key=lambda p: ("int8" not in p.name, p.name))
    if not found:
        raise Fail(f"Модель {MODELS[model_id].title} повреждена: нет {pattern}. Скачайте её заново")
    return str(found[0])


def install(model_id: str, progress: Callable[[int, int], None] = lambda done, total: None) -> None:
    if model_id not in MODELS:
        raise Fail(f"Нет такой модели: {model_id}")
    model = MODELS[model_id]
    with _lock:
        if installed(model_id):
            return
        config.MODELS_DIR.mkdir(parents=True, exist_ok=True)
        free = shutil.disk_usage(config.MODELS_DIR).free
        if free < model.bytes * 4:
            raise Fail(f"Мало места на диске: нужно {model.bytes * 4 // 10**6} МБ")
        with tempfile.TemporaryDirectory(dir=config.MODELS_DIR, prefix=".download-") as tmp:
            archive = Path(tmp) / Path(model.url).name
            _download(model, archive, progress)
            unpacked = Path(tmp) / "out"
            unpacked.mkdir()
            if archive.name.endswith(".tar.bz2"):
                _extract(archive, unpacked)
                inner = [p for p in unpacked.iterdir()]
                if len(inner) == 1 and inner[0].is_dir():
                    unpacked = inner[0]
            else:
                archive.rename(unpacked / archive.name)
            (unpacked / ".ok").write_text(model.sha256)
            target = path(model_id)
            shutil.rmtree(target, ignore_errors=True)
            os.replace(unpacked, target)


def remove(model_id: str) -> None:
    if model_id in MODELS:
        shutil.rmtree(path(model_id), ignore_errors=True)


def _download(model: Model, target: Path, progress: Callable[[int, int], None]) -> None:
    digest = hashlib.sha256()
    done = 0
    for attempt in range(4):  # при обрыве докачиваем с места остановки
        headers = {"User-Agent": "jarvis-linux"}
        if done:
            headers["Range"] = f"bytes={done}-"
        try:
            with urllib.request.urlopen(urllib.request.Request(model.url, headers=headers), timeout=30) as reply:
                if done and reply.status != 206:
                    digest, done = hashlib.sha256(), 0
                with open(target, "ab" if done else "wb") as out:
                    while chunk := reply.read(1 << 16):
                        out.write(chunk)
                        digest.update(chunk)
                        done += len(chunk)
                        progress(done, model.bytes)
            if done >= model.bytes:
                break
        except (urllib.error.URLError, socket.timeout, OSError) as exc:
            if attempt == 3:
                raise Fail(f"Не удалось скачать модель «{model.title}»: {getattr(exc, 'reason', exc)}") from exc
    if digest.hexdigest() != model.sha256:
        raise Fail(f"Файл модели «{model.title}» повреждён или подменён: контрольная сумма не совпала")


def _extract(archive: Path, target: Path) -> None:
    root = target.resolve()
    with tarfile.open(archive) as tar:
        for member in tar:
            if not (member.isfile() or member.isdir()) or not (root / member.name).resolve().is_relative_to(root):
                continue  # ссылки и пути наружу моделям не нужны
            member.mode = 0o755 if member.isdir() else 0o644
            tar.extract(member, target)
