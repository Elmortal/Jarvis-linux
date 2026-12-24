//! Что можно открыть: установленные программы, игры, сайты, папки.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use regex::Regex;
use serde_json::{Value as Json, json};

use crate::nlu::{Phrase, Resolver, Sounded, Value};
use crate::sys::{Fail, Res, env, finish, has, home, spawn, split_command};

const THRESHOLD: f64 = 0.8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    App,
    Game,
    Site,
    Folder,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::App, Kind::Game, Kind::Site, Kind::Folder];

    pub fn name(self) -> &'static str {
        match self {
            Kind::App => "app",
            Kind::Game => "game",
            Kind::Site => "site",
            Kind::Folder => "folder",
        }
    }
}

/// Как называют программу, сайт или игру.
#[derive(Clone, Debug)]
pub struct Name {
    pub text: String,
    sounded: Sounded,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub id: String,
    pub title: String,
    /// Команда, адрес или путь.
    pub target: String,
    pub names: Vec<Name>,
    pub icon: String,
    pub terminal: bool,
    pub process: String,
    pub categories: String,
}

impl Item {
    pub fn new(kind: Kind, id: &str, title: &str, target: &str, names: impl IntoIterator<Item = impl Into<String>>) -> Item {
        let mut item = Item {
            kind,
            id: id.into(),
            title: title.into(),
            target: target.into(),
            names: Vec::new(),
            icon: String::new(),
            terminal: false,
            process: String::new(),
            categories: String::new(),
        };
        item.call(names);
        item
    }

    /// Добавляет названия; повторы пропускает.
    fn call(&mut self, names: impl IntoIterator<Item = impl Into<String>>) {
        for text in names.into_iter().map(Into::into) {
            if !text.is_empty() && !self.names.iter().any(|n| n.text == text) {
                self.names.push(Name { sounded: Sounded::new(&text), text });
            }
        }
    }

    fn score(&self, query: &Sounded) -> f64 {
        self.names.iter().map(|name| query.score(&name.sounded)).fold(0.0, f64::max)
    }

    fn has_category(&self, category: &str) -> bool {
        !category.is_empty() && self.categories.split(';').any(|c| c == category)
    }

    pub fn public(&self) -> Json {
        let names: Vec<&str> = self.names.iter().take(6).map(|n| n.text.as_str()).collect();
        json!({"kind": self.kind.name(), "id": self.id, "title": self.title, "names": names, "icon": self.icon})
    }
}

type Table = IndexMap<String, Item>;
/// Название → как его произносят.
pub type Spoken = IndexMap<String, Vec<String>>;

// --- программы --------------------------------------------------------------

