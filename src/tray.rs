//! Значок в области уведомлений и его меню: протоколы StatusNotifierItem и dbusmenu.

use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::json;

use crate::dbus::{self, Arg, Kind, Listener, Message};
use crate::engine::Assistant;
use crate::sys::{Res, thread};

const WATCHER: dbus::Place = ("org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher");
const ITEM: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const PROPS: &str = "org.freedesktop.DBus.Properties";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";

/// Строки меню: номер и подпись; пустая подпись — черта.
const LINES: &[(i32, &str)] = &[(OPEN, "Открыть"), (TALK, "Говорить"), (MIC, "Слушать микрофон"), (STOP, "Остановить"), (5, ""), (QUIT, "Выйти")];
const OPEN: i32 = 1;
const TALK: i32 = 2;
const MIC: i32 = 3;
const STOP: i32 = 4;
const QUIT: i32 = 6;

pub struct Tray {
    listener: Arc<Listener>,
}

struct State {
    a: Weak<Assistant>,
    quit: Box<dyn Fn() + Send + Sync>,
}

impl State {
    fn mic(&self) -> bool {
        self.a.upgrade().is_some_and(|a| a.voice.get().is_some() && a.settings.flag("voice.enabled"))
    }

    fn click(self: &Arc<Self>, line: i32) {
        let Some(a) = self.a.upgrade() else { return };
        let me = self.clone();
        // Поток шины должен сразу отвечать дальше
        thread("tray", move || match line {
            OPEN => a.show(),
            TALK => a.hotkey("listen", ""),
            MIC => a.update_settings(json!({"voice": {"enabled": !me.mic()}})),
            STOP => a.stop_everything(),
            QUIT => (me.quit)(),
            _ => {}
        });
    }

    fn property(&self, iface: &str, name: &str) -> Option<Arg> {
        Some(match (iface, name) {
            (ITEM, "Category") => "ApplicationStatus".into(),
            (ITEM, "Id") => crate::window::APP_ID.into(),
            (ITEM, "Title") => "Jarvis".into(),
            (ITEM, "Status") => "Active".into(),
            (ITEM, "WindowId") => Arg::I32(0),
            (ITEM, "IconName" | "OverlayIconName" | "AttentionIconName" | "IconThemePath") => "".into(),
            (ITEM, "IconPixmap") => pixmaps(self.mic()),
            (ITEM, "OverlayIconPixmap" | "AttentionIconPixmap") => Arg::Array("(iiay)".into(), Vec::new()),
            (ITEM, "ToolTip") => {
                let state = if self.mic() { "Слушаю" } else { "Микрофон выключен" };
                Arg::Struct(vec!["".into(), Arg::Array("(iiay)".into(), Vec::new()), "Jarvis".into(), state.into()])
            }
            (ITEM, "ItemIsMenu") => false.into(),
            (ITEM, "Menu") => Arg::Path(MENU_PATH.into()),
            (MENU, "Version") => 3u32.into(),
            (MENU, "Status") => "normal".into(),
            (MENU, "TextDirection") => "ltr".into(),
            (MENU, "IconThemePath") => Arg::strings([]),
            _ => return None,
        })
    }

    fn all(&self, iface: &str) -> Arg {
        let names: &[&str] = if iface == ITEM {
            &["Category", "Id", "Title", "Status", "WindowId", "IconName", "IconPixmap", "OverlayIconName", "OverlayIconPixmap", "AttentionIconName",
              "AttentionIconPixmap", "ToolTip", "ItemIsMenu", "Menu", "IconThemePath"]
        } else {
            &["Version", "Status", "TextDirection", "IconThemePath"]
        };
        Arg::dict(names.iter().filter_map(|n| Some((*n, self.property(iface, n)?))))
    }

    fn line(&self, id: i32) -> Arg {
        let voice = self.a.upgrade().is_some_and(|a| a.voice.get().is_some());
        let Some((_, title)) = LINES.iter().find(|l| l.0 == id) else {
            return Arg::dict([("children-display", "submenu".into())]);
        };
        if title.is_empty() {
            return Arg::dict([("type", "separator".into())]);
        }
        let mut props = vec![("label", Arg::from(*title)), ("enabled", true.into()), ("visible", (voice || !matches!(id, TALK | MIC)).into())];
        if id == MIC {
            props.extend([("toggle-type", "checkmark".into()), ("toggle-state", Arg::I32(self.mic().into()))]);
        }
        Arg::dict(props)
    }

