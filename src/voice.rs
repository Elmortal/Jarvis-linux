//! Микрофон, распознавание и голос. Всё считается на этом компьютере, звук никуда не отправляется.
//!
//! Три потока: микрофон → распознавание, и отдельно речь, чтобы одно не ждало другое.

use std::collections::{HashSet, VecDeque};
use std::f32::consts::PI;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::catalog::Kind;
use crate::config::new_secret;
use crate::desk::sound::play_command;
use crate::engine::Assistant;
use crate::models;
use crate::nlu::{is_wake, split_wake, tokenize};
use crate::speech::{self, BLOCK, Detector, RATE, Recognizer, Speaker};
use crate::sys::{Fail, Flag, Res, fail, has, install_hint, need, thread};

/// Тишина, после которой фраза идёт в распознавание. Короткая: законченная команда выполняется сразу.
const PAUSE: f32 = 0.3;
/// Через сколько после выключения микрофона убирать модель из памяти.
const UNLOAD: Duration = Duration::from_secs(20);
/// Сколько ещё ждать продолжения, если сказанное пока не похоже на команду.
const PATIENCE: Duration = Duration::from_millis(400);

// --- звук -------------------------------------------------------------------

/// parec есть и у PulseAudio, и у PipeWire; остальные — запасные.
fn capture_command(device: &str) -> Res<Vec<String>> {
    let with = |mut argv: Vec<String>, prefix: &str| {
        if !device.is_empty() {
            argv.push(format!("{prefix}{device}"));
        }
        argv
    };
    let words = |line: &str| line.split(' ').map(String::from).collect::<Vec<_>>();
    if has("parec") {
        return Ok(with(words(&format!("parec --raw --rate={RATE} --channels=1 --format=s16le --latency-msec=30 --client-name=Jarvis")), "--device="));
    }
    if has("pw-record") {
        let mut argv = with(words(&format!("pw-record --rate={RATE} --channels=1 --format=s16")), "--target=");
        argv.push("-".into());
        return Ok(argv);
    }
    if has("arecord") {
        return Ok(with(words(&format!("arecord -q -t raw -r {RATE} -c 1 -f S16_LE")), "--device="));
    }
    fail(format!("Нет программы для записи с микрофона. Поставьте её так: {}", install_hint("parec")))
}

pub fn wav(samples: &[f32], rate: u32, gain: f32) -> Vec<u8> {
    let size = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + size as usize);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1u16, 1].iter().flat_map(|n| n.to_le_bytes()));
    out.extend([rate, rate * 2].iter().flat_map(|n| n.to_le_bytes()));
    out.extend([2u16, 16].iter().flat_map(|n| n.to_le_bytes()));
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| (((s * gain).clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()));
    out
}

/// Мягкий сигнал: (частота, секунды), соседние ноты перекрываются.
fn tone(notes: &[(f32, f32)]) -> Vec<f32> {
    let rate = 24_000.0;
    let total: f32 = notes.iter().map(|n| n.1).sum();
    let mut out = vec![0.0; (rate * (total + 0.25)) as usize];
    let mut at = 0;
    for (freq, length) in notes {
        for i in 0..(rate * (length + 0.22)) as usize {
            let t = i as f32 / rate;
            let wave = (2.0 * PI * freq * t).sin() + 0.25 * (4.0 * PI * freq * t).sin();
            if let Some(sample) = out.get_mut(at + i) {
                *sample += wave * (-t * 11.0).exp() * (t * 400.0).min(1.0) * 0.22;
            }
        }
        at += (rate * length) as usize;
    }
    out
}

const CHIMES: &[(&str, &[(f32, f32)])] = &[
    ("wake", &[(659.0, 0.08), (988.0, 0.12)]),
    ("done", &[(784.0, 0.07), (1175.0, 0.09)]),
    ("error", &[(440.0, 0.10), (330.0, 0.14)]),
    ("alarm", &[(784.0, 0.16), (988.0, 0.16), (1175.0, 0.3)]),
];

fn mean_square(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32
}

