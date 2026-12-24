//! Разбор русских фраз: нормализация, числа, шаблоны команд, исправление ошибок распознавания.
//!
//! Шаблоны пишутся так: `(сделай|поставь) громкость [на] {n}`,
//! где `(a|b)` — варианты, `[x]` — необязательная часть, `{n}` — слот, `<open>` — макрос из набора команд.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use chrono::{Datelike, Duration, NaiveDateTime};

use crate::catalog::Item;
use crate::commands::Command;

// --- нормализация -----------------------------------------------------------

const FILLERS: &[&str] = &[
    "пожалуйста", "плиз", "будь", "добр", "добра", "любезен", "ка", "ну", "эй", "слушай", "короче", "давай", "сэр",
    "типа", "а", "и",
];
/// Выбрасываем и из середины фразы.
const POLITE: &[&str] = &["пожалуйста", "плиз", "пожалуй"];

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    /// Нормализованное слово или число.
    pub word: String,
    /// Место в исходной строке, в символах.
    pub start: usize,
    pub end: usize,
}

/// Нижний регистр и «е» вместо «ё», ровно один символ на символ: позиции не сдвигаются.
fn low_char(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'ё' => 'е',
        c => c,
    }
}

pub fn low(text: &str) -> String {
    text.chars().map(low_char).collect()
}

fn is_cyrillic(c: char) -> bool {
    ('а'..='я').contains(&c)
}

fn is_digits(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit())
}

pub fn tokenize(text: &str) -> Vec<Token> {
    tokenize_chars(&text.chars().collect::<Vec<_>>())
}

fn tokenize_chars(text: &[char]) -> Vec<Token> {
    let line: Vec<char> = text.iter().map(|&c| low_char(c)).collect();
    let inner = |c: char| c.is_ascii_alphanumeric() || is_cyrillic(c) || c == '+' || c == '#';
    let at = |i: usize| line.get(i).copied().unwrap_or(' ');
    let token = |from: usize, to: usize| Token { word: line[from..to].iter().collect(), start: from, end: to };
    let mut out = Vec::new();
    let mut i = 0;
    while i < line.len() {
        if !inner(line[i]) {
            i += 1;
            continue;
        }
        let start = i;
        loop {
            while inner(at(i)) {
                i += 1;
            }
            if matches!(at(i), '.' | ':' | '/' | '@' | '_' | '-') && inner(at(i + 1)) {
                i += 1;
            } else {
                break;
            }
        }
        let word = &line[start..i];
        if at(i) == '%' {
            out.push(token(start, i));
            i += 1;
            out.last_mut().unwrap().end = i;
            out.push(Token { word: "процентов".into(), start: i, end: i });
            continue;
        }
        // «открой-ка», «кое-что»
        if let Some(dash) = word.iter().position(|&c| c == '-')
            && word.iter().enumerate().all(|(k, &c)| k == dash || is_cyrillic(c))
        {
            out.push(token(start, start + dash));
            if word[dash + 1..] != ['к', 'а'] {
                out.push(token(start + dash + 1, i));
            }
            continue;
        }
        out.push(token(start, i));
    }
    out
}

fn unit(word: &str) -> Option<i64> {
    Some(match word {
        "ноль" => 0,
        "один" | "одну" | "одна" | "одно" => 1,
        "два" | "две" => 2,
        "три" => 3,
        "четыре" => 4,
        "пять" => 5,
        "шесть" => 6,
        "семь" => 7,
        "восемь" => 8,
        "девять" => 9,
        "десять" => 10,
        "одиннадцать" => 11,
        "двенадцать" => 12,
        "тринадцать" => 13,
        "четырнадцать" => 14,
        "пятнадцать" => 15,
        "шестнадцать" => 16,
        "семнадцать" => 17,
        "восемнадцать" => 18,
        "девятнадцать" => 19,
        _ => return None,
    })
}

fn tens(word: &str) -> Option<i64> {
    Some(match word {
        "двадцать" => 20,
        "тридцать" => 30,
        "сорок" => 40,
        "пятьдесят" => 50,
        "шестьдесят" => 60,
        "семьдесят" => 70,
        "восемьдесят" => 80,
        "девяносто" => 90,
        _ => return None,
    })
}

fn hundreds(word: &str) -> Option<i64> {
    Some(match word {
        "сто" => 100,
        "двести" => 200,
        "триста" => 300,
        "четыреста" => 400,
        "пятьсот" => 500,
        "шестьсот" => 600,
        "семьсот" => 700,
        "восемьсот" => 800,
        "девятьсот" => 900,
        _ => return None,
    })
}

/// «второй», «третью», «5» → число.
pub fn ordinal(word: &str) -> Option<i64> {
    if is_digits(word) {
        return word.parse().ok();
    }
    const ENDS: &[&str] = &["ого", "его", "ый", "ой", "ий", "ая", "ое", "ье", "ья", "ую", "ью", "ом", "ем", "ые"];
    let stem = ENDS.iter().find_map(|end| word.strip_suffix(end))?;
    Some(match stem {
        "перв" => 1,
        "втор" => 2,
        "трет" => 3,
        "четверт" => 4,
        "пят" => 5,
        "шест" => 6,
        "седьм" => 7,
        "восьм" => 8,
        "девят" => 9,
        "десят" => 10,
        _ => return None,
    })
}

