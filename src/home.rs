//! Умный дом через Home Assistant: свет, розетки, шторы, климат, сцены и датчики по названию.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::config::Settings;
use crate::net::{Problem, Request};
use crate::nlu::name_score;
use crate::outputs::closest;
use crate::sys::{Fail, Res, demo, demo_note, fail, thread};

/// Чем можно управлять и о чём спросить; остальное — внутренние сущности самого Home Assistant.
const KINDS: &[&str] =
    &["light", "switch", "fan", "cover", "climate", "scene", "script", "media_player", "vacuum", "humidifier", "input_boolean", "lock", "sensor", "binary_sensor"];

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub title: String,
    state: String,
    unit: String,
    /// Яркость, положение, громкость в процентах или заданная температура.
    level: Option<i64>,
}

impl Device {
    fn kind(&self) -> &str {
        self.id.split('.').next().unwrap_or_default()
    }

    fn read(raw: &Json) -> Option<Device> {
        let id = raw["entity_id"].as_str()?.to_string();
        let title = raw["attributes"]["friendly_name"].as_str()?.trim().to_string();
        let about = &raw["attributes"];
        let level = match id.split('.').next().unwrap_or_default() {
            // У выключенной лампы яркости нет, но задать её можно
            "light" if about["supported_color_modes"].as_array().is_some_and(|m| m.iter().any(|m| m != "onoff")) => Some(about["brightness"].as_f64().unwrap_or(0.0) / 2.55),
            "cover" => about["current_position"].as_f64(),
            "fan" => about["percentage"].as_f64(),
            "humidifier" => about["humidity"].as_f64(),
            "climate" => about["temperature"].as_f64(),
            "media_player" => about["volume_level"].as_f64().map(|v| v * 100.0),
            _ => None,
        };
        let it = Device {
            state: raw["state"].as_str().unwrap_or_default().into(),
            unit: about["unit_of_measurement"].as_str().unwrap_or_default().into(),
            level: level.map(|v| v.round() as i64),
            id,
            title,
        };
        (KINDS.contains(&it.kind()) && !it.title.is_empty()).then_some(it)
    }

    /// Включено ли; `None` — у устройства нет такого состояния или с ним нет связи.
    fn on(&self) -> Option<bool> {
        match (self.kind(), self.state.as_str()) {
            ("sensor" | "binary_sensor" | "scene" | "script", _) | (_, "unavailable" | "unknown" | "") => None,
            (_, "off" | "closed" | "closing" | "locked" | "docked" | "returning" | "standby") => Some(false),
            _ => Some(true),
        }
    }

    fn shown(&self) -> String {
        let word = match self.state.as_str() {
            "on" if self.kind() == "binary_sensor" => "сработал",
            "off" if self.kind() == "binary_sensor" => "спокоен",
            "on" => "включено",
            "off" => "выключено",
            "open" | "opening" => "открыто",
            "closed" | "closing" => "закрыто",
            "locked" => "заперто",
            "unlocked" => "отперто",
            "unavailable" | "unknown" => "нет связи",
            "heat" => "греет",
            "cool" => "охлаждает",
            "auto" | "heat_cool" => "автоматически",
            "playing" => "играет",
            "paused" => "на паузе",
            "idle" | "standby" => "ждёт",
            "cleaning" => "убирает",
            "docked" => "на базе",
            "returning" => "едет на базу",
            _ if matches!(self.kind(), "scene" | "script") => "", // там время последнего запуска
            other => return format!("{} {}", other.replace('.', ","), self.unit).trim().into(),
        };
        word.into()
    }
}

#[derive(Default)]
pub struct Home {
    settings: Option<Arc<Settings>>,
    devices: Mutex<(Option<Instant>, Vec<Device>)>,
}

impl Home {
    pub fn new(settings: Arc<Settings>) -> Home {
        Home { settings: Some(settings), devices: Mutex::default() }
    }

    fn setting(&self, key: &str) -> String {
        self.settings.as_ref().map(|s| s.text(&format!("home.{key}"))).unwrap_or_default()
    }

    pub fn ready(&self) -> bool {
        !self.setting("url").is_empty() && !self.setting("token").is_empty() || demo()
    }

    fn call(&self, path: &str, body: Option<Json>) -> Res<Json> {
        let base = self.setting("url");
        let base = base.trim().trim_end_matches('/');
        if base.is_empty() || self.setting("token").is_empty() {
            return fail("Умный дом не подключён. Впишите адрес Home Assistant и ключ в разделе «Подключения»");
        }
        let url = format!("{}{base}/api/{path}", if base.contains("://") { "" } else { "http://" });
        let request = body.map_or_else(|| Request::get(&url), |b| Request::post(&url, &b));
        let problem = |e: Problem| Fail(format!("Home Assistant не отвечает: {e}"));
        let mut reply = request.header("Authorization", &format!("Bearer {}", self.setting("token").trim())).idle(8).send().map_err(problem)?;
        match reply.status {
            200 | 201 => reply.json().map_err(problem),
            401 | 403 => fail("Home Assistant не принял ключ. Создайте новый: Профиль → Безопасность → Долгосрочные токены"),
            status => fail(format!("Home Assistant ответил ошибкой {status}")),
        }
    }

