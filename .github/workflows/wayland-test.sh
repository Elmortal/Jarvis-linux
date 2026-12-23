#!/bin/bash
# Сеанс Wayland на Arch с набором пакетов, как в FurrOS: окно, чужие окна, звук и команда голосом.
# Запуск: wayland-test.sh kde|sway (от root в контейнере archlinux)
set -eu
HERE=$(readlink -f "$0")

if [ "$(id -u)" = 0 ]; then
  case $1 in
    kde) EXTRA="kwin spectacle" ;;
    sway) EXTRA="sway grim wtype hyprland" ;;
  esac
  # shellcheck disable=SC2086
  pacman -Syu --noconfirm --needed sudo git python pyside6 qt6-svg qt6-declarative qt6-webengine libnotify xdg-utils xdg-user-dirs \
    pipewire pipewire-pulse pipewire-alsa wireplumber playerctl brightnessctl mesa noto-fonts ttf-dejavu foot jq $EXTRA >/dev/null
  # Так файл выглядит в FurrOS
  sed -i 's/^NAME=.*/NAME="FurrOS"/; s/^PRETTY_NAME=.*/PRETTY_NAME="FurrOS"/; s/^ID=.*/ID=furros\nID_LIKE=arch/' /usr/lib/os-release
  useradd -m tester
  echo 'tester ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/tester
  install -d -m 700 -o tester /run/user/1000
  exec sudo -H -u tester env XDG_RUNTIME_DIR=/run/user/1000 LANG=C.UTF-8 XDG_SESSION_TYPE=wayland dbus-run-session bash "$HERE" "$1"
fi

ok() { echo "✓ $*"; }
say() { jarvis "do" "$1"; }
wait_for() {
  for _ in $(seq 1 "${2:-60}"); do if eval "$1"; then return 0; fi; sleep 0.5; done
  echo "✗ не дождались: $1"; for f in /tmp/session.log /tmp/jarvis.log; do echo "--- $f"; tail -n 20 "$f"; done; exit 1
}
export PATH="$HOME/.local/bin:$PATH"
PY=$HOME/.local/share/jarvis-linux/venv/bin/python

# --- сеанс

if [ "$1" = kde ]; then
  export XDG_CURRENT_DESKTOP=KDE WAYLAND_DISPLAY=wayland-5
  mkdir -p ~/.config
  printf '[Desktops]\nNumber=3\nRows=1\n' > ~/.config/kwinrc
  export QT_LOGGING_RULES="kwin_scripting*=true;js*=true;qml*=true" QT_FORCE_STDERR_LOGGING=1
  kwin_wayland --virtual --width 1280 --height 800 --no-lockscreen --socket "$WAYLAND_DISPLAY" >/tmp/session.log 2>&1 &
else
  export XDG_CURRENT_DESKTOP=sway WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 WAYLAND_DISPLAY=wayland-1
  sway -c /dev/null >/tmp/session.log 2>&1 &
  # shellcheck disable=SC2016
  wait_for 'ls "$XDG_RUNTIME_DIR"/sway-ipc.* >/dev/null 2>&1'
  SWAYSOCK=$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*)
  export SWAYSOCK
fi
# shellcheck disable=SC2016
wait_for 'test -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY"'
ok "сеанс $1 запущен"

pipewire >/dev/null 2>&1 &
sleep 1
wireplumber >/dev/null 2>&1 &
pipewire-pulse >/dev/null 2>&1 &
wait_for 'pactl info >/dev/null 2>&1'
pactl load-module module-null-sink sink_name=out >/dev/null
pactl load-module module-null-sink sink_name=room >/dev/null
sleep 1
pactl set-default-sink out
pactl set-default-source room.monitor
ok "звук: $(pactl info | grep -E 'Server Name|Default' | tr '\n' ' ')"

# --- установка и запуск

sh /src/install.sh --yes
"$PY" -c 'import sys; print("Python", sys.version.split()[0], sys.base_prefix); assert "jarvis-linux" in sys.base_prefix'
jarvis doctor
jarvis start > /tmp/jarvis.log 2>&1 &
wait_for 'say "который час" >/dev/null 2>&1'

"$PY" - "$1" <<'PY'
import sys, time
from jarvis.system import dbus, run
import json
def names():
    if sys.argv[1] == "sway":
        out = []
        def walk(n):
            out.append(n.get("app_id") or "")
            for c in n["nodes"] + n["floating_nodes"]: walk(c)
        walk(json.loads(run("swaymsg", "-t", "get_tree")))
        return out
    return [m[1] for m in dbus.call("org.kde.KWin", "/WindowsRunner", "org.kde.krunner1", "Match", "s", ("Jarvis",))[0]]
for _ in range(60):
    if any("jarvis" in n.lower() for n in names()): break
    time.sleep(0.5)
