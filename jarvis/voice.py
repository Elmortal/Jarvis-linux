"""Микрофон, распознавание и голос. Всё считается на этом компьютере, звук никуда не отправляется."""

from __future__ import annotations

import logging
import queue
import re
import shutil
import subprocess
import tempfile
import threading
import time
import wave
from collections import deque
from pathlib import Path
from typing import TYPE_CHECKING

import numpy as np

from . import models
from .nlu import is_wake, split_wake, tokenize
from .system import Fail, child_env, has, install_hint

if TYPE_CHECKING:
    from .engine import Assistant

log = logging.getLogger("jarvis")

RATE = 16000
BLOCK = 512  # 32 мс — размер окна Silero VAD


# --- звук -------------------------------------------------------------------


def capture_command(device: str = "") -> list[str]:
    """parec есть и у PulseAudio, и у PipeWire; остальные — запасные."""
    if has("parec"):
        return ["parec", "--raw", f"--rate={RATE}", "--channels=1", "--format=s16le", "--latency-msec=30",
                "--client-name=Jarvis", *([f"--device={device}"] if device else [])]
    if has("pw-record"):
        return ["pw-record", f"--rate={RATE}", "--channels=1", "--format=s16", *([f"--target={device}"] if device else []), "-"]
    if has("arecord"):
        return ["arecord", "-q", "-t", "raw", "-r", str(RATE), "-c", "1", "-f", "S16_LE", *(["-D", device] if device else [])]
    raise Fail(f"Нет программы для записи с микрофона. Поставьте её так: {install_hint('parec')}")


def play_wav_command() -> list[str]:
    for tool, *args in (("paplay",), ("pw-play",), ("aplay", "-q")):
        if has(tool):
            return [tool, *args]
    raise Fail(f"Нет программы для вывода звука. Поставьте её так: {install_hint('paplay')}")


def input_devices() -> list[dict]:
    """Микрофоны для выбора в настройках. Источники .monitor — это звук колонок, их пропускаем."""
    if not has("pactl"):
        return []
    try:
        out = subprocess.run(["pactl", "list", "sources"], capture_output=True, text=True, timeout=4,
                             env={**child_env(), "LC_ALL": "C"}).stdout
    except (subprocess.TimeoutExpired, OSError):
        return []
    found = re.findall(r"^\s*Name: (\S+)\n\s*Description: (.+)$", out, re.M)
    return [{"id": name, "title": title} for name, title in found if not name.endswith(".monitor")]


def write_wav(path: Path, samples: np.ndarray, rate: int) -> None:
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes((np.clip(samples, -1, 1) * 32767).astype("<i2").tobytes())


def tone(notes: list[tuple[float, float]], gain: float = 0.22) -> np.ndarray:
    """Мягкий сигнал: (частота, секунды), соседние ноты перекрываются."""
    rate = 24000
    out = np.zeros(int(rate * (sum(d for _, d in notes) + 0.25)), np.float32)
    at = 0
    for freq, dur in notes:
        t = np.arange(int(rate * (dur + 0.22))) / rate
        note = (np.sin(2 * np.pi * freq * t) + 0.25 * np.sin(4 * np.pi * freq * t)) * np.exp(-t * 11) * np.minimum(1, t * 400)
        out[at : at + len(note)] += note[: len(out) - at].astype(np.float32) * gain
        at += int(rate * dur)
    return out


CHIMES = {
    "wake": [(659, 0.08), (988, 0.12)], "done": [(784, 0.07), (1175, 0.09)], "error": [(440, 0.10), (330, 0.14)],
    "alarm": [(784, 0.16), (988, 0.16), (1175, 0.3)],
}


