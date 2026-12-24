//! Громкость, микрофон, проигрыватели (MPRIS), выбор устройства, звуковые файлы.

use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use serde_json::Value as Json;

use crate::dbus::{self, Arg, Bus};
use crate::sys::{Fail, Res, demo, demo_note, fail, has, need, quiet, run, spawn};

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Out,
    Mic,
}

impl Side {
    fn node(self) -> &'static str {
        if self == Side::Out { "@DEFAULT_AUDIO_SINK@" } else { "@DEFAULT_AUDIO_SOURCE@" }
    }
    fn pulse(self) -> (&'static str, &'static str) {
        if self == Side::Out { ("sink", "@DEFAULT_SINK@") } else { ("source", "@DEFAULT_SOURCE@") }
    }
    fn alsa(self) -> &'static str {
        if self == Side::Out { "Master" } else { "Capture" }
    }
}

fn tool() -> Res<&'static str> {
    need(&["wpctl", "pactl", "amixer"], "Управление громкостью")
}

fn found(pattern: &str, text: &str) -> Option<String> {
    Some(RegexBuilder::new(pattern).multi_line(true).build().ok()?.captures(text)?.get(1)?.as_str().to_string())
}

/// Текущая громкость в процентах и выключен ли звук.
pub fn volume(side: Side) -> Res<(i64, bool)> {
    let percent = |text: Option<String>| text.and_then(|t| t.parse().ok()).unwrap_or(0);
    Ok(match tool()? {
        "wpctl" => {
            let out = run(&["wpctl", "get-volume", side.node()])?;
            let level: f64 = found(r"([\d.]+)", &out).and_then(|n| n.parse().ok()).unwrap_or(0.0);
            ((level * 100.0).round() as i64, out.contains("MUTED"))
        }
        "pactl" => {
            let (kind, node) = side.pulse();
            let out = run(&["pactl", &format!("get-{kind}-volume"), node])?;
            let muted = run(&["pactl", &format!("get-{kind}-mute"), node])?.to_lowercase();
            // Вывод pactl переводится, поэтому смотрим на оба варианта
            (percent(found(r"(\d+)%", &out)), found(r":\s*(yes|да)\b", &muted).is_some())
        }
        _ => {
            let out = run(&["amixer", "sget", side.alsa()])?;
            (percent(found(r"\[(\d+)%\]", &out)), out.contains("[off]"))
        }
    })
}

pub fn set_volume(value: i64, side: Side) -> Res<i64> {
    let value = value.clamp(0, 100);
    match tool()? {
        "wpctl" => run(&["wpctl", "set-volume", side.node(), &format!("{:.2}", value as f64 / 100.0)])?,
        "pactl" => {
            let (kind, node) = side.pulse();
            run(&["pactl", &format!("set-{kind}-volume"), node, &format!("{value}%")])?
        }
        _ => run(&["amixer", "-q", "sset", side.alsa(), &format!("{value}%")])?,
    };
    Ok(value)
}

pub fn change_volume(delta: i64) -> Res<i64> {
    set_volume(volume(Side::Out)?.0 + delta, Side::Out)
}

/// `state`: `Some(true)` — выключить звук, `Some(false)` — вернуть, `None` — переключить.
pub fn mute(state: Option<bool>, side: Side) -> Res<()> {
    let arg = match state {
        Some(true) => "1",
        Some(false) => "0",
        None => "toggle",
    };
    match tool()? {
        "wpctl" => run(&["wpctl", "set-mute", side.node(), arg])?,
        "pactl" => {
            let (kind, node) = side.pulse();
            run(&["pactl", &format!("set-{kind}-mute"), node, arg])?
        }
        _ => {
            let word = match (state, side) {
                (Some(true), Side::Out) => "mute",
                (Some(true), Side::Mic) => "nocap",
                (Some(false), Side::Out) => "unmute",
                (Some(false), Side::Mic) => "cap",
                (None, _) => "toggle",
            };
            run(&["amixer", "-q", "sset", side.alsa(), word])?
        }
    };
    Ok(())
}

