//! Библиотека sherpa-onnx: распознавание, поиск речи в звуке и синтез. Подключается на ходу.
//!
//! Структуры ниже повторяют `c-api.h` версии 1.13.8 целиком: поля, которыми мы не пользуемся,
//! остаются нулями, но место занимать должны.

use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::LazyLock;

use crate::dl::Library;
use crate::functions;
use crate::models::{self, ENGINE_ID};
use crate::sys::{Fail, Res, env, fail};

pub const RATE: usize = 16_000;
/// 32 мс — размер окна Silero VAD.
pub const BLOCK: usize = 512;

type Str = *const c_char;
type Obj = *const c_void;

#[repr(C)]
struct OnlineModel {
    transducer: [Str; 3],
    paraformer: [Str; 2],
    zipformer2: Str,
    tokens: Str,
    threads: i32,
    provider: Str,
    debug: i32,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    tokens_buf: Str,
    tokens_buf_size: i32,
    nemo: Str,
    tone: Str,
}

#[repr(C)]
struct OnlineConfig {
    feature: [i32; 2],
    model: OnlineModel,
    decoding: Str,
    max_active: i32,
    endpoint: i32,
    rules: [f32; 3],
    hotwords_file: Str,
    hotwords_score: f32,
    fst_graph: Str,
    fst_active: i32,
    rule_fsts: Str,
    rule_fars: Str,
    blank_penalty: f32,
    hotwords_buf: Str,
    hotwords_buf_size: i32,
    homophones: [Str; 3],
}

#[repr(C)]
struct Whisper {
    paths: [Str; 4],
    numbers: [i32; 3],
}

#[repr(C)]
struct SenseVoice {
    paths: [Str; 2],
    itn: i32,
}

#[repr(C)]
struct Canary {
    paths: [Str; 4],
    punct: i32,
}

#[repr(C)]
struct FunAsr {
    paths: [Str; 6],
    max_tokens: i32,
    temperature: f32,
    top_p: f32,
    seed: i32,
    language: Str,
    itn: i32,
    hotwords: Str,
}

#[repr(C)]
struct Qwen {
    paths: [Str; 4],
    max_len: i32,
    max_tokens: i32,
    temperature: f32,
    top_p: f32,
    seed: i32,
    hotwords: Str,
}

#[repr(C)]
struct Cohere {
    paths: [Str; 3],
    numbers: [i32; 2],
}

#[repr(C)]
struct OfflineModel {
    transducer: [Str; 3],
    paraformer: Str,
    nemo_ctc: Str,
    whisper: Whisper,
    tdnn: Str,
    tokens: Str,
    threads: i32,
    debug: i32,
    provider: Str,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    telespeech: Str,
    sense_voice: SenseVoice,
    moonshine: [Str; 5],
    fire_red: [Str; 2],
    dolphin: Str,
    zipformer: Str,
    canary: Canary,
    wenet: Str,
    omnilingual: Str,
    medasr: Str,
    funasr: FunAsr,
    fire_red_ctc: Str,
    qwen: Qwen,
    cohere: Cohere,
}

#[repr(C)]
struct OfflineConfig {
    feature: [i32; 2],
    model: OfflineModel,
    lm: Str,
    lm_scale: f32,
    decoding: Str,
    max_active: i32,
    hotwords_file: Str,
    hotwords_score: f32,
    rule_fsts: Str,
    rule_fars: Str,
    blank_penalty: f32,
    homophones: [Str; 3],
}

#[repr(C)]
struct VadModel {
    model: Str,
    threshold: f32,
    min_silence: f32,
    min_speech: f32,
    window: i32,
    max_speech: f32,
}

#[repr(C)]
struct VadConfig {
    silero: VadModel,
    rate: i32,
    threads: i32,
    provider: Str,
    debug: i32,
    ten: VadModel,
}

#[repr(C)]
struct Vits {
    model: Str,
    lexicon: Str,
    tokens: Str,
    data_dir: Str,
    noise: [f32; 3],
    dict_dir: Str,
}

#[repr(C)]
struct Matcha {
    paths: [Str; 5],
    scales: [f32; 2],
    dict_dir: Str,
}