/// «две тысячи тридцать пять» → 2035, позиции в исходном тексте сохраняются.
fn digitize(tokens: Vec<Token>) -> Vec<Token> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let (mut total, mut current) = (0, 0);
        let mut level = 5; // 4 — тысячи, 3 — сотни, 2 — десятки, 1 — единицы
        let mut thousand = false;
        let mut j = i;
        while let Some(word) = tokens.get(j).map(|t| t.word.as_str()) {
            if let Some(n) = hundreds(word).filter(|_| level > 3) {
                current += n;
                level = 3;
            } else if let Some(n) = tens(word).filter(|_| level > 2) {
                current += n;
                level = 2;
            } else if let Some(n) = unit(word).filter(|_| level > 1) {
                if n >= 10 && level == 2 {
                    break;
                }
                current += n;
                level = 1;
            } else if matches!(word, "тысяча" | "тысячу" | "тысячи" | "тысяч") && !thousand {
                total += if current == 0 { 1 } else { current } * 1000;
                current = 0;
                level = 4;
                thousand = true;
            } else {
                break;
            }
            j += 1;
        }
        if j > i {
            out.push(Token { word: (total + current).to_string(), start: tokens[i].start, end: tokens[j - 1].end });
            i = j;
        } else {
            out.push(tokens[i].clone());
            i += 1;
        }
    }
    out
}

// --- похожесть слов ---------------------------------------------------------

/// Название, подготовленное к сравнению: считать ключ на каждую фразу заново слишком дорого.
#[derive(Clone, Debug)]
pub struct Sounded {
    low: Vec<char>,
    key: Vec<u8>,
}

impl Sounded {
    pub fn new(text: &str) -> Self {
        Sounded { low: text.chars().map(low_char).collect(), key: sound_key(text).into_bytes() }
    }

    /// Насколько произнесённое похоже на название: 0…1.
    pub fn score(&self, name: &Sounded) -> f64 {
        let (q, n) = (&self.low, &name.low);
        if q == n {
            return 1.0;
        }
        if !self.key.is_empty() && self.key == name.key {
            return 0.97;
        }
        if self.key.len() < 3 {
            return 0.0;
        }
        // Падежи: «открой музыку» → «музыка»
        if q.len() > 4 && n.len() > 4 && q.len().abs_diff(n.len()) <= 2 {
            let stem = q.len().min(n.len()) - 1;
            if q[..stem] == n[..stem] {
                return 0.93;
            }
        }
        similar(&self.key, &name.key) * 0.96
    }
}

pub fn name_score(query: &str, name: &str) -> f64 {
    Sounded::new(query).score(&Sounded::new(name))
}

/// Название по его части, если она подходит только одному: «лампу» → «Настольная лампа».
pub fn by_part(said: &str, names: &[String]) -> Option<String> {
    let words: Vec<&str> = said.split(' ').collect();
    if words.iter().any(|w| w.chars().count() < 4) {
        return None;
    }
    let mut found = names.iter().filter(|name| words.iter().all(|w| name.split(' ').any(|n| name_score(w, n) >= 0.93)));
    let one = found.next()?;
    found.next().is_none().then(|| one.clone())
}

/// Грубый «звуковой» ключ, чтобы сравнивать «дискорд» и Discord.
fn sound_key(text: &str) -> String {
    let mut s = String::with_capacity(text.len());
    let mut plain = [0; 4];
    for c in text.chars().map(low_char) {
        s.push_str(match c {
            'а' => "a",
            'б' => "b",
            'в' => "v",
            'г' => "g",
            'д' => "d",
            'е' | 'э' => "e",
            'ж' => "zh",
            'з' => "z",
            'и' | 'ы' => "i",
            'й' => "y",
            'к' => "k",
            'л' => "l",
            'м' => "m",
            'н' => "n",
            'о' => "o",
            'п' => "p",
            'р' => "r",
            'с' => "s",
            'т' => "t",
            'у' => "u",
            'ф' => "f",
            'х' => "h",
            'ц' => "c",
            'ч' => "ch",
            'ш' | 'щ' => "sh",
            'ъ' | 'ь' => "",
            'ю' => "yu",
            'я' => "ya",
            c => c.encode_utf8(&mut plain),
        });
    }
    for (a, b) in [
        ("sch", "sh"), ("ck", "k"), ("ph", "f"), ("qu", "kv"), ("x", "ks"), ("w", "v"), ("th", "t"), ("oo", "u"),
        ("ee", "i"), ("ea", "i"), ("dzh", "j"), ("c", "k"), ("kh", "ch"), ("ya", "a"), ("yu", "u"), ("y", "i"),
        ("j", "zh"),
    ] {
        if s.contains(a) {
            s = s.replace(a, b);
        }
    }
    s.retain(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    dedup(&s)
}

/// «ссоорр» → «сор».
fn dedup(text: &str) -> String {
    let mut out: Vec<char> = text.chars().collect();
    out.dedup();
    out.into_iter().collect()
}

/// Доля общего в двух строках: 2·совпало / всего (Ратклифф — Обершелп).
fn similar(a: &[u8], b: &[u8]) -> f64 {
    if a == b {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    2.0 * common(a, b) as f64 / (a.len() + b.len()) as f64
}

/// Самый длинный общий кусок (первый в a, затем в b) и то же слева и справа от него.
fn common(a: &[u8], b: &[u8]) -> usize {
    let (mut best_i, mut best_j, mut size) = (0, 0, 0);
    let mut row = vec![0usize; b.len() + 1];
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = 0;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if x == y { diagonal + 1 } else { 0 };
            if row[j + 1] > size {
                size = row[j + 1];
                (best_i, best_j) = (i + 1 - size, j + 1 - size);
            }
            diagonal = above;
        }
    }
    if size == 0 {
        return 0;
    }
    size + common(&a[..best_i], &b[..best_j]) + common(&a[best_i + size..], &b[best_j + size..])
}