class Claps:
    """Два хлопка подряд среди тишины.

    Хлопок — короткий шумовой всплеск. От слогов речи его отличают спектр (много высоких частот)
    и тишина вокруг: ищем рисунок «тихо — хлопок — тихо — хлопок — тихо».
    """

    QUIET = 0.04

    def __init__(self):
        self.now = 0.0
        self.loud_since = -1.0  # когда начался текущий всплеск
        self.sharp = False
        self.quiet_since = 0.0
        self.claps: list[float] = []

    def feed(self, block: np.ndarray) -> bool:
        hit = False
        for part in np.array_split(block, 4):  # по 8 мс
            self.now += len(part) / RATE
            energy = float(np.mean(part * part))
            if energy**0.5 > self.QUIET:
                if self.loud_since < 0:
                    if self.now - self.quiet_since < 0.12:
                        self.claps = []  # звук идёт сплошь, это не хлопки
                    self.loud_since = self.now
                    # У белого шума отношение 2, у гласных — около 0,1
                    self.sharp = energy > 0.015 and float(np.mean(np.diff(part) ** 2)) > 0.5 * energy
                elif self.now - self.loud_since < 0.02 and energy > 0.015:
                    self.sharp = self.sharp or float(np.mean(np.diff(part) ** 2)) > 0.5 * energy
                continue
            if self.loud_since >= 0:
                length = self.now - self.loud_since
                if self.sharp and length < 0.12:
                    if self.claps and not 0.15 < self.loud_since - self.claps[-1] < 0.9:
                        self.claps = []
                    self.claps.append(self.loud_since)
                else:
                    self.claps = []
                self.loud_since, self.quiet_since = -1.0, self.now
            elif self.claps and self.now - self.claps[-1] > 0.45 + (0.45 if len(self.claps) == 1 else 0):
                hit = hit or len(self.claps) == 2
                self.claps = []
        return hit


# --- распознавание ----------------------------------------------------------


def _sherpa():
    try:
        import sherpa_onnx
    except ImportError as exc:
        raise Fail("Не установлены голосовые библиотеки. Запустите установщик ещё раз без ключа --no-voice") from exc
    return sherpa_onnx