    fn answer(self: &Arc<Self>, msg: &Message) -> Option<Vec<Arg>> {
        let arg = |i: usize| msg.body.get(i).cloned().unwrap_or(Arg::I32(0));
        Some(match (msg.iface.as_str(), msg.member.as_str()) {
            (PROPS, "Get") => vec![Arg::Var(Box::new(self.property(arg(0).str(), arg(1).str())?))],
            (PROPS, "GetAll") => vec![self.all(arg(0).str())],
            (ITEM, "Activate" | "SecondaryActivate") => {
                self.click(if msg.member == "Activate" { OPEN } else { TALK });
                vec![]
            }
            (ITEM, _) => vec![],
            (MENU, "GetLayout") => {
                let node = |id: i32, children: Vec<Arg>| Arg::Struct(vec![Arg::I32(id), self.line(id), Arg::Array("v".into(), children)]);
                let parent = arg(0).int() as i32;
                let children = if parent == 0 { LINES.iter().map(|l| Arg::Var(Box::new(node(l.0, Vec::new())))).collect() } else { Vec::new() };
                vec![1u32.into(), node(parent, children)]
            }
            (MENU, "GetGroupProperties") => {
                let wanted: Vec<i32> = arg(0).items().iter().map(|i| i.int() as i32).collect();
                let wanted = if wanted.is_empty() { LINES.iter().map(|l| l.0).collect() } else { wanted };
                vec![Arg::Array("(ia{sv})".into(), wanted.iter().map(|id| Arg::Struct(vec![Arg::I32(*id), self.line(*id)])).collect())]
            }
            (MENU, "GetProperty") => vec![Arg::Var(Box::new(self.line(arg(0).int() as i32).at(arg(1).str())?.plain().clone()))],
            (MENU, "Event") => {
                if arg(1).str() == "clicked" {
                    self.click(arg(0).int() as i32);
                }
                vec![]
            }
            (MENU, "EventGroup") => {
                for event in arg(0).items() {
                    if let [id, kind, ..] = event.items()
                        && kind.str() == "clicked"
                    {
                        self.click(id.int() as i32);
                    }
                }
                vec![Arg::Array("i".into(), Vec::new())]
            }
            (MENU, "AboutToShow") => vec![true.into()], // галочка микрофона могла измениться
            (MENU, "AboutToShowGroup") => vec![Arg::Array("i".into(), Vec::new()), Arg::Array("i".into(), Vec::new())],
            ("org.freedesktop.DBus.Peer", "Ping") => vec![],
            _ => return None,
        })
    }
}

impl Tray {
    pub fn start(a: &Arc<Assistant>, quit: impl Fn() + Send + Sync + 'static) -> Res<Tray> {
        let state = Arc::new(State { a: Arc::downgrade(a), quit: Box::new(quit) });
        let name = format!("{ITEM}-{}-1", std::process::id());
        let own: Arc<Mutex<Option<Weak<Listener>>>> = Arc::default();
        let (inside, item) = (own.clone(), name.clone());
        let listener = Listener::start(&[dbus::owner_changed(WATCHER.0)], Box::new(move |msg| {
            if msg.kind == Kind::Signal {
                // Панель перезапустилась: значок надо показать ей заново
                let appeared = msg.member == "NameOwnerChanged" && msg.body.get(2).is_some_and(|owner| !owner.str().is_empty());
                if appeared && inside.lock().unwrap().as_ref().and_then(Weak::upgrade).is_some() {
                    let item = item.clone();
                    thread("tray", move || register(&item));
                }
                return None;
            }
            state.answer(msg)
        }))?;
        let listener = Arc::new(listener);
        *own.lock().unwrap() = Some(Arc::downgrade(&listener));
        listener.own(&name)?;
        thread("tray", move || register(&name));
        let changed = Arc::downgrade(&listener);
        a.listen_events(move |kind, _| {
            if kind == "settings"
                && let Some(listener) = changed.upgrade()
            {
                listener.signal(ITEM_PATH, ITEM, "NewIcon", &[]);
                listener.signal(ITEM_PATH, ITEM, "NewToolTip", &[]);
                listener.signal(MENU_PATH, MENU, "LayoutUpdated", &[2u32.into(), Arg::I32(0)]);
            }
        });
        Ok(Tray { listener })
    }

    pub fn close(&self) {
        self.listener.close();
    }
}

/// Панель при входе в систему может появиться позже нас: тогда сработает сигнал о её запуске.
fn register(name: &str) {
    std::thread::sleep(Duration::from_millis(100));
    if dbus::available(WATCHER.0)
        && let Err(e) = dbus::call(WATCHER, "RegisterStatusNotifierItem", &[name.into()])
    {
        debug!("значок не показан: {}", e.0);
    }
}

/// Картинки значка: пять столбиков, как на логотипе. Без микрофона — серые.
fn pixmaps(on: bool) -> Arg {
    let color = if on { [255, 0xf2, 0xb1, 0x4c] } else { [255, 0x9a, 0x9d, 0xa6] };
    let one = |size: i32| {
        let side = size as f32 / 128.0;
        // Столбики логотипа: левый край, верх, ширина, высота
        let bars = [(12.0, 50.0, 14.0, 28.0), (34.0, 30.0, 14.0, 68.0), (56.0, 10.0, 16.0, 108.0), (80.0, 34.0, 14.0, 60.0), (102.0, 52.0, 14.0, 24.0)];
        let mut data = Vec::with_capacity((size * size * 4) as usize);
        for y in 0..size {
            for x in 0..size {
                let (px, py) = ((x as f32 + 0.5) / side, (y as f32 + 0.5) / side);
                // Расстояние до столбика со скруглёнными концами даёт сглаженный край
                let cover = bars.iter().map(|(left, top, w, h)| {
                    let r: f32 = w / 2.0;
                    let (cx, cy) = (left + r, py.clamp(top + r, top + h - r));
                    ((r - (px - cx).hypot(py - cy)) * side + 0.5).clamp(0.0, 1.0)
                });
                let alpha = cover.fold(0.0, f32::max);
                data.extend([(alpha * 255.0) as u8, color[1], color[2], color[3]].map(Arg::Byte));
            }
        }
        Arg::Struct(vec![Arg::I32(size), Arg::I32(size), Arg::Array("y".into(), data)])
    };
    Arg::Array("(iiay)".into(), [22, 32, 48, 64].map(one).into())
}
