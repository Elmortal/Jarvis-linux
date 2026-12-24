//! Ответы ИИ. Все сервисы понимают один и тот же формат OpenAI, поэтому клиент один.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use regex::Regex;
use serde_json::{Value as Json, json};

use crate::config::Settings;
use crate::home::Home;
use crate::net::{Problem, Request, Response};
use crate::planner::now;
use crate::sys::{Fail, Res, demo, fail};

pub struct Provider {
    pub id: &'static str,
    pub title: &'static str,
    pub url: &'static str,
    /// Нужен ли ключ.
    pub key: bool,
    /// Где взять ключ.
    pub site: &'static str,
    /// С чего начинаются ключи этого сервиса: по вставленному ключу узнаём, чей он.
    pub prefix: &'static str,
    /// Модели, которые подойдут большинству, по порядку: берём первую, которая есть в списке сервиса.
    pub prefer: &'static [&'static str],
    pub note: &'static str,
    /// Где проверить ключ, если список моделей сервис отдаёт с любым ключом.
    check: &'static str,
    /// Где обменять ключ на временный токен. Пусто — сервис принимает сам ключ.
    login: &'static str,
}

const fn service(id: &'static str, title: &'static str, url: &'static str, site: &'static str) -> Provider {
    Provider { id, title, url, key: true, site, prefix: "", prefer: &[], note: "", check: "", login: "" }
}

pub const PROVIDERS: &[Provider] = &[
    Provider {
        key: false,
        note: "Работает на вашем компьютере: бесплатно, без интернета и ключа",
        ..service("ollama", "Ollama", "http://127.0.0.1:11434/v1", "https://ollama.com/download")
    },
    Provider {
        prefix: "AIza",
        prefer: &["gemini-flash-latest", "gemini-*-flash", "gemini-*"],
        note: "Есть бесплатный лимит",
        ..service("gemini", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta/openai", "https://aistudio.google.com/apikey")
    },
    Provider {
        prefix: "gsk_",
        prefer: &["llama-*-versatile", "openai/gpt-oss-*", "llama-*"],
        note: "Очень быстрые ответы, есть бесплатный лимит",
        ..service("groq", "Groq", "https://api.groq.com/openai/v1", "https://console.groq.com/keys")
    },
    Provider {
        prefix: "sk-or-",
        prefer: &["openrouter/auto", "openrouter/free"],
        check: "/key",
        note: "Сотни моделей с одним ключом, часть бесплатно",
        ..service("openrouter", "OpenRouter", "https://openrouter.ai/api/v1", "https://openrouter.ai/settings/keys")
    },
    Provider {
        prefer: &["GigaChat-2-Pro", "GigaChat-*-Pro", "GigaChat-Pro", "GigaChat-2", "GigaChat*"],
        note: "Модели Сбера, физлицам бесплатный лимит на год. Нужен Authorization Key: проект GigaChat API → Настройки API",
        login: "https://ngw.devices.sberbank.ru:9443/api/v2/oauth",
        ..service("gigachat", "GigaChat", "https://api.giga.chat/v1", "https://developers.sber.ru/studio/workspaces/my-space/get/gigachat-api")
    },
    Provider {
        prefix: "sk-xt-",
        prefer: &["qwen/qwen*-plus:free", "qwen/*:free", "*:free"],
        note: "Больше сотни моделей с одним ключом, часть бесплатно",
        check: "/usage",
        ..service("xkiro", "xKiro", "https://api.xkiro.com/v1", "https://xkiro.com/dashboard/api/keys")
    },
    Provider {
        prefer: &["mistral-small-latest", "mistral-*-latest"],
        note: "Есть бесплатный лимит",
        ..service("mistral", "Mistral", "https://api.mistral.ai/v1", "https://console.mistral.ai/api-keys")
    },
    Provider {
        prefix: "sk-proj-",
        prefer: &["gpt-*-mini", "gpt-*"],
        note: "Модели ChatGPT, оплата по расходу",
        ..service("openai", "OpenAI", "https://api.openai.com/v1", "https://platform.openai.com/api-keys")
    },
    Provider {
        prefix: "sk-ant-",
        prefer: &["claude-haiku-*", "claude-*-haiku-*", "claude-*"],
        note: "Модели Claude, оплата по расходу",
        ..service("anthropic", "Anthropic Claude", "https://api.anthropic.com/v1", "https://console.anthropic.com/settings/keys")
    },
    Provider {
        prefer: &["deepseek-chat", "deepseek-*"],
        note: "Недорого, оплата по расходу",
        ..service("deepseek", "DeepSeek", "https://api.deepseek.com/v1", "https://platform.deepseek.com/api_keys")
    },
    Provider {
        prefix: "xai-",
        prefer: &["grok-*-fast*", "grok-*"],
        note: "Модели Grok, оплата по расходу",
        ..service("xai", "xAI Grok", "https://api.x.ai/v1", "https://console.x.ai")
    },
    Provider { key: false, note: "LM Studio, llama.cpp, vLLM и любой другой сервер с форматом OpenAI", ..service("custom", "Свой сервер", "", "") },
];

pub fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// Чей это ключ, если это видно по нему самому.
pub fn guess(key: &str) -> Option<&'static Provider> {
    // У GigaChat это два UUID через двоеточие в base64
    static GIGACHAT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}:").unwrap());
    if BASE64.decode(key.trim()).is_ok_and(|raw| GIGACHAT.is_match(&String::from_utf8_lossy(&raw))) {
        return provider("gigachat");
    }
    let fits = PROVIDERS.iter().filter(|p| !p.prefix.is_empty() && key.trim().starts_with(p.prefix));
    fits.max_by_key(|p| p.prefix.len())
}