/// Расстояние Левенштейна; 9 — заведомо далеко.
fn distance(a: &[char], b: &[char]) -> usize {
    if a.len().abs_diff(b.len()) > 3 {
        return 9;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1).min(row[j] + 1).min(diagonal + usize::from(x != y));
            diagonal = above;
        }
    }
    row[b.len()]
}

fn chars(text: &str) -> Vec<char> {
    text.chars().collect()
}

// --- имя ассистента ---------------------------------------------------------

/// Так маленькая модель реально слышит «Джарвис» — собрано на прогонах распознавания.
const JARVIS_HEARD: &[&str] = &[
    "жарвис", "жарвиз", "жарвес", "джарвес", "джарвиз", "джервис", "чарвис", "шарвис", "жаррис", "жарлис", "чарлис",
    "чарлиз", "джарис", "джарви", "жарви", "jarvis", "джарвич", "жарвич", "джарльс", "жарльс", "чарльс", "чарльз",
    "чарлз", "джарльз", "жарльз",
];

pub fn is_wake(word: &str, wake_words: &[String]) -> bool {
    let skeleton = |w: &str| w.chars().filter(|c| !"аеиоуыэюяьъй".contains(*c)).collect::<Vec<_>>();
    wake_words.iter().map(|w| low(w.trim())).filter(|w| !w.is_empty()).any(|wake| {
        if word == wake || (wake == "джарвис" && JARVIS_HEARD.contains(&word)) {
            return true;
        }
        // Одна-две ошибки, но только если слово длинное и «скелет» согласных совпал.
        let (heard, name) = (chars(word), chars(&wake));
        let limit = if name.len() < 6 { 1 } else { 2 };
        heard.len() >= 5 && distance(&heard, &name) <= limit && distance(&skeleton(word), &skeleton(&wake)) <= 1
    })
}

fn slice(text: &str, from: usize, to: usize) -> String {
    text.chars().skip(from).take(to.saturating_sub(from)).collect()
}

/// (обратились ли к ассистенту, остаток фразы)
pub fn split_wake(text: &str, wake_words: &[String]) -> (bool, String) {
    let tokens = tokenize(text);
    let rest = |i: usize| tokens.get(i).map_or(String::new(), |t| slice(text, t.start, usize::MAX).trim().to_string());
    for (i, token) in tokens.iter().take(4).enumerate() {
        if is_wake(&token.word, wake_words) {
            return (true, rest(i + 1));
        }
        // «джар вис»
        if let Some(next) = tokens.get(i + 1)
            && is_wake(&format!("{}{}", token.word, next.word), wake_words)
        {
            return (true, rest(i + 2));
        }
    }
    if let [.., _, last] = tokens.as_slice()
        && is_wake(&last.word, wake_words)
    {
        return (true, slice(text, 0, last.start).trim_matches([' ', ',', '.']).to_string());
    }
    (false, text.to_string())
}

/// Как слово слышится: похожие звуки сводятся к одному, повторы убираются.
fn heard(word: &str) -> Vec<char> {
    let mut out: Vec<char> = low(word)
        .replace("дж", "ж")
        .chars()
        .filter_map(|c| {
            Some(match c {
                'ч' | 'ш' | 'щ' => 'ж',
                'е' | 'э' | 'я' => 'а',
                'ы' | 'й' => 'и',
                'ф' => 'в',
                'з' | 'ц' => 'с',
                'ю' => 'у',
                'т' => 'д',
                'п' => 'б',
                'к' | 'х' => 'г',
                'ь' | 'ъ' => return None,
                c => c,
            })
        })
        .collect();
    out.dedup();
    out
}

/// Первое слово отдалённо похоже на имя: «шервис», «джарлиз», «жарри». Возвращает остаток фразы.
///
/// Одного сходства мало: вызывающий принимает его, только если дальше идёт понятная команда.
pub fn like_wake(text: &str, wake_words: &[String]) -> Option<String> {
    let tokens = tokenize(text);
    if tokens.len() < 2 || tokens[0].word.chars().count() < 4 {
        return None;
    }
    let said = heard(&tokens[0].word);
    let similar_name = wake_words.iter().map(|w| heard(w)).filter(|name| name.len() >= 5).any(|name| {
        // «д» вместо «дж» тоже бывает, но так начинаются обычные имена: Денис, Давид — поэтому строже
        let limit = match (said.first(), name[0]) {
            (Some(&a), b) if a == b => name.len() / 2,
            (Some('ж'), 'д') | (Some('д'), 'ж') => 2,
            _ => return false,
        };
        distance(&said, &name) <= limit
    });
    similar_name.then(|| slice(text, tokens[1].start, usize::MAX).trim().to_string())
}

// --- время и длительность ---------------------------------------------------

