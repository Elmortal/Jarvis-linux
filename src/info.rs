//! Сведения: погода, курсы, состояние компьютера, место на диске, поиск файлов.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value as Json, json};

use crate::money::{CURRENCIES, currency};
use crate::net::Request;
use crate::nlu::low;
use crate::sys::{Fail, Res, demo, fail, home, url_encode};

static CACHE: LazyLock<Mutex<HashMap<String, (Instant, String)>>> = LazyLock::new(Mutex::default);

/// Страница из интернета. Недавно полученная берётся из памяти.
pub fn fetch(url: &str, fresh_for: u64, headers: &[(&str, &str)]) -> Res<String> {
    let hit = CACHE.lock().unwrap().get(url).cloned();
    if let Some((at, body)) = &hit
        && at.elapsed().as_secs() < fresh_for
    {
        return Ok(body.clone());
    }
    let request = headers.iter().fold(Request::get(url), |r, (name, value)| r.header(name, value));
    let got = request.send().and_then(|mut reply| if reply.ok() { reply.text().map(Some) } else { Ok(None) });
    match got {
        Ok(Some(body)) => {
            CACHE.lock().unwrap().insert(url.into(), (Instant::now(), body.clone()));
            Ok(body)
        }
        // Лучше чуть устаревшие данные, чем ничего
        _ if hit.is_some() => Ok(hit.unwrap().1),
        Ok(None) => fail("Сайт со сведениями сейчас не отвечает"),
        Err(e) => {
            debug!("{url}: {e}");
            fail("Нет связи с интернетом")
        }
    }
}

fn fetch_json(url: &str, fresh_for: u64) -> Res<Json> {
    serde_json::from_str(&fetch(url, fresh_for, &[])?).map_err(|_| Fail("Сайт прислал непонятный ответ".into()))
}

pub fn plural<'a>(n: i64, one: &'a str, few: &'a str, many: &'a str) -> &'a str {
    let n = n.abs();
    match (n % 10, n % 100) {
        (1, h) if h != 11 => one,
        (2..=4, h) if !(12..=14).contains(&h) => few,
        _ => many,
    }
}

// --- погода -----------------------------------------------------------------

fn sky(code: i64) -> &'static str {
    match code {
        0 => "ясно",
        1 => "малооблачно",
        2 => "переменная облачность",
        3 => "пасмурно",
        45 => "туман",
        48 => "туман с изморозью",
        51 => "лёгкая морось",
        53 => "морось",
        55 => "сильная морось",
        56 | 57 => "ледяная морось",
        61 => "небольшой дождь",
        63 => "дождь",
        65 => "сильный дождь",
        66 | 67 => "ледяной дождь",
        71 => "небольшой снег",
        73 => "снег",
        75 => "сильный снег",
        77 => "снежная крупа",
        80 => "кратковременный дождь",
        81 => "ливень",
        82 => "сильный ливень",
        85 => "снегопад",
        86 => "сильный снегопад",
        95 => "гроза",
        96 => "гроза с градом",
        99 => "сильная гроза с градом",
        _ => "",
    }
}

/// «в Москве» → пробуем как есть, затем с типичными окончаниями именительного падежа.
fn city_variants(city: &str) -> Vec<String> {
    let mut out = vec![city.to_string()];
    let Some(last) = city.chars().last() else { return out };
    let stem = &city[..city.len() - last.len_utf8()];
    let endings: &[&str] = match last.to_lowercase().next() {
        Some('е' | 'и') => &["а", "", "ь", "я"],
        Some('у') => &["а", ""],
        _ => &[],
    };
    out.extend(endings.iter().map(|end| format!("{stem}{end}")));
    out
}

/// Из найденного берём самый большой город с точно таким названием: на «Москве» сервер предлагает и посёлок Москверо.
fn biggest(found: &[(String, Json)]) -> Option<Json> {
    let all = || found.iter().flat_map(|(name, places)| places.as_array().into_iter().flatten().map(move |p| (low(name), p)));
    let people = |p: &Json| p["population"].as_i64().unwrap_or(0);
    let exact = all().filter(|(name, p)| p["name"].as_str().is_some_and(|n| low(n) == *name)).max_by_key(|(_, p)| people(p));
    exact.or_else(|| all().next()).map(|(_, p)| p.clone())
}