else:
    sys.exit(f"✗ окна нет: {names()}\n" + open("/tmp/jarvis.log").read())
print("✓ своё окно открылось:", [n for n in names() if n][:3])
PY

# --- чужие окна и рабочие столы

wait_for 'say "открой foot" >/dev/null; sleep 2; pgrep -x foot >/dev/null' 5
ok "программа запущена голосовой командой"
sleep 2
if [ "$1" = kde ]; then
  kwin() { "$PY" - "$@" <<'PY'
import sys
from jarvis.system import dbus
if sys.argv[1] == "desktop":
    print(dbus.call("org.kde.KWin", "/VirtualDesktopManager", "org.freedesktop.DBus.Properties", "Get", "ss", ("org.kde.KWin.VirtualDesktopManager", "current"))[0][1])
else:
    for name in ("foot", "jarvis"):
        ids = [m[0] for m in dbus.call("org.kde.KWin", "/WindowsRunner", "org.kde.krunner1", "Match", "s", (name,))[0]]
        info = dbus.call("org.kde.KWin", "/KWin", "org.kde.KWin", "getWindowInfo", "s", (ids[0].split("_", 1)[1],))[0] if ids else {}
        got = {k: v[1] for k, v in info.items()}
        print(name, got.get("maximizeHorizontal"), f"{got.get('width')}x{got.get('height')}", end="; ")
PY
  }
  echo "до: развёрнуто=$(kwin max), стол=$(kwin desktop)"
  "$PY" - <<'PY'
import time, tempfile, os
from jarvis.system import dbus, windows, run
def prop(p): return dbus.call("org.kde.KWin", "/VirtualDesktopManager", "org.freedesktop.DBus.Properties", "Get", "ss", ("org.kde.KWin.VirtualDesktopManager", p))[0][1]
def size():
    out = []
    for name in ("foot", "jarvis"):
        ids = [m[0] for m in dbus.call("org.kde.KWin", "/WindowsRunner", "org.kde.krunner1", "Match", "s", (name,))[0]]
        for i in ids[:1]:
            got = {k: v[1] for k, v in dbus.call("org.kde.KWin", "/KWin", "org.kde.KWin", "getWindowInfo", "s", (i.split("_", 1)[1],))[0].items()}
            out.append((name, got.get("maximizeHorizontal"), got.get("width"), got.get("minimized"), got.get("desktops")))
    return out
print("DIAG", run("kwin_wayland", "--version").strip(), "столов:", prop("count"), [d[2] for d in prop("desktops")])
names = dbus.call("org.kde.kglobalaccel", "/component/kwin", "org.kde.kglobalaccel.Component", "shortcutNames")[0]
print("DIAG имён", len(names), [n for n in windows._KWIN.values() if n not in names], [n for n in names if "Desktop 2" in n])
def script(code):
    with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as f: f.write(code)
    n = dbus.call("org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting", "loadScript", "ss", (f.name, f"d{time.time()}"))[0]
    dbus.call("org.kde.KWin", f"/Scripting/Script{n}", "org.kde.kwin.Script", "run"); time.sleep(0.5)
script('print("DIAG active: " + (workspace.activeWindow ? workspace.activeWindow.resourceClass + " max=" + workspace.activeWindow.maximizable : "нет"))')
print("DIAG 0", prop("current")[:8], size())
windows._kwin("Switch to Desktop 2"); time.sleep(1); print("DIAG стол сочетанием", prop("current")[:8])
windows._kwin("Switch to Desktop 1"); time.sleep(1); print("DIAG стол сочетанием", prop("current")[:8])
script("workspace.currentDesktop = workspace.desktops[1]"); print("DIAG стол скриптом", prop("current")[:8])
script("workspace.currentDesktop = workspace.desktops[0]"); print("DIAG стол скриптом", prop("current")[:8])
script('for (const w of workspace.windowList()) if (w.resourceClass == "foot") workspace.activeWindow = w; print("DIAG active: " + (workspace.activeWindow ? workspace.activeWindow.resourceClass : "нет"))')
windows._kwin("Window Maximize"); time.sleep(1); print("DIAG развернуть сочетанием", size())
script("workspace.slotWindowMaximize()"); time.sleep(1); print("DIAG развернуть скриптом", size())
script("workspace.activeWindow.setMaximize(true, true)"); time.sleep(1); print("DIAG setMaximize", size())
script("workspace.slotWindowMinimize()"); time.sleep(1); print("DIAG свернуть скриптом", size())
print("\n".join(x for x in open("/tmp/session.log").read().splitlines() if "DIAG" in x or "rror" in x)[-1500:])
PY
  busctl --user --no-pager introspect org.kde.kglobalaccel /component/kwin 2>&1 | grep -i invoke || busctl --user --no-pager list 2>/dev/null | grep -i kde || true
  say "переключись на foot"
  sleep 1
  say "разверни окно"
  sleep 1
  kwin max
  wait_for 'kwin max | grep -q "foot [^0N]"' 10
  ok "окно развёрнуто: $(kwin max)"
  WAS=$(kwin desktop)
  export WAS
  say "второй рабочий стол"
  # shellcheck disable=SC2016
  wait_for '[ "$(kwin desktop)" != "$WAS" ]' 10
  ok "рабочий стол переключён"
  say "первый рабочий стол"
  # shellcheck disable=SC2016
  wait_for '[ "$(kwin desktop)" = "$WAS" ]' 10
