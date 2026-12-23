"""Локальный сервер: интерфейс в окне программы и пульт в телефоне."""

from __future__ import annotations

import asyncio
import io
import ipaddress
import json
import logging
import re
import secrets
import socket
import time
from datetime import datetime
from importlib import resources
from pathlib import Path

from aiohttp import WSMsgType, web

from . import __version__, ai, autostart, config, doctor, info, models, system
from .actions import ACTIONS
from .catalog import icon_file
from .engine import Assistant
from .nlu import TemplateError, compile_template
from .system import Fail, clipboard, record, run, screen

log = logging.getLogger("jarvis")
WEB = Path(str(resources.files("jarvis") / "web"))
COOKIE = "jarvis"
# Телефону доступно только это: настройки, ключи и файлы с него не видны.
REMOTE_PATHS = {"/ws", "/api/command", "/api/listen", "/api/stop", "/api/remote/state"}


def lan_address() -> str:
    """Адрес в домашней сети. Пакеты не отправляются: система только выбирает интерфейс."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        try:
            s.connect(("192.0.2.1", 9))
            return s.getsockname()[0]
        except OSError:
            return "127.0.0.1"


def firewall_hint(address: str, port: int, conf: str = "/etc/ufw/ufw.conf") -> str:
    """Команда, которая пустит телефон через ufw. Есть ли уже такое правило, без пароля не узнать."""
    try:
        if not re.search(r"^ENABLED=yes", Path(conf).read_text(), re.M):
            return ""
    except OSError:
        return ""
    network = ipaddress.ip_network(f"{address}/24", strict=False)
    try:
        found = re.search(rf"inet ({re.escape(address)}/\d+)", run("ip", "-o", "-4", "addr", check=False))
        network = ipaddress.ip_network(found[1], strict=False) if found else network
    except Fail:
        pass
    return f"sudo ufw allow from {network} to any port {port} proto tcp"


def valid_patch(patch: object, shape: dict = config.DEFAULTS, path: str = "") -> dict:
    """Не даёт записать в настройки неизвестные ключи и значения не того типа."""
    if not isinstance(patch, dict):
        raise web.HTTPBadRequest(text="Ожидались настройки")
    out = {}
    for key, value in patch.items():
        where = f"{path}{key}"
        if key not in shape:
            raise web.HTTPBadRequest(text=f"Нет такой настройки: {where}")
        old = shape[key]
        if isinstance(old, dict) and old:
            out[key] = valid_patch(value, old, where + ".")
            continue
        number = isinstance(old, (int, float)) and not isinstance(old, bool)
        good = (isinstance(value, (int, float)) and not isinstance(value, bool)) if number else isinstance(value, type(old))
        if not good:
            raise web.HTTPBadRequest(text=f"Неверное значение: {where}")
        out[key] = value
    return out


class Server:
    def __init__(self, assistant: Assistant, port: int | None = None, host: str = "", open_access: bool = False):
        self.a = assistant
        self.port = port or int(assistant.settings.get("remote.port") or 8765)
        self.host = host
        self.open = open_access  # только для демонстрации: команды там ничего не запускают
        self.token = config.server_token()
        self.loop: asyncio.AbstractEventLoop | None = None
        self.sockets: set[web.WebSocketResponse] = set()
        self.runner: web.AppRunner | None = None
        self.site: web.TCPSite | None = None
        self.downloads: dict[str, int] = {}
        self.on_quit = lambda: None
        self.on_show = lambda: None
        self.has_window = False
        assistant.listeners.append(self._event)

    # --- запуск

    def app(self) -> web.Application:
        app = web.Application(middlewares=[self._guard], client_max_size=2 * 1024 * 1024)
        r = app.router
        r.add_get("/", self.index)
        r.add_get("/remote", self.remote_page)
        r.add_get("/ws", self.ws)
        r.add_static("/static", WEB)
        for method, path, handler in (
            ("GET", "/api/boot", self.boot), ("POST", "/api/command", self.command), ("POST", "/api/listen", self.listen),
            ("POST", "/api/stop", self.stop), ("POST", "/api/quit", self.quit), ("POST", "/api/show", self.show), ("PATCH", "/api/settings", self.settings),
            ("GET", "/api/commands", self.commands), ("PATCH", "/api/commands/{id}", self.command_edit),
            ("GET", "/api/scenarios", self.scenarios), ("PUT", "/api/scenarios", self.scenarios_save),
            ("POST", "/api/scenarios/test", self.scenario_test), ("GET", "/api/planner", self.planner),
            ("POST", "/api/planner", self.planner_add), ("DELETE", "/api/planner/{id}", self.planner_remove),
            ("POST", "/api/notes", self.note_add), ("PATCH", "/api/notes/{id}", self.note_edit), ("DELETE", "/api/notes/{id}", self.note_remove),
            ("GET", "/api/catalog", self.catalog), ("POST", "/api/catalog/open", self.catalog_open), ("GET", "/api/icon", self.icon),
            ("GET", "/api/models", self.models), ("POST", "/api/models/{id}", self.model_install), ("DELETE", "/api/models/{id}", self.model_remove),
            ("GET", "/api/devices", self.devices), ("POST", "/api/voice/preview", self.voice_preview), ("POST", "/api/voice/training", self.training),
            ("GET", "/api/ai/models", self.ai_models), ("POST", "/api/ai/clear", self.ai_clear), ("GET", "/api/info", self.info), ("GET", "/api/weather", self.weather),
            ("GET", "/api/rates", self.rates), ("GET", "/api/disk", self.disk), ("GET", "/api/doctor", self.doctor),
            ("GET", "/api/shots", self.shots), ("GET", "/api/shots/{name}", self.shot), ("GET", "/api/export", self.export),
            ("POST", "/api/import", self.import_), ("GET", "/api/remote", self.remote), ("POST", "/api/remote/reset", self.remote_reset),
            ("GET", "/api/remote/state", self.remote_state),
            ("GET", "/api/macros", self.macros), ("POST", "/api/macros/record", self.macro_record), ("POST", "/api/macros/finish", self.macro_finish),
            ("POST", "/api/macros/stop", self.macro_stop), ("POST", "/api/macros/{id}/play", self.macro_play),
            ("PATCH", "/api/macros/{id}", self.macro_edit), ("DELETE", "/api/macros/{id}", self.macro_remove),
            ("GET", "/api/hotkeys", self.hotkeys), ("PUT", "/api/hotkeys", self.hotkeys_save), ("POST", "/api/hotkeys/pause", self.hotkeys_pause),
            ("POST", "/api/hotkeys/press", self.hotkeys_press),
            ("GET", "/api/clips", self.clips), ("POST", "/api/clips/clear", self.clips_clear), ("POST", "/api/clips/{id}/copy", self.clip_copy),
            ("PATCH", "/api/clips/{id}", self.clip_pin), ("DELETE", "/api/clips/{id}", self.clip_remove),
            ("GET", "/api/outputs", self.outputs), ("POST", "/api/outputs", self.output_set),
        ):
            r.add_route(method, path, handler)
        return app

    async def start(self) -> None:
        self.loop = asyncio.get_running_loop()
        self.runner = web.AppRunner(self.app(), access_log=None)
        await self.runner.setup()
        await self._bind()

    async def _bind(self) -> None:
        host = self.host or ("0.0.0.0" if self.a.settings.get("remote.enabled") else "127.0.0.1")
        if self.site:
            await self.site.stop()
        self.site = web.TCPSite(self.runner, host, self.port, reuse_address=True)
        await self.site.start()

    async def close(self) -> None:
        for ws in list(self.sockets):
            await ws.close()
        if self.runner:
            await self.runner.cleanup()

    # --- доступ

    def _role(self, request: web.Request) -> str:
        if self.open:
            return "owner"
        header = request.headers.get("Authorization", "")
        given = header[7:] if header.startswith("Bearer ") else request.cookies.get(COOKIE, "")
        if given and secrets.compare_digest(given.encode(), self.token.encode()):
            return "owner"
        remote = self.a.settings.get("remote.token", "")
        if remote and self.a.settings.get("remote.enabled") and given and secrets.compare_digest(given.encode(), remote.encode()):
            return "remote"
        return ""

    @web.middleware
    async def _guard(self, request: web.Request, handler):
        path = request.path
        if path in ("/", "/remote") and "t" in request.query:
            # Секрет из ссылки сразу уходит в cookie, чтобы не остаться в истории браузера
            reply = web.HTTPFound(path)
            reply.set_cookie(COOKIE, request.query["t"], httponly=True, samesite="Strict", max_age=86400 * 365)
            return reply
        role = self._role(request)
        public = path.startswith("/static/") or path == "/remote"
        if not public and (not role or (role == "remote" and path not in REMOTE_PATHS)):
            if path == "/":
                return web.Response(status=403, text="Откройте Jarvis из меню программ или командой jarvis: у этой вкладки нет доступа.")
            raise web.HTTPForbidden(text="Нет доступа")
        # Чужая страница в браузере не должна управлять ассистентом
        origin = request.headers.get("Origin")
        if origin and not self.open and origin.split("://")[-1] != request.host:
            raise web.HTTPForbidden(text="Запрос с другого сайта отклонён")
        request["role"] = role
        try:
            reply = await handler(request)
        except Fail as exc:
            return web.json_response({"error": str(exc)}, status=409)
        except (json.JSONDecodeError, KeyError, TypeError, ValueError) as exc:
            log.debug("неверный запрос %s", path, exc_info=True)
            return web.json_response({"error": f"Неверный запрос: {exc}"}, status=400)
        except web.HTTPException as exc:
            if path.startswith("/api/") and exc.status >= 400:
                return web.json_response({"error": exc.text}, status=exc.status)
            raise
        if not reply.prepared:
            reply.headers.setdefault("Cache-Control", "no-cache")
            reply.headers["X-Content-Type-Options"] = "nosniff"
            reply.headers["Referrer-Policy"] = "no-referrer"
        return reply

    # --- события

    def _event(self, kind: str, data: dict) -> None:
        if self.loop and self.sockets and not self.loop.is_closed():
            self.loop.call_soon_threadsafe(lambda: self.loop.create_task(self._broadcast(kind, data)))

    async def _broadcast(self, kind: str, data: dict) -> None:
        text = json.dumps({**data, "event": kind}, ensure_ascii=False)
        for ws in list(self.sockets):
            if ws.get("role") == "remote" and kind not in ("message", "state", "voice", "speaking", "level"):
                continue
            try:
                await asyncio.wait_for(ws.send_str(text), 3)
            except (ConnectionError, asyncio.TimeoutError, RuntimeError):
                self.sockets.discard(ws)

    async def ws(self, request: web.Request) -> web.WebSocketResponse:
        ws = web.WebSocketResponse(heartbeat=25)
        await ws.prepare(request)
        ws["role"] = request["role"]
        self.sockets.add(ws)
        try:
            async for msg in ws:
                if msg.type == WSMsgType.ERROR:
                    break
        finally:
            self.sockets.discard(ws)
        return ws

    async def _bg(self, fn, *args):
        return await asyncio.get_running_loop().run_in_executor(None, fn, *args)

    # --- страницы

    async def index(self, request: web.Request) -> web.FileResponse:
        return web.FileResponse(WEB / "index.html", headers={"Cache-Control": "no-cache"})

    async def remote_page(self, request: web.Request) -> web.FileResponse:
        return web.FileResponse(WEB / "remote.html", headers={"Cache-Control": "no-cache"})

    # --- общее

    def _voice(self) -> dict:
        if self.a.voice:
            return self.a.voice.status()
        return {"state": "off", "problem": "", "stt_ready": False, "tts_ready": False, "heard": ""}

    async def boot(self, request: web.Request) -> web.Response:
        a = self.a
        return web.json_response({
            "version": __version__, "demo": system.demo(), "settings": a.settings.public(), "voice": self._voice(), "log": list(a.log),
            "providers": {k: {"title": v["title"], "key": v["key"], "site": v["site"]} for k, v in ai.PROVIDERS.items()},
            "roles": {k: v[0] for k, v in ai.ROLES.items()}, "problems": a.problems, "session": doctor.session(),
            "distro": system.distro().get("PRETTY_NAME", "Linux"),
        })

    async def command(self, request: web.Request) -> web.Response:
        data = await request.json()
        text = str(data["text"])[:2000]
        if data.get("wait") and request["role"] != "remote":  # терминалу нужен ответ и признак ошибки
            answer = await self._bg(self.a.handle, text, "text")
            return web.json_response({"answer": answer, "error": bool(self.a.log and self.a.log[-1].get("error"))})
        self.a.submit(text, "remote" if request["role"] == "remote" else "text")
        return web.json_response({})

    async def listen(self, request: web.Request) -> web.Response:
        self.a.listen()
        return web.json_response({})

    async def stop(self, request: web.Request) -> web.Response:
        await self._bg(self.a.stop_everything)
        return web.json_response({})

    async def quit(self, request: web.Request) -> web.Response:
        if system.demo():
            raise Fail("В демонстрации выключать нечего")
        self.on_quit()
        return web.json_response({})

    async def show(self, request: web.Request) -> web.Response:
        self.on_show()
        return web.json_response({"window": self.has_window})

    async def settings(self, request: web.Request) -> web.Response:
        patch = valid_patch(await request.json())
        before = {k: self.a.settings.get(k) for k in ("remote.enabled", "general.autostart")}
        if patch.get("remote", {}).get("enabled") and not self.a.settings.get("remote.token"):
            patch["remote"]["token"] = secrets.token_urlsafe(18)
        if any(not (isinstance(c, dict) and str(c.get("name") or "").strip() and str(c.get("telegram") or "").strip()) for c in patch.get("contacts", [])):
            raise Fail("У контакта должны быть имя и ник или телефон")
        await self._bg(self.a.update_settings, patch)
        if "voice" in patch and self.a.voice and patch["voice"].keys() - {"speed", "volume", "chime", "tts", "clap"}:
            self.a.voice.reload()
        if self.a.settings.get("general.autostart") != before["general.autostart"] and not system.demo():
            await self._bg(autostart.set_autostart, bool(self.a.settings.get("general.autostart")))
        if self.a.settings.get("remote.enabled") != before["remote.enabled"]:
            # Ответ должен уйти раньше, чем закроется соединение
            self.loop.call_later(0.3, lambda: self.loop.create_task(self._bind()))
        return web.json_response(self.a.settings.public())

    # --- команды и сценарии

    async def commands(self, request: web.Request) -> web.Response:
        extra = self.a.settings.get("extra_phrases") or {}
        items = [
            {**c.public(), "extra": extra.get(c.id, []), "used": self.a.stats.get(c.id, 0)}
            for c in self.a.commands.values()
        ]
        return web.json_response({"items": items, "problems": self.a.problems})

    async def command_edit(self, request: web.Request) -> web.Response:
        cid = request.match_info["id"]
        if cid not in self.a.commands:
            raise web.HTTPNotFound(text="Нет такой команды")
        data = await request.json()
        patch: dict = {}
        if "enabled" in data:
            off = set(self.a.settings.get("disabled_commands") or [])
            off.discard(cid) if data["enabled"] else off.add(cid)
            patch["disabled_commands"] = sorted(off)
        if "extra" in data:
            phrases = [str(p).strip().lower()[:200] for p in data["extra"] if str(p).strip()]
            allowed = self.a.commands[cid].slots
            for phrase in phrases:
                try:
                    slots = set(compile_template(phrase, self.a.macros).slots)
                except TemplateError as exc:
                    raise Fail(str(exc)) from exc
                if slots - allowed:
                    raise Fail(f"У этой команды нет слота {{{(slots - allowed).pop()}}}")
            patch["extra_phrases"] = {**(self.a.settings.get("extra_phrases") or {}), cid: phrases}
        await self._bg(self.a.update_settings, patch)
        return web.json_response({})

    @staticmethod
    def _actions() -> list[dict]:
        return [{"name": x.name, "title": x.title, "group": x.group, "arg": x.arg} for x in ACTIONS.values() if x.editor]

    async def scenarios(self, request: web.Request) -> web.Response:
        return web.json_response({"items": self.a.scenarios, "actions": self._actions()})

    def _clean_scenario(self, raw: dict) -> dict:
        title = str(raw.get("title") or "").strip()[:80]
        phrases = [str(p).strip().lower() for p in raw.get("phrases") or [] if str(p).strip()][:20]
        steps = [{"do": str(s["do"]), "arg": str(s.get("arg") or "").strip()[:2000]} for s in raw.get("steps") or []][:60]
        if not title:
            raise Fail("Назовите сценарий")
        if not phrases:
            raise Fail(f"«{title}»: добавьте хотя бы одну фразу")
        for phrase in phrases:
            try:
                compile_template(phrase, self.a.macros)
            except TemplateError as exc:
                raise Fail(f"«{title}»: {exc}") from exc
        for step in steps:
            if step["do"] not in ACTIONS:
                raise Fail(f"«{title}»: нет действия {step['do']}")
            if ACTIONS[step["do"]].arg and not step["arg"] and "пусто" not in ACTIONS[step["do"]].arg and step["do"] not in _OPTIONAL_ARG:
                raise Fail(f"«{title}»: заполните поле у шага «{ACTIONS[step['do']].title}»")
        return {
            "id": str(raw.get("id") or "sc-" + secrets.token_hex(4))[:60], "title": title, "phrases": phrases, "steps": steps,
            "reply": str(raw.get("reply") or "").strip()[:500], "confirm": str(raw.get("confirm") or "").strip()[:200],
            "enabled": bool(raw.get("enabled", True)),
        }

    async def scenarios_save(self, request: web.Request) -> web.Response:
        items = [self._clean_scenario(s) for s in (await request.json())["items"]]
        await self._bg(self.a.save_scenarios, items)
        return web.json_response({"items": items})

    async def scenario_test(self, request: web.Request) -> web.Response:
        sc = self._clean_scenario({"title": "Проверка", "phrases": ["проверка"], **await request.json()})

        def work() -> None:
            self.a.cancelled.clear()
            for step in sc["steps"]:
                if self.a.cancelled.is_set():
                    return
                result = self.a.run_action(step["do"], step["arg"])
                if result:
                    self.a.say(result)
            if sc["reply"]:
                self.a.say(self.a._fill(sc["reply"], {}))

        await self._bg(work)
        return web.json_response({})

    # --- расписание и заметки

    async def planner(self, request: web.Request) -> web.Response:
        return web.json_response({"items": self.a.planner.upcoming(), "notes": self.a.planner.notes})

    async def planner_add(self, request: web.Request) -> web.Response:
        data = await request.json()
        kind, text, repeat = data["kind"], str(data.get("text") or "").strip()[:500], str(data.get("repeat") or "")
        if kind not in ("reminder", "alarm", "command", "timer"):
            raise Fail("Неизвестный вид записи")
        if kind in ("command", "reminder") and not text:
            raise Fail("Впишите команду" if kind == "command" else "Впишите, о чём напомнить")
        at = datetime.fromisoformat(data["at"])
        if at <= datetime.now() and not repeat:
            raise Fail("Это время уже прошло")
        if kind == "command":
            from .nlu import Phrase

            if not self.a.matcher.parse(Phrase.parse(text)):
                raise Fail(f"Не понимаю команду «{text}»")
        return web.json_response(self.a.planner.add(kind, at, text, repeat))

    async def planner_remove(self, request: web.Request) -> web.Response:
        self.a.planner.remove(request.match_info["id"])
        return web.json_response({})

    async def note_add(self, request: web.Request) -> web.Response:
        text = str((await request.json())["text"]).strip()[:20000]
        if not text:
            raise Fail("Заметка пустая")
        return web.json_response(self.a.planner.add_note(text))

    async def note_edit(self, request: web.Request) -> web.Response:
        self.a.planner.edit_note(request.match_info["id"], str((await request.json())["text"])[:20000])
        return web.json_response({})

    async def note_remove(self, request: web.Request) -> web.Response:
        self.a.planner.remove_note(request.match_info["id"])
        return web.json_response({})

    # --- программы

    async def catalog(self, request: web.Request) -> web.Response:
        if request.query.get("scan"):
            await self._bg(self.a.catalog.scan)
        return web.json_response({"items": [i.public() for i in self.a.catalog.items()], "aliases": self.a.settings.get("app_aliases")})

    async def catalog_open(self, request: web.Request) -> web.Response:
        item = self.a.item(str((await request.json())["id"]))
        await self._bg(self.a.catalog.open, item)
        return web.json_response({})

    async def icon(self, request: web.Request) -> web.StreamResponse:
        path = await self._bg(icon_file, request.query.get("name", ""))
        if not path:
            raise web.HTTPNotFound(text="Нет значка")
        return web.FileResponse(path, headers={"Cache-Control": "max-age=86400", "Content-Security-Policy": "script-src 'none'"})

    # --- модели и голос

    async def models(self, request: web.Request) -> web.Response:
        return web.json_response({"items": [{**m, "progress": self.downloads.get(m["id"])} for m in models.status()]})

    async def model_install(self, request: web.Request) -> web.Response:
        mid = request.match_info["id"]
        if mid not in models.MODELS:
            raise web.HTTPNotFound(text="Нет такой модели")
        if system.demo():
            raise Fail("В демонстрации модели не скачиваются")
        if mid not in self.downloads:
            self.downloads[mid] = 0
            self.loop.create_task(self._install(mid))
        return web.json_response({})

    async def _install(self, mid: str) -> None:
        def progress(done: int, total: int) -> None:
            percent = done * 100 // total
            if percent != self.downloads.get(mid):
                self.downloads[mid] = percent
                self._event("download", {"id": mid, "percent": percent})

        error = ""
        try:
            await self._bg(models.install, mid, progress)
        except Fail as exc:
            error = str(exc)
        except Exception as exc:
            log.exception("сбой загрузки модели")
            error = f"Сбой загрузки: {exc}"
        self.downloads.pop(mid, None)
        self._event("download", {"id": mid, "percent": None, "error": error})
        if self.a.voice and not error:
            self.a.voice.reload()
            self._event("voice", self._voice())

    async def model_remove(self, request: web.Request) -> web.Response:
        mid = request.match_info["id"]
        if mid in (self.a.settings.get("voice.stt"), self.a.settings.get("voice.tts")):
            raise Fail("Эта модель сейчас используется. Сначала выберите другую")
        await self._bg(models.remove, mid)
        return web.json_response({})

    async def devices(self, request: web.Request) -> web.Response:
        from .voice import input_devices

        return web.json_response({"items": await self._bg(input_devices)})

    async def voice_preview(self, request: web.Request) -> web.Response:
        if not self.a.voice:
            raise Fail("Голос выключен")
        self.a.voice.silence()
        self.a.voice.say(self.a._fill(str((await request.json()).get("text") or "К вашим услугам, {address}. Меня зовут {name}")[:300], {}))
        return web.json_response({})

    async def training(self, request: web.Request) -> web.Response:
        if not self.a.voice:
            raise Fail("Голос выключен: приложение запущено без микрофона")
        self.a.voice.training = bool((await request.json())["on"])
        return web.json_response({})

    # --- ИИ

    async def ai_models(self, request: web.Request) -> web.Response:
        return web.json_response({"items": await self._bg(self.a.ai.models)})

    async def ai_clear(self, request: web.Request) -> web.Response:
        self.a.ai.history.clear()
        self.a.log.clear()
        return web.json_response({})

    # --- сведения

    async def info(self, request: web.Request) -> web.Response:
        from .system import sound

        data = await self._bg(info.system)
        try:
            data["playing"] = await self._bg(sound.now_playing)
        except Fail:
            data["playing"] = None
        return web.json_response(data)

    async def weather(self, request: web.Request) -> web.Response:
        return web.json_response(await self._bg(info.weather, self.a.settings.get("general.city", "")))

    async def rates(self, request: web.Request) -> web.Response:
        return web.json_response({"items": await self._bg(info.rates_brief)})

    async def disk(self, request: web.Request) -> web.Response:
        return web.json_response(await self._bg(info.disk_report))

    async def doctor(self, request: web.Request) -> web.Response:
        return web.json_response({"items": await self._bg(doctor.report, self.a.settings), "session": doctor.session(), "listen_hint": autostart.listen_hint(), "autostart_hint": autostart.manual_hint()})

    def _shots(self) -> Path:
        folder = self.a.settings.get("general.screenshots_dir", "")
        return Path(folder).expanduser() if folder else screen.pictures_dir()

    async def shots(self, request: web.Request) -> web.Response:
        folder = self._shots()
        files = [f for f in folder.glob("*.png") if f.is_file()] if folder.is_dir() else []
        files.sort(key=lambda f: f.stat().st_mtime, reverse=True)
        return web.json_response({"folder": str(folder), "items": [{"name": f.name, "at": int(f.stat().st_mtime)} for f in files[:60]]})

    async def shot(self, request: web.Request) -> web.StreamResponse:
        name = request.match_info["name"]
        path = self._shots() / name
        if "/" in name or path.suffix != ".png" or not path.is_file():
            raise web.HTTPNotFound(text="Нет такого снимка")
        return web.FileResponse(path)

    # --- перенос настроек

    async def export(self, request: web.Request) -> web.Response:
        """Резервная копия без ключей и паролей: файл часто пересылают."""
        data = json.loads(json.dumps(self.a.settings.data))
        data["ai"]["keys"], data["obs"]["password"] = {}, ""
        data["remote"] = {"enabled": False, "port": data["remote"]["port"]}
        body = {"app": config.APP, "version": 1, "settings": data, "scenarios": self.a.scenarios, "notes": self.a.planner.notes,
                "macros": self.a.macro.items, "hotkeys": self.a.hotkeys.items, "planner": [i for i in self.a.planner.items if i["repeat"]]}
        return web.Response(
            text=json.dumps(body, ensure_ascii=False, indent=2), content_type="application/json",
            headers={"Content-Disposition": f'attachment; filename="jarvis-{time.strftime("%Y-%m-%d")}.json"'},
        )

    async def import_(self, request: web.Request) -> web.Response:
        data = await request.json()
        if data.get("app") != config.APP:
            raise Fail("Это не резервная копия Jarvis")
        known = {k: v for k, v in data["settings"].items() if k in config.DEFAULTS and k != "remote"}
        known.get("ai", {}).pop("keys", None)
        known.get("obs", {}).pop("password", None)
        patch = valid_patch(known)
        scenarios = [self._clean_scenario(s) for s in data.get("scenarios") or []]
        await self._bg(self.a.update_settings, patch)
        await self._bg(self.a.save_scenarios, scenarios)
        if data.get("macros"):
            await self._bg(self.a.macro.merge, data["macros"])
        if data.get("hotkeys"):
            await self._bg(self.a.hotkeys.save, data["hotkeys"])
        have = {n["text"] for n in self.a.planner.notes}
        for note in reversed(data.get("notes") or []):
            if str(note["text"]) not in have:
                self.a.planner.add_note(str(note["text"]))
        return web.json_response({})

    # --- макросы

    async def macros(self, request: web.Request) -> web.Response:
        ok, detail, fix = (True, "", "") if system.demo() else await self._bg(record.support)
        return web.json_response({"items": self.a.macro.public(), "status": self.a.macro.status(), "support": {"ok": ok, "detail": detail, "fix": fix}})

    async def macro_record(self, request: web.Request) -> web.Response:
        data = await request.json()
        return web.json_response({"text": await self._bg(self.a.macro.record, str(data.get("title") or "").strip()[:80])})

    async def macro_finish(self, request: web.Request) -> web.Response:
        # Остановили мышью в окне: этот щелчок в макрос не нужен
        return web.json_response({"text": await self._bg(self.a.macro.finish, True)})

    async def macro_stop(self, request: web.Request) -> web.Response:
        await self._bg(self.a.macro.stop)
        return web.json_response({})

    async def macro_play(self, request: web.Request) -> web.Response:
        mid = self.a.macro.get(request.match_info["id"])["id"]
        self.loop.run_in_executor(None, self.a.hotkey, "macro.play", mid)
        return web.json_response({})

    async def macro_edit(self, request: web.Request) -> web.Response:
        await self._bg(self.a.macro.edit, request.match_info["id"], await request.json())
        return web.json_response({})

    async def macro_remove(self, request: web.Request) -> web.Response:
        await self._bg(self.a.macro.remove, request.match_info["id"])
        return web.json_response({})

    # --- горячие клавиши

    async def hotkeys(self, request: web.Request) -> web.Response:
        games = [{"title": g.title, "cls": "steam_app_" + g.id[6:]} for g in self.a.catalog.games.values() if g.id.startswith("steam-")]
        return web.json_response({**self.a.hotkeys.public(), "actions": self._actions(), "games": games})

    async def hotkeys_save(self, request: web.Request) -> web.Response:
        await self._bg(self.a.hotkeys.save, (await request.json())["profiles"])
        return web.json_response(self.a.hotkeys.public())

    async def hotkeys_pause(self, request: web.Request) -> web.Response:
        self.a.hotkeys.pause(bool((await request.json()).get("on")))
        return web.json_response({})

    async def hotkeys_press(self, request: web.Request) -> web.Response:
        self.a.hotkeys.press(str((await request.json())["key"]))
        return web.json_response({})

    # --- история буфера обмена

    async def clips(self, request: web.Request) -> web.Response:
        c = self.a.clips
        return web.json_response({"items": [{**i, "text": i["text"][:4000], "size": len(i["text"])} for i in c.items], "note": c.note or await self._bg(clipboard.trouble, c.source)})

    async def clip_copy(self, request: web.Request) -> web.Response:
        await self._bg(clipboard.write, self.a.clips.get(request.match_info["id"])["text"])
        return web.json_response({})

    async def clip_pin(self, request: web.Request) -> web.Response:
        await self._bg(self.a.clips.pin, request.match_info["id"], bool((await request.json())["pin"]))
        return web.json_response({})

    async def clip_remove(self, request: web.Request) -> web.Response:
        await self._bg(self.a.clips.remove, request.match_info["id"])
        return web.json_response({})

    async def clips_clear(self, request: web.Request) -> web.Response:
        return web.json_response({"count": await self._bg(self.a.clips.clear)})

    # --- куда идёт звук

    async def outputs(self, request: web.Request) -> web.Response:
        return web.json_response({"items": await self._bg(self.a.outputs.list)})

    async def output_set(self, request: web.Request) -> web.Response:
        return web.json_response({"text": await self._bg(self.a.outputs.switch, str((await request.json())["id"]))})

    # --- телефон

    async def remote(self, request: web.Request) -> web.Response:
        s = self.a.settings
        if not s.get("remote.enabled"):
            return web.json_response({"enabled": False})
        import segno

        url = f"http://{lan_address()}:{self.port}/remote?t={s.get('remote.token')}"
        out = io.BytesIO()
        segno.make(url, error="m").save(out, kind="svg", scale=6, border=2, xmldecl=False, svgns=True, dark="#111", light="#fff")
        return web.json_response({"enabled": True, "url": url, "qr": out.getvalue().decode(), "firewall": await self._bg(firewall_hint, lan_address(), self.port)})

    async def remote_reset(self, request: web.Request) -> web.Response:
        self.a.settings.update({"remote": {"token": secrets.token_urlsafe(18)}})
        for ws in list(self.sockets):
            if ws.get("role") == "remote":
                await ws.close()
        return web.json_response({})

    async def remote_state(self, request: web.Request) -> web.Response:
        s = self.a.settings
        return web.json_response({
            "name": s.get("assistant.name"), "favorites": s.get("favorites"), "accent": s.get("appearance.accent"), "voice": self._voice(),
            "scenarios": [{"title": x["title"], "phrase": x["phrases"][0]} for x in self.a.scenarios if x.get("enabled", True) and x.get("phrases")],
            "log": [m for m in list(self.a.log)[-20:]],
        })


_OPTIONAL_ARG = {
    "macro.play", "sound.output", "clipboard.paste", "volume.up", "volume.down", "brightness.up", "brightness.down", "click", "info.rate", "scroll",
}