/// Два хлопка подряд среди тишины.
///
/// Хлопок — короткий шумовой всплеск. От слогов речи его отличают спектр (много высоких частот)
/// и тишина вокруг: ищем рисунок «тихо — хлопок — тихо — хлопок — тихо».
struct Claps {
    now: f32,
    /// Когда начался текущий всплеск.
    loud: Option<f32>,
    sharp: bool,
    quiet_since: f32,
    claps: Vec<f32>,
}

impl Claps {
    const QUIET: f32 = 0.04;

    fn new() -> Claps {
        Claps { now: 0.0, loud: None, sharp: false, quiet_since: 0.0, claps: Vec::new() }
    }

    fn feed(&mut self, block: &[f32]) -> bool {
        let mut hit = false;
        for part in block.chunks(BLOCK / 4) {
            self.now += part.len() as f32 / RATE as f32; // по 8 мс
            let energy = mean_square(part);
            // У белого шума отношение 2, у гласных — около 0,1
            let steps: Vec<f32> = part.windows(2).map(|w| w[1] - w[0]).collect();
            let sharp = energy > 0.015 && mean_square(&steps) > 0.5 * energy;
            if energy.sqrt() > Self::QUIET {
                match self.loud {
                    None => {
                        if self.now - self.quiet_since < 0.12 {
                            self.claps.clear(); // звук идёт сплошь, это не хлопки
                        }
                        (self.loud, self.sharp) = (Some(self.now), sharp);
                    }
                    Some(since) if self.now - since < 0.02 => self.sharp |= sharp,
                    Some(_) => {}
                }
                continue;
            }
            if let Some(since) = self.loud.take() {
                if self.sharp && self.now - since < 0.12 {
                    if self.claps.last().is_some_and(|last| !(0.15..0.9).contains(&(since - last))) {
                        self.claps.clear();
                    }
                    self.claps.push(since);
                } else {
                    self.claps.clear();
                }
                self.quiet_since = self.now;
            } else if let Some(last) = self.claps.last()
                && self.now - last > if self.claps.len() == 1 { 0.9 } else { 0.45 }
            {
                hit |= self.claps.len() == 2;
                self.claps.clear();
            }
        }
        hit
    }
}

// --- всё вместе -------------------------------------------------------------

enum Said {
    Text(String),
    Chime(&'static str),
}

/// Законченный кусок речи с микрофона.
struct Piece {
    samples: Vec<f32>,
    /// Команду ждали и без имени.
    open: bool,
    /// В это время говорил сам ассистент.
    echo: bool,
}

struct State {
    name: &'static str,
    problem: String,
    heard: String,
}

pub struct Voice {
    a: Weak<Assistant>,
    state: Mutex<State>,
    stop: Flag,
    reload: AtomicBool,
    pub training: AtomicBool,
    /// До какого времени принимаем команду без имени.
    window: Mutex<Option<Instant>>,
    /// Ассистента позвали явно: на непонятное нужно ответить, а не промолчать, как после обычного разговора.
    asked: AtomicBool,
    speech: Mutex<VecDeque<Said>>,
    new_speech: Condvar,
    talking: AtomicBool,
    /// Человек говорит прямо сейчас.
    hearing: AtomicBool,
    said: Mutex<VecDeque<(Instant, String)>>,
    player: Mutex<Option<Child>>,
    capture: Mutex<Option<Child>>,
    speaker: Mutex<Option<Speaker>>,
    sounds: PathBuf,
}

impl Voice {
    pub fn new(a: &Arc<Assistant>) -> Res<Arc<Voice>> {
        let sounds = std::env::temp_dir().join(format!("jarvis-{}", new_secret().map_err(|e| Fail(e.to_string()))?));
        let fill = || -> std::io::Result<()> {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&sounds)?;
            CHIMES.iter().try_for_each(|(name, notes)| std::fs::write(sounds.join(format!("{name}.wav")), wav(&tone(notes), 24_000, 1.0)))
        };
        fill().map_err(|e| Fail(format!("Нет места для временных файлов: {e}")))?;
        Ok(Arc::new(Voice {
            a: Arc::downgrade(a),
            state: Mutex::new(State { name: "off", problem: String::new(), heard: String::new() }),
            stop: Flag::default(),
            reload: AtomicBool::default(),
            training: AtomicBool::default(),
            window: Mutex::default(),
            asked: AtomicBool::new(false),
            speech: Mutex::default(),
            new_speech: Condvar::new(),
            talking: AtomicBool::default(),
            hearing: AtomicBool::default(),
            said: Mutex::default(),
            player: Mutex::default(),
            capture: Mutex::default(),
            speaker: Mutex::default(),
            sounds,
        }))
    }