/// Роль: код, название, указание для ИИ.
pub const ROLES: &[(&str, &str, &str)] = &[
    ("short", "Коротко", "Отвечай одним-тремя предложениями."),
    ("teacher", "Учитель", "Объясняй просто и по шагам, приводи пример из жизни."),
    ("coder", "Программист", "Ты опытный разработчик под Linux. Давай точные команды и код, предупреждай об опасных."),
    ("friend", "Собеседник", "Общайся живо и по-дружески, с лёгким юмором."),
];

static COMMAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[\[(.+?)\]\]").unwrap());
/// Сколько прошлых реплик помнит разговор.
const HISTORY: usize = 12;

/// Временные токены по ключам. Живут полчаса, обновляем чуть раньше.
static TOKENS: LazyLock<Mutex<HashMap<String, (String, Instant)>>> = LazyLock::new(Mutex::default);
const TOKEN_LIFE: Duration = Duration::from_secs(25 * 60);

/// Подключение к сервису: чем и куда.
#[derive(Clone)]
pub struct Access {
    provider: &'static Provider,
    url: String,
    key: String,
    login: String,
}

impl Access {
    /// Проверяет, что ключ есть, если он нужен, и что адрес известен.
    pub fn new(id: &str, key: &str, custom: &str) -> Res<Access> {
        let Some(provider) = provider(id) else { return fail("Неизвестный сервис ИИ") };
        if provider.key && key.trim().is_empty() {
            return fail(format!("Для {} нужен ключ. Впишите его в разделе «Подключения»", provider.title));
        }
        // Свой адрес действует только для локальных серверов, чтобы ключ не ушёл не туда
        let custom = custom.trim().trim_end_matches('/');
        let url = if matches!(id, "custom" | "ollama") && !custom.is_empty() { custom } else { provider.url };
        if url.is_empty() {
            return fail("Укажите адрес сервера ИИ в разделе «Подключения»");
        }
        Ok(Access { provider, url: url.into(), key: key.trim().into(), login: provider.login.into() })
    }

