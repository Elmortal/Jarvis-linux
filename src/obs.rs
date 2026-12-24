//! Управление OBS Studio через встроенный в неё WebSocket-сервер (протокол v5).

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::config::Settings;
use crate::nlu::name_score;
use crate::sys::{Fail, Res, demo, demo_note, fail};
use crate::ws::Client;

fn answer(password: &str, salt: &str, challenge: &str) -> String {
    let secret = BASE64.encode(Sha256::digest(format!("{password}{salt}")));
    BASE64.encode(Sha256::digest(format!("{secret}{challenge}")))
}

struct Obs(Client);

fn silent<E>(_: E) -> Fail {
    Fail("OBS не отвечает. Запустите её и включите: Сервис → Настройки сервера WebSocket".into())
}

impl Obs {
    fn receive(&mut self) -> Res<Option<Json>> {
        Ok(self.0.receive().map_err(silent)?.and_then(|text| serde_json::from_str(&text).ok()))
    }

    fn login(host: &str, port: u16, password: &str) -> Res<Obs> {
        let mut obs = Obs(Client::connect(host, port, "/").map_err(silent)?);
        let hello = obs.receive()?.ok_or_else(|| silent(()))?;
        let mut data = json!({"rpcVersion": 1, "eventSubscriptions": 0});
        let auth = &hello["d"]["authentication"];
        if let (Some(salt), Some(challenge)) = (auth["salt"].as_str(), auth["challenge"].as_str()) {
            data["authentication"] = answer(password, salt, challenge).into();
        }
        obs.0.send(&json!({"op": 1, "d": data}).to_string()).map_err(silent)?;
        match obs.receive() {
            Ok(Some(reply)) if reply["op"] == 2 => Ok(obs),
            _ => fail("OBS не приняла пароль. Проверьте его в разделе «Подключения»"),
        }
    }

    fn call(&mut self, kind: &str, data: Json) -> Res<Json> {
        let ask = json!({"op": 6, "d": {"requestType": kind, "requestId": kind, "requestData": data}});
        self.0.send(&ask.to_string()).map_err(silent)?;
        loop {
            let reply = self.receive()?.ok_or_else(|| silent(()))?;
            if reply["op"] != 7 || reply["d"]["requestId"] != kind {
                continue;
            }
            let status = &reply["d"]["requestStatus"];
            if status["result"] == true {
                return Ok(reply["d"]["responseData"].clone());
            }
            return fail(match status["code"].as_i64() {
                Some(500) => "OBS: уже запущено".into(),
                Some(501) => "OBS: ещё не запущено".into(),
                _ => format!("OBS: {}", status["comment"].as_str().unwrap_or("запрос отклонён")),
            });
        }
    }
}

/// Проверка из раздела «Подключения»: версия и сцены.
pub fn check(settings: &Settings) -> Res<Json> {
    if demo() {
        return Ok(json!({"version": "31.0.0", "scenes": ["Игра", "Камера", "Перерыв"]}));
    }
    let mut obs = Obs::login(&settings.text("obs.host"), settings.number("obs.port") as u16, &settings.text("obs.password"))?;
    let version = obs.call("GetVersion", json!({}))?["obsVersion"].clone();
    let list = obs.call("GetSceneList", json!({}))?;
    let scenes: Vec<&Json> = list["scenes"].as_array().into_iter().flatten().map(|s| &s["sceneName"]).collect();
    Ok(json!({"version": version, "scenes": scenes}))
}