fn place(city: &str) -> Res<Json> {
    let mut found = Vec::new();
    let mut trouble = Fail(format!("Не нашёл город {city}"));
    for name in city_variants(city) {
        let url = format!("https://geocoding-api.open-meteo.com/v1/search?name={}&count=10&language=ru", url_encode(&name));
        match fetch_json(&url, 86400) {
            Ok(mut answer) => found.push((name.clone(), answer["results"].take())),
            Err(e) => trouble = e,
        }
        // Крупный город с таким именем: остальные варианты можно не спрашивать
        if let Some(place) = biggest(&found).filter(|p| p["population"].as_i64() > Some(100_000) && p["name"].as_str().is_some_and(|n| low(n) == low(&name))) {
            return Ok(place);
        }
    }
    biggest(&found).ok_or(trouble)
}

/// Погода: `day` — сегодня, завтра или послезавтра. Готовая фраза — в поле `text`.
pub fn weather(city: &str, day: usize) -> Res<Json> {
    if demo() {
        let city = if city.is_empty() { "Москва" } else { city };
        return Ok(json!({
            "city": city, "temp": -4, "feels": -9, "sky": "небольшой снег", "wind": 4, "max": -2, "min": -8, "rain": 60, "day_sky": "снег", "code": 71,
            "text": format!("{city}: -4 градуса, небольшой снег, ветер 4 метра в секунду, ощущается как -9"),
            "hours": [[18, -4, 71], [21, -5, 73], [0, -6, 3], [3, -7, 1], [6, -8, 0], [9, -6, 1]],
            "days": [["ср", -2, -8, 73], ["чт", -5, -12, 1], ["пт", -7, -14, 0]],
        }));
    }
    if city.is_empty() {
        return fail("Укажите город в настройках или скажите: погода в Москве");
    }
    let place = place(city)?;
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&timezone=auto&forecast_days=3&wind_speed_unit=ms\
         &current=temperature_2m,apparent_temperature,weather_code,wind_speed_10m&hourly=temperature_2m,weather_code\
         &daily=weather_code,temperature_2m_max,temperature_2m_min,precipitation_probability_max",
        place["latitude"], place["longitude"]
    );
    let data = fetch_json(&url, 900)?;
    let round = |v: &Json| v.as_f64().unwrap_or(0.0).round() as i64;
    let (now, daily) = (&data["current"], &data["daily"]);
    let city = place["name"].as_str().unwrap_or(city);
    let (temp, feels, wind) = (round(&now["temperature_2m"]), round(&now["apparent_temperature"]), round(&now["wind_speed_10m"]));
    let (max, min) = (round(&daily["temperature_2m_max"][day]), round(&daily["temperature_2m_min"][day]));
    let rain = round(&daily["precipitation_probability_max"][day]);
    let (sky_now, sky_day) = (sky(now["weather_code"].as_i64().unwrap_or(-1)), sky(daily["weather_code"][day].as_i64().unwrap_or(-1)));
    let degrees = |t: i64| format!("{t} {}", plural(t, "градус", "градуса", "градусов"));
    let mut text = if day > 0 {
        format!("{}, {city}: {sky_day}, от {min} до {}", if day == 1 { "Завтра" } else { "Послезавтра" }, degrees(max))
    } else {
        let meters = plural(wind, "метр", "метра", "метров");
        let feeling = if (feels - temp).abs() >= 3 { format!(", ощущается как {feels}") } else { String::new() };
        format!("{city}: {}, {sky_now}, ветер {wind} {meters} в секунду{feeling}", degrees(temp))
    };
    if rain >= 50 {
        text += &format!(". Вероятность осадков {rain} процентов");
    }
    // Ближайшие часы с шагом в три часа и дни недели — для карточки в окне
    let hourly = &data["hourly"];
    let since = now["time"].as_str().unwrap_or_default().get(..13).unwrap_or_default().to_string();
    let start = hourly["time"].as_array().and_then(|t| t.iter().position(|h| h.as_str().is_some_and(|h| h.starts_with(&since)))).unwrap_or(0);
    let hour = |i: usize| hourly["time"][i].as_str().and_then(|t| t.get(11..13)).and_then(|h| h.parse::<i64>().ok());
    let hours: Vec<Json> = (1..=6)
        .map(|n| start + n * 3)
        .filter_map(|i| Some(json!([hour(i)?, round(&hourly["temperature_2m"][i]), hourly["weather_code"][i]])))
        .collect();
    let week = |i: usize| {
        let date = chrono::NaiveDate::parse_from_str(daily["time"][i].as_str()?, "%Y-%m-%d").ok()?;
        Some(["пн", "вт", "ср", "чт", "пт", "сб", "вс"][chrono::Datelike::weekday(&date).num_days_from_monday() as usize])
    };
    let days: Vec<Json> = (0..3)
        .filter_map(|i| Some(json!([week(i)?, round(&daily["temperature_2m_max"][i]), round(&daily["temperature_2m_min"][i]), daily["weather_code"][i]])))
        .collect();
    Ok(json!({
        "city": city, "temp": temp, "feels": feels, "sky": sky_now, "wind": wind, "max": max, "min": min, "rain": rain,
        "day_sky": sky_day, "code": now["weather_code"], "text": text, "hours": hours, "days": days,
    }))
}