#[repr(C)]
struct Kokoro {
    paths: [Str; 4],
    length: f32,
    rest: [Str; 3],
}

#[repr(C)]
struct Kitten {
    paths: [Str; 4],
    length: f32,
}

#[repr(C)]
struct Zipvoice {
    paths: [Str; 6],
    numbers: [f32; 4],
}

#[repr(C)]
struct Pocket {
    paths: [Str; 7],
    cache: i32,
}

#[repr(C)]
struct TtsConfig {
    vits: Vits,
    threads: i32,
    debug: i32,
    provider: Str,
    matcha: Matcha,
    kokoro: Kokoro,
    kitten: Kitten,
    zipvoice: Zipvoice,
    pocket: Pocket,
    supertonic: [Str; 7],
    rule_fsts: Str,
    max_sentences: i32,
    rule_fars: Str,
    silence: f32,
}

#[repr(C)]
struct Segment {
    start: i32,
    samples: *const f32,
    n: i32,
}

#[repr(C)]
struct Audio {
    samples: *const f32,
    n: i32,
    rate: i32,
}

functions! {
    struct Api {
        SherpaOnnxCreateOnlineRecognizer: fn(*const OnlineConfig) -> Obj,
        SherpaOnnxDestroyOnlineRecognizer: fn(Obj),
        SherpaOnnxCreateOnlineStream: fn(Obj) -> Obj,
        SherpaOnnxDestroyOnlineStream: fn(Obj),
        SherpaOnnxOnlineStreamAcceptWaveform: fn(Obj, i32, *const f32, i32),
        SherpaOnnxOnlineStreamInputFinished: fn(Obj),
        SherpaOnnxIsOnlineStreamReady: fn(Obj, Obj) -> i32,
        SherpaOnnxDecodeOnlineStream: fn(Obj, Obj),
        SherpaOnnxGetOnlineStreamResult: fn(Obj, Obj) -> *const Str,
        SherpaOnnxDestroyOnlineRecognizerResult: fn(*const Str),
        SherpaOnnxCreateOfflineRecognizer: fn(*const OfflineConfig) -> Obj,
        SherpaOnnxDestroyOfflineRecognizer: fn(Obj),
        SherpaOnnxCreateOfflineStream: fn(Obj) -> Obj,
        SherpaOnnxDestroyOfflineStream: fn(Obj),
        SherpaOnnxAcceptWaveformOffline: fn(Obj, i32, *const f32, i32),
        SherpaOnnxDecodeOfflineStream: fn(Obj, Obj),
        SherpaOnnxGetOfflineStreamResult: fn(Obj) -> *const Str,
        SherpaOnnxDestroyOfflineRecognizerResult: fn(*const Str),
        SherpaOnnxCreateVoiceActivityDetector: fn(*const VadConfig, f32) -> Obj,
        SherpaOnnxDestroyVoiceActivityDetector: fn(Obj),
        SherpaOnnxVoiceActivityDetectorAcceptWaveform: fn(Obj, *const f32, i32),
        SherpaOnnxVoiceActivityDetectorEmpty: fn(Obj) -> i32,
        SherpaOnnxVoiceActivityDetectorDetected: fn(Obj) -> i32,
        SherpaOnnxVoiceActivityDetectorPop: fn(Obj),
        SherpaOnnxVoiceActivityDetectorFront: fn(Obj) -> *const Segment,
        SherpaOnnxDestroySpeechSegment: fn(*const Segment),
        SherpaOnnxCreateOfflineTts: fn(*const TtsConfig) -> Obj,
        SherpaOnnxDestroyOfflineTts: fn(Obj),
        SherpaOnnxOfflineTtsGenerate: fn(Obj, Str, i32, f32) -> *const Audio,
        SherpaOnnxDestroyOfflineTtsGeneratedAudio: fn(*const Audio),
        SherpaOnnxGetVersionStr: fn() -> Str,
    }
}

fn load() -> Result<Api, String> {
    let path = match env("JARVIS_ENGINE") {
        Some(dir) => format!("{dir}/libsherpa-onnx-c-api.so"),
        None => models::find(ENGINE_ID, "libsherpa-onnx-c-api", ".so").map_err(|e| e.0)?,
    };
    let lib = Library::open(&[&path])?;
    // SAFETY: сигнатуры взяты из c-api.h той же версии
    unsafe { Api::load(&lib) }
}