/// «1 час 30 минут», «полчаса», «полтора часа», «минуту» → секунды.
pub fn parse_duration(words: &[&str]) -> Option<i64> {
    let mut total = 0.0;
    let mut pending: Option<f64> = None;
    let mut found = false;
    for &word in words {
        match word {
            "и" | "на" | "через" => {}
            "полчаса" => {
                total += 1800.0;
                found = true;
            }
            "полтора" | "полторы" => pending = Some(1.5),
            "пол" | "половину" | "половина" => pending = Some(0.5),
            "пару" => pending = Some(2.0),
            _ if is_digits(word) => {
                if pending.is_some() {
                    return None;
                }
                pending = word.parse().ok();
            }
            _ => {
                const UNITS: &[(&str, f64)] =
                    &[("секунд", 1.0), ("минут", 60.0), ("час", 3600.0), ("ден", 86400.0), ("дн", 86400.0), ("сут", 86400.0)];
                let unit = UNITS.iter().find(|(stem, _)| word.starts_with(stem))?.1;
                total += pending.take().unwrap_or(1.0) * unit;
                found = true;
            }
        }
    }
    (found && pending.is_none()).then_some(total as i64)
}

fn weekday(word: &str) -> Option<i64> {
    Some(match word {
        "понедельник" => 0,
        "вторник" => 1,
        "среду" | "среда" => 2,
        "четверг" => 3,
        "пятницу" | "пятница" => 4,
        "субботу" | "суббота" => 5,
        "воскресенье" => 6,
        _ => return None,
    })
}

/// «19:45», «7.30» → часы и минуты.
fn clock(word: &str) -> Option<(i64, i64)> {
    let (h, m) = word.split_once([':', '.'])?;
    (is_digits(h) && h.len() <= 2 && is_digits(m) && m.len() == 2).then(|| (h.parse().unwrap(), m.parse().unwrap()))
}

/// «в 7 30», «завтра в 9 утра», «в 19:45», «в 8 вечера» → ближайший момент.
///
/// exact: понимать час буквально — будильник «на 7» ставят на утро, а не на 19:00.
pub fn parse_time(words: &[&str], now: NaiveDateTime, exact: bool) -> Option<NaiveDateTime> {
    #[derive(PartialEq)]
    enum Part {
        None,
        Morning,
        Evening,
        Night,
    }
    let mut day = 0;
    let mut explicit_day = false;
    let mut default = None;
    let mut nums: Vec<i64> = Vec::new();
    let mut part = Part::None;
    for &word in words {
        match word {
            "в" | "во" | "на" | "к" | "час" | "часа" | "часов" | "минут" | "минуты" | "ровно" | "00" => {}
            "сегодня" => explicit_day = true,
            "завтра" => (day, explicit_day) = (1, true),
            "послезавтра" => (day, explicit_day) = (2, true),
            "утра" | "утром" => (part, default) = (Part::Morning, Some(9)),
            "дня" | "днем" => (part, default) = (Part::Evening, Some(14)),
            "вечера" | "вечером" => (part, default) = (Part::Evening, Some(19)),
            "ночи" | "ночью" => (part, default) = (Part::Night, Some(23)),
            "полдень" | "полудень" => nums = vec![12],
            "полночь" => (nums, part) = (vec![0], Part::None),
            _ => {
                if let Some(n) = weekday(word) {
                    let ahead = (n - i64::from(now.weekday().num_days_from_monday())).rem_euclid(7);
                    (day, explicit_day) = (if ahead == 0 { 7 } else { ahead }, true);
                } else if let Some((h, m)) = clock(word) {
                    nums = vec![h, m];
                } else if is_digits(word) {
                    nums.push(word.parse().unwrap_or(i64::MAX));
                } else {
                    return None;
                }
            }
        }
    }
    // «семь ноль пять»
    if nums.len() == 3 && nums[1] == 0 {
        nums.remove(1);
    }
    if nums.is_empty() && (explicit_day || default.is_some()) {
        (nums, part) = (vec![default.unwrap_or(9)], Part::None);
    }
    let (mut hour, minute) = match nums[..] {
        [h] => (h, 0),
        [h, m] => (h, m),
        _ => return None,
    };
    if part == Part::Evening && hour < 12 {
        hour += 12;
    }
    if part == Part::Night && hour == 12 {
        hour = 0;
    }
    if hour > 23 || minute > 59 {
        return None;
    }
    let mut when = now.date().and_hms_opt(hour as u32, minute as u32, 0)? + Duration::days(day);
    if when <= now && !explicit_day {
        // «в 8» в три часа дня — это 20:00, а не завтрашнее утро
        let evening = when + Duration::hours(12);
        when = if !exact && part == Part::None && hour < 12 && evening > now { evening } else { when + Duration::days(1) };
    }
    (when > now).then_some(when)
}

// --- шаблоны ----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct TemplateError(pub String);

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TemplateError {}

/// Шаг программы сопоставления. Программа идёт по словам, а не по символам.
#[derive(Debug, Clone)]
enum Op {
    Word(Box<str>),
    Is(fn(&str) -> bool),
    /// Сначала первый путь; второй — если первый не привёл к концу.
    Split(usize, usize),
    Jump(usize),
    Open(usize),
    Close(usize),
    End,
}

#[derive(Debug)]
pub struct Template {
    pub source: String,
    programs: Vec<Vec<Op>>,
    pub slots: Vec<String>,
    pub literals: BTreeSet<String>,
    /// Сколько букв задано буквально — чем больше, тем точнее шаблон.
    pub weight: usize,
}

enum Node {
    Word(String),
    Slot(usize, String),
    Any(Vec<Vec<Node>>),
    Maybe(Vec<Vec<Node>>),
}

