"""Ответы ИИ. Все сервисы понимают один и тот же формат OpenAI, поэтому клиент один."""

from __future__ import annotations

import json
import re
import socket
import urllib.error
import urllib.request
from datetime import datetime
from typing import Callable, Iterator

from .config import Settings
from .system import Fail

PROVIDERS: dict[str, dict] = {
    "ollama": {"title": "Ollama (на этом компьютере)", "url": "http://127.0.0.1:11434/v1", "key": False, "site": "https://ollama.com/download"},
    "gemini": {"title": "Google Gemini", "url": "https://generativelanguage.googleapis.com/v1beta/openai", "key": True, "site": "https://aistudio.google.com/apikey"},
    "groq": {"title": "Groq", "url": "https://api.groq.com/openai/v1", "key": True, "site": "https://console.groq.com/keys"},
    "openrouter": {"title": "OpenRouter", "url": "https://openrouter.ai/api/v1", "key": True, "site": "https://openrouter.ai/settings/keys"},
    "mistral": {"title": "Mistral", "url": "https://api.mistral.ai/v1", "key": True, "site": "https://console.mistral.ai/api-keys"},
    "openai": {"title": "OpenAI", "url": "https://api.openai.com/v1", "key": True, "site": "https://platform.openai.com/api-keys"},
    "anthropic": {"title": "Anthropic Claude", "url": "https://api.anthropic.com/v1", "key": True, "site": "https://console.anthropic.com/settings/keys"},
    "deepseek": {"title": "DeepSeek", "url": "https://api.deepseek.com/v1", "key": True, "site": "https://platform.deepseek.com/api_keys"},
    "xai": {"title": "xAI Grok", "url": "https://api.x.ai/v1", "key": True, "site": "https://console.x.ai"},
    "custom": {"title": "Свой сервер (LM Studio, llama.cpp, vLLM…)", "url": "", "key": False, "site": ""},
}

ROLES = {
    "short": ("Коротко", "Отвечай одним-тремя предложениями."),
    "teacher": ("Учитель", "Объясняй просто и по шагам, приводи пример из жизни."),
    "coder": ("Программист", "Ты опытный разработчик под Linux. Давай точные команды и код, предупреждай об опасных."),
    "friend": ("Собеседник", "Общайся живо и по-дружески, с лёгким юмором."),
}

_COMMAND = re.compile(r"\[\[(.+?)\]\]")
HISTORY = 12


