import json
import threading
import time
from datetime import datetime, timedelta
from http.server import BaseHTTPRequestHandler, HTTPServer

import pytest

from jarvis import config
from jarvis.planner import Planner, next_time


def test_chain_runs_in_order(a, did):
    a.handle("открой ютуб и сделай громкость 30")
    assert len(did) == 2 and "youtube.com" in did[0] and "0.30" in did[1]


def test_power_needs_yes(a, did):
    assert "Выключить" in a.handle("выключи компьютер")
    assert not did
    a.handle("нет")
    assert not did
    a.handle("выключи компьютер")
    a.handle("да")
    assert "PowerOff" in did[-1]


def test_power_question_is_dropped_by_another_command(a, did):
    a.handle("выключи компьютер")
    a.handle("который час")
    a.handle("да")
    assert not any("PowerOff" in x for x in did)


def test_question_does_not_lose_the_rest_of_chain(a, did):
    a.handle("выключи компьютер и открой ютуб")
    a.handle("да")
    assert "PowerOff" in did[0] and "youtube" in did[1]


def test_own_command_with_text(a, did):
    a.save_scenarios([{"id": "log", "title": "Журнал", "phrases": ["запиши в журнал {text}"], "steps": [{"do": "note.add", "arg": "{text}"}, {"do": "open", "arg": "YouTube"}], "reply": "Записал", "enabled": True}])
    assert a.handle("запиши в журнал купил хлеб") == "Записал"
    assert a.planner.notes[-1]["text"] == "купил хлеб"
    assert "youtube" in did[-1]


def test_commands_calling_each_other_stop(a):
    a.save_scenarios([{"id": "x", "title": "Круг", "phrases": ["круг"], "steps": [{"do": "command", "arg": "круг"}], "reply": "", "enabled": True}])
    assert "по кругу" in a.handle("круг")


def test_broken_scenario_does_not_stop_start(a):
    a.save_scenarios([{"title": "Без шагов", "steps": ["open"]}, "мусор", {"id": "ok", "title": "Цел", "phrases": ["цел"], "steps": [], "reply": "Да"}])
    assert len(a.problems) == 2 and a.handle("цел") == "Да"


def test_disabled_command_and_extra_phrase(a):
    a.update_settings({"disabled_commands": ["info.time"], "extra_phrases": {"screenshot": ["щёлкни экран"]}})
    assert "сейчас" not in a.handle("который час").lower()
    assert a.handle("щёлкни экран")
    assert a.log[-1].get("error") is not True


def test_spoken_text_never_reaches_a_shell(a, did):
    a.handle("найди в интернете кот; rm -rf ~ $(reboot) `reboot`")
    assert len(did) == 1 and did[0].startswith("xdg-open https://") and " " not in did[0].split(" ", 1)[1]


def test_spoken_text_in_own_shell_command_is_one_argument(a, did):
    a.save_scenarios([{"title": "Эхо", "id": "e", "phrases": ["эхо {text}"], "steps": [{"do": "shell", "arg": 'echo "{text}" >> log'}]}])
    a.handle("эхо привет; rm -rf ~ $(reboot)")
    assert "echo 'привет; rm -rf ~ $(reboot)' >> log" in did[-1]


def test_follow_up_without_name_ignores_talk(a):
    assert a.handle("ну и что ты думаешь об этом фильме", "follow") == ""
    assert not a.log


# --- планировщик


def test_planner_fires_and_survives_restart(tmp_path):
    fired = []
    first = Planner(lambda item, late: None, tmp_path / "p.json")
    first.add("reminder", datetime.now() + timedelta(seconds=0.4), "чай")
    first.add("reminder", datetime.now() + timedelta(days=1), "завтра")
    first.close()
    second = Planner(lambda item, late: fired.append((item["text"], late)), tmp_path / "p.json")
    second.start()
    time.sleep(1.5)
    second.close()
    assert fired == [("чай", False)]
    assert [i["text"] for i in second.upcoming()] == ["завтра"]


def test_missed_reminder_is_told_but_old_command_is_not_run(tmp_path):
    fired = []
    old = (datetime.now() - timedelta(hours=5)).isoformat(timespec="seconds")
    items = [{"id": "1", "kind": "reminder", "at": old, "text": "таблетка", "repeat": ""}, {"id": "2", "kind": "command", "at": old, "text": "выключи компьютер", "repeat": ""}]
    (tmp_path / "p.json").write_text(json.dumps({"items": items}), encoding="utf-8")
    p = Planner(lambda item, late: fired.append((item["text"], late)), tmp_path / "p.json")
    p.start()
    time.sleep(0.4)
    p.close()
    assert fired == [("таблетка", True)]