// --- куда идёт звук ---------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Output {
    pub id: String,
    pub title: String,
    /// headphones, speakers, tv или пусто
    pub kind: &'static str,
    pub active: bool,
}

pub fn kind_title(kind: &str) -> &'static str {
    match kind {
        "headphones" => "Наушники",
        "speakers" => "Колонки",
        "tv" => "Телевизор или монитор",
        _ => "Звуковое устройство",
    }
}

pub fn kind_of(text: &str, bluetooth: bool) -> &'static str {
    static KINDS: LazyLock<[(Regex, &str); 3]> = LazyLock::new(|| {
        [
            (r"headphone|headset|earbud|earphone|hands-free|airpod|\bbuds|наушник|гарнитур", "headphones"),
            (r"hdmi|displayport|\btv\b", "tv"),
            (r"speaker|lineout|line out|колонк|динамик", "speakers"),
        ]
        .map(|(pattern, kind)| (Regex::new(pattern).unwrap(), kind))
    });
    let text = text.to_lowercase();
    KINDS.iter().find(|(re, _)| re.is_match(&text)).map_or(if bluetooth { "headphones" } else { "" }, |(_, kind)| kind)
}

/// Вывод pactl переводится, поэтому язык задаём сами.
fn pactl(args: &[&str]) -> Res<String> {
    run(&[&["env", "LC_ALL=C", "pactl"], args].concat())
}

struct Port {
    name: String,
    title: String,
    kind: String,
    off: bool,
}

#[derive(Default)]
struct Sink {
    name: String,
    title: String,
    port: String,
    props: Vec<(String, String)>,
    ports: Vec<Port>,
}

impl Sink {
    fn prop(&self, key: &str) -> &str {
        self.props.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v)
    }
}

fn json_sinks(text: &str) -> Option<Vec<Sink>> {
    let list: Vec<Json> = serde_json::from_str(text).ok()?;
    let word = |v: &Json| v.as_str().unwrap_or_default().to_string();
    let or = |a: String, b: &str| if a.is_empty() { b.to_string() } else { a };
    list.iter()
        .map(|s| {
            let name = s["name"].as_str()?;
            let ports = s["ports"].as_array().into_iter().flatten();
            Some(Sink {
                name: name.into(),
                title: or(word(&s["description"]), name),
                port: word(&s["active_port"]),
                props: s["properties"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), word(v))).collect(),
                ports: ports
                    .map(|p| Port {
                        name: word(&p["name"]),
                        title: or(word(&p["description"]), &word(&p["name"])),
                        kind: word(&p["type"]),
                        off: p["availability"] == "not available",
                    })
                    .collect(),
            })
        })
        .collect()
}

/// Обычный вывод `pactl list sinks`: старые версии не умеют JSON.
fn text_sinks(text: &str) -> Vec<Sink> {
    let mut out: Vec<Sink> = Vec::new();
    let mut part = "";
    for line in text.lines() {
        if line.starts_with("Sink #") {
            out.push(Sink::default());
            part = "";
            continue;
        }
        let Some(sink) = out.last_mut() else { continue };
        if let Some(line) = line.strip_prefix("\t\t") {
            if part == "Properties" {
                if let Some((key, value)) = line.split_once(" = ") {
                    sink.props.push((key.into(), value.trim_matches('"').into()));
                }
            } else if part == "Ports"
                && let Some((name, rest)) = line.split_once(": ")
                && let Some((title, about)) = rest.rsplit_once(" (")
            {
                sink.ports.push(Port { name: name.into(), title: title.into(), kind: title.into(), off: about.contains("not available") });
            }
        } else if let Some((key, value)) = line.trim_start().split_once(':') {
            let value = value.trim().to_string();
            match key {
                "Name" => sink.name = value,
                "Description" => sink.title = value,
                "Active Port" => sink.port = value,
                _ => part = if key == "Ports" { "Ports" } else if key == "Properties" { "Properties" } else { "" },
            }
        }
    }
    for sink in &mut out {
        if sink.title.is_empty() {
            sink.title = sink.name.clone();
        }
    }
    out
}

static DEMO_OUTPUT: Mutex<&str> = Mutex::new("speakers");