class Recognizer:
    def __init__(self, model_id: str, hotwords: list[str] | None = None):
        so = _sherpa()
        self.model_id = model_id
        self.online = model_id == "vosk-small-ru"
        tokens = models.find(model_id, "tokens.txt")
        if not self.online:
            self.rec = so.OfflineRecognizer.from_nemo_ctc(model=models.find(model_id, "model*.onnx"), tokens=tokens, num_threads=2)
            return
        extra = {}
        words = [w for w in hotwords or [] if re.fullmatch(r"[а-я ]{4,40}", w)]
        if words:
            # Подсказки поднимают вероятность имени ассистента и названий программ
            folder = Path(tempfile.mkdtemp(prefix="jarvis-"))
            try:
                vocab = folder / "bpe.vocab"
                with open(tokens, encoding="utf-8") as src, open(vocab, "w", encoding="utf-8") as out:
                    for line in src:
                        piece, _, index = line.rstrip("\n").rpartition(" ")
                        out.write(f"{piece}\t{-max(0, int(index) - 3)}\n")
                (folder / "words.txt").write_text("\n".join(dict.fromkeys(words)) + "\n", encoding="utf-8")
                extra = dict(
                    decoding_method="modified_beam_search", max_active_paths=4, modeling_unit="bpe", bpe_vocab=str(vocab),
                    hotwords_file=str(folder / "words.txt"), hotwords_score=1.5,
                )
                self.rec = self._online(so, tokens, extra)
            finally:
                shutil.rmtree(folder, ignore_errors=True)
        else:
            self.rec = self._online(so, tokens, extra)

    def _online(self, so, tokens: str, extra: dict):
        return so.OnlineRecognizer.from_transducer(
            tokens=tokens, encoder=models.find(self.model_id, "encoder*.onnx"), decoder=models.find(self.model_id, "decoder*.onnx"),
            joiner=models.find(self.model_id, "joiner*.onnx"), num_threads=2, **extra,
        )

    def text(self, samples: np.ndarray) -> str:
        stream = self.rec.create_stream()
        pad = np.zeros(RATE // 4, np.float32)
        if self.online:
            # Потоковой модели нужен хвост тишины, иначе она глотает последнее слово
            stream.accept_waveform(RATE, np.concatenate([pad, samples, np.zeros(int(RATE * 0.7), np.float32)]))
            stream.input_finished()
            while self.rec.is_ready(stream):
                self.rec.decode_stream(stream)
            return self.rec.get_result(stream).strip()
        stream.accept_waveform(RATE, np.concatenate([pad, samples, pad]))
        self.rec.decode_stream(stream)
        return stream.result.text.strip()


class Speaker:
    def __init__(self, model_id: str):
        so = _sherpa()
        self.model_id = model_id
        data = models.path(model_id) / "espeak-ng-data"
        cfg = so.OfflineTtsConfig(model=so.OfflineTtsModelConfig(
            vits=so.OfflineTtsVitsModelConfig(
                model=models.find(model_id, "*.onnx"), tokens=models.find(model_id, "tokens.txt"), data_dir=str(data),
            ), num_threads=2,
        ))
        self.tts = so.OfflineTts(cfg)

    def render(self, text: str, speed: float) -> tuple[np.ndarray, int]:
        audio = self.tts.generate(text, sid=0, speed=speed)
        return np.array(audio.samples, dtype=np.float32), audio.sample_rate


# --- всё вместе -------------------------------------------------------------


class Voice:
    """Три потока: микрофон → распознавание, и отдельно речь, чтобы одно не ждало другое."""

    def __init__(self, assistant: "Assistant"):
        self.a = assistant
        self.problem = ""
        self.state = "off"
        self._stop = threading.Event()
        self._segments: queue.Queue = queue.Queue(maxsize=8)
        self._speech: queue.Queue = queue.Queue()
        self._window = 0.0  # до какого времени принимаем команду без имени
        self._talking = False
        self._said: deque[tuple[float, str]] = deque(maxlen=6)
        self._player: subprocess.Popen | None = None
        self._capture: subprocess.Popen | None = None
        self._recognizer: Recognizer | None = None
        self._speaker: Speaker | None = None
        self._speaker_lock = threading.Lock()
        self._chimes = Path(tempfile.mkdtemp(prefix="jarvis-chime-"))
        for name, notes in CHIMES.items():
            write_wav(self._chimes / f"{name}.wav", tone(notes), 24000)
        self._reload = threading.Event()
        self.last_heard = ""
        self.training = False

    # --- управление

    def start(self) -> None:
        for target, name in ((self._listen_loop, "mic"), (self._recognize_loop, "stt"), (self._speak_loop, "tts")):
            threading.Thread(target=target, name=name, daemon=True).start()

    def close(self) -> None:
        self._stop.set()
        self.silence()
        self._kill_capture()
        shutil.rmtree(self._chimes, ignore_errors=True)

    def reload(self) -> None:
        """После смены настроек: перечитать модели и микрофон."""
        self._reload.set()
        self._kill_capture()

    def cfg(self, key: str, default=None):
        return self.a.settings.get(f"voice.{key}", default)

    def listen_once(self) -> None:
        """Кнопка «Говорить» и команда «jarvis listen»: слушаем одну фразу без имени."""
        self.silence()
        self._window = time.monotonic() + 9
        self.chime("wake")
        self._set("listening")

    def status(self) -> dict:
        return {
            "state": self.state, "problem": self.problem, "stt_ready": models.installed(self.cfg("stt")) and models.installed("silero-vad"),
            "tts_ready": models.installed(self.cfg("tts")), "heard": self.last_heard,
        }

    def _set(self, state: str, problem: str = "") -> None:
        if state != self.state or problem != self.problem:
            self.state, self.problem = state, problem
            self.a.emit("voice", self.status())

    # --- микрофон

    def _wanted(self) -> bool:
        if not self.cfg("enabled"):
            return False
        return not self.cfg("push_to_talk") or time.monotonic() < self._window

    def _listen_loop(self) -> None:
        while not self._stop.is_set():
            if not self._wanted():
                self._set("off" if not self.cfg("enabled") else "waiting")
                self._stop.wait(0.15)
                continue
            if not (models.installed("silero-vad") and models.installed(self.cfg("stt"))):
                self._set("error", "Не скачана модель распознавания. Скачайте её в настройках голоса")
                self._stop.wait(2)
                continue
            try:
                self._capture_once()
            except Fail as exc:
                self._set("error", str(exc))
                self._stop.wait(5)
            except Exception as exc:
                log.exception("сбой микрофона")
                self._set("error", f"Микрофон не работает: {exc}")
                self._stop.wait(5)

    def _capture_once(self) -> None:
        so = _sherpa()
        self._reload.clear()
        vad_cfg = so.VadModelConfig()
        vad_cfg.silero_vad.model = models.find("silero-vad", "*.onnx")
        # Ползунок «чувствительность» 0…1 → порог 0.75…0.25
        vad_cfg.silero_vad.threshold = 0.75 - 0.5 * min(1, max(0, float(self.cfg("sensitivity", 0.5))))
        vad_cfg.silero_vad.min_silence_duration = 0.45
        vad_cfg.silero_vad.min_speech_duration = 0.2
        vad_cfg.silero_vad.max_speech_duration = 18
        vad_cfg.sample_rate = RATE
        vad = so.VoiceActivityDetector(vad_cfg, buffer_size_in_seconds=40)
        claps = Claps()
        errors = tempfile.TemporaryFile()
        proc = self._capture = subprocess.Popen(
            capture_command(self.cfg("input_device", "")), stdout=subprocess.PIPE, stderr=errors, env=child_env(),
        )
        self._set("listening" if time.monotonic() < self._window else "ready")
        got = 0
        shown = 0.0
        speaking = False
        order = "<i2"
        try:
            head = proc.stdout.read(24)
            if head[:4] == b".snd":  # pw-record пишет в поток формат AU: заголовок и обратный порядок байт
                order = ">i2"
                proc.stdout.read(max(0, int.from_bytes(head[4:8], "big") - 24))
            while not self._stop.is_set() and not self._reload.is_set():
                if not self._wanted() and not vad.is_speech_detected():
                    break
                raw = proc.stdout.read(BLOCK * 2)
                if not raw or len(raw) < BLOCK * 2:
                    break
                got += 1
                block = np.frombuffer(raw, order).astype(np.float32) / 32768
                vad.accept_waveform(block)
                now = time.monotonic()
                if vad.is_speech_detected() != speaking:
                    speaking = not speaking
                    if speaking and self._window > now:
                        self._window = max(self._window, now + 6)  # пользователь уже говорит — не обрываем
                if now - shown > 0.08:
                    shown = now
                    self.a.emit("level", {"level": round(min(1.0, float(np.sqrt(np.mean(block * block))) * 7), 3), "speech": speaking})
                while not vad.empty():
                    samples = np.array(vad.front.samples, dtype=np.float32)
                    vad.pop()
                    try:
                        self._segments.put_nowait((samples, self._window > now, self._talking or self._recent_speech()))
                    except queue.Full:
                        log.warning("распознавание не успевает, фраза пропущена")
                clap = self.cfg("clap", "")
                if clap and claps.feed(block) and not self._talking and not speaking:
                    self.a.submit(clap, "voice")
        finally:
            proc.kill()
            proc.wait()
            self._capture = None
            errors.seek(0)
            detail = errors.read().decode("utf-8", "replace").strip().splitlines()
            errors.close()
        if not got and not self._stop.is_set() and not self._reload.is_set():
            raise Fail("Микрофон не отдаёт звук" + (f": {detail[-1]}" if detail else ". Проверьте, что он подключён"))

    def _kill_capture(self) -> None:
        if self._capture and self._capture.poll() is None:
            self._capture.kill()

    # --- распознавание

    def hotwords(self) -> list[str]:
        names = [w.lower().replace("ё", "е") for w in self.a.settings.get("assistant.wake_words") if len(w) > 3]
        for item in self.a.catalog.items("app", "game"):
            names += [n.lower().replace("ё", "е") for n in item.names[:6]]
        return names[:400]

    def _load_recognizer(self) -> Recognizer:
        if self._recognizer is None or self._recognizer.model_id != self.cfg("stt"):
            self._recognizer = Recognizer(self.cfg("stt"), self.hotwords())
        return self._recognizer

    def _recognize_loop(self) -> None:
        while not self._stop.is_set():
            try:
                samples, open_window, echo = self._segments.get(timeout=0.5)
            except queue.Empty:
                # Модель загружаем заранее, чтобы первая команда не ждала
                if self.cfg("enabled") and self._recognizer is None and models.installed(self.cfg("stt")):
                    try:
                        self._load_recognizer()
                    except Exception as exc:
                        log.warning("модель распознавания не загрузилась: %s", exc)
                        self._set("error", f"Модель распознавания не загрузилась: {exc}")
                        self._stop.wait(5)
                continue
            try:
                text = self._load_recognizer().text(samples)
            except Fail as exc:
                self._set("error", str(exc))
                continue
            except Exception:
                log.exception("сбой распознавания")
                continue
            if text:
                self.on_text(text, open_window, echo)

    def on_text(self, text: str, open_window: bool = False, echo: bool = False) -> None:
        """Решает, обращались ли к ассистенту."""
        self.last_heard = text
        self.a.emit("heard", {"text": text, "training": self.training})
        if self.training:
            return  # интерфейс собирает, как распознаётся имя у этого пользователя
        if echo and self._own_speech(text):
            return
        # Пока ассистент говорит, ждём точного имени: похожее слово могло прозвучать из колонок
        woke, rest = split_wake(text, self.a.wake_words()) if echo else self.a.addressed(text)
        push = self.cfg("push_to_talk")
        if woke:
            if self._talking:
                self.silence()  # перебить можно, назвав по имени
            if not rest:
                self._window = time.monotonic() + 7
                self.chime("wake")
                self._set("listening")
                return
            self._command(rest, "voice")
        elif open_window and not echo:
            self._command(text, "voice" if push else "follow")

    def _command(self, text: str, source: str) -> None:
        seconds = float(self.a.settings.get("assistant.follow_up_seconds") or 0)
        self._window = 0.0

        def work() -> None:
            self.a.handle(text, source)
            while self._talking or not self._speech.empty():  # окно для продолжения — после ответа
                if self._stop.wait(0.05):
                    return
            if seconds and not self.cfg("push_to_talk"):
                self._window = time.monotonic() + seconds
                self._set("listening")
                self._stop.wait(seconds)
                if time.monotonic() >= self._window and self.state == "listening":
                    self._set("ready")

        threading.Thread(target=work, name="command", daemon=True).start()

    def _recent_speech(self) -> bool:
        return bool(self._said) and time.monotonic() - self._said[-1][0] < 1.2

    def _own_speech(self, text: str) -> bool:
        """Микрофон услышал колонки: слова фразы — это то, что мы сами только что сказали."""
        words = {t.word for t in tokenize(text)}
        spoken = {t.word for _, s in self._said for t in tokenize(s)}
        if any(is_wake(w, self.a.wake_words()) for w in words - spoken):
            return False
        return bool(words) and len(words & spoken) >= 0.5 * len(words)

    # --- речь

    def say(self, text: str) -> None:
        self._speech.put(("say", text))

    def chime(self, name: str) -> None:
        if self.cfg("chime", True):
            self._speech.put(("chime", name))

    def ring(self, text: str, times: int = 1) -> None:
        for _ in range(times):
            self._speech.put(("chime", "alarm"))
            self._speech.put(("say", text))

    def silence(self) -> None:
        while True:
            try:
                self._speech.get_nowait()
            except queue.Empty:
                break
        player = self._player
        if player and player.poll() is None:
            player.kill()

    def render(self, text: str) -> tuple[np.ndarray, int]:
        voice = self.cfg("tts")
        with self._speaker_lock:
            if self._speaker is None or self._speaker.model_id != voice:
                if not models.installed(voice):
                    raise Fail("Не скачан голос. Выберите его в настройках голоса")
                self._speaker = Speaker(voice)
            return self._speaker.render(text, float(self.cfg("speed", 1.0)))

    def _speak_loop(self) -> None:
        while not self._stop.is_set():
            try:
                kind, value = self._speech.get(timeout=0.3)
            except queue.Empty:
                continue
            try:
                if kind == "chime":
                    self._play(self._chimes / f"{value}.wav")
                    continue
                self._talking = True
                self._said.append((time.monotonic(), value))
                self.a.emit("speaking", {"on": True})
                samples, rate = self.render(value)
                path = self._chimes / "speech.wav"
                write_wav(path, samples * float(self.cfg("volume", 1.0)), rate)
                self._play(path)
                self._said.append((time.monotonic(), value))
            except Fail as exc:
                log.warning("не произнесено: %s", exc)
                self.a.emit("voice", {**self.status(), "problem": str(exc)})
            except Exception:
                log.exception("сбой речи")
            finally:
                if kind == "say":
                    self._talking = not self._speech.empty()
                    self.a.emit("speaking", {"on": self._talking})

    def _play(self, path: Path) -> None:
        self._player = subprocess.Popen(
            [*play_wav_command(), str(path)], env=child_env(), stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        self._player.wait()
