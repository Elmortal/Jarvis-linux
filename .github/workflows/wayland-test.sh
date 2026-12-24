#!/bin/bash
# Сеанс Wayland на Arch с набором пакетов, как в FurrOS: окно, чужие окна, звук и команда голосом.
# Запуск: wayland-test.sh kde|sway (от root в контейнере archlinux)
set -eu
HERE=$(readlink -f "$0")

if [ "$(id -u)" = 0 ]; then
  case $1 in
    kde) EXTRA="kwin spectacle plasma-workspace" ;;
    sway) EXTRA="sway grim wtype" ;;
  esac
  # shellcheck disable=SC2086
  pacman -Syu --noconfirm --needed sudo git python python-numpy pyside6 qt6-svg qt6-declarative qt6-webengine libnotify xdg-utils xdg-user-dirs \
    pipewire pipewire-pulse pipewire-alsa wireplumber playerctl brightnessctl mesa noto-fonts ttf-dejavu foot jq $EXTRA >/dev/null
  # Так файл выглядит в FurrOS
  sed -i 's/^NAME=.*/NAME="FurrOS"/; s/^PRETTY_NAME=.*/PRETTY_NAME="FurrOS"/; s/^ID=.*/ID=furros\nID_LIKE=arch/' /usr/lib/os-release
  ln -sf ../usr/lib/os-release /etc/os-release
  useradd -m tester
  echo 'tester ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/tester
  install -d -m 700 -o tester /run/user/1000
  exec sudo -H -u tester env JARVIS_FILE="${JARVIS_FILE:-}" XDG_RUNTIME_DIR=/run/user/1000 LANG=C.UTF-8 XDG_SESSION_TYPE=wayland dbus-run-session bash "$HERE" "$1"
fi

# shellcheck disable=SC2046
trap 'kill $(jobs -p) 2>/dev/null' EXIT
ok() { echo "✓ $*"; }
say() { jarvis "do" "$1"; }
wait_for() {
  for _ in $(seq 1 "${2:-60}"); do if eval "$1"; then return 0; fi; sleep 0.5; done
  echo "✗ не дождались: $1"; for f in /tmp/session.log /tmp/jarvis.log; do echo "--- $f"; tail -n 20 "$f"; done; exit 1
}
export PATH="$HOME/.local/bin:$PATH"

# --- сеанс