// --- курсы ------------------------------------------------------------------

const CBR: &str = "https://www.cbr-xml-daily.ru/daily_json.js";

/// Курс за единицу валюты сегодня и вчера.
fn cbr(code: &str) -> Res<(f64, f64)> {
    let all = fetch_json(CBR, 3600)?;
    let v = &all["Valute"][code];
    let nominal = v["Nominal"].as_f64().ok_or_else(|| Fail("ЦБ не прислал этот курс".into()))?;
    Ok((v["Value"].as_f64().unwrap_or(0.0) / nominal, v["Previous"].as_f64().unwrap_or(0.0) / nominal))
}

pub fn rate(name: &str) -> Res<String> {
    if demo() {
        return Ok("Доллар по курсу ЦБ — 78,40 ₽ (вырос)".into());
    }
    let Some(found) = currency(name) else { return fail(format!("Не знаю курс «{name}»")) };
    let title = capital(found.title);
    if !found.crypto {
        let (value, old) = cbr(found.code)?;
        let trend = if value > old { "вырос" } else if value < old { "снизился" } else { "не изменился" };
        return Ok(format!("{title} по курсу ЦБ — {} ({trend})", money(value)));
    }
    let coin = found.code;
    let url = format!("https://api.coingecko.com/api/v3/simple/price?ids={coin}&vs_currencies=usd,rub&include_24hr_change=true");
    let all = fetch_json(&url, 120)?;
    let of = |key: &str| all[coin][key].as_f64().unwrap_or(0.0);
    Ok(format!("{title}: {} $, {} ₽, за сутки {:+.1}%", number(of("usd")), number(of("rub")), of("usd_24h_change")))
}

pub fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// 12345.6 → «12 346», 78.4 → «78,40».
pub fn number(value: f64) -> String {
    let text = if value >= 1000.0 { format!("{value:.0}") } else { format!("{value:.2}") };
    let (whole, part) = text.split_once('.').map_or((text.as_str(), String::new()), |(w, p)| (w, format!(",{p}")));
    let grouped: Vec<&str> = {
        let first = (whole.len() - 1) % 3 + 1;
        std::iter::once(&whole[..first]).chain((first..whole.len()).step_by(3).map(|i| &whole[i..i + 3])).collect()
    };
    grouped.join(" ") + &part
}

pub fn money(rub: f64) -> String {
    format!("{} ₽", number(rub))
}

pub fn rates_brief() -> Res<Json> {
    if demo() {
        return Ok(json!([
            {"code": "USD", "value": 78.4, "delta": 0.32}, {"code": "EUR", "value": 91.7, "delta": -0.18}, {"code": "CNY", "value": 11.1, "delta": 0.04},
        ]));
    }
    ["USD", "EUR", "CNY"].iter().map(|code| cbr(code).map(|(value, old)| json!({"code": code, "value": value, "delta": value - old}))).collect()
}