fn expand(source: &str, macros: &HashMap<String, String>, depth: usize) -> Result<String, TemplateError> {
    if depth > 5 {
        return Err(TemplateError(format!("зацикленный макрос: {source}")));
    }
    let mut out = String::new();
    let mut rest = source;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let tail = &rest[open + 1..];
        match tail.find('>').map(|end| &tail[..end]) {
            Some(name) if !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => {
                let body = macros.get(name).ok_or_else(|| TemplateError(format!("неизвестный макрос <{name}>")))?;
                out = out + "(" + &expand(body, macros, depth + 1)? + ")";
                rest = &tail[name.len() + 1..];
            }
            _ => {
                out.push('<');
                rest = tail;
            }
        }
    }
    Ok(out + rest)
}

struct Reader<'a> {
    source: &'a str,
    parts: std::vec::IntoIter<String>,
    slots: Vec<String>,
    literals: BTreeSet<String>,
}

impl Reader<'_> {
    fn options(&mut self, closer: Option<&str>) -> Result<(Vec<Vec<Node>>, usize), TemplateError> {
        let mut options = Vec::new();
        let mut heaviest = 0;
        let (mut seq, mut weight) = (Vec::new(), 0);
        loop {
            let part = self.parts.next();
            match part.as_deref() {
                None if closer.is_some() => return Err(TemplateError(format!("не закрыта скобка в «{}»", self.source))),
                None | Some("|" | ")" | "]") => {
                    if matches!(part.as_deref(), Some(p) if p != "|" && Some(p) != closer) {
                        return Err(TemplateError(format!("лишняя скобка в «{}»", self.source)));
                    }
                    options.push(std::mem::take(&mut seq));
                    heaviest = heaviest.max(std::mem::take(&mut weight));
                    if part.as_deref() != Some("|") {
                        return Ok((options, heaviest));
                    }
                }
                Some("(") => {
                    let (inner, w) = self.options(Some(")"))?;
                    seq.push(Node::Any(inner));
                    weight += w;
                }
                Some("[") => seq.push(Node::Maybe(self.options(Some("]"))?.0)),
                Some(p) if p.starts_with('{') => {
                    let name = p[1..p.len() - 1].to_string();
                    seq.push(Node::Slot(self.slots.len(), name.clone()));
                    self.slots.push(name);
                }
                Some(p) => {
                    weight += p.chars().count();
                    self.literals.insert(p.to_string());
                    seq.push(Node::Word(p.to_string()));
                }
            }
        }
    }
}

pub fn compile_template(source: &str, macros: &HashMap<String, String>) -> Result<Template, TemplateError> {
    let text = expand(&low(source), macros, 0)?;
    let wrong = || TemplateError(format!("не могу разобрать шаблон: {source}"));
    let mut parts: Vec<String> = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let size = match first {
            '(' | ')' | '[' | ']' | '|' => 1,
            '{' => {
                let end = rest.find('}').ok_or_else(wrong)?;
                if end < 2 || !rest[1..end].bytes().all(|b| b.is_ascii_lowercase()) {
                    return Err(wrong());
                }
                end + 1
            }
            '}' => return Err(wrong()),
            _ => rest.find(|c: char| c.is_whitespace() || "()[]|{}".contains(c)).unwrap_or(rest.len()),
        };
        parts.push(rest[..size].to_string());
        rest = rest[size..].trim_start();
    }
    let mut reader = Reader { source, parts: parts.into_iter(), slots: Vec::new(), literals: BTreeSet::new() };
    let (tree, weight) = reader.options(None)?;
    let Reader { slots, literals, .. } = reader;
    if slots.iter().collect::<BTreeSet<_>>().len() != slots.len() {
        return Err(TemplateError(format!("слот повторяется в «{source}»")));
    }
    if literals.is_empty() && slots.is_empty() {
        return Err(TemplateError("пустая фраза".into()));
    }
    // Имя из одного, двух или трёх слов — отдельные варианты, иначе не понять, где кончается имя и начинается текст
    let sizes = if slots.iter().any(|s| s == "contact") { 1..=3 } else { 1..=1 };
    let programs = sizes
        .map(|contact| {
            let mut program = Vec::new();
            emit_options(&tree, contact, &mut program);
            program.push(Op::End);
            program
        })
        .collect();
    Ok(Template { source: source.to_string(), programs, slots, literals, weight })
}

fn emit_options(options: &[Vec<Node>], contact: usize, out: &mut Vec<Op>) {
    let mut exits = Vec::new();
    for (i, seq) in options.iter().enumerate() {
        let split = out.len();
        let last = i + 1 == options.len();
        if !last {
            out.push(Op::End);
        }
        for node in seq {
            match node {
                Node::Word(word) => out.push(Op::Word(word.as_str().into())),
                Node::Any(inner) => emit_options(inner, contact, out),
                Node::Maybe(inner) => maybe(out, |out| emit_options(inner, contact, out)),
                Node::Slot(n, name) => {
                    out.push(Op::Open(*n));
                    emit_slot(name, contact, out);
                    out.push(Op::Close(*n));
                }
            }
        }
        if !last {
            exits.push(out.len());
            out.push(Op::End);
            out[split] = Op::Split(split + 1, out.len());
        }
    }
    let end = out.len();
    for at in exits {
        out[at] = Op::Jump(end);
    }
}

