"""Окна и рабочие столы: X11 (EWMH), KDE, Hyprland, Sway/i3, niri, а в остальных — горячие клавиши."""

from __future__ import annotations

import json
import tempfile
import time
from pathlib import Path

from . import Fail, dbus, demo, demo_log, desktop, has, keys, run, wayland, x11

# --- KDE --------------------------------------------------------------------

_KWIN = {
    "close": "Window Close", "minimize": "Window Minimize", "maximize": "Window Maximize",
    "fullscreen": "Window Fullscreen", "show_desktop": "Show Desktop", "left": "Window Quick Tile Left",
    "right": "Window Quick Tile Right", "next_window": "Walk Through Windows", "overview": "Overview",
    "desktop_next": "Switch to Next Desktop", "desktop_prev": "Switch to Previous Desktop",
    "to_next_desktop": "Window to Next Desktop", "on_top": "Window Above Other Windows",
}


def _kwin(shortcut: str) -> None:
    dbus.call(
        "org.kde.kglobalaccel", "/component/kwin", "org.kde.kglobalaccel.Component", "invokeShortcut", "s", (shortcut,)
    )


def _kwin_script(query: str, act: str) -> None:
    """Ищет окно по названию программы и активирует или закрывает его."""
    code = f"""
const q = {json.dumps(query.lower())};
const list = workspace.windowList ? workspace.windowList() : workspace.clientList();
for (const w of list) {{
  if (!w.normalWindow) continue;
  const id = (w.resourceClass + " " + w.resourceName + " " + (w.desktopFileName || "")).toLowerCase();
  if (id.includes(q)) {{
    {'w.closeWindow();' if act == 'close' else 'w.minimized = false; if ("activeWindow" in workspace) workspace.activeWindow = w; else workspace.activeClient = w; break;'}
  }}
}}"""
    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as fh:
        fh.write(code)
    name = f"jarvis-{int(time.time() * 1000)}"
    try:
        body = dbus.call("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "loadScript", "ss", (fh.name, name))
        number = body[0]
        for path in (f"/Scripting/Script{number}", f"/{number}"):  # Plasma 6 и Plasma 5
            try:
                dbus.call("org.kde.KWin", path, "org.kde.kwin.Script", "run")
                break
            except Fail:
                continue
        time.sleep(0.2)
        dbus.call("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "unloadScript", "s", (name,))
    finally:
        Path(fh.name).unlink(missing_ok=True)


# --- X11 --------------------------------------------------------------------


class _Ewmh:
    def __init__(self):
        from Xlib import X
        from Xlib.display import Display
        from Xlib.protocol import event

        self.X, self.event = X, event
        self.d = Display()
        self.root = self.d.screen().root

    def atom(self, name: str) -> int:
        return self.d.intern_atom(name)

    def prop(self, win, name: str):
        got = win.get_full_property(self.atom(name), self.X.AnyPropertyType)
        return got.value if got else None

    def send(self, win, kind: str, *data: int) -> None:
        payload = (list(data) + [0] * 5)[:5]
        msg = self.event.ClientMessage(window=win, client_type=self.atom(kind), data=(32, payload))
        mask = self.X.SubstructureRedirectMask | self.X.SubstructureNotifyMask
        self.root.send_event(msg, event_mask=mask)
        self.d.sync()

    def active(self):
        ids = self.prop(self.root, "_NET_ACTIVE_WINDOW")
        if ids is None or not len(ids) or not ids[0]:
            raise Fail("Нет активного окна")
        return self.d.create_resource_object("window", ids[0])

    def windows(self) -> list[tuple[object, str]]:
        out = []
        for wid in self.prop(self.root, "_NET_CLIENT_LIST") or []:
            win = self.d.create_resource_object("window", wid)
            try:
                cls = " ".join(win.get_wm_class() or ())
                title = self.prop(win, "_NET_WM_NAME") or b""
            except Exception:
                continue
            out.append((win, f"{cls} {title.decode(errors='replace') if isinstance(title, bytes) else title}".lower()))
        return out

    def state(self, win, *atoms: str, action: int = 2) -> None:
        self.send(win, "_NET_WM_STATE", action, *(self.atom(a) for a in atoms), *([0] if len(atoms) == 1 else []), 1)

    def do(self, act: str, arg: int = 0) -> None:
        S = "_NET_WM_STATE_"
        if act == "show_desktop":
            now = self.prop(self.root, "_NET_SHOWING_DESKTOP")
            self.send(self.root, "_NET_SHOWING_DESKTOP", 0 if now is not None and len(now) and now[0] else 1)
        elif act in ("desktop", "desktop_next", "desktop_prev"):
            count = self.prop(self.root, "_NET_NUMBER_OF_DESKTOPS")[0]
            now = self.prop(self.root, "_NET_CURRENT_DESKTOP")[0]
            target = {"desktop": arg - 1, "desktop_next": (now + 1) % count, "desktop_prev": (now - 1) % count}[act]
            if not 0 <= target < count:
                raise Fail(f"Рабочих столов всего {count}")
            self.send(self.root, "_NET_CURRENT_DESKTOP", target, 0)
        else:
            win = self.active()
            if act == "close":
                self.send(win, "_NET_CLOSE_WINDOW", 0, 1)
            elif act == "minimize":
                self.send(win, "WM_CHANGE_STATE", 3)
            elif act == "maximize":
                self.state(win, S + "MAXIMIZED_VERT", S + "MAXIMIZED_HORZ")
            elif act == "fullscreen":
                self.state(win, S + "FULLSCREEN")
            elif act == "on_top":
                self.state(win, S + "ABOVE")
            else:
                raise Fail("not supported")


# --- общий вход -------------------------------------------------------------

# Действие → команда на Lua и она же в прежнем виде. С версии 0.57 Hyprland понимает только Lua
_HYPR = {
    "close": ("hl.dsp.window.close({})", "killactive"),
    "fullscreen": ('hl.dsp.window.fullscreen({ mode = "fullscreen" })', "fullscreen", "0"),
    "maximize": ('hl.dsp.window.fullscreen({ mode = "maximized" })', "fullscreen", "1"),
    "minimize": ('hl.dsp.window.move({ workspace = "special:minimized", follow = false })', "movetoworkspacesilent", "special:minimized"),
    "next_window": ("hl.dsp.window.cycle_next({})", "cyclenext"),
    "desktop_next": ('hl.dsp.focus({ workspace = "e+1" })', "workspace", "e+1"),
    "desktop_prev": ('hl.dsp.focus({ workspace = "e-1" })', "workspace", "e-1"),
    "left": ('hl.dsp.window.move({ direction = "left" })', "movewindow", "l"),
    "right": ('hl.dsp.window.move({ direction = "right" })', "movewindow", "r"),
    "on_top": ("hl.dsp.window.pin({})", "pin"),
    "float": ("hl.dsp.window.float({})", "togglefloating"),
    "to_next_desktop": ('hl.dsp.window.move({ workspace = "r+1" })', "movetoworkspace", "r+1"),
    "desktop": ('hl.dsp.focus({ workspace = "%s" })', "workspace", "%s"),
    "close_window": ('hl.dsp.window.close({ window = "address:%s" })', "closewindow", "address:%s"),
    "focus_window": ('hl.dsp.focus({ window = "address:%s" })', "focuswindow", "address:%s"),
    "exit": ("hl.dsp.exit()", "exit"),
}


def hypr(name: str, arg: object = "") -> None:
    lua, *old = (part.replace("%s", str(arg)) for part in _HYPR[name])
    reply = run("hyprctl", "dispatch", lua, check=False).strip()
    if "invalid dispatcher" in reply.lower():  # настройки ещё в старом формате
        reply = run("hyprctl", "dispatch", *old, check=False).strip()
    if not reply.startswith("ok") and not demo():
        raise Fail(f"Hyprland не выполнил команду: {reply.splitlines()[0] if reply else 'нет ответа'}")


_SWAY = {
    "close": "kill", "fullscreen": "fullscreen toggle", "minimize": "move scratchpad", "next_window": "focus next",
    "desktop_next": "workspace next", "desktop_prev": "workspace prev", "left": "move left", "right": "move right",
    "on_top": "sticky toggle", "float": "floating toggle", "maximize": "fullscreen toggle",
}
_NIRI = {
    "close": "close-window", "fullscreen": "fullscreen-window", "maximize": "maximize-column",
    "desktop_next": "focus-workspace-down", "desktop_prev": "focus-workspace-up", "left": "move-column-left",
    "right": "move-column-right", "next_window": "focus-column-right", "overview": "toggle-overview",
    "to_next_desktop": "move-window-to-workspace-down",
}
# Стандартные сочетания GNOME, Cinnamon, COSMIC и большинства остальных
_HOTKEYS = {
    "close": "alt+f4", "minimize": "super+h", "maximize": "super+up", "fullscreen": "f11", "show_desktop": "super+d",
    "left": "super+left", "right": "super+right", "next_window": "alt+tab", "overview": "super",
    "desktop_next": "super+pagedown", "desktop_prev": "super+pageup", "to_next_desktop": "super+shift+pagedown",
}


def act(name: str, arg: int = 0) -> None:
    """Действие с активным окном или рабочим столом."""
    if demo():
        demo_log.append(f"окно: {name} {arg or ''}".strip())
        return
    de = desktop()
    if de == "hyprland" and has("hyprctl") and name in _HYPR:
        hypr(name, arg)
        return
    if de in ("sway", "i3") and (name in _SWAY or name == "desktop"):
        msg = "swaymsg" if de == "sway" else "i3-msg"
        run(msg, f"workspace number {arg}" if name == "desktop" else _SWAY[name])
        return
    if de == "niri" and (name in _NIRI or name == "desktop"):
        run("niri", "msg", "action", *(["focus-workspace", str(arg)] if name == "desktop" else [_NIRI[name]]))
        return
    if de == "kde" and (name in _KWIN or name == "desktop"):
        _kwin(f"Switch to Desktop {arg}" if name == "desktop" else _KWIN[name])
        return
    if x11():
        try:
            _Ewmh().do(name, arg)
            return
        except Fail as exc:
            if str(exc) != "not supported":
                raise
        except Exception as exc:
            raise Fail(f"X11 не ответил: {exc}") from exc
    if name == "desktop":
        keys.press(f"super+{arg}" if 1 <= arg <= 9 else "super")
        return
    if name not in _HOTKEYS:
        raise Fail("В этом окружении так управлять окнами нельзя")
    keys.press(_HOTKEYS[name])


def by_app(query: str, action: str) -> bool:
    """Активирует или закрывает окно программы. False — если окружение не даёт доступа к чужим окнам."""
    if demo():
        demo_log.append(f"окно «{query}»: {action}")
        return True
    q = query.lower()
    de = desktop()
    if de == "hyprland":
        clients = json.loads(run("hyprctl", "-j", "clients") or "[]")
        hits = [c["address"] for c in clients if q in f"{c['class']} {c['initialClass']}".lower()]
        for address in hits if action == "close" else hits[:1]:
            hypr("close_window" if action == "close" else "focus_window", address)
        return bool(hits)
    if de in ("sway", "i3"):
        msg = "swaymsg" if de == "sway" else "i3-msg"
        verb = "kill" if action == "close" else "focus"
        ok = False
        for attr in ("app_id", "class") if de == "sway" else ("class",):
            try:
                run(msg, f'[{attr}="(?i){q}"] {verb}')
                ok = True
            except Fail:
                continue
        return ok
    if de == "kde":
        _kwin_script(q, action)
        return True
    if x11():
        try:
            ewmh = _Ewmh()
            hits = [w for w, name in ewmh.windows() if q in name]
            for win in hits if action == "close" else hits[:1]:
                if action == "close":
                    ewmh.send(win, "_NET_CLOSE_WINDOW", 0, 1)
                else:
                    ewmh.send(win, "_NET_ACTIVE_WINDOW", 1, 0)
            return bool(hits)
        except Exception as exc:
            raise Fail(f"X11 не ответил: {exc}") from exc
    return False


def support() -> tuple[bool, str]:
    """Для проверки системы: как управляются окна."""
    de = desktop()
    if de in ("hyprland", "sway", "i3", "niri", "kde"):
        return True, f"напрямую через {de}"
    if x11():
        return True, "через X11"
    if wayland() and keys.method() == "uinput":
        return True, "горячими клавишами (окружение не даёт программам управлять чужими окнами)"
    return False, "нужен доступ к виртуальной клавиатуре"