// --- компьютер --------------------------------------------------------------

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn read_number(path: impl AsRef<Path>) -> Option<f64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn entries(path: &str) -> Vec<PathBuf> {
    let mut list: Vec<PathBuf> = fs::read_dir(path).into_iter().flatten().flatten().map(|e| e.path()).collect();
    list.sort();
    list
}

fn memory() -> (u64, u64) {
    let text = read("/proc/meminfo");
    let of = |key: &str| {
        let line = text.lines().find_map(|l| l.strip_prefix(key));
        line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) * 1024
    };
    let total = of("MemTotal:");
    (total, total.saturating_sub(of("MemAvailable:")))
}

/// Загрузка процессора с прошлого вызова.
fn cpu_percent() -> f64 {
    static LAST: Mutex<Option<(f64, f64)>> = Mutex::new(None);
    let text = read("/proc/stat");
    let parts: Vec<f64> = text.lines().next().unwrap_or_default().split_whitespace().skip(1).filter_map(|p| p.parse().ok()).collect();
    if parts.len() < 5 {
        return 0.0;
    }
    let (idle, total) = (parts[3] + parts[4], parts.iter().take(8).sum::<f64>());
    match LAST.lock().unwrap().replace((idle, total)) {
        Some((was_idle, was_total)) if total > was_total => (100.0 * (1.0 - (idle - was_idle) / (total - was_total))).clamp(0.0, 100.0),
        _ => 0.0,
    }
}

fn temperature() -> Option<f64> {
    let known = ["coretemp", "k10temp", "zenpower", "cpu_thermal"];
    let sensors = entries("/sys/class/hwmon").into_iter().filter(|hw| known.contains(&read(hw.join("name")).trim()));
    let all = sensors.flat_map(|hw| entries(&hw.to_string_lossy())).filter(|f| {
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        name.starts_with("temp") && name.ends_with("_input")
    });
    all.filter_map(read_number).map(|t| t / 1000.0).reduce(f64::max)
}

/// Заряд в процентах и заряжается ли.
pub fn battery() -> Option<(i64, bool)> {
    let all = entries("/sys/class/power_supply").into_iter();
    all.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("BAT")))
        .find_map(|p| Some((read_number(p.join("capacity"))? as i64, matches!(read(p.join("status")).trim(), "Charging" | "Full"))))
}

/// Всего и свободно на диске, где лежит эта папка.
pub fn disk(path: &Path) -> (u64, u64) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return (0, 0) };
    // SAFETY: statvfs заполняет структуру целиком, если вернула ноль
    unsafe {
        let mut stat: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return (0, 0);
        }
        #[allow(clippy::unnecessary_cast)] // на других процессорах размеры полей другие
        let unit = stat.f_frsize as u64;
        #[allow(clippy::unnecessary_cast)]
        (stat.f_blocks as u64 * unit, stat.f_bavail as u64 * unit)
    }
}

pub fn uptime() -> i64 {
    read("/proc/uptime").split_whitespace().next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0) as i64
}

pub fn system() -> Json {
    let (total, used) = memory();
    let (disk_total, disk_free) = disk(&home());
    let share = |part: u64, whole: u64| if whole == 0 { 0 } else { (100.0 * part as f64 / whole as f64).round() as i64 };
    json!({
        "cpu": cpu_percent().round() as i64, "mem": share(used, total), "mem_total": total, "mem_used": used,
        "disk": share(disk_total.saturating_sub(disk_free), disk_total), "disk_free": disk_free, "disk_total": disk_total,
        "temp": temperature(), "battery": battery().map(|(percent, charging)| json!({"percent": percent, "charging": charging})),
        "uptime": uptime(),
    })
}

pub fn size(bytes: u64) -> String {
    let mut n = bytes as f64;
    for unit in ["Б", "КБ", "МБ", "ГБ"] {
        if n < 1024.0 {
            return if n >= 10.0 || unit == "Б" { format!("{n:.0} {unit}") } else { format!("{n:.1} {unit}").replace('.', ",") };
        }
        n /= 1024.0;
    }
    if n >= 10.0 { format!("{n:.0} ТБ") } else { format!("{n:.1} ТБ").replace('.', ",") }
}