    /// То, чем подписывать запросы: сам ключ или токен, полученный за него.
    fn pass(&self, fresh: bool, stop: &Arc<AtomicBool>) -> Res<String> {
        if self.login.is_empty() {
            return Ok(self.key.clone());
        }
        if !fresh && let Some((token, since)) = TOKENS.lock().unwrap().get(&self.key) && since.elapsed() < TOKEN_LIFE {
            return Ok(token.clone());
        }
        // Ключ выдан физлицу, компании с пакетом или компании с оплатой по расходу: по нему самому этого не видно
        for scope in ["PERS", "B2B", "CORP"] {
            let id = std::fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|e| Fail(format!("Не удалось создать номер запроса: {e}")))?;
            let mut request = Request::form(&self.login, &format!("scope=GIGACHAT_API_{scope}"))
                .header("Authorization", &format!("Basic {}", self.key))
                .header("RqUID", id.trim())
                .header("Accept", "application/json");
            request.stop = stop.clone();
            let mut reply = request.send().map_err(|e| self.explain(e))?;
            let answer = reply.json().ok();
            if let Some(token) = answer.as_ref().and_then(|a| a["access_token"].as_str()) {
                TOKENS.lock().unwrap().insert(self.key.clone(), (token.into(), Instant::now()));
                return Ok(token.into());
            }
            let detail = answer.as_ref().map(message).unwrap_or_default();
            match reply.status {
                400 | 401 if detail.contains("scope") => {}
                400 | 401 => break,
                status => return fail(refusal(status, &detail)),
            }
        }
        fail("Ключ не подошёл. Нужен Authorization Key из проекта GigaChat API, скопированный целиком")
    }

    fn send(&self, path: &str, body: Option<&Json>, idle: u64, stop: &Arc<AtomicBool>) -> Res<Response> {
        let mut reply = self.once(path, body, idle, stop, false)?;
        if reply.status == 401 && !self.login.is_empty() {
            reply = self.once(path, body, idle, stop, true)?; // токен могли отозвать раньше срока
        }
        if reply.ok() {
            return Ok(reply);
        }
        let detail = reply.json().map(|d| message(&d)).unwrap_or_default();
        Err(Fail(refusal(reply.status, &detail)))
    }

    fn once(&self, path: &str, body: Option<&Json>, idle: u64, stop: &Arc<AtomicBool>, fresh: bool) -> Res<Response> {
        let url = format!("{}{path}", self.url);
        let mut request = body.map_or_else(|| Request::get(&url), |b| Request::post(&url, b)).idle(idle);
        request.stop = stop.clone();
        if !self.key.is_empty() {
            request = request.header("Authorization", &format!("Bearer {}", self.pass(fresh, stop)?));
            if self.provider.id == "anthropic" {
                request = request.header("x-api-key", &self.key).header("anthropic-version", "2023-06-01");
            }
        }
        request.send().map_err(|e| self.explain(e))
    }

    fn explain(&self, problem: Problem) -> Fail {
        Fail(match problem {
            Problem::Refused if self.provider.id == "ollama" => "Ollama не запущена. Запустите её командой: ollama serve".into(),
            Problem::Timeout => "ИИ не ответил вовремя".into(),
            Problem::Stopped => String::new(),
            other => format!("Нет связи с ИИ: {other}"),
        })
    }

    pub fn models(&self) -> Res<Vec<String>> {
        static OTHER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)embed|whisper|tts|image|moderation|dall|rerank|transcri|realtime|audio|guard|ocr|imagen|veo|gigacheck").unwrap());
        if !self.provider.check.is_empty() {
            self.send(self.provider.check, None, 10, &Arc::default())?;
        }
        let data = self.send("/models", None, 10, &Arc::default())?.json().map_err(|e| self.explain(e))?;
        let names = data["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str());
        let mut names: Vec<String> =
            names.map(|n| n.trim_start_matches("models/").to_string()).filter(|n| !n.is_empty() && !OTHER.is_match(n)).collect();
        names.sort();
        names.dedup();
        Ok(names)
    }

    /// Модель, с которой стоит начать; у локальных серверов — первая попавшаяся.
    pub fn suggest(&self, names: &[String]) -> Option<String> {
        let fits = |pattern: &str, name: &str| {
            let parts: Vec<&str> = pattern.split('*').collect();
            let mut rest = name;
            parts.iter().enumerate().all(|(i, part)| match rest.find(part) {
                Some(at) if i > 0 || at == 0 => {
                    rest = &rest[at + part.len()..];
                    i + 1 < parts.len() || rest.is_empty() || pattern.ends_with('*')
                }
                _ => false,
            })
        };
        // При нескольких подходящих берём последнюю по алфавиту: у моделей это обычно самая новая
        let found = self.provider.prefer.iter().find_map(|p| names.iter().rev().find(|n| fits(p, n)));
        found.or(if self.provider.key { None } else { names.first() }).cloned()
    }
}