/// Куда можно направить звук и что выбрано сейчас.
pub fn outputs() -> Res<Vec<Output>> {
    if demo() {
        let now = *DEMO_OUTPUT.lock().unwrap();
        let known = [("speakers", "Встроенный звук", "speakers"), ("buds", "Sony WH-1000XM5", "headphones"), ("hdmi", "LG TV", "tv")];
        return Ok(known.map(|(id, title, kind)| Output { id: id.into(), title: title.into(), kind, active: id == now }).into());
    }
    if has("pactl") {
        let current = match pactl(&["get-default-sink"]) {
            Ok(name) => name.trim().to_string(),
            Err(_) => found(r"^Default Sink: (.*)$", &pactl(&["info"])?).unwrap_or_default(),
        };
        let sinks = match pactl(&["--format=json", "list", "sinks"]).ok().and_then(|text| json_sinks(&text)) {
            Some(sinks) => sinks,
            None => text_sinks(&pactl(&["list", "sinks"])?),
        };
        return Ok(sinks.iter().flat_map(|sink| of_sink(sink, &current)).collect());
    }
    if has("wpctl") {
        return Ok(wpctl_outputs(&run(&["wpctl", "status"])?));
    }
    need(&["pactl", "wpctl"], "Выбор устройства звука").map(|_| Vec::new())
}

fn of_sink(sink: &Sink, current: &str) -> Vec<Output> {
    let about = format!("{} {} {} {}", sink.name, sink.title, sink.prop("device.form_factor"), sink.prop("device.icon_name"));
    let bluetooth = sink.prop("device.api") == "bluez5" || sink.name.starts_with("bluez_");
    let here = sink.name == current;
    let ports: Vec<&Port> = sink.ports.iter().filter(|p| !p.off).collect();
    let words = |p: &Port| format!("{} {} {}", p.name, p.title, p.kind);
    if ports.len() < 2 {
        let kind = kind_of(&format!("{about} {}", ports.first().map(|p| words(p)).unwrap_or_default()), bluetooth);
        return vec![Output { id: sink.name.clone(), title: sink.title.clone(), kind, active: here }];
    }
    // Например, колонки и наушники в разных гнёздах одной карты
    ports
        .into_iter()
        .map(|p| Output {
            id: format!("{}|{}", sink.name, p.name),
            title: format!("{} ({})", p.title, sink.title),
            kind: match kind_of(&words(p), false) {
                "" => kind_of(&about, false),
                kind => kind,
            },
            active: here && p.name == sink.port,
        })
        .collect()
}