fn maybe(out: &mut Vec<Op>, body: impl FnOnce(&mut Vec<Op>)) {
    let split = out.len();
    out.push(Op::End);
    body(out);
    out[split] = Op::Split(split + 1, out.len());
}

/// Слово с одной необязательной буквой на конце: «секунд», «секунду».
fn stem(word: &str, stem: &str) -> bool {
    word.strip_prefix(stem).is_some_and(|tail| tail.is_empty() || tail.chars().count() == 1 && tail.chars().all(is_cyrillic))
}

fn is_unit(word: &str) -> bool {
    stem(word, "секунд")
        || stem(word, "минут")
        || matches!(word, "полчаса" | "час" | "часа" | "часов" | "часик" | "день" | "дня" | "дней" | "сутки" | "суток")
}

fn is_moment(word: &str) -> bool {
    weekday(word).is_some()
        || matches!(
            word,
            "сегодня" | "завтра" | "послезавтра" | "утра" | "утром" | "дня" | "днем" | "вечера" | "вечером" | "ночи" | "ночью"
                | "полдень" | "полночь"
        )
}

fn is_short_number(word: &str) -> bool {
    is_digits(word) && word.len() <= 2
}

fn emit_slot(name: &str, contact: usize, out: &mut Vec<Op>) {
    let optional = |out: &mut Vec<Op>, test: fn(&str) -> bool| maybe(out, |out| out.push(Op::Is(test)));
    let start = out.len();
    match name {
        "contact" => out.extend((0..contact).map(|_| Op::Is(|_| true))),
        "ord" | "word" => out.push(Op::Is(|_| true)),
        "n" => {
            out.push(Op::Is(is_digits));
            optional(out, |w| w.strip_prefix("процент").is_some_and(|tail| tail.chars().all(is_cyrillic)));
        }
        // У времени и длительности своя грамматика: за ними обычно сразу идёт свободный текст
        "duration" => {
            optional(out, |w| w == "и");
            optional(out, |w| is_digits(w) || matches!(w, "полтора" | "полторы" | "пол" | "пару" | "половину"));
            out.push(Op::Is(is_unit));
            out.push(Op::Split(start, out.len() + 1));
        }
        "time" | "wake" => {
            optional(out, |w| matches!(w, "в" | "во" | "на" | "к"));
            optional(out, |w| w == "ровно");
            let split = out.len();
            out.push(Op::End);
            out.push(Op::Is(is_moment));
            let jump = out.len();
            out.push(Op::End);
            out[split] = Op::Split(split + 1, out.len());
            out.push(Op::Is(|w| is_short_number(w) || clock(w).is_some()));
            optional(out, |w| matches!(w, "час" | "часа" | "часов"));
            optional(out, |w| w == "0");
            optional(out, is_short_number);
            optional(out, |w| stem(w, "минут"));
            optional(out, |w| w == "ровно");
            out[jump] = Op::Jump(out.len());
            out.push(Op::Split(start, out.len() + 1));
        }
        // Любые слова, но как можно меньше
        _ => {
            out.push(Op::Is(|_| true));
            out.push(Op::Split(out.len() + 1, start));
        }
    }
}

/// Память сопоставления: одна на фразу, чтобы не выделять её для каждого из сотен шаблонов.
#[derive(Default)]
struct Scratch {
    seen: Vec<u64>,
    jobs: Vec<Job>,
    spans: Vec<Option<(usize, usize)>>,
}

enum Job {
    Try(usize, usize),
    Restore(usize, Option<(usize, usize)>),
}

/// Проходит программу по всем словам; границы слотов остаются в `scratch.spans`.
fn run_program(program: &[Op], slots: usize, words: &[String], scratch: &mut Scratch) -> bool {
    // Дважды в одно место с тем же словом не заходим: первый заход уже не дошёл до конца
    let width = words.len() + 1;
    scratch.seen.clear();
    scratch.seen.resize((program.len() * width).div_ceil(64), 0);
    scratch.spans.clear();
    scratch.spans.resize(slots, None);
    scratch.jobs.clear();
    scratch.jobs.push(Job::Try(0, 0));
    while let Some(job) = scratch.jobs.pop() {
        let (mut pc, mut at) = match job {
            Job::Try(pc, at) => (pc, at),
            Job::Restore(slot, old) => {
                scratch.spans[slot] = old;
                continue;
            }
        };
        loop {
            let bit = pc * width + at;
            if scratch.seen[bit / 64] & (1 << (bit % 64)) != 0 {
                break;
            }
            scratch.seen[bit / 64] |= 1 << (bit % 64);
            match &program[pc] {
                Op::Word(word) if words.get(at).is_some_and(|w| **w == **word) => (pc, at) = (pc + 1, at + 1),
                Op::Is(test) if words.get(at).is_some_and(|w| test(w)) => (pc, at) = (pc + 1, at + 1),
                Op::Word(_) | Op::Is(_) => break,
                Op::Split(first, second) => {
                    scratch.jobs.push(Job::Try(*second, at));
                    pc = *first;
                }
                Op::Jump(to) => pc = *to,
                Op::Open(slot) => {
                    scratch.jobs.push(Job::Restore(*slot, scratch.spans[*slot]));
                    scratch.spans[*slot] = Some((at, at));
                    pc += 1;
                }
                Op::Close(slot) => {
                    let old = scratch.spans[*slot];
                    scratch.jobs.push(Job::Restore(*slot, old));
                    scratch.spans[*slot] = old.map(|(from, _)| (from, at));
                    pc += 1;
                }
                Op::End if at == words.len() => return true,
                Op::End => break,
            }
        }
    }
    false
}

