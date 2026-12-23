import asyncio
import threading

import aiohttp
import pytest

from jarvis.server import Server, valid_patch


@pytest.fixture
def web(a):
    """Настоящий сервер в своём потоке, как в программе."""
    server = Server(a, port=18765)
    loop = asyncio.new_event_loop()
    ready = threading.Event()

    def run():
        asyncio.set_event_loop(loop)
        loop.run_until_complete(server.start())
        ready.set()
        loop.run_forever()

    threading.Thread(target=run, daemon=True).start()
    assert ready.wait(10)

    def ask(method, path, token=server.token, **kw):
        async def go():
            headers = {**({"Authorization": f"Bearer {token}"} if token else {}), **kw.pop("headers", {})}
            async with aiohttp.ClientSession(headers=headers) as http, http.request(method, f"http://127.0.0.1:18765{path}", **kw) as r:
                return r.status, (await r.json() if "json" in r.headers.get("Content-Type", "") else await r.text())

        return asyncio.run(go())

    yield server, ask
    asyncio.run_coroutine_threadsafe(server.close(), loop).result(5)
    loop.call_soon_threadsafe(loop.stop)


def test_every_page_request_answers(web):
    _, ask = web
    for path in ("/", "/remote", "/static/app.js", "/static/icons.svg", "/api/boot", "/api/commands", "/api/scenarios", "/api/planner", "/api/catalog",
                 "/api/models", "/api/devices", "/api/info", "/api/weather", "/api/rates", "/api/doctor", "/api/shots", "/api/export", "/api/remote", "/api/remote/state"):
        status, body = ask("GET", path)
        assert status == 200, (path, body)


def test_stranger_gets_nothing(web):
    _, ask = web
    assert ask("GET", "/api/boot", token="")[0] == 403
    assert ask("GET", "/api/boot", token="wrong")[0] == 403
    assert ask("POST", "/api/command", json={"text": "открой ютуб"}, headers={"Origin": "https://evil.example"})[0] == 403


def test_terminal_gets_the_answer_and_the_error(web):
    _, ask = web
    assert ask("POST", "/api/command", json={"text": "сколько будет 7 умножить на 8", "wait": True}) == (200, {"answer": "56", "error": False})
    assert ask("POST", "/api/command", json={"text": "абракадабра кракозябра", "wait": True})[1]["error"] is True


def test_phone_can_command_but_not_configure(web, a, did):
    server, ask = web
    assert ask("PATCH", "/api/settings", json={"remote": {"enabled": True}})[0] == 200
    phone = a.settings.get("remote.token")
    assert len(phone) > 20
    assert ask("POST", "/api/command", token=phone, json={"text": "открой ютуб"})[0] == 200
    for method, path in (("GET", "/api/boot"), ("PATCH", "/api/settings"), ("GET", "/api/export"), ("POST", "/api/quit"), ("PUT", "/api/scenarios"), ("GET", "/api/shots")):
        assert ask(method, path, token=phone, json={})[0] in (403, 405), path
    assert ask("POST", "/api/remote/reset")[0] == 200
    assert ask("GET", "/api/remote/state", token=phone)[0] == 403


def test_remote_token_and_keys_never_leave(web, a):
    _, ask = web
    ask("PATCH", "/api/settings", json={"ai": {"keys": {"openai": "sk-very-secret"}}, "obs": {"password": "obs-very-secret"}, "remote": {"enabled": True}})
    for path in ("/api/boot", "/api/export"):
        body = str(ask("GET", path)[1])
        assert "very-secret" not in body and a.settings.get("remote.token") not in body


def test_import_of_own_export(web, a):
    _, ask = web
    a.planner.add_note("проверка")
    _, copy = ask("GET", "/api/export")
    a.save_scenarios([])
    assert ask("POST", "/api/import", json=copy)[0] == 200
    assert len(a.scenarios) == 2
    assert ask("POST", "/api/import", json={"app": "other"})[0] == 409


def test_wrong_settings_are_rejected(web):
    _, ask = web
    assert ask("PATCH", "/api/settings", json={"voice": {"speed": "быстро"}})[0] == 400
    assert ask("PATCH", "/api/settings", json={"nope": 1})[0] == 400
    assert valid_patch({"voice": {"speed": 1}}) == {"voice": {"speed": 1}}


def test_scenario_is_checked_before_saving(web, a):
    _, ask = web
    before = a.scenarios
    status, body = ask("POST", "/api/scenarios", json={"items": [{"title": "x", "phrases": ["x"], "steps": [{"do": "нет такого"}]}]})
    assert status in (405, 409)
    status, body = ask("PUT", "/api/scenarios", json={"items": [{"title": "x", "phrases": ["x"], "steps": [{"do": "нет такого"}]}]})
    assert status in (405, 409) and a.scenarios == before