/// 90 → «1 минута 30 секунд».
pub fn span(seconds: i64) -> String {
    let mut left = seconds;
    let mut parts = Vec::new();
    for (unit, one, few, many) in
        [(86400, "день", "дня", "дней"), (3600, "час", "часа", "часов"), (60, "минута", "минуты", "минут"), (1, "секунда", "секунды", "секунд")]
    {
        let count = left / unit;
        left %= unit;
        if count > 0 {
            parts.push(format!("{count} {}", plural(count, one, few, many)));
        }
    }
    parts.truncate(2);
    if parts.is_empty() { "0 секунд".into() } else { parts.join(" ") }
}

/// Программы, которым нужно больше всего памяти: имя и байты.
pub fn top_processes(limit: usize) -> Vec<(String, u64)> {
    // SAFETY: sysconf только читает параметры системы
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
    let mut totals: HashMap<String, u64> = HashMap::new();
    for proc in entries("/proc").into_iter().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().bytes().all(|b| b.is_ascii_digit()))) {
        let statm: Vec<u64> = read(proc.join("statm")).split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if let [_, rss, shared, ..] = statm[..] {
            // Общую память вычитаем, иначе браузер из 30 процессов «съест» больше памяти, чем есть
            *totals.entry(read(proc.join("comm")).trim().to_string()).or_default() += rss.saturating_sub(shared) * page;
        }
    }
    let mut top: Vec<_> = totals.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(limit);
    top
}

/// Самые большие папки внутри домашней, скрытые тоже: имя и байты. `false` — не хватило времени посчитать всё.
pub fn disk_report(root: &Path, budget: Duration) -> (Vec<(PathBuf, u64)>, bool) {
    let deadline = Instant::now() + budget;
    let device = fs::metadata(root).map_or(0, |m| m.dev());
    let mut complete = true;
    let mut measure = |path: PathBuf| {
        let mut total = 0;
        let mut stack = vec![path];
        while let Some(dir) = stack.pop() {
            if Instant::now() > deadline {
                complete = false;
                break;
            }
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let Ok(meta) = entry.metadata() else { continue };
                if !meta.is_dir() {
                    total += meta.blocks() * 512;
                } else if meta.dev() == device {
                    stack.push(entry.path());
                }
            }
        }
        total
    };
    let mut sizes = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_symlink() {
            let bytes = if meta.is_dir() { measure(entry.path()) } else { meta.blocks() * 512 };
            sizes.push((entry.path(), bytes));
        }
    }
    sizes.sort_by_key(|s| std::cmp::Reverse(s.1));
    sizes.truncate(12);
    (sizes, complete)
}

pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

const SKIP: &[&str] = &["node_modules", "__pycache__", ".git", ".cache", "Trash", ".venv", "venv", "site-packages", "steamapps"];

/// Ищет файлы по названию: сначала свежие.
pub fn find_files(query: &str, root: &Path) -> Vec<Json> {
    if demo() {
        return vec![
            json!({"name": format!("{query} — черновик.odt"), "path": "/home/demo/Документы/a.odt", "mtime": 0, "bytes": 18_000, "dir": false}),
            json!({"name": format!("{query}.pdf"), "path": "/home/demo/Загрузки/b.pdf", "mtime": 0, "bytes": 240_000, "dir": false}),
        ];
    }
    let low = |s: &str| s.to_lowercase().replace('ё', "е");
    let query = low(query);
    let words: Vec<&str> = query.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '.').filter(|w| !w.is_empty()).collect();
    let mut found = Vec::new();
    if words.is_empty() {
        return found;
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0)]);
    while let Some((dir, depth)) = queue.pop_front() {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            if is_dir && (name.starts_with('.') || SKIP.contains(&name.as_str())) {
                continue;
            }
            if words.iter().all(|w| low(&name).contains(w))
                && let Ok(meta) = fs::metadata(entry.path())
            {
                found.push(json!({"path": entry.path().to_string_lossy(), "name": name, "mtime": meta.mtime(), "bytes": meta.len(), "dir": is_dir}));
            }
            if is_dir && depth < 10 {
                queue.push_back((entry.path(), depth + 1));
            }
        }
        if Instant::now() > deadline || found.len() > 400 {
            break;
        }
    }
    found.sort_by_key(|f| -f["mtime"].as_i64().unwrap_or(0));
    found.truncate(30);
    found
}