// --- фраза ------------------------------------------------------------------

/// Разобранный ввод: слова для сопоставления и их место в исходном тексте.
#[derive(Clone, Debug)]
pub struct Phrase {
    text: Arc<[char]>,
    pub tokens: Vec<Token>,
}

impl Phrase {
    pub fn parse(text: &str) -> Phrase {
        let text: Arc<[char]> = text.chars().collect();
        let mut tokens = tokenize_chars(&text);
        tokens.retain(|t| !POLITE.contains(&t.word.as_str()));
        let tokens = digitize(tokens);
        // Слова-паразиты убираем только по краям, чтобы не портить свободный текст.
        let filler = |t: &Token| FILLERS.contains(&t.word.as_str());
        let from = tokens.iter().position(|t| !filler(t)).unwrap_or(tokens.len());
        let to = tokens.iter().rposition(|t| !filler(t)).map_or(from, |i| i + 1);
        Phrase { text, tokens: tokens[from..to].to_vec() }
    }

    pub fn words(&self) -> Vec<&str> {
        self.tokens.iter().map(|t| t.word.as_str()).collect()
    }

    pub fn joined(&self) -> String {
        self.words().join(" ")
    }

    fn part(&self, from: usize, to: usize) -> Phrase {
        Phrase { text: self.text.clone(), tokens: self.tokens[from..to].to_vec() }
    }

    /// Исходный текст вместе с регистром и пунктуацией.
    pub fn raw(&self) -> String {
        let (Some(first), Some(last)) = (self.tokens.first(), self.tokens.last()) else { return String::new() };
        let tail = self.text[last.end..].iter().take_while(|c| "!?.…)»\"".contains(**c)).count();
        self.text[first.start..last.end + tail].iter().collect()
    }
}

/// Что попало в слот.
#[derive(Clone, Debug)]
pub enum Value {
    Number(i64),
    Duration(i64),
    Time(NaiveDateTime),
    Text(String),
    Item(Arc<Item>),
}

/// Значение слота и уверенность от 0 до 1.
pub type Resolver = Box<dyn Fn(&Phrase) -> Option<(Value, f64)> + Send + Sync>;

fn text_value(p: &Phrase) -> Option<(Value, f64)> {
    let raw = p.raw().trim().to_string();
    (!raw.is_empty()).then_some((Value::Text(raw), 0.75))
}

fn base_resolvers(now: fn() -> NaiveDateTime) -> HashMap<String, Resolver> {
    let mut out: HashMap<String, Resolver> = HashMap::new();
    let mut add = |name: &str, f: Resolver| out.insert(name.to_string(), f);
    add("n", Box::new(|p| p.tokens[0].word.parse().ok().map(|n| (Value::Number(n), 1.0))));
    add("ord", Box::new(|p| ordinal(&p.tokens[0].word).filter(|n| *n != 0).map(|n| (Value::Number(n), 1.0))));
    add("duration", Box::new(|p| parse_duration(&p.words()).filter(|n| *n != 0).map(|n| (Value::Duration(n), 1.0))));
    add("time", Box::new(move |p| parse_time(&p.words(), now(), false).map(|t| (Value::Time(t), 1.0))));
    add("wake", Box::new(move |p| parse_time(&p.words(), now(), true).map(|t| (Value::Time(t), 1.0))));
    for name in ["text", "word", "city"] {
        add(name, Box::new(text_value));
    }
    out
}

// --- сопоставление ----------------------------------------------------------

/// «скажи, какая погода», «можешь открыть ютуб»: без вступления это обычная команда
const LEAD_IN: &[&str] = &[
    "скажи", "подскажи", "можешь", "можно", "хочу", "я", "мне", "надо", "нужно", "ты", "бы", "теперь", "еще", "сейчас",
    "быстро", "срочно", "тогда",
];

const CONNECTORS: &[&[&str]] = &[
    &["а", "затем"], &["и", "затем"], &["а", "потом"], &["и", "потом"], &["после", "этого"], &["затем"], &["потом"], &["и"],
    &["а", "также"],
];

#[derive(Clone, Debug)]
pub struct Match {
    pub command: Arc<Command>,
    pub slots: Vec<(String, Value)>,
    pub score: f64,
    pub template: String,
}

impl Match {
    pub fn slot(&self, name: &str) -> Option<&Value> {
        self.slots.iter().find(|(n, _)| n == name).map(|(_, v)| v)
    }
}

pub struct Matcher {
    resolvers: HashMap<String, Resolver>,
    entries: Vec<(Template, Arc<Command>)>,
    vocab: BTreeSet<String>,
}

type Solved = HashMap<(usize, String), Option<Vec<Match>>>;

impl Matcher {
    pub fn new(now: fn() -> NaiveDateTime, extra: impl IntoIterator<Item = (String, Resolver)>) -> Self {
        let mut resolvers = base_resolvers(now);
        resolvers.extend(extra);
        Matcher { resolvers, entries: Vec::new(), vocab: BTreeSet::new() }
    }

    pub fn add(&mut self, template: Template, command: Arc<Command>) -> Result<(), TemplateError> {
        if let Some(slot) = template.slots.iter().find(|s| !self.resolvers.contains_key(*s)) {
            return Err(TemplateError(format!("неизвестный слот {{{slot}}} в «{}»", template.source)));
        }
        self.vocab.extend(template.literals.iter().filter(|w| w.chars().count() > 3).cloned());
        self.entries.push((template, command));
        Ok(())
    }