class AI:
    def __init__(self, settings: Settings):
        self.settings = settings
        self.history: list[dict] = []
        self._response = None  # открытый ответ, чтобы его можно было прервать

    # --- соединение

    @property
    def enabled(self) -> bool:
        return bool(self.settings.get("ai.enabled"))

    def _url(self) -> str:
        provider = self.settings.get("ai.provider")
        # Свой адрес действует только для локальных серверов, чтобы ключ не ушёл не туда.
        custom = self.settings.get("ai.base_url", "").strip().rstrip("/")
        url = custom if provider in ("custom", "ollama") and custom else PROVIDERS[provider]["url"]
        if not url:
            raise Fail("Укажите адрес сервера ИИ в настройках")
        return url

    def _open(self, path: str, body: dict | None = None, timeout: float = 90):
        provider = self.settings.get("ai.provider")
        key = self.settings.get("ai.keys", {}).get(provider, "")
        if PROVIDERS[provider]["key"] and not key:
            raise Fail(f"Для {PROVIDERS[provider]['title']} нужен ключ. Впишите его в настройках ИИ")
        headers = {"Content-Type": "application/json", "User-Agent": "jarvis-linux"}
        if key:
            headers["Authorization"] = f"Bearer {key}"
            if provider == "anthropic":
                headers |= {"x-api-key": key, "anthropic-version": "2023-06-01"}
        request = urllib.request.Request(self._url() + path, json.dumps(body).encode() if body else None, headers)
        try:
            return urllib.request.urlopen(request, timeout=timeout)
        except urllib.error.HTTPError as exc:
            raise Fail(_explain(exc)) from exc
        except (urllib.error.URLError, OSError, ValueError) as exc:
            reason = getattr(exc, "reason", exc)
            if provider == "ollama" and isinstance(reason, ConnectionRefusedError):
                raise Fail("Ollama не запущена. Запустите её командой: ollama serve") from exc
            if isinstance(reason, (TimeoutError, socket.timeout)):
                raise Fail("ИИ не ответил вовремя") from exc
            raise Fail(f"Нет связи с ИИ: {reason}") from exc

    def models(self) -> list[str]:
        with self._open("/models", timeout=10) as reply:
            data = json.load(reply)
        names = [str(m.get("id", "")).removeprefix("models/") for m in data.get("data") or []]
        return sorted(n for n in names if n and not re.search(r"embed|whisper|tts|image|moderation|dall|rerank", n, re.I))

    def model(self) -> str:
        chosen = self.settings.get("ai.model", "")
        if chosen:
            return chosen
        names = self.models()
        if not names:
            if self.settings.get("ai.provider") == "ollama":
                raise Fail("В Ollama нет моделей. Скачайте любую с сайта ollama.com, например командой: ollama pull qwen3")
            raise Fail("Выберите модель в настройках ИИ")
        if self.settings.get("ai.provider") in ("ollama", "custom"):
            return names[0]
        raise Fail("Выберите модель в настройках ИИ")

    # --- разговор

    def _system(self) -> str:
        s = self.settings
        role = s.get("ai.role", "short")
        own = s.get("ai.roles", {}).get(role)
        now = datetime.now()
        text = (
            f"Ты {s.get('assistant.name')}, голосовой ассистент на компьютере с Linux. Обращайся к пользователю «{s.get('assistant.address')}», "
            f"но не в каждой фразе. {own or ROLES.get(role, ROLES['short'])[1]} Отвечай на языке собеседника. Ответ будет прочитан вслух: "
            f"пиши без таблиц, эмодзи и разметки; код давай только если просят. Сейчас {now:%d.%m.%Y %H:%M}. "
            "Если чего-то не знаешь, скажи прямо."
        )
        if s.get("general.city"):
            text += f" Город пользователя: {s.get('general.city')}."
        if s.get("ai.allow_commands"):
            text += (
                " Если просят сделать что-то на компьютере, вставь в ответ команды в двойных квадратных скобках, по одной на действие. "
                "Умеешь: [[открой ютуб]], [[закрой файрфокс]], [[громкость 30]], [[пауза]], [[следующий трек]], [[включи на ютубе название]], "
                "[[найди в интернете запрос]], [[сверни все окна]], [[напечатай текст]], [[таймер на 10 минут]], "
                "[[напомни через 20 минут текст]], [[напомни завтра в 9 текст]], [[запиши текст заметки]], [[сделай скриншот]], [[яркость 50]]. "
                "Других команд не придумывай. Не вставляй скобки, если действия не просят."
            )
        return text

    def _stream(self, messages: list[dict], max_tokens: int) -> Iterator[str]:
        body = {"model": self.model(), "messages": messages, "stream": True}
        # Новые модели OpenAI знают только max_completion_tokens, остальные — только max_tokens.
        body["max_completion_tokens" if self.settings.get("ai.provider") == "openai" else "max_tokens"] = max_tokens
        thinking = False
        with self._open("/chat/completions", body) as reply:
            self._response = reply
            try:
                for raw in reply:
                    line = raw.decode("utf-8", "replace").strip()
                    if not line.startswith("data:"):
                        continue
                    line = line[5:].strip()
                    if line == "[DONE]":
                        break
                    try:
                        data = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    if data.get("error"):
                        raise Fail(f"ИИ вернул ошибку: {_message(data)}")
                    for choice in data.get("choices") or []:
                        text = (choice.get("delta") or {}).get("content") or ""
                        # Рассуждения некоторых локальных моделей приходят в том же потоке — вслух их читать не нужно
                        if "<think>" in text:
                            thinking = True
                        if "</think>" in text:
                            thinking, text = False, text.split("</think>", 1)[1]
                        if text and not thinking:
                            yield text
            except (OSError, ValueError, AttributeError) as exc:
                if self._response is None:
                    return  # пользователь сказал «стоп»
                raise Fail("Связь с ИИ прервалась") from exc
            finally:
                self._response = None

    def stop(self) -> None:
        reply, self._response = self._response, None
        if reply is not None:
            try:
                reply.close()
            except OSError:
                pass

    def complete(self, prompt: str, max_tokens: int = 800, plain: bool = False) -> str:
        """Один вопрос без истории разговора."""
        if not self.enabled:
            raise Fail("Для этого нужен ИИ. Включите его в настройках")
        messages = [{"role": "user", "content": prompt}]
        if not plain:
            messages.insert(0, {"role": "system", "content": self._system()})
        text = "".join(self._stream(messages, max_tokens)).strip()
        if not text:
            raise Fail("ИИ ничего не ответил")
        return text if plain else _COMMAND.sub("", text).strip()

    def chat(self, text: str, on_text: Callable[[str], None]) -> tuple[str, list[str]]:
        """Ответ с памятью разговора: (текст без команд, команды для выполнения)."""
        messages = [{"role": "system", "content": self._system()}, *self.history[-HISTORY:], {"role": "user", "content": text}]
        full = shown = ""
        for piece in self._stream(messages, 1200):
            full += piece
            # Незакрытую скобку придерживаем: это может быть начало команды
            visible = _COMMAND.sub("", full)
            cut = visible.find("[")
            visible = visible if cut < 0 or len(visible) - cut > 200 else visible[:cut]
            if len(visible) > len(shown) and visible.startswith(shown):
                on_text(visible[len(shown):])
                shown = visible
        clean = _COMMAND.sub("", full).strip()
        if clean.startswith(shown.strip()) and len(clean) > len(shown.strip()):
            on_text(clean[len(shown.strip()):])
        if full.strip():
            self.history += [{"role": "user", "content": text}, {"role": "assistant", "content": full.strip()}]
            self.history = self.history[-HISTORY:]
        commands = [c.strip() for c in _COMMAND.findall(full)] if self.settings.get("ai.allow_commands") else []
        return clean, commands[:6]