pub fn data_dirs() -> Vec<PathBuf> {
    let user = env("XDG_DATA_HOME").map_or_else(|| home().join(".local/share"), PathBuf::from);
    let system = env("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut out: IndexSet<PathBuf> = [user.clone()].into();
    out.extend(system.split(':').filter(|p| !p.is_empty()).map(PathBuf::from));
    out.extend([
        user.join("flatpak/exports/share"),
        "/var/lib/flatpak/exports/share".into(),
        "/var/lib/snapd/desktop".into(),
        home().join(".nix-profile/share"),
        "/run/current-system/sw/share".into(),
    ]);
    out.into_iter().collect()
}

/// Встречается ли `word` в `text` отдельным куском: «code» не должен цепляться к «vscode-insiders» посреди слова.
fn whole_part(text: &str, word: &str) -> bool {
    let border = |c: Option<char>| c.is_none_or(|c| "._-".contains(c));
    text.match_indices(word)
        .any(|(at, _)| border(text[..at].chars().next_back()) && border(text[at + word.len()..].chars().next()))
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

pub fn parse_desktop(path: &Path, app_id: &str, spoken: &Spoken) -> Option<Item> {
    static FIELD_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*%[a-zA-Z]").unwrap());
    let text = std::fs::read_to_string(path).ok()?;
    let mut entry: IndexMap<&str, &str> = IndexMap::new();
    let mut inside = false;
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with(['#', ';'])) {
        if line.starts_with('[') {
            inside = line == "[Desktop Entry]";
        } else if let Some((key, value)) = line.split_once('=').filter(|_| inside) {
            entry.insert(key.trim_end(), value.trim_start());
        }
    }
    let get = |key: &str| entry.get(key).copied().unwrap_or("");
    let yes = |key: &str| get(key).eq_ignore_ascii_case("true");
    if !entry.contains_key("Exec") || !matches!(get("Type"), "" | "Application") || yes("NoDisplay") || yes("Hidden") {
        return None;
    }
    let title = [get("Name[ru]"), get("Name"), app_id].into_iter().find(|t| !t.is_empty())?;
    let command = FIELD_CODE.replace_all(get("Exec"), "").replace("%%", "%").trim().to_string();
    let argv = split_command(&command)?;
    let process = argv.iter().filter(|a| !a.contains('=')).map(|a| base_name(a)).find(|name| !matches!(*name, "env" | "sh"));
    let kind = if get("Categories").split(';').any(|c| c == "Game") { Kind::Game } else { Kind::App };

    let mut item = Item::new(kind, app_id, title, &command, [title, get("Name"), get("GenericName[ru]"), get("StartupWMClass")]);
    let low = app_id.to_lowercase();
    for (_, words) in spoken.iter().filter(|(key, _)| whole_part(&low, &key.to_lowercase())) {
        item.call(words);
    }
    item.icon = get("Icon").into();
    item.terminal = yes("Terminal");
    item.process = process.filter(|p| !p.contains("flatpak")).unwrap_or("").into();
    item.categories = get("Categories").into();
    Some(item)
}

fn desktop_files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        // Ссылки на папки не обходим: они могут вести по кругу
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            desktop_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "desktop") {
            out.push(path);
        }
    }
}

fn find_apps(spoken: &Spoken) -> Table {
    let mut apps = Table::new();
    for base in data_dirs() {
        let folder = base.join("applications");
        let mut files = Vec::new();
        desktop_files(&folder, &mut files);
        files.sort();
        for path in files {
            let relative = path.strip_prefix(&folder).unwrap_or(&path).with_extension("");
            let id = relative.to_string_lossy().replace('/', "-");
            // Файл пользователя важнее системного
            if !apps.contains_key(&id)
                && let Some(item) = parse_desktop(&path, &id, spoken)
            {
                apps.insert(id, item);
            }
        }
    }
    apps
}

const SETTINGS_APPS: &[&str] = &[
    "org.gnome.Settings", "gnome-control-center", "systemsettings", "cinnamon-settings", "xfce-settings-manager",
    "mate-control-center", "lxqt-config",
];

/// Общие слова → категория из меню; для настроек — известные программы, категории у них разные.
const GENERIC: &[(&[&str], &str)] = &[
    (&["браузер", "интернет", "браузера"], "WebBrowser"),
    (&["терминал", "консоль", "командную строку", "терминала"], "TerminalEmulator"),
    (&["проводник", "файлы", "файловый менеджер", "проводника"], "FileManager"),
    (&["настройки", "параметры", "настройки системы", "панель управления"], ""),
    (&["почту", "почта", "почтовый клиент"], "Email"),
];

/// «Открой браузер» — это браузер по умолчанию, а не слово из названия.
fn name_defaults(apps: &mut Table) {
    let default = if has("xdg-settings") {
        finish(&["xdg-settings", "get", "default-web-browser"], None, Duration::from_secs(3)).map_or(String::new(), |d| d.out)
    } else {
        String::new()
    };
    let default = default.trim().trim_end_matches(".desktop");
    let is_settings = |id: &str| SETTINGS_APPS.iter().any(|s| id.ends_with(s)) || id.contains("cosmic") && id.ends_with("ettings");
    for (words, category) in GENERIC {
        let fits = apps.values_mut().filter(|i| if category.is_empty() { is_settings(&i.id) } else { i.has_category(category) });
        if let Some(item) = fits.min_by_key(|i| (i.id != default, i.title.chars().count())) {
            item.call(words.iter().copied());
        }
    }
}