    fn a(&self) -> Arc<Assistant> {
        self.a.upgrade().expect("ассистент живёт дольше своего голоса")
    }

    // --- управление

    pub fn start(self: &Arc<Self>) {
        let (send, receive) = sync_channel(8);
        let (mic, stt, tts) = (self.clone(), self.clone(), self.clone());
        thread("mic", move || mic.listen_loop(&send));
        thread("stt", move || stt.recognize_loop(&receive));
        thread("tts", move || tts.speak_loop());
    }

    pub fn close(&self) {
        self.stop.set();
        self.silence();
        kill(&self.capture);
        let _ = std::fs::remove_dir_all(&self.sounds);
    }

    /// После смены настроек: перечитать модели и микрофон.
    pub fn reload(&self) {
        self.reload.store(true, Relaxed);
        kill(&self.capture);
    }

    fn text(&self, key: &str) -> String {
        self.a().settings.text(&format!("voice.{key}"))
    }

    fn flag(&self, key: &str) -> bool {
        self.a().settings.flag(&format!("voice.{key}"))
    }

    fn number(&self, key: &str) -> f64 {
        self.a().settings.number(&format!("voice.{key}"))
    }

    /// Кнопка «Говорить» и команда «jarvis listen»: слушаем одну фразу без имени.
    pub fn listen_once(&self) {
        self.silence();
        *self.window.lock().unwrap() = Some(Instant::now() + Duration::from_secs(9));
        self.asked.store(true, Relaxed);
        self.chime("wake");
        self.set("listening", "");
    }

    fn open(&self) -> bool {
        self.window.lock().unwrap().is_some_and(|until| until > Instant::now())
    }

    pub fn status(&self) -> Json {
        let ready = self.ready();
        let state = self.state.lock().unwrap();
        json!({
            "state": state.name, "problem": state.problem, "heard": state.heard, "stt_ready": ready,
            "tts_ready": speech::ready() && models::installed(&self.text("tts")),
        })
    }

    fn ready(&self) -> bool {
        speech::ready() && models::installed("silero-vad") && models::installed(&self.text("stt"))
    }

    fn set(&self, name: &'static str, problem: &str) {
        {
            let mut state = self.state.lock().unwrap();
            if state.name == name && state.problem == problem {
                return;
            }
            (state.name, state.problem) = (name, problem.into());
        }
        self.a().emit("voice", self.status());
    }

    // --- микрофон

    fn wanted(&self) -> bool {
        self.flag("enabled") && (!self.flag("push_to_talk") || self.open())
    }

    fn listen_loop(self: Arc<Self>, pieces: &SyncSender<Piece>) {
        let _a = self.a(); // пока поток жив, жив и ассистент
        while !self.stop.is_set() {
            if !self.wanted() {
                self.set(if self.flag("enabled") { "waiting" } else { "off" }, "");
                self.stop.wait(Duration::from_millis(150));
                continue;
            }
            let (result, pause) = if self.ready() {
                (self.capture_once(pieces), 5)
            } else {
                (fail("Не скачана модель распознавания. Скачайте её в настройках голоса"), 1)
            };
            if let Err(e) = result {
                self.set("error", &e.0);
                self.stop.wait(Duration::from_secs(pause));
            }
        }
    }