/// Рассуждения некоторых локальных моделей приходят в том же потоке, между <think> и </think>: вслух их читать не нужно.
#[derive(Default)]
struct Thoughts {
    inside: bool,
    /// Метка может прийти по частям, поэтому похожее на её начало придерживаем.
    held: String,
}

impl Thoughts {
    fn feed(&mut self, piece: &str, mut on_text: impl FnMut(&str)) {
        self.held += piece;
        loop {
            let tag = if self.inside { "</think>" } else { "<think>" };
            if let Some((before, after)) = self.held.split_once(tag) {
                if !self.inside && !before.is_empty() {
                    on_text(before);
                }
                self.inside = !self.inside;
                self.held = after.into();
                continue;
            }
            let keep = (1..tag.len()).rev().find(|n| self.held.ends_with(&tag[..*n])).unwrap_or(0);
            let ready = self.held.len() - keep;
            if !self.inside && ready > 0 {
                on_text(&self.held[..ready]);
            }
            self.held.drain(..ready);
            return;
        }
    }

    fn end(&mut self, mut on_text: impl FnMut(&str)) {
        if !self.inside && !self.held.is_empty() {
            on_text(&std::mem::take(&mut self.held));
        }
    }
}

pub struct Ai {
    settings: Arc<Settings>,
    home: Arc<Home>,
    history: Mutex<Vec<Json>>,
    /// Просьба прервать ответ, который сейчас идёт.
    stop: Mutex<Arc<AtomicBool>>,
}

impl Ai {
    pub fn new(settings: Arc<Settings>, home: Arc<Home>) -> Ai {
        Ai { settings, home, history: Mutex::default(), stop: Mutex::default() }
    }

    pub fn enabled(&self) -> bool {
        self.settings.flag("ai.enabled")
    }

    pub fn access(&self) -> Res<Access> {
        let id = self.settings.text("ai.provider");
        Access::new(&id, self.settings.get("ai.keys")[&id].as_str().unwrap_or_default(), &self.settings.text("ai.base_url"))
    }

    fn model(&self, access: &Access) -> Res<String> {
        let chosen = self.settings.text("ai.model");
        if !chosen.is_empty() {
            return Ok(chosen);
        }
        let names = access.models()?;
        if names.is_empty() && access.provider.id == "ollama" {
            return fail("В Ollama нет моделей. Скачайте любую с сайта ollama.com, например командой: ollama pull qwen3");
        }
        access.suggest(&names).ok_or_else(|| Fail("Выберите модель в разделе «Подключения»".into()))
    }

    // --- разговор

    /// В показе вместо ответов — заготовка, если не указан адрес своего сервера.
    fn canned(&self) -> bool {
        demo() && self.settings.text("ai.base_url").is_empty()
    }

    fn system(&self) -> String {
        let s = &self.settings;
        let role = s.text("ai.role");
        let own = s.get("ai.roles")[&role].as_str().unwrap_or_default().to_string();
        let role = if own.is_empty() { ROLES.iter().find(|r| r.0 == role).unwrap_or(&ROLES[0]).2 } else { &own };
        let mut text = format!(
            "Ты {}, голосовой ассистент на компьютере с Linux. Обращайся к пользователю «{}», но не в каждой фразе. {role} \
             Отвечай на языке собеседника. Ответ будет прочитан вслух: пиши без таблиц, эмодзи и разметки; код давай только если просят. \
             Сейчас {}. Если чего-то не знаешь, скажи прямо.",
            s.text("assistant.name"),
            s.text("assistant.address"),
            now().format("%d.%m.%Y %H:%M")
        );
        let city = s.text("general.city");
        if !city.is_empty() {
            text += &format!(" Город пользователя: {city}.");
        }
        let facts = s.list("ai.memory");
        if !facts.is_empty() {
            text += &format!(" Что ты помнишь о пользователе: {}.", facts.join("; "));
        }
        if s.flag("ai.allow_commands") {
            let devices = self.home.names();
            let home = if devices.is_empty() {
                String::new()
            } else {
                format!(" Умный дом: [[включи название]], [[выключи название]], [[название на 50]]. Устройства: {}.", devices.iter().take(60).cloned().collect::<Vec<_>>().join(", "))
            };
            text += &format!(
                " Если просят сделать что-то на компьютере, вставь в ответ команды в двойных квадратных скобках, по одной на действие. \
                     Умеешь: [[открой ютуб]], [[закрой файрфокс]], [[громкость 30]], [[пауза]], [[следующий трек]], [[включи на ютубе название]], \
                     [[найди в интернете запрос]], [[сверни все окна]], [[напечатай текст]], [[таймер на 10 минут]], \
                     [[напомни через 20 минут текст]], [[напомни завтра в 9 текст]], [[запиши текст заметки]], [[сделай скриншот]], [[яркость 50]], \
                     [[запомни обо мне факт]] — если пользователь сообщил о себе важное надолго, [[режим фокуса на 25 минут]].{home} \
                     Других команд не придумывай. Не вставляй скобки, если действия не просят."
            );
        }
        text
    }