/// Ищет картинку значка в темах; размер и формат — что подойдёт браузеру.
pub fn icon_file(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        let path = PathBuf::from(name);
        return (path.extension().is_some_and(|e| e == "png" || e == "svg") && path.is_file()).then_some(path);
    }
    let sizes = ["scalable", "128x128", "96x96", "64x64", "48x48", "256x256", "512x512", "32x32"];
    data_dirs().into_iter().find_map(|base| {
        let themed = sizes.iter().map(|size| base.join("icons/hicolor").join(size).join("apps"));
        themed
            .chain([base.join("pixmaps")])
            .flat_map(|dir| [dir.join(format!("{name}.svg")), dir.join(format!("{name}.png"))])
            .find(|path| path.is_file())
    })
}

// --- игры -------------------------------------------------------------------

/// Как произносят популярные игры. Ключ ищется в названии игры в нижнем регистре.
const GAME_NAMES: &[(&str, &[&str])] = &[
    ("counter-strike 2", &["кс", "кс 2", "контра", "каэс", "контер страйк", "кс го"]),
    ("counter-strike", &["контра", "контер страйк"]),
    ("dota 2", &["дота", "дота 2", "доту", "доту 2"]),
    ("grand theft auto", &["гта", "гта 5", "джи ти эй"]),
    ("cyberpunk", &["киберпанк"]),
    ("witcher 3", &["ведьмак", "ведьмак 3", "ведьмака"]),
    ("stalker", &["сталкер"]),
    ("s.t.a.l.k.e.r.", &["сталкер", "сталкера"]),
    ("elden ring", &["элден ринг"]),
    ("baldur's gate 3", &["балдурс гейт", "врата балдура"]),
    ("red dead", &["рдр", "ред дед", "рдр 2"]),
    ("terraria", &["террария", "террарию"]),
    ("stardew", &["стардью", "стардью вэлли"]),
    ("rust", &["раст"]),
    ("pubg", &["пабг", "пубг"]),
    ("apex", &["апекс"]),
    ("team fortress", &["тимка", "тим фортресс"]),
    ("left 4 dead", &["лефт фо дед", "лефт 4 дед"]),
    ("garry's mod", &["гаррис мод", "гмод"]),
    ("portal", &["портал"]),
    ("half-life", &["халва", "халф лайф"]),
    ("hollow knight", &["холлоу найт"]),
    ("euro truck", &["евро трак", "етс", "дальнобойщики"]),
    ("factorio", &["факторио"]),
    ("rimworld", &["римворлд"]),
    ("civilization", &["цивилизация", "цива", "цивилизацию"]),
    ("warframe", &["варфрейм"]),
    ("war thunder", &["вар тандер", "тундра"]),
    ("helldivers", &["хеллдайверс"]),
    ("skyrim", &["скайрим"]),
    ("fallout", &["фоллаут", "фолаут"]),
    ("the sims", &["симс", "симсы"]),
    ("forza", &["форза"]),
    ("phasmophobia", &["фазмофобия", "фазма"]),
    ("dead by daylight", &["дбд", "дед бай дейлайт"]),
    ("overwatch", &["овервотч"]),
    ("hades", &["хейдес", "аид"]),
    ("resident evil", &["резидент", "резидент ивел"]),
    ("metro", &["метро"]),
    ("subnautica", &["сабнатика"]),
    ("valheim", &["вальхейм"]),
    ("no man's sky", &["ноу мэнс скай"]),
    ("sekiro", &["секиро"]),
    ("dark souls", &["дарк соулс", "дарк соулз"]),
    ("minecraft", &["майнкрафт", "майн"]),
    ("rocket league", &["рокет лига", "рокет лиг"]),
    ("among us", &["амонг ас"]),
    ("path of exile", &["пое", "пас оф экзайл"]),
    ("world of tanks", &["танки"]),
    ("deep rock", &["дип рок", "дип рок галактик"]),
];