    fn capture_once(&self, pieces: &SyncSender<Piece>) -> Res<()> {
        let a = self.a();
        self.reload.store(false, Relaxed);
        let mut detector = Detector::new(self.number("sensitivity"), PAUSE)?;
        let mut claps = Claps::new();
        let argv = capture_command(&self.text("input_device"))?;
        let child = Command::new(&argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        let mut child = child.map_err(|e| Fail(format!("Микрофон не работает: {} не запускается: {e}", argv[0])))?;
        let (Some(mut out), Some(mut errors)) = (child.stdout.take(), child.stderr.take()) else { return fail("Микрофон не работает") };
        *self.capture.lock().unwrap() = Some(child);
        self.set(if self.open() { "listening" } else { "ready" }, "");

        let mut read = || -> std::io::Result<bool> {
            // pw-record пишет в поток формат AU: заголовок и обратный порядок байт
            let mut head = [0; 24];
            out.read_exact(&mut head)?;
            let big = head.starts_with(b".snd");
            if big {
                let size = u32::from_be_bytes([head[4], head[5], head[6], head[7]]).clamp(24, 4096);
                out.read_exact(&mut vec![0; size as usize - 24])?;
            }
            let mut raw = [0; BLOCK * 2];
            let mut got = false;
            let mut shown = Instant::now();
            while !self.stop.is_set() && !self.reload.load(Relaxed) && (self.wanted() || detector.speaking()) {
                if out.read_exact(&mut raw).is_err() {
                    break;
                }
                got = true;
                let sample = |b: &[u8; 2]| f32::from(if big { i16::from_be_bytes(*b) } else { i16::from_le_bytes(*b) }) / 32768.0;
                let block: Vec<f32> = raw.as_chunks().0.iter().map(sample).collect();
                detector.feed(&block);
                let speaking = detector.speaking();
                if speaking && !self.hearing.load(Relaxed) && self.open() {
                    // Пользователь уже говорит — не обрываем
                    let mut window = self.window.lock().unwrap();
                    *window = (*window).max(Some(Instant::now() + Duration::from_secs(6)));
                }
                self.hearing.store(speaking, Relaxed);
                if shown.elapsed() > Duration::from_millis(80) {
                    shown = Instant::now();
                    let level = (mean_square(&block).sqrt() * 7.0).min(1.0);
                    a.emit("level", json!({"level": (level * 1000.0).round() / 1000.0, "speech": speaking}));
                }
                while let Some(samples) = detector.take() {
                    let piece = Piece { samples, open: self.open(), echo: self.talking.load(Relaxed) || self.just_spoke() };
                    if let Err(TrySendError::Full(_)) = pieces.try_send(piece) {
                        log!("распознавание не успевает, фраза пропущена");
                    }
                }
                let clap = self.text("clap");
                if !clap.is_empty() && claps.feed(&block) && !self.talking.load(Relaxed) && !speaking {
                    a.submit(&clap, "voice");
                }
            }
            Ok(got)
        };
        let got = read().unwrap_or(false);
        self.hearing.store(false, Relaxed);
        kill(&self.capture);
        let mut detail = String::new();
        let _ = errors.read_to_string(&mut detail);
        if !got && !self.stop.is_set() && !self.reload.load(Relaxed) {
            let why = match detail.trim().lines().next_back() {
                None => ". Проверьте, что он подключён".into(),
                Some(line) if line.contains("Connection refused") || line.contains("Host is down") => ": не запущена звуковая служба (PipeWire или PulseAudio)".into(),
                Some(line) => format!(": {line}"),
            };
            return fail(format!("Микрофон не отдаёт звук{why}"));
        }
        Ok(())
    }

    // --- распознавание

    fn hotwords(&self) -> Vec<String> {
        let a = self.a();
        let plain = |w: &str| w.to_lowercase().replace('ё', "е");
        let mut names: Vec<String> = a.settings.list("assistant.wake_words").iter().filter(|w| w.chars().count() > 3).map(|w| plain(w)).collect();
        for item in a.catalog.items(&[Kind::App, Kind::Game]) {
            names.extend(item.names.iter().take(6).map(|n| plain(&n.text)));
        }
        names.truncate(400);
        names
    }

    fn recognizer<'r>(&self, slot: &'r mut Option<Recognizer>) -> Res<&'r mut Recognizer> {
        let model = self.text("stt");
        if slot.as_ref().is_none_or(|r| r.model != model) {
            *slot = None; // сначала освобождаем память
            *slot = Some(Recognizer::new(&model, &self.hotwords())?);
        }
        slot.as_mut().ok_or_else(|| Fail("Распознавание не загрузилось".into()))
    }

    fn recognize_loop(self: Arc<Self>, pieces: &Receiver<Piece>) {
        let _a = self.a();
        let mut slot = None;
        // Начало фразы, которое пока не похоже на команду: вдруг человек просто задумался
        let mut held: Option<(Piece, String, Instant)> = None;
        let mut off = Instant::now(); // с каких пор микрофон выключен
        while !self.stop.is_set() {
            let wait = held.as_ref().map_or(Duration::from_millis(500), |h| h.2.saturating_duration_since(Instant::now()));
            let mut piece = match pieces.recv_timeout(wait) {
                Ok(piece) => piece,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some((piece, text, _)) = held.take() {
                        if self.hearing.load(Relaxed) && !self.wanted_now(&text) {
                            held = Some((piece, text, Instant::now() + Duration::from_millis(100)));
                        } else {
                            self.on_text(&text, piece.open, piece.echo);
                        }
                    } else if slot.is_none() && self.flag("enabled") && self.ready() {
                        // Модель загружаем заранее, чтобы первая команда не ждала
                        if let Err(e) = self.recognizer(&mut slot) {
                            log!("модель распознавания: {}", e.0);
                            self.set("error", &e.0);
                            self.stop.wait(Duration::from_secs(5));
                        }
                    }
                    if self.flag("enabled") {
                        off = Instant::now();
                    } else if slot.is_some() && off.elapsed() > UNLOAD {
                        slot = None; // точная модель занимает 300 МБ
                        #[cfg(target_env = "gnu")]
                        // SAFETY: только возвращает системе свободную память
                        unsafe {
                            libc::malloc_trim(0);
                        }
                    }
                    continue;
                }
            };
            if let Some((before, ..)) = held.take() {
                piece.samples = [before.samples, vec![0.0; (RATE as f32 * PAUSE) as usize], piece.samples].concat();
                piece.open |= before.open;
                piece.echo |= before.echo;
            }
            let text = match self.recognizer(&mut slot) {
                Ok(recognizer) => recognizer.text(&piece.samples),
                Err(e) => {
                    self.set("error", &e.0);
                    continue;
                }
            };
            let long = piece.samples.len() > RATE * 25;
            if text.is_empty() {
            } else if long || self.training.load(Relaxed) || self.wanted_now(&text) || !self.for_us(&text, &piece) {
                self.on_text(&text, piece.open, piece.echo);
            } else {
                held = Some((piece, text, Instant::now() + PATIENCE));
            }
        }
    }

    fn for_us(&self, text: &str, piece: &Piece) -> bool {
        piece.open || self.a().addressed(text).0
    }

    /// Сказано достаточно: это уже законченная команда.
    fn wanted_now(&self, text: &str) -> bool {
        let a = self.a();
        let (woke, rest) = a.addressed(text);
        let phrase = crate::nlu::Phrase::parse(if woke { &rest } else { text });
        !phrase.tokens.is_empty() && !a.book().matcher.parse(&phrase).is_empty()
    }

    /// Решает, обращались ли к ассистенту.
    pub fn on_text(self: &Arc<Self>, text: &str, open: bool, echo: bool) {
        let a = self.a();
        self.state.lock().unwrap().heard = text.into();
        let training = self.training.load(Relaxed);
        a.emit("heard", json!({"text": text, "training": training}));
        // При обучении интерфейс собирает, как распознаётся имя у этого пользователя
        if training || echo && self.own_speech(text) {
            return;
        }
        // Пока ассистент говорит, ждём точного имени: похожее слово могло прозвучать из колонок
        let (woke, rest) = if echo { split_wake(text, &a.wake_words()) } else { a.addressed(text) };
        if woke {
            if self.talking.load(Relaxed) {
                self.silence(); // перебить можно, назвав по имени
            }
            if rest.is_empty() {
                *self.window.lock().unwrap() = Some(Instant::now() + Duration::from_secs(7));
                self.asked.store(true, Relaxed);
                self.chime("wake");
                self.set("listening", "");
                return;
            }
            self.command(rest, "voice");
        } else if open && !echo {
            self.command(text.into(), if self.asked.load(Relaxed) || self.flag("push_to_talk") { "voice" } else { "follow" });
        }
    }

    fn command(self: &Arc<Self>, text: String, source: &'static str) {
        let me = self.clone();
        *self.window.lock().unwrap() = None;
        thread("command", move || {
            let a = me.a();
            a.handle(&text, source);
            while me.talking.load(Relaxed) || !me.speech.lock().unwrap().is_empty() {
                if me.stop.wait(Duration::from_millis(50)) {
                    return; // окно для продолжения — после ответа
                }
            }
            let seconds = a.settings.number("assistant.follow_up_seconds");
            if seconds > 0.0 && !me.flag("push_to_talk") {
                let span = Duration::from_secs_f64(seconds.min(60.0));
                *me.window.lock().unwrap() = Some(Instant::now() + span);
                me.asked.store(false, Relaxed);
                me.set("listening", "");
                me.stop.wait(span);
                if !me.open() && me.state.lock().unwrap().name == "listening" {
                    me.set("ready", "");
                }
            }
        });
    }

    fn just_spoke(&self) -> bool {
        self.said.lock().unwrap().back().is_some_and(|s| s.0.elapsed() < Duration::from_millis(1200))
    }

    /// Микрофон услышал колонки: слова фразы — это то, что мы сами только что сказали.
    fn own_speech(&self, text: &str) -> bool {
        let words = |text: &str| tokenize(text).into_iter().map(|t| t.word).collect::<HashSet<_>>();
        let heard = words(text);
        let spoken: HashSet<String> = self.said.lock().unwrap().iter().flat_map(|(_, s)| words(s)).collect();
        let names = self.a().wake_words();
        if heard.difference(&spoken).any(|w| is_wake(w, &names)) {
            return false;
        }
        !heard.is_empty() && heard.intersection(&spoken).count() * 2 >= heard.len()
    }

    // --- речь

    fn queue(&self, items: impl IntoIterator<Item = Said>) {
        self.speech.lock().unwrap().extend(items);
        self.new_speech.notify_one();
    }

    pub fn say(&self, text: &str) {
        self.queue([Said::Text(text.into())]);
    }

    pub fn chime(&self, name: &'static str) {
        if self.flag("chime") {
            self.queue([Said::Chime(name)]);
        }
    }

    pub fn ring(&self, text: &str, times: usize) {
        self.queue((0..times).flat_map(|_| [Said::Chime("alarm"), Said::Text(text.into())]));
    }

    pub fn silence(&self) {
        self.speech.lock().unwrap().clear();
        if let Some(player) = self.player.lock().unwrap().as_mut() {
            let _ = player.kill();
        }
    }

    /// Готовый звук: проба голоса в настройках и речь.
    pub fn render(&self, text: &str) -> Res<(Vec<f32>, u32)> {
        let model = self.text("tts");
        let mut slot = self.speaker.lock().unwrap();
        if slot.as_ref().is_none_or(|s| s.model != model) {
            if !models::installed(&model) {
                return fail("Не скачан голос. Выберите его в настройках голоса");
            }
            *slot = None;
            *slot = Some(Speaker::new(&model)?);
        }
        let speaker = slot.as_mut().ok_or_else(|| Fail("Голос не загрузился".into()))?;
        speaker.render(text, self.number("speed").clamp(0.3, 3.0) as f32)
    }

    fn speak_loop(self: Arc<Self>) {
        let a = self.a();
        while !self.stop.is_set() {
            let next = {
                let queue = self.speech.lock().unwrap();
                let mut queue = self.new_speech.wait_timeout_while(queue, Duration::from_millis(500), |q| q.is_empty()).unwrap().0;
                let next = queue.pop_front();
                if matches!(next, Some(Said::Text(_))) {
                    self.talking.store(true, Relaxed);
                }
                next
            };
            match next {
                None => {}
                Some(Said::Chime(name)) => {
                    if let Err(e) = self.play(&self.sounds.join(format!("{name}.wav"))) {
                        log!("сигнал: {}", e.0);
                    }
                }
                Some(Said::Text(text)) => {
                    a.emit("speaking", json!({"on": true}));
                    if let Err(e) = self.speak(&text) {
                        log!("не произнесено: {}", e.0);
                        let mut status = self.status();
                        status["problem"] = e.0.into();
                        a.emit("voice", status);
                    }
                    let more = !self.speech.lock().unwrap().is_empty();
                    self.talking.store(more, Relaxed);
                    a.emit("speaking", json!({"on": more}));
                }
            }
        }
    }

    fn speak(&self, text: &str) -> Res<()> {
        self.remember(text);
        let (samples, rate) = self.render(text)?;
        let path = self.sounds.join("speech.wav");
        std::fs::write(&path, wav(&samples, rate, self.number("volume") as f32)).map_err(|e| Fail(format!("Нет места для временных файлов: {e}")))?;
        let result = self.play(&path);
        self.remember(text);
        result
    }

    fn remember(&self, text: &str) {
        let mut said = self.said.lock().unwrap();
        said.push_back((Instant::now(), text.into()));
        while said.len() > 6 {
            said.pop_front();
        }
    }

    fn play(&self, path: &Path) -> Res<()> {
        let path = path.to_string_lossy();
        let Some(argv) = play_command(&path) else {
            need(&["paplay"], "Вывод звука")?;
            return fail("Нечем воспроизвести звук");
        };
        let child = Command::new(argv[0]).args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        *self.player.lock().unwrap() = Some(child.map_err(|e| Fail(format!("{} не запускается: {e}", argv[0])))?);
        // Ждём короткими шагами, чтобы «стоп» мог завершить программу в любой момент
        while self.player.lock().unwrap().as_mut().is_some_and(|p| matches!(p.try_wait(), Ok(None))) {
            std::thread::sleep(Duration::from_millis(15));
        }
        *self.player.lock().unwrap() = None;
        Ok(())
    }
}