    pub fn refresh(&self) -> Res<Vec<Device>> {
        let found = if demo() {
            let shown = self.devices.lock().unwrap().1.clone();
            if shown.is_empty() { samples() } else { shown }
        } else {
            let mut found: Vec<Device> = self.call("states", None)?.as_array().into_iter().flatten().filter_map(Device::read).collect();
            found.sort_by(|a, b| a.title.cmp(&b.title));
            found
        };
        *self.devices.lock().unwrap() = (Some(Instant::now()), found.clone());
        Ok(found)
    }

    /// Названия для распознавания фраз. Список обновляется в стороне: разбор фразы не должен ждать сеть.
    pub fn names(self: &Arc<Self>) -> Vec<String> {
        if !self.ready() {
            return Vec::new();
        }
        let mut devices = self.devices.lock().unwrap();
        if devices.0.is_none_or(|at| at.elapsed() > Duration::from_secs(600)) {
            devices.0 = Some(Instant::now());
            let it = self.clone();
            thread("home", move || {
                if let Err(e) = it.refresh() {
                    log!("умный дом: {}", e.0);
                }
            });
        }
        devices.1.iter().map(|d| d.title.clone()).collect()
    }

    /// После смены адреса или ключа.
    pub fn reset(&self) {
        *self.devices.lock().unwrap() = Default::default();
    }

    fn find(&self, name: &str) -> Res<Device> {
        let mut devices = self.devices.lock().unwrap().1.clone();
        if devices.is_empty() {
            devices = self.refresh()?;
        }
        let found = devices.iter().find(|d| d.id == name).or_else(|| closest(&devices, 0.65, |d| name_score(name, &d.title)));
        found.cloned().ok_or_else(|| Fail(format!("В умном доме нет устройства «{name}»")))
    }

    /// В показе устройств нет, но переключатели должны откликаться.
    fn pretend(&self, device: &Device, service: &str, data: &Json) {
        let mut devices = self.devices.lock().unwrap();
        let Some(it) = devices.1.iter_mut().find(|d| d.id == device.id) else { return };
        let number = ["brightness_pct", "position", "percentage", "temperature"].iter().find_map(|k| data[*k].as_i64());
        it.level = match service {
            "cover/open_cover" => Some(100),
            "cover/close_cover" => Some(0),
            _ => number.or(it.level),
        };
        it.state = match service.rsplit('/').next().unwrap_or_default() {
            "turn_on" => "on",
            "turn_off" => "off",
            "open_cover" => "open",
            "close_cover" => "closed",
            _ => return,
        }
        .into();
    }

    fn service(&self, device: &Device, service: &str, mut data: Json) -> Res<()> {
        if demo() {
            demo_note(format!("умный дом: {service} {} {data}", device.id));
            self.pretend(device, service, &data);
            return Ok(());
        }
        data["entity_id"] = device.id.as_str().into();
        self.call(&format!("services/{service}"), Some(data)).map(drop)
    }

    /// Включает или выключает и говорит, что сделано.
    pub fn turn(&self, name: &str, on: bool) -> Res<String> {
        let device = self.find(name)?;
        let service = match (device.kind(), on) {
            ("cover", true) => "cover/open_cover",
            ("cover", false) => "cover/close_cover",
            // Голосом дверь мог бы открыть кто угодно рядом с микрофоном
            ("lock", true) => return fail("Замки я только запираю. Отпереть можно в самом Home Assistant"),
            ("lock", false) => "lock/lock",
            ("vacuum", true) => "vacuum/start",
            ("vacuum", false) => "vacuum/return_to_base",
            ("sensor" | "binary_sensor", _) => return fail(format!("«{}» — датчик, его нельзя включить или выключить", device.title)),
            (_, true) => "homeassistant/turn_on",
            (_, false) => "homeassistant/turn_off",
        };
        self.service(&device, service, json!({}))?;
        let title = &device.title;
        Ok(match (device.kind(), on) {
            ("scene" | "script", _) => format!("Сцена «{title}»"),
            ("cover", true) => format!("{title}: открываю"),
            ("cover", false) => format!("{title}: закрываю"),
            ("lock", _) => format!("{title}: запираю"),
            ("vacuum", true) => format!("{title}: начинаю уборку"),
            ("vacuum", false) => format!("{title}: возвращаю на базу"),
            (_, true) => format!("{title}: включаю"),
            (_, false) => format!("{title}: выключаю"),
        })
    }

