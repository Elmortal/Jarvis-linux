"""Полный круг без микрофона: каждый голос произносит команды, каждая модель их распознаёт.

    jarvis models install silero-vad vosk-small-ru gigaam-v3-ru piper-dmitri piper-ruslan piper-denis piper-irina
    python tests/speech_report.py
"""

import sys
import tempfile
import time
from pathlib import Path

import numpy as np

from jarvis import config, demo, system
from jarvis.engine import Assistant
from jarvis.nlu import Phrase
from jarvis.voice import RATE, Recognizer, Speaker

PHRASES = {
    "Джарвис, открой ютуб": "open",
    "Джарвис, который час?": "info.time",
    "Джарвис, сделай погромче": "volume.up",
    "Джарвис, громкость тридцать": "volume.set",
    "Джарвис, открой телеграм и дискорд": "open open",
    "Джарвис, следующий трек": "media.next",
    "Джарвис, сверни все окна": "window.show_desktop",
    "Джарвис, поставь таймер на десять минут": "timer",
    "Джарвис, напомни завтра в девять утра позвонить маме": "reminder.at",
    "Джарвис, какая сегодня погода?": "info.weather",
    "Джарвис, сделай скриншот": "screenshot",
    "Джарвис, выключи компьютер": "power.off",
    "Джарвис, включи на ютубе музыку для работы": "youtube.play",
    "Джарвис, сколько будет пятнадцать умножить на четыре?": "calc",
    "Джарвис, закрой окно": "window.close",
}

system.DEMO = True
folder = Path(tempfile.mkdtemp())
a = Assistant(config.Settings(folder / "s.json"), folder, folder)
demo.fill(a)
a.catalog.scan()
a.reload()



def memory() -> int:
    return int(Path("/proc/self/statm").read_text().split()[1]) * 4096 // 10**6


failed = []
clips = {v: [Speaker(v).render(p, 1.0) for p in PHRASES] for v in ("piper-dmitri", "piper-ruslan", "piper-denis", "piper-irina")}
for model in ("vosk-small-ru", "gigaam-v3-ru"):
    before, total = memory(), 0
    rec = Recognizer(model, ["джарвис", "ютуб", "телеграм", "дискорд"] if model == "vosk-small-ru" else None)
    for voice, sounds in clips.items():
        named = right = 0
        spent = length = 0.0
        misses = []
        for (phrase, want), (x, rate) in zip(PHRASES.items(), sounds):
            x = np.interp(np.arange(0, len(x), rate / RATE), np.arange(len(x)), x).astype(np.float32)
            began = time.perf_counter()
            text = rec.text(x)
            spent += time.perf_counter() - began
            length += len(x) / RATE
            ok, rest = a.addressed(text)
            got = " ".join(m.command.id for m in a.matcher.parse(Phrase.parse(rest if ok else text.split(" ", 1)[-1])))
            named += ok
            right += got == want
            if not ok or got != want:
                misses.append(text)
        n = len(PHRASES)
        total += right
        print(f"{model:14} {voice:13} имя {named}/{n}, команда {right}/{n}, {spent / length:.2f} с на секунду речи" + (f"; ошибки: {' | '.join(misses)}" if misses else ""))
    print(f"{model:14} занимает памяти: {memory() - before} МБ")
    # Быстрая модель на отдельных голосах сильно плавает, поэтому у неё смотрим на сумму
    need = 0.65 if model == "vosk-small-ru" else 0.9
    if total < need * len(clips) * len(PHRASES):
        failed.append(f"{model}: понято {total} команд, нужно хотя бы {need:.0%}")
print(*failed, sep="\n")
sys.exit(bool(failed))