if [ "$1" = kde ]; then
  export XDG_CURRENT_DESKTOP=KDE WAYLAND_DISPLAY=wayland-5
  mkdir -p ~/.config
  printf '[Desktops]\nNumber=3\nRows=1\n' > ~/.config/kwinrc
  printf '[Layout]\nUse=true\nLayoutList=us,ru\n' > ~/.config/kxkbrc
  # Видеокарты нет, рисует процессор через /dev/udmabuf: без отрисовки программы не подтверждают новый размер окна
  [ -w /dev/udmabuf ] || { echo "✗ нет /dev/udmabuf, KWin не сможет рисовать"; ls -l /dev/udmabuf /dev/dri || true; exit 1; }
  # Журнал нажатий нужен, чтобы по сбою было видно, какую клавишу получил KWin
  QT_FORCE_STDERR_LOGGING=1 QT_LOGGING_RULES="kf.globalaccel.kglobalacceld.debug=true" \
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
jarvis doctor | tee /tmp/doctor
grep -q FurrOS /tmp/doctor
du -shc "$HOME"/.local/share/jarvis-linux/* "$HOME/.cache" 2>/dev/null | sed 's/^/размер: /'
jarvis start --debug > /tmp/jarvis.log 2>&1 &
wait_for 'say "который час" >/dev/null 2>&1'

# Названия окон, какими их видит сам рабочий стол
windows() {
  if [ "$1" = sway ]; then swaymsg -t get_tree | jq -r '.. | objects | select(.app_id) | .app_id'
  else busctl --user --json=short call org.kde.KWin /WindowsRunner org.kde.krunner1 Match s "$2" | jq -r '.data[0][] | .[1]'; fi
}
wait_for "windows $1 Jarvis | grep -qi jarvis"
if grep -i 'в браузере' /tmp/jarvis.log; then exit 1; fi
ok "своё окно открылось: $(windows "$1" Jarvis | head -3 | tr '\n' ' ')"

# --- чужие окна и рабочие столы

wait_for 'say "открой foot" >/dev/null; sleep 2; pgrep -x foot >/dev/null' 5
ok "программа запущена голосовой командой"
sleep 2
if [ "$1" = kde ]; then
  bus() { busctl --user --json=short call org.kde.KWin "$@"; }
  kwin() {
    if [ "$1" = desktop ]; then
      busctl --user --json=short get-property org.kde.KWin /VirtualDesktopManager org.kde.KWin.VirtualDesktopManager current | jq -r .data
      return
    fi
    for name in foot jarvis; do
      id=$(bus /WindowsRunner org.kde.krunner1 Match s "$name" | jq -r '.data[0][0][0] // ""')
      if [ -n "$id" ]; then
        bus /KWin org.kde.KWin getWindowInfo s "${id#*_}" | jq -j --arg name "$name" \
          '.data[0] | "\($name) \(.maximizeHorizontal.data) \(.width.data)x\(.height.data) \(if .minimized.data then "свёрнуто" else "видно" end); "'
      fi
    done
  }
  echo "до: развёрнуто=$(kwin max), стол=$(kwin desktop)"
  say "переключись на foot"
  sleep 1
  say "разверни окно"
  sleep 1
  kwin max
  wait_for 'kwin max | grep -q "foot [1-9t]"' 10
  ok "окно развёрнуто: $(kwin max)"
  say "сверни окно"
  wait_for 'kwin max | grep -q "foot [^;]*свёрнуто"' 10
  say "переключись на foot"
  wait_for 'kwin max | grep -q "foot [^;]*видно"' 10
  ok "окно свёрнуто и возвращено по названию"
  WAS=$(kwin desktop)
  export WAS
  say "второй рабочий стол"
  # shellcheck disable=SC2016
  wait_for '[ "$(kwin desktop)" != "$WAS" ]' 10
  ok "рабочий стол переключён"
  say "первый рабочий стол"
  # shellcheck disable=SC2016
  wait_for '[ "$(kwin desktop)" = "$WAS" ]' 10

  # Макросы, клавиши, буфер обмена и выбор устройства звука
  # Klipper живёт внутри панели Plasma, здесь его загружает отдельная программа
  printf 'import QtQml\nimport org.kde.plasma.private.clipboard\nQtObject { property var it: KlipperInterface {} }\n' > /tmp/klipper.qml
  /usr/bin/python3 - > /tmp/klipper.log 2>&1 <<'PY' &
from PySide6.QtQml import QQmlApplicationEngine
from PySide6.QtWidgets import QApplication
app = QApplication(["klipper"])
app.setQuitOnLastWindowClosed(False)
app.setQuitLockEnabled(False)  # иначе программа закроется, когда Klipper закончит первую же фоновую запись
engine = QQmlApplicationEngine("/tmp/klipper.qml")
print("код завершения:", app.exec(), flush=True)
PY
  wait_for 'busctl --user list | grep -q org.kde.klipper' 40
  foot sh -c 'read -r x; echo "$x" > /tmp/typed; read -r x; echo "$x" > /tmp/played; sleep 1' &
  sleep 3
  say "напечатай Привет, мир!"
  say "нажми энтер"
  wait_for 'grep -qi "привет, мир" /tmp/typed 2>/dev/null' 10
  ok "напечатано: $(cat /tmp/typed)"
  python3 "$(dirname "$HERE")/features-test.py" kde
  sleep 2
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

jarvis models install piper-irina
speak() {  # тишина, фраза потише, тишина: так речь приходит с микрофона
  jarvis say --voice piper-irina --file /tmp/raw.wav "$2"
  python3 - "$1" <<'PY'
import sys, wave
import numpy as np
with wave.open("/tmp/raw.wav") as f:
    rate, x = f.getframerate(), np.frombuffer(f.readframes(f.getnframes()), np.int16)
with wave.open(sys.argv[1], "wb") as f:
    f.setnchannels(1); f.setsampwidth(2); f.setframerate(rate)
    f.writeframes(np.concatenate([np.zeros(rate // 2, np.int16), (x * 0.6).astype(np.int16), np.zeros(rate, np.int16)]).tobytes())
PY
}
speak /tmp/set.wav "Джарвис, громкость тридцать."
speak /tmp/talk.wav "Мы вчера ездили на дачу, погода была отличная."
speak /tmp/time.wav "Джарвис, громкость пятьдесят."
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

jarvis quit