fn wpctl_outputs(text: &str) -> Vec<Output> {
    static ROW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\W*?(\*)?\s*(\d+)\. (.*?)(?:\s*\[vol:.*)?$").unwrap());
    let after = text.split_once("Sinks:\n").map_or("", |(_, rest)| rest);
    let rows = after.lines().map_while(|line| ROW.captures(line));
    rows.map(|m| Output { id: m[2].into(), title: m[3].trim().into(), kind: kind_of(&m[3], false), active: m.get(1).is_some() }).collect()
}

/// Делает устройство основным и переводит на него то, что уже играет.
pub fn set_output(item: &Output) -> Res<()> {
    if demo() {
        *DEMO_OUTPUT.lock().unwrap() = match item.id.as_str() {
            "buds" => "buds",
            "hdmi" => "hdmi",
            _ => "speakers",
        };
        demo_note(format!("звук в {}", item.title));
        return Ok(());
    }
    if !has("pactl") {
        return run(&["wpctl", "set-default", &item.id]).map(drop);
    }
    let (sink, port) = item.id.split_once('|').unwrap_or((&item.id, ""));
    pactl(&["set-default-sink", sink])?;
    if !port.is_empty() {
        pactl(&["set-sink-port", sink, port])?;
    }
    std::thread::sleep(Duration::from_millis(300)); // обычно программы переходят сами, вручную переводим только отставших
    let sinks = pactl(&["list", "short", "sinks"])?;
    let Some(index) = sinks.lines().find_map(|l| l.split_once('\t').filter(|(_, rest)| rest.split('\t').next() == Some(sink))) else {
        return Ok(());
    };
    for line in pactl(&["list", "short", "sink-inputs"])?.lines() {
        let mut parts = line.split('\t');
        if let (Some(stream), Some(place)) = (parts.next(), parts.next())
            && place != index.0
        {
            let _ = pactl(&["move-sink-input", stream, sink]); // поток мог закончиться или привязан к своему устройству
        }
    }
    Ok(())
}

pub struct Paired {
    pub path: String,
    pub title: String,
    pub kind: &'static str,
}

/// Сопряжённые, но не подключённые наушники и колонки Bluetooth.
pub fn bluetooth_audio() -> Vec<Paired> {
    if demo() {
        return Vec::new();
    }
    let place = ("org.bluez", "/", "org.freedesktop.DBus.ObjectManager");
    let Ok(body) = dbus::call_on(Bus::System, place, "GetManagedObjects", &[], dbus::WAIT) else { return Vec::new() };
    let objects = body.first().map(Arg::items).unwrap_or_default();
    let device = |entry: &Arg| {
        let Arg::Entry(pair) = entry else { return None };
        let about = pair.1.at("org.bluez.Device1")?;
        let word = |key: &str| about.at(key).map(|v| v.str().to_string()).unwrap_or_default();
        let on = |key: &str| about.at(key).is_some_and(Arg::is_true);
        if !on("Paired") || on("Connected") || !word("Icon").starts_with("audio-") {
            return None;
        }
        let title = [word("Alias"), word("Name"), "Bluetooth".into()].into_iter().find(|t| !t.is_empty())?;
        Some(Paired { path: pair.0.str().into(), kind: kind_of(&format!("{} {title}", word("Icon")), true), title })
    };
    objects.iter().filter_map(device).collect()
}

pub fn bluetooth_connect(path: &str) -> Res<()> {
    dbus::call_on(Bus::System, ("org.bluez", path, "org.bluez.Device1"), "Connect", &[], Duration::from_secs(20)).map(drop)
}

// --- проигрыватели ----------------------------------------------------------

const MPRIS: &str = "org.mpris.MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const PLAYER_PATH: &str = "/org/mpris/MediaPlayer2";

fn status(name: &str) -> Option<String> {
    dbus::get(Bus::Session, (name, PLAYER_PATH, PLAYER), "PlaybackStatus").ok()?.map(|v| v.str().to_string())
}

/// Играющий проигрыватель, а если все на паузе — первый попавшийся.
pub fn active_player() -> Option<String> {
    let found: Vec<String> =
        dbus::names().into_iter().filter(|n| n.starts_with(MPRIS) && n[MPRIS.len()..].starts_with('.') && !n.contains("playerctld")).collect();
    let playing = found.iter().find(|name| status(name).as_deref() == Some("Playing"));
    playing.or(found.first()).cloned()
}

fn player(method: &str, args: &[Arg]) -> Res<()> {
    let name = if demo() { MPRIS.to_string() } else { active_player().ok_or_else(|| Fail("Сейчас ничего не играет".into()))? };
    dbus::call((&name, PLAYER_PATH, PLAYER), method, args).map(drop)
}

/// Play, Pause, PlayPause, Next, Previous, Stop
pub fn media(method: &str) -> Res<()> {
    player(method, &[])
}

pub fn seek(seconds: i64) -> Res<()> {
    player("Seek", &[Arg::I64(seconds * 1_000_000)])
}

pub struct Playing {
    pub title: String,
    pub artist: String,
    pub status: String,
}

pub fn now_playing() -> Option<Playing> {
    let name = active_player()?;
    let meta = dbus::get(Bus::Session, (&name, PLAYER_PATH, PLAYER), "Metadata").ok()?;
    let value = |key: &str| meta.as_ref().and_then(|m| m.at(key)).cloned();
    let artist = value("xesam:artist").map(|a| match a.items() {
        [] => a.str().to_string(),
        many => many.iter().map(Arg::str).collect::<Vec<_>>().join(", "),
    });
    Some(Playing {
        title: value("xesam:title").map(|t| t.str().to_string()).unwrap_or_default(),
        artist: artist.unwrap_or_default(),
        status: status(&name).unwrap_or_default(),
    })
}

// --- звуковые файлы ---------------------------------------------------------

pub fn play_command(path: &str) -> Option<Vec<&str>> {
    let wav = path.to_lowercase().ends_with(".wav");
    // paplay и aplay не умеют mp3 и ogg одинаково хорошо, поэтому не-wav отдаём ffplay и mpv
    let simple: &[Vec<&str>] = &[vec!["paplay", path], vec!["pw-play", path], vec!["aplay", "-q", path]];
    let rich: &[Vec<&str>] =
        &[vec!["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", path], vec!["mpv", "--no-video", "--really-quiet", path]];
    simple.iter().filter(|_| wav).chain(rich).find(|argv| has(argv[0])).cloned()
}

pub fn play_file(path: &str) -> Res<()> {
    let argv = match play_command(path) {
        Some(argv) => argv,
        None if demo() => vec!["paplay", path],
        None => {
            need(&[if path.to_lowercase().ends_with(".wav") { "paplay" } else { "ffplay" }], "Воспроизведение звука")?;
            return fail("Нечем воспроизвести звук");
        }
    };
    spawn(&argv.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

/// Микрофоны: id и название.
pub fn microphones() -> Vec<(String, String)> {
    if !has("pactl") {
        return Vec::new();
    }
    let out = quiet(&["env", "LC_ALL=C", "pactl", "list", "sources"]);
    text_sinks(&out.replace("Source #", "Sink #")).into_iter().filter(|s| !s.name.ends_with(".monitor")).map(|s| (s.name, s.title)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "Sink #1\n\tState: RUNNING\n\tName: alsa_out\n\tDescription: Built-in Audio\n\tProperties:\n\t\tdevice.api = \"alsa\"\n\t\tdevice.form_factor = \"internal\"\n\tPorts:\n\t\tanalog-output-speaker: Speakers (type: Speaker, priority: 100, availability unknown)\n\t\tanalog-output-headphones: Headphones (type: Headphones, priority: 200, available)\n\tActive Port: analog-output-speaker\n\tFormats:\n\t\tpcm\nSink #2\n\tName: bluez_output.AA\n\tDescription: WH-1000XM5\n\tProperties:\n\t\tdevice.api = \"bluez5\"\n";

    #[test]
    fn old_pactl_output_is_understood() {
        let all: Vec<Output> = text_sinks(OLD).iter().flat_map(|s| of_sink(s, "alsa_out")).collect();
        let short: Vec<_> = all.iter().map(|o| (o.id.as_str(), o.kind, o.active)).collect();
        assert_eq!(
            short,
            [
                ("alsa_out|analog-output-speaker", "speakers", true),
                ("alsa_out|analog-output-headphones", "headphones", false),
                ("bluez_output.AA", "headphones", false),
            ]
        );
    }

    #[test]
    fn json_from_new_pactl_is_understood() {
        let text = r#"[{"name":"hdmi-stereo","description":"LG TV","ports":[{"name":"hdmi-0","description":"HDMI","type":"HDMI","availability":"available"},{"name":"x","description":"x","availability":"not available"}],"properties":{},"active_port":"hdmi-0"}]"#;
        let sinks = json_sinks(text).unwrap();
        let all = of_sink(&sinks[0], "hdmi-stereo");
        assert_eq!((all.len(), all[0].kind, all[0].active), (1, "tv", true));
    }

    #[test]
    fn wpctl_status_is_understood() {
        let text = "Audio\n ├─ Sinks:\n │  *   46. Built-in Speakers [vol: 0.40]\n │      51. WH-1000XM5 Headset [vol: 1.00]\n │  \n ├─ Sources:\n │  *   47. Mic\n";
        let all = wpctl_outputs(text);
        assert_eq!(all.iter().map(|o| (o.id.as_str(), o.kind, o.active)).collect::<Vec<_>>(), [("46", "speakers", true), ("51", "headphones", false)]);
    }
}