/// Движок загружается один раз. Не установлен — попробуем в следующий раз.
fn api() -> Res<&'static Api> {
    static API: LazyLock<Result<Api, String>> = LazyLock::new(load);
    if !ready() {
        return fail(if models::ENGINE.is_some() { "Не скачан движок речи. Скачайте его в настройках голоса" } else { "Для этого процессора движка речи нет" });
    }
    API.as_ref().map_err(|e| Fail(format!("Движок речи не загрузился: {e}")))
}

pub fn ready() -> bool {
    env("JARVIS_ENGINE").is_some() || models::installed(ENGINE_ID)
}

pub fn version() -> Res<String> {
    let api = api()?;
    // SAFETY: функция без аргументов возвращает постоянную строку
    Ok(unsafe { text((api.SherpaOnnxGetVersionStr)()) })
}

/// SAFETY: указатель пустой или на строку, законченную нулём.
unsafe fn text(from: Str) -> String {
    if from.is_null() { String::new() } else { unsafe { CStr::from_ptr(from).to_string_lossy().trim().to_string() } }
}

/// Держит строки живыми, пока библиотека читает настройки.
#[derive(Default)]
struct Strings(Vec<CString>);

impl Strings {
    fn add(&mut self, text: impl Into<Vec<u8>>) -> Str {
        self.0.push(CString::new(text).unwrap_or_default());
        self.0.last().map_or(std::ptr::null(), |s| s.as_ptr()) // CString хранит текст в куче, переезд Vec его не двигает
    }
}

/// SAFETY всех вызовов ниже: объект создан этой же библиотекой, живёт дольше вызова и освобождается один раз.
fn created(object: Obj, what: &str) -> Res<Obj> {
    if object.is_null() { fail(format!("{what}: файлы модели повреждены, скачайте её заново")) } else { Ok(object) }
}

// --- распознавание ----------------------------------------------------------

pub struct Recognizer {
    pub model: String,
    api: &'static Api,
    object: Obj,
    online: bool,
}

// SAFETY: sherpa-onnx разрешает пользоваться объектом из любого потока, но по очереди; `&mut self` это гарантирует
unsafe impl Send for Recognizer {}

impl Recognizer {
    pub fn new(model: &str, hotwords: &[String]) -> Res<Recognizer> {
        let api = api()?;
        let mut keep = Strings::default();
        let tokens = models::find(model, "tokens", ".txt")?;
        let online = model == "vosk-small-ru";
        if !online {
            // SAFETY: нули — допустимое «не задано» для всех полей
            let mut config: OfflineConfig = unsafe { std::mem::zeroed() };
            config.model.nemo_ctc = keep.add(models::find(model, "model", ".onnx")?);
            config.model.tokens = keep.add(tokens);
            config.model.threads = 2;
            let object = created(unsafe { (api.SherpaOnnxCreateOfflineRecognizer)(&config) }, "Распознавание")?;
            return Ok(Recognizer { model: model.into(), api, object, online });
        }
        // SAFETY: как выше
        let mut config: OnlineConfig = unsafe { std::mem::zeroed() };
        for (i, part) in ["encoder", "decoder", "joiner"].iter().enumerate() {
            config.model.transducer[i] = keep.add(models::find(model, part, ".onnx")?);
        }
        config.model.tokens = keep.add(tokens.clone());
        config.model.threads = 2;
        let fits = |w: &&String| (4..=40).contains(&w.chars().count()) && w.chars().all(|c| matches!(c, 'а'..='я' | ' '));
        let mut words: Vec<&str> = Vec::new();
        for word in hotwords.iter().filter(fits) {
            if !words.contains(&word.as_str()) {
                words.push(word);
            }
        }
        let vocab = std::env::temp_dir().join(format!("jarvis-{}.vocab", crate::config::new_secret().unwrap_or_default()));
        if !words.is_empty() {
            // Подсказки поднимают вероятность имени ассистента и названий программ
            let list = std::fs::read_to_string(&tokens).map_err(|e| Fail(format!("Модель не читается: {e}")))?;
            let lines = list.lines().filter_map(|line| line.rsplit_once(' '));
            let lines: String = lines.map(|(piece, index)| format!("{piece}\t{}\n", -(index.parse::<i64>().unwrap_or(0) - 3).max(0))).collect();
            std::fs::write(&vocab, lines).map_err(|e| Fail(format!("Нет места для временного файла: {e}")))?;
            config.decoding = keep.add("modified_beam_search");
            config.max_active = 4;
            config.model.modeling_unit = keep.add("bpe");
            config.model.bpe_vocab = keep.add(vocab.to_string_lossy().into_owned());
            let list = words.join("\n") + "\n";
            config.hotwords_buf_size = list.len() as i32;
            config.hotwords_buf = keep.add(list);
            config.hotwords_score = 1.5;
        }
        let object = unsafe { (api.SherpaOnnxCreateOnlineRecognizer)(&config) };
        let _ = std::fs::remove_file(vocab);
        Ok(Recognizer { model: model.into(), api, object: created(object, "Распознавание")?, online })
    }