    fn match_words(&self, phrase: &Phrase, words: &[String]) -> Option<Match> {
        if words.is_empty() {
            return None;
        }
        let mut best: Option<Match> = None;
        let mut scratch = Scratch::default();
        for (template, command) in &self.entries {
            let bonus = template.weight.min(60) as f64 + f64::from(command.priority);
            if best.as_ref().is_some_and(|b| 100.0 + bonus <= b.score) {
                continue; // даже при полной уверенности не обгонит найденное
            }
            for program in &template.programs {
                if !run_program(program, template.slots.len(), words, &mut scratch) {
                    continue;
                }
                let mut slots = Vec::new();
                let mut quality: f64 = 1.0;
                let resolved = template.slots.iter().zip(&scratch.spans).all(|(name, span)| {
                    let Some((from, to)) = *span else { return true }; // слот внутри необязательной части
                    let Some((value, sure)) = self.resolvers[name](&phrase.part(from, to)) else { return false };
                    slots.push((name.clone(), value));
                    quality = quality.min(sure);
                    true
                });
                let score = quality * 100.0 + bonus;
                if resolved && best.as_ref().is_none_or(|b| score > b.score) {
                    best = Some(Match { command: command.clone(), slots, score, template: template.source.clone() });
                }
            }
        }
        best
    }

    pub fn find(&self, phrase: &Phrase, fuzzy: bool) -> Option<Match> {
        let words: Vec<String> = phrase.tokens.iter().map(|t| t.word.clone()).collect();
        let found = self.match_words(phrase, &words);
        if found.is_some() || !fuzzy {
            return found;
        }
        let fixed = self.correct(&words);
        if fixed == words { None } else { self.match_words(phrase, &fixed) }
    }

    /// Подтягивает расслышанное с ошибкой слово к ближайшему из словаря команд.
    fn correct(&self, words: &[String]) -> Vec<String> {
        words
            .iter()
            .map(|word| {
                let said = chars(word);
                if said.len() < 4 || self.vocab.contains(word) || is_digits(word) {
                    return word.clone();
                }
                let limit = if said.len() < 6 { 1 } else { 2 };
                self.vocab
                    .iter()
                    .filter_map(|known| {
                        let name = chars(known);
                        let far = distance(&said, &name);
                        let prefix = said.iter().zip(&name).take_while(|(a, b)| a == b).count();
                        (far <= limit).then_some(((far, std::cmp::Reverse(prefix)), known))
                    })
                    .min()
                    .map_or_else(|| word.clone(), |(_, known)| known.clone())
            })
            .collect()
    }

    // Несколько команд в одной фразе

    fn cuts(words: &[&str]) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < words.len() {
            match CONNECTORS.iter().find(|c| words[i..].starts_with(c)) {
                Some(c) => {
                    out.push((i, i + c.len()));
                    i += c.len();
                }
                None => i += 1,
            }
        }
        out
    }

    /// Одна или несколько команд; пустой список — ничего не поняли.
    pub fn parse(&self, phrase: &Phrase) -> Vec<Match> {
        let words = phrase.words();
        let cuts = Self::cuts(&words);
        let mut whole = self.find(phrase, false);
        if whole.as_ref().is_some_and(|m| cuts.is_empty() || m.slot("text").is_none()) {
            return whole.into_iter().collect();
        }
        // «напечатай привет и пока»: разделить не выйдет, и весь хвост останется текстом.
        if !cuts.is_empty() {
            let mut solved = Solved::new();
            if let Some(split) = self.solve(phrase, &cuts, 0, "", &mut solved).filter(|m| m.len() > 1) {
                return split;
            }
        }
        if whole.is_none() {
            whole = self.find(phrase, true);
        }
        if whole.is_none() && words.len() > 1 && LEAD_IN.contains(&words[0]) {
            return self.parse(&phrase.part(1, words.len()));
        }
        whole.into_iter().collect()
    }

    fn solve(&self, phrase: &Phrase, cuts: &[(usize, usize)], start: usize, verb: &str, solved: &mut Solved) -> Option<Vec<Match>> {
        let key = (start, verb.to_string());
        if let Some(known) = solved.get(&key) {
            return known.clone();
        }
        let total = phrase.tokens.len();
        let mut answer = None;
        for &(end, next) in cuts.iter().filter(|c| c.0 > start).chain([&(total, total)]) {
            let part = phrase.part(start, end);
            if part.tokens.is_empty() {
                continue;
            }
            let mut found = self.find(&part, true);
            if found.is_none() && !verb.is_empty() {
                // «открой телеграм и ютуб» — глагол переносим на вторую часть
                let mut carried = part.clone();
                carried.tokens.insert(0, Token { word: verb.to_string(), start: 0, end: 0 });
                found = self.find(&carried, true);
            }
            let Some(found) = found else { continue };
            if next < total && found.slot("text").is_some() {
                continue;
            }
            if end == total {
                answer = Some(vec![found]);
                break;
            }
            let carry = if found.slots.is_empty() { verb.to_string() } else { part.tokens[0].word.clone() };
            if let Some(rest) = self.solve(phrase, cuts, next, &carry, solved) {
                answer = Some([vec![found], rest].concat());
                break;
            }
        }
        solved.insert(key, answer.clone());
        answer
    }
}