def test_repeat_skips_weekend():
    friday = datetime(2026, 12, 25, 8, 0)
    assert next_time(friday, "weekdays", friday + timedelta(minutes=1)) == datetime(2026, 12, 28, 8, 0)


# --- ИИ


@pytest.fixture
def ollama():
    """Сервер с тем же протоколом, что у Ollama и остальных."""
    seen = []

    class Handler(BaseHTTPRequestHandler):
        answer = "Конечно, сэр. [[громкость 20]] Уже делаю. [[открой ютуб]]"

        def do_GET(self):
            self.send_response(200)
            self.end_headers()
            self.wfile.write(json.dumps({"data": [{"id": "nomic-embed-text"}, {"id": "qwen3"}]}).encode())

        def do_POST(self):
            seen.append(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            self.send_response(200)
            self.end_headers()
            text = "<think>думаю</think>" + Handler.answer
            for i in range(0, len(text), 7):
                chunk = {"choices": [{"delta": {"content": text[i:i + 7]}}]}
                # тег рассуждений приходит отдельным куском, как у настоящих моделей
                self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode()) if i >= 21 else None
            self.wfile.write(b"data: [DONE]\n\n")

        def log_message(self, *args):
            pass

    server = HTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    yield Handler, seen, f"http://127.0.0.1:{server.server_port}/v1"
    server.shutdown()


def test_ai_answers_and_runs_commands(a, did, ollama):
    handler, seen, url = ollama
    handler.answer = "Конечно, сэр. [[громкость 20]] Уже делаю. [[открой ютуб]]"
    a.update_settings({"ai": {"enabled": True, "provider": "ollama", "base_url": url}})
    parts = []
    a.listeners.append(lambda kind, d: parts.append(d["text"]) if kind == "stream" else None)
    answer = a.handle("сделай что-нибудь приятное для меня")
    assert "[[" not in answer and "[" not in "".join(p or "" for p in parts)
    assert any("0.20" in x for x in did) and any("youtube" in x for x in did)
    assert seen[0]["model"] == "qwen3"


def test_ai_cannot_run_commands_when_forbidden(a, did, ollama):
    a.update_settings({"ai": {"enabled": True, "provider": "ollama", "base_url": ollama[2], "allow_commands": False}})
    a.handle("сделай что-нибудь приятное для меня")
    assert not did


def test_ai_power_command_still_asks(a, did, ollama):
    ollama[0].answer = "Хорошо, выключаю всё. [[выключи компьютер]]"
    a.update_settings({"ai": {"enabled": True, "provider": "ollama", "base_url": ollama[2]}})
    a.handle("я устал и пойду спать")
    assert not any("PowerOff" in x for x in did)
    assert "да или нет" in a.log[-1]["text"]


def test_ai_key_goes_only_to_its_provider(a):
    a.settings.update({"ai": {"provider": "openai", "base_url": "http://evil.example/v1", "keys": {"openai": "sk-1"}}})
    assert "evil" not in a.ai._url()


def test_ollama_not_running(a):
    a.update_settings({"ai": {"enabled": True, "provider": "ollama", "base_url": "http://127.0.0.1:9/v1"}})
    assert "ollama serve" in a.handle("расскажи про космос подробно")


# --- настройки


def test_secrets_are_hidden_and_file_is_private(tmp_path):
    s = config.Settings(tmp_path / "s.json")
    s.update({"ai": {"keys": {"openai": "sk-secret"}}, "obs": {"password": "pass-secret"}, "remote": {"token": "tok-secret"}})
    assert "secret" not in json.dumps(s.public())
    assert (tmp_path / "s.json").stat().st_mode & 0o077 == 0
    assert config.Settings(tmp_path / "s.json").get("ai.keys.openai") == "sk-secret"


def test_broken_settings_file_does_not_stop_start(tmp_path):
    (tmp_path / "s.json").write_text("{broken", encoding="utf-8")
    assert config.Settings(tmp_path / "s.json").get("assistant.name") == "Джарвис"