    /// Яркость, температура, положение шторы или громкость — смотря что это за устройство.
    pub fn set(&self, name: &str, value: i64) -> Res<String> {
        let device = self.find(name)?;
        let percent = value.clamp(0, 100);
        match device.kind() {
            "light" => self.service(&device, "light/turn_on", json!({"brightness_pct": percent})),
            "climate" => self.service(&device, "climate/set_temperature", json!({"temperature": value})),
            "cover" => self.service(&device, "cover/set_cover_position", json!({"position": percent})),
            "fan" => self.service(&device, "fan/set_percentage", json!({"percentage": percent})),
            "humidifier" => self.service(&device, "humidifier/set_humidity", json!({"humidity": percent})),
            "media_player" => self.service(&device, "media_player/volume_set", json!({"volume_level": percent as f64 / 100.0})),
            _ => fail(format!("У «{}» нечего настраивать числом", device.title)),
        }?;
        Ok(if device.kind() == "climate" { format!("{}: {value} °C", device.title) } else { format!("{}: {percent}%", device.title) })
    }

    pub fn state(&self, name: &str) -> Res<String> {
        let id = self.find(name)?.id;
        let fresh = self.refresh()?.into_iter().find(|d| d.id == id);
        fresh.map(|d| format!("{}: {}", d.title, d.shown())).ok_or_else(|| Fail("Устройство пропало из Home Assistant".into()))
    }

    pub fn public(&self) -> Res<Json> {
        Ok(self.refresh()?.iter().map(|d| json!({"id": d.id, "title": d.title, "kind": d.kind(), "state": d.shown(), "on": d.on(), "level": d.level})).collect())
    }
}

fn samples() -> Vec<Device> {
    [
        ("light.hall", "Свет в гостиной", "on", "", Some(80)),
        ("light.lamp", "Настольная лампа", "off", "", Some(35)),
        ("switch.kettle", "Чайник", "off", "", None),
        ("cover.curtain", "Шторы", "open", "", Some(100)),
        ("climate.bedroom", "Батарея в спальне", "heat", "", Some(22)),
        ("scene.movie", "Кино", "", "", None),
        ("scene.night", "Спокойной ночи", "", "", None),
        ("sensor.t", "Температура в спальне", "21.5", "°C", None),
        ("sensor.h", "Влажность в спальне", "41", "%", None),
        ("binary_sensor.door", "Входная дверь", "off", "", None),
    ]
    .map(|(id, title, state, unit, level)| Device { id: id.into(), title: title.into(), state: state.into(), unit: unit.into(), level })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn lamp_by_name() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for body in [r#"[{"entity_id":"light.a","state":"off","attributes":{"friendly_name":"Свет в спальне"}},{"entity_id":"zone.home","state":"0","attributes":{"friendly_name":"Дом"}}]"#, "[]"] {
                let (mut tcp, _) = listener.accept().unwrap();
                let mut data = [0; 4096];
                let n = tcp.read(&mut data).unwrap();
                asked.push(String::from_utf8_lossy(&data[..n]).into_owned());
                write!(tcp, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            }
            asked
        });
        let path = std::env::temp_dir().join(format!("jarvis-home-{}.json", std::process::id()));
        let settings = Settings::load(path.clone());
        let Json::Object(patch) = json!({"home": {"url": url, "token": "ключ"}}) else { unreachable!() };
        settings.update(patch).unwrap();
        let _ = std::fs::remove_file(path);
        let home = Home::new(Arc::new(settings));
        home.set("свет в спальне", 40).unwrap();
        let asked = server.join().unwrap();
        assert!(asked[0].starts_with("GET /api/states ") && asked[0].contains("Bearer"));
        assert!(asked[1].starts_with("POST /api/services/light/turn_on ") && asked[1].contains("\"brightness_pct\":40") && asked[1].contains("light.a"));
        assert_eq!(home.devices.lock().unwrap().1.len(), 1);
    }

    #[test]
    fn device_levels() {
        let read = |raw: Json| Device::read(&raw).unwrap();
        let lamp = read(json!({"entity_id": "light.a", "state": "on", "attributes": {"friendly_name": "Лампа", "brightness": 128, "supported_color_modes": ["brightness"]}}));
        assert_eq!((lamp.on(), lamp.level), (Some(true), Some(50)));
        let plain = read(json!({"entity_id": "light.b", "state": "off", "attributes": {"friendly_name": "Лампа", "supported_color_modes": ["onoff"]}}));
        assert_eq!((plain.on(), plain.level), (Some(false), None));
        let scene = read(json!({"entity_id": "scene.c", "state": "2026-12-23T10:00:00", "attributes": {"friendly_name": "Кино"}}));
        assert_eq!((scene.on(), scene.shown().as_str()), (None, ""));
        let lost = read(json!({"entity_id": "switch.d", "state": "unavailable", "attributes": {"friendly_name": "Розетка"}}));
        assert_eq!(lost.on(), None);
    }
}
