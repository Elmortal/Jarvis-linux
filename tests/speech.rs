//! Полный круг без микрофона: каждый голос произносит команды, каждая модель их распознаёт.
//!
//!     jarvis models install silero-vad vosk-small-ru gigaam-v3-ru piper-dmitri piper-ruslan piper-denis piper-irina
//!     cargo test --release --test speech -- --ignored --nocapture

use std::time::Instant;

use jarvis::engine::Assistant;
use jarvis::nlu::Phrase;
use jarvis::speech::{BLOCK, Detector, RATE, Recognizer, Speaker};
use jarvis::sys::set_demo;
use jarvis::{demo, models};

const PHRASES: &[(&str, &str)] = &[
    ("Джарвис, открой ютуб", "open"),
    ("Джарвис, который час?", "info.time"),
    ("Джарвис, сделай погромче", "volume.up"),
    ("Джарвис, громкость тридцать", "volume.set"),
    ("Джарвис, открой телеграм и дискорд", "open open"),
    ("Джарвис, следующий трек", "media.next"),
    ("Джарвис, сверни все окна", "window.show_desktop"),
    ("Джарвис, поставь таймер на десять минут", "timer"),
    ("Джарвис, напомни завтра в девять утра позвонить маме", "reminder.at"),
    ("Джарвис, какая сегодня погода?", "info.weather"),
    ("Джарвис, сделай скриншот", "screenshot"),
    ("Джарвис, выключи компьютер", "power.off"),
    ("Джарвис, включи на ютубе музыку для работы", "youtube.play"),
    ("Джарвис, сколько будет пятнадцать умножить на четыре?", "calc"),
    ("Джарвис, закрой окно", "window.close"),
];

fn memory() -> i64 {
    let pages = std::fs::read_to_string("/proc/self/statm").unwrap();
    pages.split(' ').nth(1).unwrap().parse::<i64>().unwrap() * 4096 / 1_000_000
}

fn at_rate(x: &[f32], from: u32) -> Vec<f32> {
    let step = f64::from(from) / RATE as f64;
    let sample = |i: usize| {
        let at = i as f64 * step;
        let (k, part) = (at as usize, at.fract() as f32);
        x[k] + (x.get(k + 1).unwrap_or(&x[k]) - x[k]) * part
    };
    (0..(x.len() as f64 / step) as usize).map(sample).collect()
}

/// То, что слышно из микрофона: тишина, фраза, тишина. Возвращает найденные куски речи.
fn heard(detector: &mut Detector, sound: &[f32]) -> Vec<f32> {
    let all = [&vec![0.0; RATE / 2], sound, &vec![0.0; RATE]].concat();
    let mut out = Vec::new();
    for block in all.as_chunks::<BLOCK>().0 {
        detector.feed(block);
        while let Some(piece) = detector.take() {
            out.extend(piece);
        }
    }
    out
}

#[test]
#[ignore = "нужны скачанные модели"]
fn voices_and_models() {
    set_demo(true);
    let folder = std::env::temp_dir().join(format!("jarvis-speech-{}", std::process::id()));
    let a = Assistant::new(folder.join("config"), folder.join("data"));
    demo::fill(&a);
    let installed = |kind: &'static str| models::MODELS.iter().filter(move |m| m.kind == kind && models::installed(m.id));
    let clips: Vec<_> = installed("tts")
        .map(|voice| {
            let mut speaker = Speaker::new(voice.id).unwrap();
            let sound = |p: &(&str, &str)| {
                let (x, rate) = speaker.render(p.0, 1.0).unwrap();
                at_rate(&x, rate)
            };
            (voice.id, PHRASES.iter().map(sound).collect::<Vec<_>>())
        })
        .collect();
    assert!(!clips.is_empty(), "нет ни одного голоса");
    let mut detector = Detector::new(0.5, 0.3).unwrap();
    let mut failed = Vec::new();
    for model in installed("stt").map(|m| m.id) {
        let before = memory();
        let hotwords = ["джарвис", "ютуб", "телеграм", "дискорд"].map(String::from);
        let mut recognizer = Recognizer::new(model, if model == "vosk-small-ru" { &hotwords } else { &[] }).unwrap();
        let mut total = 0;
        for (voice, sounds) in &clips {
            let (mut named, mut right, mut spent, mut length, mut misses) = (0, 0, 0.0, 0.0, Vec::new());
            for ((_, want), sound) in PHRASES.iter().zip(sounds) {
                let speech = heard(&mut detector, sound);
                let began = Instant::now();
                let text = recognizer.text(&speech);
                spent += began.elapsed().as_secs_f64();
                length += speech.len() as f64 / RATE as f64;
                let (woke, rest) = a.addressed(&text);
                let rest = if woke { rest } else { text.split_once(' ').map_or(text.clone(), |t| t.1.into()) };
                let got: Vec<String> = a.book().matcher.parse(&Phrase::parse(&rest)).iter().map(|m| m.command.id.clone()).collect();
                let fine = got.join(" ") == *want;
                named += i32::from(woke);
                right += i32::from(fine);
                if !woke || !fine {
                    misses.push(text);
                }
            }
            total += right;
            let n = PHRASES.len();
            let misses = if misses.is_empty() { String::new() } else { format!("; ошибки: {}", misses.join(" | ")) };
            println!("{model:14} {voice:13} имя {named}/{n}, команда {right}/{n}, {:.2} с на секунду речи{misses}", spent / length);
        }
        println!("{model:14} занимает памяти: {} МБ", memory() - before);
        // Быстрая модель на отдельных голосах сильно плавает, поэтому у неё смотрим на сумму
        let need = if model == "vosk-small-ru" { 0.65 } else { 0.9 };
        if f64::from(total) < need * (clips.len() * PHRASES.len()) as f64 {
            failed.push(format!("{model}: понято {total} команд"));
        }
    }
    a.close();
    let _ = std::fs::remove_dir_all(folder);
    assert!(failed.is_empty(), "{failed:?}");
}