    pub fn text(&mut self, samples: &[f32]) -> String {
        let api = self.api;
        // Потоковой модели нужен хвост тишины, иначе она глотает последнее слово
        let tail = if self.online { RATE * 7 / 10 } else { RATE / 4 };
        let audio = [&vec![0.0; RATE / 4], samples, &vec![0.0; tail]].concat();
        let (rate, n) = (RATE as i32, audio.len() as i32);
        // SAFETY: см. `created`
        unsafe {
            if self.online {
                let stream = (api.SherpaOnnxCreateOnlineStream)(self.object);
                (api.SherpaOnnxOnlineStreamAcceptWaveform)(stream, rate, audio.as_ptr(), n);
                (api.SherpaOnnxOnlineStreamInputFinished)(stream);
                while (api.SherpaOnnxIsOnlineStreamReady)(self.object, stream) != 0 {
                    (api.SherpaOnnxDecodeOnlineStream)(self.object, stream);
                }
                let result = (api.SherpaOnnxGetOnlineStreamResult)(self.object, stream);
                let said = if result.is_null() { String::new() } else { text(*result) };
                (api.SherpaOnnxDestroyOnlineRecognizerResult)(result);
                (api.SherpaOnnxDestroyOnlineStream)(stream);
                return said;
            }
            let stream = (api.SherpaOnnxCreateOfflineStream)(self.object);
            (api.SherpaOnnxAcceptWaveformOffline)(stream, rate, audio.as_ptr(), n);
            (api.SherpaOnnxDecodeOfflineStream)(self.object, stream);
            let result = (api.SherpaOnnxGetOfflineStreamResult)(stream);
            let said = if result.is_null() { String::new() } else { text(*result) };
            (api.SherpaOnnxDestroyOfflineRecognizerResult)(result);
            (api.SherpaOnnxDestroyOfflineStream)(stream);
            said
        }
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        let destroy = if self.online { self.api.SherpaOnnxDestroyOnlineRecognizer } else { self.api.SherpaOnnxDestroyOfflineRecognizer };
        unsafe { destroy(self.object) }
    }
}

// --- речь в звуке -----------------------------------------------------------

pub struct Detector {
    api: &'static Api,
    object: Obj,
}

impl Detector {
    /// `sensitivity` — ползунок 0…1; `pause` — тишина, после которой фраза считается законченной.
    pub fn new(sensitivity: f64, pause: f32) -> Res<Detector> {
        let api = api()?;
        let mut keep = Strings::default();
        // SAFETY: нули — допустимое «не задано» для всех полей
        let mut config: VadConfig = unsafe { std::mem::zeroed() };
        config.silero = VadModel {
            model: keep.add(models::find("silero-vad", "", ".onnx")?),
            threshold: 0.75 - 0.5 * sensitivity.clamp(0.0, 1.0) as f32,
            min_silence: pause,
            min_speech: 0.2,
            window: BLOCK as i32,
            max_speech: 18.0,
        };
        config.rate = RATE as i32;
        config.threads = 1;
        let object = created(unsafe { (api.SherpaOnnxCreateVoiceActivityDetector)(&config, 40.0) }, "Поиск речи")?;
        Ok(Detector { api, object })
    }