// --- YouTube ----------------------------------------------------------------

pub struct Video {
    pub title: String,
    pub url: String,
}

/// Список роликов без ключа API. Пустой список — страница изменилась или недоступна.
pub fn youtube_search(query: &str) -> Res<Vec<Video>> {
    static ROW: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#""videoRenderer":\{"videoId":"([\w-]{11})".*?"title":\{"runs":\[\{"text":("(?:[^"\\]|\\.)*")"#).unwrap());
    let url = format!("https://www.youtube.com/results?search_query={}&hl=ru", url_encode(query));
    // Cookie нужна в странах ЕС: без неё вместо поиска отдают страницу согласия
    let page = fetch(&url, 300, &[("Cookie", "SOCS=CAI"), ("User-Agent", "Mozilla/5.0 (X11; Linux x86_64)")])?;
    let mut out: Vec<Video> = Vec::new();
    for found in ROW.captures_iter(&page) {
        let url = format!("https://www.youtube.com/watch?v={}", &found[1]);
        if out.iter().all(|v| v.url != url) {
            out.push(Video { title: serde_json::from_str(&found[2]).unwrap_or_default(), url });
        }
    }
    out.truncate(15);
    Ok(out)
}

/// Все названия валют: для подсказок.
pub fn currencies() -> impl Iterator<Item = &'static str> {
    CURRENCIES.iter().map(|c| c.title)
}

/// Адрес в домашней сети. Пакеты не отправляются: система только выбирает интерфейс.
pub fn lan_address() -> String {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr()));
    socket.map_or_else(|_| "127.0.0.1".into(), |at| at.ip().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn city_in_any_case() {
        let place = |name: &str, people: i64| json!({"name": name, "population": people});
        let found = [("Москве".to_string(), json!([place("Москверо", 90)])), ("Москва".to_string(), json!([place("Москва", 25_000), place("Москва", 10_381_222)])), ("Москв".to_string(), Json::Null)];
        assert_eq!(biggest(&found).unwrap()["population"], 10_381_222);
        assert_eq!(biggest(&found[..1]).unwrap()["name"], "Москверо");
        assert!(biggest(&found[2..]).is_none());
        assert_eq!(city_variants("Твери")[1..], ["Твера", "Твер", "Тверь", "Тверя"]);
    }

    #[test]
    fn words_and_numbers() {
        assert_eq!([1, 2, 5, 11, 21, 112].map(|n| plural(n, "градус", "градуса", "градусов")), ["градус", "градуса", "градусов", "градусов", "градус", "градусов"]);
        assert_eq!((span(90).as_str(), span(3600).as_str(), span(0).as_str()), ("1 минута 30 секунд", "1 час", "0 секунд"));
        assert_eq!((number(78.4).as_str(), number(1234567.0).as_str(), number(999.999).as_str()), ("78,40", "1 234 567", "1 000,00"));
        assert_eq!((size(5).as_str(), size(1536).as_str(), size(50 << 30).as_str()), ("5 Б", "1,5 КБ", "50 ГБ"));
        assert_eq!(city_variants("Москве"), ["Москве", "Москва", "Москв", "Москвь", "Москвя"]);
    }

    #[test]
    fn files_are_found() {
        let root = std::env::temp_dir().join(format!("jarvis-files-{}", std::process::id()));
        fs::create_dir_all(root.join("документы/node_modules")).unwrap();
        fs::write(root.join("документы/Отчёт за май.odt"), "x").unwrap();
        fs::write(root.join("документы/node_modules/отчет май.js"), "x").unwrap();
        let found = find_files("отчет май", &root);
        let (sizes, complete) = disk_report(&root, Duration::from_secs(5));
        fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["name"], "Отчёт за май.odt");
        assert!(complete && file_name(&sizes[0].0) == "документы");
    }
}