pub fn command(settings: &Settings, name: &str, arg: &str) -> Res<Option<String>> {
    if demo() {
        demo_note(format!("OBS: {name} {arg}").trim().into());
        return Ok(None);
    }
    let port = settings.number("obs.port") as u16;
    let mut obs = Obs::login(&settings.text("obs.host"), port, &settings.text("obs.password"))?;
    let simple = match name {
        "stream_start" => "StartStream",
        "stream_stop" => "StopStream",
        "record_start" => "StartRecord",
        "record_stop" => "StopRecord",
        "record_pause" => "ToggleRecordPause",
        "replay_save" => "SaveReplayBuffer",
        _ => "",
    };
    if !simple.is_empty() {
        return obs.call(simple, json!({})).map(|_| None);
    }
    if name == "scene" {
        let list = obs.call("GetSceneList", json!({}))?;
        let scenes: Vec<&str> = list["scenes"].as_array().into_iter().flatten().filter_map(|s| s["sceneName"].as_str()).collect();
        let best = scenes.iter().max_by(|a, b| name_score(arg, a).total_cmp(&name_score(arg, b))).filter(|s| name_score(arg, s) >= 0.7);
        let Some(best) = best else {
            return fail(format!("В OBS нет сцены «{arg}». Есть: {}", scenes.iter().take(6).copied().collect::<Vec<_>>().join(", ")));
        };
        obs.call("SetCurrentProgramScene", json!({"sceneName": best}))?;
        return Ok(Some(format!("Сцена {best}")));
    }
    let special = obs.call("GetSpecialInputs", json!({}))?;
    let mics: Vec<&str> = ["mic1", "mic2", "mic3", "mic4"].iter().filter_map(|k| special[*k].as_str()).filter(|m| !m.is_empty()).collect();
    if mics.is_empty() {
        return fail("В OBS не настроен микрофон");
    }
    for mic in mics {
        obs.call("SetInputMute", json!({"inputName": mic, "inputMuted": name == "mute"}))?;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ws::{Reader, TEXT, accept, frame};
    use std::io::{Read, Write};

    #[test]
    fn password_and_scene() {
        // Пример из описания протокола OBS
        assert_eq!(answer("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="), "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4=");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut tcp, _) = listener.accept().unwrap();
            let mut data = [0; 2048];
            let n = tcp.read(&mut data).unwrap();
            let text = String::from_utf8_lossy(&data[..n]).into_owned();
            let key = text.lines().find_map(|l| l.strip_prefix("Sec-WebSocket-Key: ")).unwrap();
            write!(tcp, "HTTP/1.1 101 Switching Protocols\r\nSec-WebSocket-Accept: {}\r\n\r\n", accept(key)).unwrap();
            let mut reader = Reader::new(tcp.try_clone().unwrap(), Vec::new(), false);
            let mut say = |v: Json| tcp.write_all(&frame(TEXT, v.to_string().as_bytes(), false)).unwrap();
            let mut hear = || serde_json::from_str::<Json>(&reader.message().unwrap().unwrap()).unwrap();
            say(json!({"op": 0, "d": {"authentication": {"salt": "s", "challenge": "c"}}}));
            assert_eq!(hear()["d"]["authentication"], answer("pw", "s", "c"));
            say(json!({"op": 2, "d": {}}));
            assert_eq!(hear()["d"]["requestType"], "GetSceneList");
            say(json!({"op": 5, "d": {}}));
            say(json!({"op": 7, "d": {"requestId": "GetSceneList", "requestStatus": {"result": true}, "responseData": {"scenes": [{"sceneName": "Игра"}, {"sceneName": "Перерыв"}]}}}));
            let ask = hear();
            say(json!({"op": 7, "d": {"requestId": "SetCurrentProgramScene", "requestStatus": {"result": true}}}));
            ask["d"]["requestData"]["sceneName"].as_str().unwrap().to_string()
        });
        let path = std::env::temp_dir().join(format!("jarvis-obs-{}.json", std::process::id()));
        let settings = Settings::load(path.clone());
        let Json::Object(patch) = json!({"obs": {"port": port, "password": "pw"}}) else { unreachable!() };
        settings.update(patch).unwrap();
        let _ = std::fs::remove_file(path);
        assert_eq!(command(&settings, "scene", "перерыв").unwrap().as_deref(), Some("Сцена Перерыв"));
        assert_eq!(server.join().unwrap(), "Перерыв");
    }
}