    /// Ответ по частям. Рассуждения моделей не показываем.
    fn stream(&self, messages: Vec<Json>, max_tokens: u32, mut on_text: impl FnMut(&str)) -> Res<()> {
        let stop = Arc::new(AtomicBool::new(false));
        *self.stop.lock().unwrap() = stop.clone();
        let access = self.access()?;
        let mut body = json!({"model": self.model(&access)?, "messages": messages, "stream": true});
        // Новые модели OpenAI знают только max_completion_tokens, остальные — только max_tokens
        body[if access.provider.id == "openai" { "max_completion_tokens" } else { "max_tokens" }] = max_tokens.into();
        let mut reply = match access.send("/chat/completions", Some(&body), 90, &stop) {
            Err(e) if e.0.is_empty() => return Ok(()), // пользователь сказал «стоп»
            other => other?,
        };
        let mut buffer = Vec::new();
        let mut thoughts = Thoughts::default();
        loop {
            let chunk = match reply.chunk() {
                Ok(chunk) => chunk,
                Err(Problem::Stopped) => return Ok(()),
                Err(_) => return fail("Связь с ИИ прервалась"),
            };
            let finished = chunk.is_empty();
            buffer.extend(chunk);
            if finished {
                buffer.push(b'\n');
            }
            while let Some(end) = buffer.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buffer.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else { continue };
                if data == "[DONE]" {
                    thoughts.end(&mut on_text);
                    return Ok(());
                }
                let Ok(data) = serde_json::from_str::<Json>(data) else { continue };
                if !data["error"].is_null() {
                    return fail(format!("ИИ вернул ошибку: {}", message(&data)));
                }
                for choice in data["choices"].as_array().into_iter().flatten() {
                    thoughts.feed(choice["delta"]["content"].as_str().unwrap_or_default(), &mut on_text);
                }
            }
            if finished {
                thoughts.end(&mut on_text);
                return Ok(());
            }
        }
    }

    pub fn stop(&self) {
        self.stop.lock().unwrap().store(true, Ordering::Relaxed);
    }

    /// Один вопрос без истории разговора. `plain` — без роли ассистента.
    pub fn complete(&self, prompt: &str, max_tokens: u32, plain: bool) -> Res<String> {
        if !self.enabled() {
            return fail("Для этого нужен ИИ. Включите его в настройках");
        }
        if self.canned() {
            return Ok("Это показ: здесь был бы ответ ИИ".into());
        }
        let mut messages = vec![json!({"role": "user", "content": prompt})];
        if !plain {
            messages.insert(0, json!({"role": "system", "content": self.system()}));
        }
        let mut text = String::new();
        self.stream(messages, max_tokens, |piece| text += piece)?;
        let text = if plain { text.trim().to_string() } else { COMMAND.replace_all(&text, "").trim().to_string() };
        if text.is_empty() { fail("ИИ ничего не ответил") } else { Ok(text) }
    }

    /// Ответ с памятью разговора: текст без команд и команды для выполнения.
    pub fn chat(&self, text: &str, mut on_text: impl FnMut(&str)) -> Res<(String, Vec<String>)> {
        if self.canned() {
            let answer = "Это показ, поэтому ИИ отвечает заготовкой. С вашим ключом здесь будет настоящий ответ.";
            for word in answer.split_inclusive(' ') {
                on_text(word);
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
            return Ok((answer.into(), Vec::new()));
        }
        let mut messages = vec![json!({"role": "system", "content": self.system()})];
        messages.extend(self.history.lock().unwrap().iter().cloned());
        messages.push(json!({"role": "user", "content": text}));
        let (mut full, mut shown) = (String::new(), String::new());
        let result = self.stream(messages, 1200, |piece| {
            full += piece;
            // Незакрытую скобку придерживаем: это может быть начало команды
            let clean = COMMAND.replace_all(&full, "");
            let visible = match clean.find('[') {
                Some(cut) if clean.len() - cut <= 400 => &clean[..cut],
                _ => &clean,
            };
            if let Some(new) = visible.strip_prefix(shown.as_str()).filter(|n| !n.is_empty()) {
                on_text(new);
                shown = visible.to_string();
            }
        });
        // Связь оборвалась на середине: то, что уже сказано, лучше ошибки
        if full.trim().is_empty() {
            result?;
        }
        let clean = COMMAND.replace_all(&full, "").trim().to_string();
        if let Some(rest) = clean.strip_prefix(shown.trim()).filter(|r| !r.is_empty()) {
            on_text(rest);
        }
        if !full.trim().is_empty() {
            let mut history = self.history.lock().unwrap();
            history.push(json!({"role": "user", "content": text}));
            history.push(json!({"role": "assistant", "content": full.trim()}));
            let extra = history.len().saturating_sub(HISTORY);
            history.drain(..extra);
        }
        let commands = if self.settings.flag("ai.allow_commands") {
            COMMAND.captures_iter(&full).map(|c| c[1].trim().to_string()).take(6).collect()
        } else {
            Vec::new()
        };
        Ok((clean, commands))
    }

    pub fn forget(&self) {
        self.history.lock().unwrap().clear();
    }
}

