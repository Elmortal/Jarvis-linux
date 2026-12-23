"""Команда jarvis."""

from __future__ import annotations

import argparse
import asyncio
import json
import logging
import os
import signal
import sys
import threading
import urllib.error
import urllib.request

from . import __version__, config, system
from .system import Fail

RUN_FILE = config.CACHE_DIR / "run.json"

HELP = """\
  jarvis                     открыть окно (и запустить ассистента, если он не работает)
  jarvis start --hidden      запустить в фоне, без окна
  jarvis do "открой ютуб"    выполнить команду
  jarvis listen              послушать одну фразу без имени — удобно повесить на клавишу
  jarvis press super+f9      выполнить действие, назначенное сочетанию в разделе «Клавиши»
  jarvis stop                остановить речь и выполняющиеся действия
  jarvis quit                завершить работу
  jarvis doctor              проверить, что работает на этом компьютере
  jarvis models              список моделей; install <id> и remove <id>
  jarvis setup-keys          разрешить нажимать клавиши и печатать (нужен пароль администратора)
  jarvis autostart on|off    запускать вместе с сеансом
  jarvis demo                посмотреть интерфейс, ничего не запуская на компьютере
"""


# --- связь с работающим ассистентом -----------------------------------------


def call(path: str, body: dict | None = None, timeout: float = 5) -> dict:
    run = config.read_json(RUN_FILE, {})
    if not run.get("port"):
        raise ConnectionError("не запущен")
    request = urllib.request.Request(
        f"http://127.0.0.1:{run['port']}{path}", None if body is None else json.dumps(body).encode(),
        {"Authorization": f"Bearer {config.server_token()}", "Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as reply:
            return json.load(reply)
    except urllib.error.HTTPError as exc:
        try:
            raise Fail(json.loads(exc.read()).get("error", "")) from exc
        except (ValueError, AttributeError):
            raise ConnectionError("на порту отвечает другая программа") from exc
    except (urllib.error.URLError, OSError, ValueError) as exc:
        raise ConnectionError("не запущен") from exc


def running() -> bool:
    try:
        return "version" in call("/api/boot", timeout=2)
    except (ConnectionError, Fail):
        return False


# --- запуск -----------------------------------------------------------------


class Runtime:
    """Ассистент, сервер и окно. Сервер живёт в своём потоке: главный нужен Qt."""

    def __init__(self, port: int | None = None, host: str = "", voice: bool = True, demo: bool = False):
        from .engine import Assistant
        from .server import Server

        self.stopped = threading.Event()
        self.show_requested = threading.Event()
        self.demo = demo
        self.assistant = Assistant()
        if voice and not demo:
            from .voice import Voice

            self.assistant.voice = Voice(self.assistant)
        self.server = Server(self.assistant, port, host, open_access=demo)
        self.server.on_quit = self.quit
        self.server.on_show = self.show_requested.set
        self.assistant.on_show = self.show
        self._ready = threading.Event()
        self._error: Exception | None = None
        self._thread = threading.Thread(target=self._serve, name="server", daemon=True)

    def url(self, token: bool = False) -> str:
        return f"http://127.0.0.1:{self.server.port}/" + (f"?t={self.server.token}" if token else "")

    def _serve(self) -> None:
        async def main() -> None:
            wanted = self.server.port
            for attempt in range(10):
                try:
                    await self.server.start()
                    break
                except OSError:
                    await self.server.close()
                    if attempt == 9 or self.demo:
                        raise
                    self.server.port += 1
            if self.server.port != wanted:
                logging.getLogger("jarvis").warning("порт %s занят, работаю на %s", wanted, self.server.port)
            if not self.demo:
                config.write_json(RUN_FILE, {"port": self.server.port, "pid": os.getpid()})
            self._ready.set()
            while not self.stopped.is_set():
                await asyncio.sleep(0.15)
            await self.server.close()

        try:
            asyncio.run(main())
        except Exception as exc:
            self._error = exc
            self._ready.set()

    def show(self) -> None:
        """Окно на передний план. Без Qt интерфейс живёт в браузере: открываем вкладку, если её закрыли."""
        if self.server.has_window:
            self.show_requested.set()
        elif not self.demo and not self.server.sockets:
            from . import window

            window.open_browser(self.url(token=True))

    def start(self) -> None:
        self.assistant.start()
        self._thread.start()
        self._ready.wait(20)
        if self._error:
            raise Fail(f"Не удалось запустить сервер: {self._error}")
        if self.assistant.voice:
            self.assistant.voice.start()

    def quit(self) -> None:
        self.stopped.set()

    def close(self) -> None:
        self.stopped.set()
        self._thread.join(5)
        self.assistant.close()
        if not self.demo:
            RUN_FILE.unlink(missing_ok=True)


def start(args: argparse.Namespace) -> int:
    from . import window

    hidden = getattr(args, "hidden", False)
    if running():
        if not hidden:
            # Своё окно поднимет сам ассистент; если он работает без Qt, открываем браузер
            if not call("/api/show", {}).get("window"):
                window.open_browser(f"http://127.0.0.1:{config.read_json(RUN_FILE, {})['port']}/?t={config.server_token()}")
        return 0
    rt = Runtime(getattr(args, "port", None), voice=not getattr(args, "no_voice", False))
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: rt.quit())
    rt.start()
    try:
        own = not getattr(args, "browser", False) and window.qt_installed() and (system.wayland() or system.x11())
        problem = window.qt_problem() if own else ""
        if problem:
            print(f"Своё окно не открылось: {problem}. Открываю в браузере.", flush=True)
        if own and not problem:
            rt.server.has_window = True
            window.run_qt(rt, hidden)
        else:
            if not hidden:
                window.open_browser(rt.url(token=True))
            print(f"Jarvis работает: {rt.url()}  Завершить: Ctrl+C или jarvis quit", flush=True)
            while not rt.stopped.wait(0.5):
                pass
    finally:
        rt.close()
    return 0


def demo(args: argparse.Namespace) -> int:
    import tempfile
    from pathlib import Path

    from . import demo as fake

    folder = Path(tempfile.mkdtemp(prefix="jarvis-demo-"))
    config.CONFIG_DIR = config.DATA_DIR = config.CACHE_DIR = folder
    config.MODELS_DIR, config.PACKS_DIR = folder / "models", folder / "packs"
    system.DEMO = True
    rt = Runtime(args.port or 8765, args.host, voice=False, demo=True)
    fake.fill(rt.assistant)
    rt.start()
    fake.after_start(rt.assistant)
    print(f"Демонстрация: http://{args.host}:{rt.server.port}/  Команды ничего не запускают.", flush=True)
    for sig in (signal.SIGINT, signal.SIGTERM):
        signal.signal(sig, lambda *_: rt.quit())
    while not rt.stopped.wait(0.5):
        pass
    rt.close()
    return 0


def do(args: argparse.Namespace) -> int:
    text = " ".join(args.text)
    try:
        got = call("/api/command", {"text": text, "wait": True}, timeout=900)
        if got.get("answer"):
            print(got["answer"])
        return int(bool(got.get("error")))
    except ConnectionError:
        pass
    # Ассистент не запущен — выполняем сами, без голоса
    from .engine import Assistant

    a = Assistant()
    a.catalog.scan()
    answer = a.handle(text)
    if answer:
        print(answer)
    return 0 if a.log and not a.log[-1].get("error") else 1


def models_cmd(args: argparse.Namespace) -> int:
    from . import models

    if args.action == "list":
        for m in models.status():
            print(f" {'✓' if m['installed'] else ' '} {m['id']:15} {m['bytes'] / 1e6:6.0f} МБ  {m['title']}: {m['note']}")
        return 0
    if not args.id:
        settings = config.Settings()
        args.id = ["silero-vad", settings.get("voice.stt"), settings.get("voice.tts")]
    for mid in args.id:
        if args.action == "remove":
            models.remove(mid)
            continue
        shown = -1

        def progress(done: int, total: int) -> None:
            nonlocal shown
            percent = done * 100 // total
            if percent != shown and (sys.stdout.isatty() or percent % 25 == 0):
                shown = percent
                print(f"\r{mid}: {percent}%", end="" if sys.stdout.isatty() else "\n", flush=True)

        models.install(mid, progress)
        print(f"\r{mid}: готово")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        prog="jarvis", description="Jarvis — голосовой ассистент для Linux", epilog=HELP, usage="jarvis [команда]",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("-V", "--version", action="version", version=f"jarvis {__version__}")
    parser.add_argument("-v", "--verbose", action="store_true", help="подробный журнал")
    sub = parser.add_subparsers(dest="cmd", metavar="")
    p = sub.add_parser("start")
    p.add_argument("--hidden", action="store_true")
    p.add_argument("--browser", action="store_true", help="интерфейс в браузере, даже если есть Qt")
    p.add_argument("--no-voice", action="store_true")
    p.add_argument("--port", type=int)
    p = sub.add_parser("do")
    p.add_argument("text", nargs="+")
    for name in ("listen", "stop", "quit", "doctor", "setup-keys"):
        sub.add_parser(name)
    p = sub.add_parser("press")
    p.add_argument("key")
    p = sub.add_parser("models")
    p.add_argument("action", nargs="?", choices=("list", "install", "remove"), default="list")
    p.add_argument("id", nargs="*")
    p = sub.add_parser("autostart")
    p.add_argument("state", choices=("on", "off"))
    p = sub.add_parser("demo")
    p.add_argument("--port", type=int)
    p.add_argument("--host", default="127.0.0.1")
    args = parser.parse_args(argv)
    logging.basicConfig(level=logging.DEBUG if args.verbose else logging.INFO, format="%(levelname).1s %(message)s")
    logging.getLogger("asyncio").setLevel(logging.WARNING)

    try:
        if args.cmd in (None, "start"):
            return start(args)
        if args.cmd == "demo":
            return demo(args)
        if args.cmd == "do":
            return do(args)
        if args.cmd in ("listen", "stop", "quit"):
            call(f"/api/{args.cmd}", {})
            return 0
        if args.cmd == "press":
            call("/api/hotkeys/press", {"key": args.key})
            return 0
        if args.cmd == "doctor":
            from . import doctor

            print(doctor.text(config.Settings()))
            return 0
        if args.cmd == "models":
            return models_cmd(args)
        from . import autostart

        if args.cmd == "setup-keys":
            print(autostart.setup_keys())
            return 0
        on = args.state == "on"
        autostart.set_autostart(on)
        config.Settings().update({"general": {"autostart": on}})
        print("Автозапуск включён" if on else "Автозапуск выключен")
        if on and autostart.manual_hint():
            print("Ваше окружение не читает общий автозапуск. Добавьте строку в", autostart.manual_hint())
        return 0
    except ConnectionError:
        print("Jarvis не запущен. Запустите его из меню программ или командой jarvis", file=sys.stderr)
        return 1
    except Fail as exc:
        print(exc, file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