else
  say "на весь экран"
  wait_for 'swaymsg -t get_tree | jq -e ".. | objects | select(.app_id==\"foot\" and .fullscreen_mode==1)" >/dev/null' 10
  ok "окно на весь экран"
  say "на весь экран"
  sleep 1
  say "второй рабочий стол"
  wait_for 'swaymsg -t get_workspaces | jq -e ".[] | select(.focused and .num==2)" >/dev/null' 10
  ok "рабочий стол переключён"
  # В сеансе без клавиатуры первое нажатие теряется, поэтому держим подключённой одну виртуальную
  wtype -s 600000 -k Shift_L &
  foot sh -c 'read -r x; echo "$x" > /tmp/typed' &
  sleep 2
  say "напечатай Привет, мир!"
  sleep 2
  wtype -k Return
  wait_for 'grep -qi "привет, мир" /tmp/typed 2>/dev/null' 10
  ok "напечатано: $(cat /tmp/typed)"
  say "первый рабочий стол"
fi
sleep 1
say "закрой foot"
wait_for '! pgrep -x foot >/dev/null' 20
ok "чужое окно закрыто по названию"

say "сделай скриншот" || true
if [ "$1" = sway ]; then
  # shellcheck disable=SC2016
  wait_for 'find "$HOME" -name "*.png" -path "*Screenshots*" | grep -q .' 20
  ok "снимок экрана сохранён"
else
  sleep 6
  find "$HOME" -name '*.png' -path '*Screenshots*' | grep . || echo "– снимок экрана не сохранился: виртуальный экран KWin без видеокарты"
fi

# --- голос: настоящий микрофонный вход PipeWire

"$PY" - <<'PY'
from pathlib import Path
import numpy as np
from jarvis import models, voice
models.install("piper-irina") if not models.installed("piper-irina") else None
sp = voice.Speaker("piper-irina")
for name, text in {"set": "Джарвис, громкость тридцать.", "talk": "Мы вчера ездили на дачу, погода была отличная.", "time": "Джарвис, громкость пятьдесят."}.items():
    x, rate = sp.render(text, 1.0)
    voice.write_wav(Path(f"/tmp/{name}.wav"), np.concatenate([np.zeros(rate // 2, np.float32), x * 0.6, np.zeros(rate, np.float32)]), rate)
PY
level() { pactl get-sink-volume out | grep -o '[0-9]*%' | head -1; }
pactl set-sink-volume out 80%
sleep 3
paplay --device=room /tmp/talk.wav
sleep 4
[ "$(level)" = 80% ] && ok "обычный разговор без имени пропущен"
paplay --device=room /tmp/set.wav
wait_for '[ "$(level)" = 30% ]' 30
ok "голосом: «Джарвис, громкость тридцать» → $(level)"
sleep 8
paplay --device=room /tmp/time.wav
wait_for '[ "$(level)" = 50% ]' 30
ok "голосом второй раз → $(level)"

if [ "$1" = sway ]; then
  # Сам Hyprland без видеокарты не запустить, но он проверяет, что все наши команды существуют и правильно записаны
  "$PY" - <<'PY'
import json
from pathlib import Path
from jarvis import autostart
from jarvis.system import windows
autostart.desktop = lambda: "hyprland"
lines = [autostart.manual_hint().split(": ", 1)[1], autostart.listen_hint().split(": ", 1)[1]]
lines += [f'hl.bind("SUPER + F{i}", {lua[0].replace("%s", "0x1")})' for i, lua in enumerate(windows._HYPR.values(), 1)]
Path("/tmp/hyprland.lua").write_text("\n".join(lines) + "\n")
Path("/tmp/bad.lua").write_text('hl.bind("SUPER + F1", hl.dsp.window.nonsense({}))\n')
PY
  cat /tmp/hyprland.lua
  Hyprland --version | head -1
  Hyprland --verify-config --config /tmp/hyprland.lua > /tmp/verify 2>&1 || { tail -20 /tmp/verify; exit 1; }
  tail -3 /tmp/verify
  if Hyprland --verify-config --config /tmp/bad.lua >/tmp/verify-bad 2>&1; then echo "✗ проверка Hyprland пропускает ошибки"; tail -5 /tmp/verify-bad; exit 1; fi
  ok "команды для Hyprland правильные"
fi
jarvis quit