fn message(data: &Json) -> String {
    let data = data.get(0).unwrap_or(data);
    let error = data.get("error").unwrap_or(data);
    let text = error.get("message").unwrap_or(error);
    text.as_str().map_or_else(|| text.to_string(), String::from).chars().take(300).collect()
}

fn refusal(status: u16, detail: &str) -> String {
    let text = match status {
        401 => return "Ключ не подошёл. Проверьте, что он скопирован целиком".into(),
        // Google отвечает на неверный ключ кодом 400
        400 if detail.contains("API key") => return "Ключ не подошёл. Проверьте, что он скопирован целиком".into(),
        402 => "На счёте сервиса ИИ закончились деньги".into(),
        403 if detail.contains("plan") || detail.contains("paid") => "Эта модель не входит в ваш тариф. Выберите другую в разделе «Подключения»".into(),
        403 => "Сервис ИИ отказал в доступе. Возможно, он не работает в вашей стране".into(),
        404 => "Такой модели нет. Выберите другую в разделе «Подключения»".into(),
        429 => "Лимит запросов к ИИ исчерпан. Подождите или смените модель".into(),
        500.. => "Сервис ИИ временно недоступен".into(),
        _ => format!("ИИ отклонил запрос ({status})"),
    };
    if detail.is_empty() || detail == "{}" { text } else { format!("{text}. {detail}") }
}