fn kill(slot: &Mutex<Option<Child>>) {
    if let Some(mut child) = slot.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(parts: &[(f32, bool)]) -> bool {
        // Ступенька +1/−1 на каждом отсчёте — самый «острый» звук; синус 150 Гц похож на гласный
        let mut claps = Claps::new();
        let mut sound: Vec<f32> = Vec::new();
        for (seconds, clap) in parts {
            let n = (seconds * RATE as f32) as usize;
            sound.extend((0..n).map(|i| if *clap { if i % 2 == 0 { 0.5 } else { -0.5 } } else { 0.0 }));
        }
        sound.resize(sound.len() + RATE, 0.0);
        sound.chunks(BLOCK).filter(|b| claps.feed(b)).count() == 1
    }

    #[test]
    fn two_claps() {
        assert!(heard(&[(0.5, false), (0.03, true), (0.35, false), (0.03, true)]));
        assert!(!heard(&[(0.5, false), (0.03, true)]));
        assert!(!heard(&[(0.5, false), (0.03, true), (0.35, false), (0.03, true), (0.35, false), (0.03, true)]));
        assert!(!heard(&[(0.5, false), (0.4, true), (0.35, false), (0.4, true)]));
    }

    #[test]
    fn wav_header() {
        let file = wav(&[0.0, 1.0, -2.0], 24_000, 1.0);
        assert_eq!(file.len(), 50);
        assert_eq!((&file[..4], &file[44..]), (&b"RIFF"[..], &[0, 0, 255, 127, 1, 128][..]));
    }
}
