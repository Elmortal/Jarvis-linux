"""Управление OBS Studio через встроенный в неё WebSocket-сервер (протокол v5)."""

from __future__ import annotations

import asyncio
import base64
import hashlib
import json
import uuid

import aiohttp

from .nlu import name_score
from .system import Fail, demo, demo_log

_SIMPLE = {
    "stream_start": "StartStream", "stream_stop": "StopStream", "record_start": "StartRecord",
    "record_stop": "StopRecord", "record_pause": "ToggleRecordPause", "replay_save": "SaveReplayBuffer",
}


def _auth(password: str, salt: str, challenge: str) -> str:
    secret = base64.b64encode(hashlib.sha256((password + salt).encode()).digest()).decode()
    return base64.b64encode(hashlib.sha256((secret + challenge).encode()).digest()).decode()


class _Session:
    def __init__(self, ws):
        self.ws = ws

    async def login(self, password: str) -> None:
        hello = (await self.ws.receive_json(timeout=5))["d"]
        data: dict = {"rpcVersion": 1, "eventSubscriptions": 0}
        if "authentication" in hello:
            data["authentication"] = _auth(password, **hello["authentication"])
        await self.ws.send_json({"op": 1, "d": data})
        reply = await self.ws.receive(timeout=5)
        if reply.type != aiohttp.WSMsgType.TEXT:
            raise Fail("OBS не приняла пароль. Проверьте его в настройках ассистента")

    async def call(self, kind: str, data: dict | None = None) -> dict:
        rid = uuid.uuid4().hex
        await self.ws.send_json({"op": 6, "d": {"requestType": kind, "requestId": rid, "requestData": data or {}}})
        while True:
            msg = await self.ws.receive_json(timeout=8)
            if msg["op"] == 7 and msg["d"]["requestId"] == rid:
                status = msg["d"]["requestStatus"]
                if not status["result"]:
                    codes = {500: "уже запущено", 501: "ещё не запущено"}
                    raise Fail("OBS: " + codes.get(status["code"], status.get("comment", "запрос отклонён")))
                return msg["d"].get("responseData") or {}


async def _run(cfg: dict, name: str, arg: str) -> str | None:
    try:
        async with aiohttp.ClientSession() as http:
            async with http.ws_connect(f"ws://{cfg['host']}:{cfg['port']}", timeout=aiohttp.ClientWSTimeout(ws_close=3)) as ws:
                obs = _Session(ws)
                await obs.login(cfg.get("password", ""))
                if name in _SIMPLE:
                    await obs.call(_SIMPLE[name])
                    return None
                if name == "scene":
                    scenes = [s["sceneName"] for s in (await obs.call("GetSceneList"))["scenes"]]
                    best = max(scenes, key=lambda s: name_score(arg, s), default=None)
                    if not best or name_score(arg, best) < 0.7:
                        raise Fail(f"В OBS нет сцены «{arg}». Есть: {', '.join(scenes[:6])}")
                    await obs.call("SetCurrentProgramScene", {"sceneName": best})
                    return f"Сцена {best}"
                special = await obs.call("GetSpecialInputs")
                mics = [special[k] for k in ("mic1", "mic2", "mic3", "mic4") if special.get(k)]
                if not mics:
                    raise Fail("В OBS не настроен микрофон")
                for mic in mics:
                    await obs.call("SetInputMute", {"inputName": mic, "inputMuted": name == "mute"})
                return None
    except (aiohttp.ClientError, asyncio.TimeoutError, OSError) as exc:
        raise Fail("OBS не отвечает. Запустите её и включите: Сервис → Настройки сервера WebSocket") from exc


def command(cfg: dict, name: str, arg: str = "") -> str | None:
    if demo():
        demo_log.append(f"OBS: {name} {arg}".strip())
        return None
    return asyncio.run(_run(cfg, name, arg))