def _message(data) -> str:
    if isinstance(data, list):
        data = data[0] if data else {}
    error = data.get("error", data) if isinstance(data, dict) else data
    return str(error.get("message", error) if isinstance(error, dict) else error)[:300]


def _explain(exc: urllib.error.HTTPError) -> str:
    try:
        detail = _message(json.loads(exc.read() or b"{}"))
    except (ValueError, OSError):
        detail = ""
    known = {
        401: "Ключ ИИ не подошёл. Проверьте его в настройках", 403: "Сервис ИИ отказал в доступе. Возможно, он не работает в вашей стране",
        402: "На счёте сервиса ИИ закончились деньги", 404: "Такой модели нет. Выберите другую в настройках ИИ",
        429: "Лимит запросов к ИИ исчерпан. Подождите или смените модель",
    }
    text = known.get(exc.code, "Сервис ИИ временно недоступен" if exc.code >= 500 else f"ИИ отклонил запрос ({exc.code})")
    return f"{text}. {detail}" if detail and exc.code not in (401,) else text


def speakable(text: str) -> str:
    """Убирает разметку, которую синтезатор прочитал бы как «звёздочка звёздочка»."""
    text = re.sub(r"```.*?(```|$)", " Код показан на экране. ", text, flags=re.S)
    text = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"https?://\S+", " ссылка ", text)
    text = re.sub(r"[*_`#>|~]+", "", text)
    for sign, word in (("₽", " рублей"), ("$", " долларов"), ("€", " евро"), ("%", " процентов"), ("°C", " градусов"), ("°", " градусов")):
        text = text.replace(sign, word)
    return re.sub(r"\s+", " ", text).strip()