fn game_names(title: &str) -> Vec<String> {
    let low = title.to_lowercase();
    let plain = low.replace('\'', "");
    let words: Vec<&str> = plain
        .split(|c: char| !(c.is_ascii_alphanumeric() || ('а'..='я').contains(&c)))
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "ii" => "2",
            "iii" => "3",
            "iv" => "4",
            "v" => "5",
            "vi" => "6",
            "vii" => "7",
            "viii" => "8",
            w => w,
        })
        .collect();
    let mut names = vec![title.to_string(), words.join(" ")];
    names.extend(title.split_once(':').map(|(head, _)| head.to_string()));
    for (_, spoken) in GAME_NAMES.iter().filter(|(key, _)| low.contains(key)) {
        names.extend(spoken.iter().map(|s| s.to_string()));
    }
    names
}

pub fn game(id: &str, title: &str, target: &str) -> Item {
    Item::new(Kind::Game, id, title, target, game_names(title))
}

fn read_lossy(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn find_games() -> Table {
    static LIBRARY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""path"\s+"([^"]+)""#).unwrap());
    static APP_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""appid"\s+"(\d+)""#).unwrap());
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""name"\s+"([^"]+)""#).unwrap());
    let mut games = Table::new();
    let mut seen = HashSet::new();
    let roots = [
        ".steam/steam",
        ".local/share/Steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        "snap/steam/common/.local/share/Steam",
    ];
    for root in roots.iter().map(|r| home().join(r)).filter(|r| r.is_dir()) {
        let list = read_lossy(&root.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        let libraries = LIBRARY.captures_iter(&list).map(|m| PathBuf::from(&m[1]));
        for library in [root].into_iter().chain(libraries) {
            let Ok(apps) = library.join("steamapps").canonicalize() else { continue };
            if !seen.insert(apps.clone()) {
                continue;
            }
            let mut manifests: Vec<PathBuf> = std::fs::read_dir(&apps).into_iter().flatten().flatten().map(|e| e.path()).collect();
            manifests.retain(|p| base_name(&p.to_string_lossy()).starts_with("appmanifest_") && p.extension().is_some_and(|e| e == "acf"));
            manifests.sort();
            for text in manifests.iter().filter_map(|p| read_lossy(p)) {
                let (Some(id), Some(name)) = (APP_ID.captures(&text), NAME.captures(&text)) else { continue };
                let service = ["Proton", "Steam Linux Runtime", "Steamworks", "SteamVR"];
                if service.iter().any(|s| name[1].starts_with(s)) {
                    continue;
                }
                let key = format!("steam-{}", &id[1]);
                games.insert(key.clone(), game(&key, &name[1], &format!("steam://rungameid/{}", &id[1])));
            }
        }
    }
    for (id, name) in lutris(&home().join(".local/share/lutris/pga.db")) {
        let key = format!("lutris-{id}");
        games.insert(key.clone(), game(&key, &name, &format!("lutris:rungameid/{id}")));
    }
    games
}

/// Установленные игры из базы Lutris. Библиотека SQLite есть почти в каждой системе; нет её — нет и списка.
fn lutris(db: &Path) -> Vec<(i64, String)> {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    type Row = extern "C" fn(*mut c_void, c_int, *mut *mut c_char, *mut *mut c_char) -> c_int;
    extern "C" fn row(out: *mut c_void, count: c_int, values: *mut *mut c_char, _: *mut *mut c_char) -> c_int {
        // SAFETY: SQLite передаёт count указателей на строки (или null), out — наш Vec, он жив весь запрос
        unsafe {
            let out = &mut *out.cast::<Vec<(i64, String)>>();
            let text = |i: usize| {
                let value = *values.add(i);
                (!value.is_null()).then(|| CStr::from_ptr(value).to_string_lossy().into_owned())
            };
            if count == 2
                && let (Some(id), Some(name)) = (text(0), text(1))
                && let Ok(id) = id.parse()
                && !name.is_empty()
            {
                out.push((id, name));
            }
        }
        0
    }
    let mut out: Vec<(i64, String)> = Vec::new();
    let Some(path) = db.to_str().filter(|_| db.is_file()).and_then(|p| CString::new(p).ok()) else { return out };
    // SAFETY: подписи функций взяты из sqlite3.h; база открывается только на чтение и закрывается здесь же
    unsafe {
        let lib = libc::dlopen(c"libsqlite3.so.0".as_ptr(), libc::RTLD_NOW);
        if lib.is_null() {
            return out;
        }
        let find = |name: &CStr| libc::dlsym(lib, name.as_ptr());
        let (open, exec, close) = (find(c"sqlite3_open_v2"), find(c"sqlite3_exec"), find(c"sqlite3_close"));
        if open.is_null() || exec.is_null() || close.is_null() {
            return out;
        }
        let open: extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int = std::mem::transmute(open);
        let exec: extern "C" fn(*mut c_void, *const c_char, Row, *mut c_void, *mut *mut c_char) -> c_int = std::mem::transmute(exec);
        let close: extern "C" fn(*mut c_void) -> c_int = std::mem::transmute(close);
        const READ_ONLY: c_int = 1;
        let mut handle = std::ptr::null_mut();
        if open(path.as_ptr(), &mut handle, READ_ONLY, std::ptr::null()) == 0 {
            let sql = c"SELECT id, name FROM games WHERE installed = 1";
            exec(handle, sql.as_ptr(), row, (&raw mut out).cast(), std::ptr::null_mut());
        }
        close(handle);
    }
    out
}

// --- папки ------------------------------------------------------------------

const FOLDERS: &[(&str, &str, &str, &[&str])] = &[
    ("DOWNLOAD", "Загрузки", "Downloads", &["загрузки", "папку загрузки", "скачанное", "загрузок"]),
    ("DOCUMENTS", "Документы", "Documents", &["документы", "папку документы", "документов"]),
    ("PICTURES", "Изображения", "Pictures", &["изображения", "картинки", "фотографии", "фото"]),
    ("MUSIC", "Папка с музыкой", "Music", &["папку с музыкой", "папку музыка"]),
    ("VIDEOS", "Видео", "Videos", &["папку с видео", "папку видео"]),
    ("DESKTOP", "Рабочий стол", "Desktop", &["папку рабочий стол", "папку рабочего стола"]),
];

/// Папки пользователя: где лежат загрузки, документы и остальное, записано в user-dirs.dirs.
pub fn user_dir(key: &str) -> Option<PathBuf> {
    let config = env("XDG_CONFIG_HOME").map_or_else(|| home().join(".config"), PathBuf::from);
    let text = std::fs::read_to_string(config.join("user-dirs.dirs")).ok()?;
    let start = format!("XDG_{key}_DIR=\"");
    let value = text.lines().find_map(|line| line.strip_prefix(&start)?.split('"').next())?;
    Some(PathBuf::from(value.replace("$HOME", &home().to_string_lossy())))
}

fn find_folders() -> Table {
    let names = ["домашнюю папку", "домашняя папка", "мои файлы"];
    let mut out = Table::from([("home".into(), Item::new(Kind::Folder, "home", "Домашняя папка", &home().to_string_lossy(), names))]);
    for (key, title, default, names) in FOLDERS {
        let path = user_dir(key).unwrap_or_else(|| home().join(default));
        if path != home() && path.is_dir() {
            let id = key.to_lowercase();
            out.insert(id.clone(), Item::new(Kind::Folder, &id, title, &path.to_string_lossy(), names.iter().copied()));
        }
    }
    out
}

/// Выдуманные программы для показа.
fn demo_tables(spoken: &Spoken) -> [Table; 4] {
    use crate::demo::{APPS, FOLDERS, GAMES};
    let app = |(id, title): &(&str, &str)| {
        let known = spoken.iter().filter(|(key, _)| id.to_lowercase().contains(&key.to_lowercase())).flat_map(|(_, words)| words);
        let mut item = Item::new(Kind::App, id, title, id, [title.to_string()].into_iter().chain(known.cloned()));
        item.call((*id == "firefox").then_some("браузер"));
        item.process = id.to_string();
        (id.to_string(), item)
    };
    let game = |(id, title): &(&str, &str)| {
        let key = format!("steam-{id}");
        (key.clone(), Item::new(Kind::Game, &key, title, &format!("steam://rungameid/{id}"), game_names(title)))
    };
    let folder = |(id, title, names): &(&str, &str, &[&str])| {
        (id.to_string(), Item::new(Kind::Folder, id, title, &format!("~/{title}"), names.iter().copied()))
    };
    let (sites, _) = crate::commands::builtin_names();
    let sites = Catalog::new(&sites, Spoken::new()).sites;
    [APPS.iter().map(app).collect(), GAMES.iter().map(game).collect(), sites, FOLDERS.iter().map(folder).collect()]
}

// --- каталог ----------------------------------------------------------------

#[derive(Default)]
struct Tables {
    /// Программы, игры, сайты, папки — в порядке `Kind::ALL`.
    all: [IndexMap<String, Arc<Item>>; 4],
    scanned: Option<Instant>,
}

pub struct Catalog {
    sites: Table,
    spoken: Spoken,
    aliases: RwLock<IndexMap<String, Vec<String>>>,
    tables: RwLock<Tables>,
}

impl Catalog {
    /// `sites` — название → адрес и как его произносят, `spoken` — id программы → как её произносят.
    pub fn new(sites: &Spoken, spoken: Spoken) -> Self {
        let sites = sites.iter().filter_map(|(title, about)| {
            let (url, names) = about.split_first()?;
            Some((title.clone(), Item::new(Kind::Site, title, title, url, [title].into_iter().chain(names))))
        });
        let catalog = Catalog { sites: sites.collect(), spoken, aliases: RwLock::default(), tables: RwLock::default() };
        catalog.publish([Table::new(), Table::new(), catalog.sites.clone(), Table::new()], None);
        catalog
    }

    pub fn set_aliases(&self, aliases: IndexMap<String, Vec<String>>) {
        *self.aliases.write().unwrap() = aliases;
    }

    pub fn scan(&self) {
        if crate::sys::demo() {
            return self.fill(demo_tables(&self.spoken));
        }
        let (mut apps, mut games) = (find_apps(&self.spoken), find_games());
        let from_menu: Vec<String> = apps.values().filter(|i| i.kind == Kind::Game).map(|i| i.id.clone()).collect();
        for id in from_menu {
            let Some(mut item) = apps.shift_remove(&id) else { continue };
            // Steam сам кладёт ярлыки игр в меню: оставляем один вариант
            if !item.target.contains("steam://rungameid/") {
                item.call(game_names(&item.title.clone()));
                games.insert(id, item);
            }
        }
        name_defaults(&mut apps);
        self.fill([apps, games, self.sites.clone(), find_folders()]);
    }

    /// Готовый набор вместо найденного на компьютере: для демонстрации и тестов.
    pub fn fill(&self, mut tables: [Table; 4]) {
        let aliases = self.aliases.read().unwrap();
        for table in &mut tables {
            for (id, words) in aliases.iter() {
                if let Some(item) = table.get_mut(id) {
                    let old = std::mem::take(&mut item.names);
                    item.call(words);
                    item.call(old.into_iter().map(|n| n.text));
                }
            }
        }
        self.publish(tables, Some(Instant::now()));
    }

    fn publish(&self, tables: [Table; 4], scanned: Option<Instant>) {
        let all = tables.map(|table| table.into_iter().map(|(id, item)| (id, Arc::new(item))).collect());
        *self.tables.write().unwrap() = Tables { all, scanned };
    }

    pub fn refresh(&self, max_age: Duration) {
        let scanned = self.tables.read().unwrap().scanned;
        if scanned.is_none_or(|at| at.elapsed() > max_age) {
            self.scan();
        }
    }

    pub fn get(&self, kind: Kind, id: &str) -> Option<Arc<Item>> {
        self.tables.read().unwrap().all[kind as usize].get(id).cloned()
    }

    pub fn items(&self, kinds: &[Kind]) -> Vec<Arc<Item>> {
        let tables = self.tables.read().unwrap();
        kinds.iter().flat_map(|kind| tables.all[*kind as usize].values().cloned()).collect()
    }

    /// Самое похожее название среди указанных видов и насколько оно похоже.
    pub fn find(&self, query: &str, kinds: &[Kind]) -> Option<(Arc<Item>, f64)> {
        let query = Sounded::new(query.trim());
        let tables = self.tables.read().unwrap();
        let mut best: Option<(&Arc<Item>, f64, f64)> = None;
        for kind in kinds {
            // Программа важнее сайта с тем же названием, поэтому у видов разный вес
            let bonus = match kind {
                Kind::App => 0.03,
                Kind::Folder | Kind::Game => 0.02,
                Kind::Site => 0.0,
            };
            for item in tables.all[*kind as usize].values() {
                let score = item.score(&query);
                let rank = score + bonus - item.title.chars().count() as f64 / 10000.0;
                if score >= THRESHOLD && best.is_none_or(|(_, _, top)| rank > top) {
                    best = Some((item, score, rank));
                }
            }
        }
        best.map(|(item, score, _)| (item.clone(), score))
    }

    pub fn resolver(self: &Arc<Self>, kinds: &'static [Kind]) -> Resolver {
        let catalog = self.clone();
        Box::new(move |phrase: &Phrase| {
            if phrase.tokens.len() > 5 {
                return None;
            }
            catalog.find(&phrase.joined(), kinds).map(|(item, score)| (Value::Item(item), score))
        })
    }
}

pub fn open(item: &Item) -> Res<()> {
    let target = item.target.as_str();
    let line = |tool: &str| vec![tool.to_string(), target.to_string()];
    if matches!(item.kind, Kind::Site | Kind::Folder) {
        return spawn(&line("xdg-open"));
    }
    if target.starts_with("steam://") {
        return spawn(&line(if has("steam") { "steam" } else { "xdg-open" }));
    }
    if target.starts_with("lutris:") {
        return spawn(&line("lutris"));
    }
    let argv = split_command(target).ok_or_else(|| Fail(format!("Не разобрал команду запуска «{}»", item.title)))?;
    if item.terminal { spawn(&terminal_command(argv)?) } else { spawn(&argv) }
}

pub fn terminal_command(argv: Vec<String>) -> Res<Vec<String>> {
    let terminals = [
        ("xdg-terminal-exec", ""), ("kitty", ""), ("foot", ""), ("alacritty", "-e"), ("ghostty", "-e"), ("ptyxis", "--"),
        ("kgx", "--"), ("gnome-terminal", "--"), ("konsole", "-e"), ("xfce4-terminal", "-x"), ("tilix", "-e"),
        ("wezterm", "start"), ("lxterminal", "-e"), ("x-terminal-emulator", "-e"), ("xterm", "-e"),
    ];
    let (tool, flag) = terminals.into_iter().find(|(tool, _)| has(tool)).ok_or(Fail("Не нашёл терминал".into()))?;
    Ok([tool, flag].into_iter().filter(|s| !s.is_empty()).map(String::from).chain(argv).collect())
}