    pub fn feed(&mut self, block: &[f32]) {
        unsafe { (self.api.SherpaOnnxVoiceActivityDetectorAcceptWaveform)(self.object, block.as_ptr(), block.len() as i32) }
    }

    /// Сейчас кто-то говорит.
    pub fn speaking(&self) -> bool {
        unsafe { (self.api.SherpaOnnxVoiceActivityDetectorDetected)(self.object) != 0 }
    }

    /// Следующая законченная фраза.
    pub fn next(&mut self) -> Option<Vec<f32>> {
        // SAFETY: см. `created`; отрезок копируется до того, как его освободят
        unsafe {
            if (self.api.SherpaOnnxVoiceActivityDetectorEmpty)(self.object) != 0 {
                return None;
            }
            let segment = (self.api.SherpaOnnxVoiceActivityDetectorFront)(self.object);
            let samples = if segment.is_null() { Vec::new() } else { std::slice::from_raw_parts((*segment).samples, (*segment).n.max(0) as usize).to_vec() };
            (self.api.SherpaOnnxDestroySpeechSegment)(segment);
            (self.api.SherpaOnnxVoiceActivityDetectorPop)(self.object);
            Some(samples)
        }
    }
}

impl Drop for Detector {
    fn drop(&mut self) {
        unsafe { (self.api.SherpaOnnxDestroyVoiceActivityDetector)(self.object) }
    }
}

// --- синтез -----------------------------------------------------------------

pub struct Speaker {
    pub model: String,
    api: &'static Api,
    object: Obj,
}

// SAFETY: как у `Recognizer`
unsafe impl Send for Speaker {}

impl Speaker {
    pub fn new(model: &str) -> Res<Speaker> {
        let api = api()?;
        let mut keep = Strings::default();
        // SAFETY: нули — допустимое «не задано» для всех полей
        let mut config: TtsConfig = unsafe { std::mem::zeroed() };
        config.vits.model = keep.add(models::find(model, "", ".onnx")?);
        config.vits.tokens = keep.add(models::find(model, "tokens", ".txt")?);
        config.vits.data_dir = keep.add(models::path(model).join("espeak-ng-data").to_string_lossy().into_owned());
        config.threads = 2;
        let object = created(unsafe { (api.SherpaOnnxCreateOfflineTts)(&config) }, "Голос")?;
        Ok(Speaker { model: model.into(), api, object })
    }

    /// Звук и его частота.
    pub fn render(&mut self, said: &str, speed: f32) -> Res<(Vec<f32>, u32)> {
        let said = CString::new(said.replace('\0', "")).unwrap_or_default();
        // SAFETY: см. `created`; звук копируется до того, как его освободят
        unsafe {
            let audio = (self.api.SherpaOnnxOfflineTtsGenerate)(self.object, said.as_ptr(), 0, speed);
            if audio.is_null() {
                return fail("Голос не смог это произнести");
            }
            let samples = if (*audio).samples.is_null() { Vec::new() } else { std::slice::from_raw_parts((*audio).samples, (*audio).n.max(0) as usize).to_vec() };
            let rate = (*audio).rate.max(1) as u32;
            (self.api.SherpaOnnxDestroyOfflineTtsGeneratedAudio)(audio);
            Ok((samples, rate))
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        unsafe { (self.api.SherpaOnnxDestroyOfflineTts)(self.object) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// Числа посчитаны компилятором C по c-api.h 1.13.8.
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn same_layout_as_the_header() {
        assert_eq!([size_of::<OnlineConfig>(), size_of::<OfflineConfig>(), size_of::<VadConfig>(), size_of::<TtsConfig>()], SIZES);
        assert_eq!([offset_of!(OnlineConfig, hotwords_buf), offset_of!(OfflineConfig, decoding), offset_of!(VadConfig, ten), offset_of!(TtsConfig, rule_fsts)], OFFSETS);
        assert_eq!([offset_of!(OfflineModel, funasr), offset_of!(OfflineModel, cohere)], NESTED);
    }
    const SIZES: [usize; 4] = [272, 608, 88, 448];
    const OFFSETS: [usize; 4] = [232, 528, 56, 416];
    const NESTED: [usize; 2] = [312, 472];
}