/// Убирает разметку, которую синтезатор прочитал бы как «звёздочка звёздочка».
pub fn speakable(text: &str) -> String {
    static RULES: LazyLock<[(Regex, &str); 5]> = LazyLock::new(|| {
        [
            (r"(?s)```.*?(```|$)", " Код показан на экране. "),
            (r"!?\[([^\]]*)\]\([^)]*\)", "$1"),
            (r"https?://\S+", " ссылка "),
            (r"[*_`#>|~]+", ""),
            (r"\s+", " "),
        ]
        .map(|(rule, to)| (Regex::new(rule).unwrap(), to))
    });
    let mut out = text.to_string();
    for (sign, word) in [("₽", " рублей"), ("$", " долларов"), ("€", " евро"), ("%", " процентов"), ("°C", " градусов"), ("°", " градусов")] {
        out = out.replace(sign, word);
    }
    for (rule, to) in RULES.iter() {
        out = rule.replace_all(&out, *to).into_owned();
    }
    out.trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn settings(patch: Json) -> Arc<Settings> {
        let path = std::env::temp_dir().join(format!("jarvis-ai-{}-{}.json", std::process::id(), crate::planner::new_id()));
        let it = Settings::load(path.clone());
        let Json::Object(patch) = patch else { panic!() };
        it.update(patch).unwrap();
        let _ = std::fs::remove_file(path);
        Arc::new(it)
    }

    /// Поддельный сервис: отвечает на список моделей и на вопрос, запоминает запросы.
    fn service(models: &'static str, stream: &'static str) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let mut asked = Vec::new();
            while asked.len() < 2 {
                let (mut tcp, _) = listener.accept().unwrap();
                let mut data = [0; 8192];
                let n = tcp.read(&mut data).unwrap();
                asked.push(String::from_utf8_lossy(&data[..n]).into_owned());
                let body = if asked.last().unwrap().starts_with("GET") { models } else { stream };
                write!(tcp, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
            asked
        });
        (url, handle)
    }

    #[test]
    fn answers_with_commands() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"<think>хм\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"да</think>Сейчас. \"}}]}\n\
                      data: {\"choices\":[{\"delta\":{\"content\":\"[[громкость\"}}]}\ndata: {\"choices\":[{\"delta\":{\"content\":\" 30]] Готово\"}}]}\ndata: [DONE]\n";
        let (url, asked) = service(r#"{"data":[{"id":"text-embed"},{"id":"qwen3"}]}"#, stream);
        let settings = settings(json!({"ai": {"enabled": true, "provider": "custom", "base_url": url, "keys": {"custom": "секрет1"}, "memory": ["любит чай"]}}));
        let ai = Ai::new(settings.clone(), Arc::new(Home::new(settings)));
        let mut said = String::new();
        let (text, commands) = ai.chat("сделай тише", |t| said += t).unwrap();
        assert_eq!((text.as_str(), commands), ("Сейчас.  Готово", vec!["громкость 30".to_string()]));
        assert_eq!(said.trim(), "Сейчас.  Готово");
        let asked = asked.join().unwrap();
        assert!(asked[1].contains("\"model\":\"qwen3\"") && asked[1].contains("любит чай") && asked[1].contains("Authorization: Bearer"));
        assert_eq!(ai.history.lock().unwrap().len(), 2);
    }

    #[test]
    fn keys_and_models_are_recognised() {
        let id = |key: &str| guess(key).map(|p| p.id);
        assert_eq!([id("sk-or-v1-1"), id("sk-ant-x"), id("sk-proj-1"), id("AIzaSy"), id("что-то")], [Some("openrouter"), Some("anthropic"), Some("openai"), Some("gemini"), None]);
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let pick = |id: &str, list: &[&str]| Access::new(id, "k", "http://x").unwrap().suggest(&names(list));
        assert_eq!(pick("gemini", &["gemini-2.5-flash", "gemini-2.5-pro", "gemini-3-flash"]).as_deref(), Some("gemini-3-flash"));
        assert_eq!(pick("openai", &["babbage", "gpt-5", "gpt-5-mini"]).as_deref(), Some("gpt-5-mini"));
        assert_eq!(pick("openai", &["babbage"]), None);
        assert_eq!(pick("ollama", &["qwen3"]).as_deref(), Some("qwen3"));
        let xkiro = ["cohere/command-r-08-2024", "openai/gpt-6-sol", "qwen/qwen3-coder-plus:free", "qwen/qwen3.6-plus:free", "qwen/qwen3.7-flash:free", "qwen/qwen3.7-plus:free", "qwen/qwen3.8-plus"];
        assert_eq!(pick("xkiro", &xkiro).as_deref(), Some("qwen/qwen3.7-plus:free"));
        assert_eq!(id(" sk-xt-abc "), Some("xkiro"));
        let gigachat = BASE64.encode("0b5dd3ab-98a4-4b0c-9f0c-0d5e2d7f1a11:7c1d2f7e-1111-4222-8333-944455556666");
        assert_eq!([id(&gigachat), id(&BASE64.encode("просто текст"))], [Some("gigachat"), None]);
        assert!(Access::new("groq", " ", "").is_err() && Access::new("custom", "", "").is_err());
        assert_eq!(Access::new("openai", "k", "http://evil").unwrap().url, "https://api.openai.com/v1");
    }

    /// Сервер, который отвечает по порядку заготовками «код, тело» и запоминает запросы.
    fn script(answers: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            let answer = |(status, body): (u16, &str)| {
                let (mut tcp, _) = listener.accept().unwrap();
                let mut data = [0; 8192];
                let n = tcp.read(&mut data).unwrap();
                write!(tcp, "HTTP/1.1 {status} x\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
                String::from_utf8_lossy(&data[..n]).into_owned()
            };
            answers.into_iter().map(answer).collect()
        });
        (url, handle)
    }

    fn to(id: &str, key: &str, url: &str) -> Access {
        let it = Access::new(id, key, "").unwrap();
        let login = if it.login.is_empty() { String::new() } else { format!("{url}/oauth") };
        Access { url: url.into(), login, ..it }
    }

    #[test]
    fn gigachat_key_is_exchanged_for_a_token() {
        let models = r#"{"data":[{"id":"Embeddings"},{"id":"GigaChat-2"},{"id":"GigaChat-2-Max"},{"id":"GigaChat-2-Pro"},{"id":"GigaCheckDetection"}]}"#;
        let (url, asked) = script(vec![
            (400, r#"{"code":7,"message":"scope from db not fully includes consumed scope"}"#),
            (200, r#"{"access_token":"первый","expires_at":1}"#),
            (401, r#"{"status":401,"message":"Token has expired"}"#),
            (400, r#"{"code":7,"message":"scope from db not fully includes consumed scope"}"#),
            (200, r#"{"access_token":"второй","expires_at":1}"#),
            (200, models),
            (200, "data: {\"choices\":[{\"delta\":{\"content\":\"Да\"}}]}\n\ndata: [DONE]\n\n"),
        ]);
        let access = to("gigachat", "ключ-компании", &url);
        let names = access.models().unwrap();
        assert_eq!(names, ["GigaChat-2", "GigaChat-2-Max", "GigaChat-2-Pro"]);
        assert_eq!(access.suggest(&names).as_deref(), Some("GigaChat-2-Pro"));
        access.send("/chat/completions", Some(&json!({"model": "GigaChat-2-Pro"})), 5, &Arc::default()).unwrap();
        let asked = asked.join().unwrap();
        assert!(asked[0].starts_with("POST /oauth") && asked[0].contains("Authorization: Basic ключ-компании") && asked[0].ends_with("scope=GIGACHAT_API_PERS"));
        assert!(asked[1].ends_with("scope=GIGACHAT_API_B2B"));
        let id = |text: &str| text.lines().find_map(|l| l.strip_prefix("RqUID: ").map(str::to_string)).unwrap();
        assert!(id(&asked[0]).len() == 36 && id(&asked[0]) != id(&asked[1]));
        assert!(asked[2].contains("Bearer первый") && asked[5].contains("Bearer второй"));
        assert!(asked[6].contains("Bearer второй"), "токен берётся из памяти");
        assert!(asked[2..].iter().filter(|a| !a.starts_with("POST /oauth")).all(|a| !a.contains("ключ-компании")));
    }

    #[test]
    fn wrong_keys_of_new_services_are_explained() {
        let (url, asked) = script(vec![(401, r#"{"code":6,"message":"credentials doesn't match db data"}"#)]);
        assert!(to("gigachat", "чужой", &url).models().unwrap_err().0.starts_with("Ключ не подошёл. Нужен Authorization Key"));
        asked.join().unwrap();
        // Список моделей xKiro отдаёт кому угодно, поэтому до него дело дойти не должно
        let (url, asked) = script(vec![(401, r#"{"error":{"message":"Invalid API key."}}"#)]);
        assert!(to("xkiro", "sk-xt-1", &url).models().unwrap_err().0.starts_with("Ключ не подошёл"));
        assert!(asked.join().unwrap()[0].starts_with("GET /usage"));
        let paid = refusal(403, "This is a premium model. The Free plan only allows free models");
        assert!(paid.contains("не входит в ваш тариф"), "{paid}");
    }

    #[test]
    fn speech_has_no_markup() {
        assert_eq!(speakable("**Привет**, [сайт](https://a.b) 5%\n```sh\nls\n```"), "Привет, сайт 5 процентов Код показан на экране.");
    }
}
