#!/bin/bash
# Настоящий сеанс X11 без монитора: своё окно, управление чужими окнами, печать текста
set -eu
export DISPLAY=:9 XDG_CURRENT_DESKTOP=openbox LANG=C.UTF-8 LC_ALL=C.UTF-8 PATH="$HOME/.local/bin:$PATH"
unset WAYLAND_DISPLAY XDG_SESSION_TYPE
# shellcheck disable=SC2046
trap 'kill $(jobs -p) 2>/dev/null' EXIT  # иначе после сбоя шаг ждал бы оставшиеся программы
Xvfb :9 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 2
openbox >/dev/null 2>&1 &
sleep 1

say() { jarvis "do" "$1"; }
ok() { echo "✓ $*"; }
wait_for() { for _ in $(seq 1 60); do if eval "$1"; then return 0; fi; sleep 0.5; done; echo "✗ не дождались: $1"; cat /tmp/jarvis.log; wmctrl -lx; exit 1; }

sh install.sh --yes
desktop-file-validate "$HOME/.local/share/applications/jarvis-linux.desktop"
jarvis autostart on
desktop-file-validate "$HOME/.config/autostart/jarvis-linux.desktop"
grep Exec "$HOME/.config/autostart/jarvis-linux.desktop"
jarvis autostart off
test ! -e "$HOME/.config/autostart/jarvis-linux.desktop"
ok "ярлык и автозапуск правильные"
jarvis start --debug > /tmp/jarvis.log 2>&1 &
wait_for 'jarvis do "который час" 2>/dev/null'
wait_for 'wmctrl -lx | grep -qi jarvis'
ok "своё окно открылось: $(wmctrl -lx | grep -i jarvis)"
if grep -i 'в браузере' /tmp/jarvis.log; then exit 1; fi
sleep 5  # страница успевает нарисоваться
scrot -o /tmp/window.png
# Пустое или сломанное окно сжалось бы в несколько килобайт
[ "$(stat -c %s /tmp/window.png)" -gt 40000 ] || { echo "✗ страница не нарисовалась"; exit 1; }
ok "страница нарисована"
scrot -o -q 45 -t 60 /tmp/small.jpg
# Только для сведения: с серверов GitHub эти службы могут не отвечать
for phrase in "какая погода в Москве" "курс доллара"; do say "$phrase" || true; done

xterm -xrm 'XTerm*vt100.translations: #override Ctrl<Key>v: insert-selection(CLIPBOARD)' -T Проба -e sh -c 'read -r x; echo "$x" > /tmp/typed; sleep 100' &
wait_for 'wmctrl -lx | grep -qi xterm'
sleep 1
say "напечатай Привет, мир!"
sleep 2
say "нажми энтер"
wait_for 'test -s /tmp/typed'
ok "напечатано: $(cat /tmp/typed)"
grep -qi "привет, мир" /tmp/typed

xterm -T Macro -e sh -c 'read -r x; echo "$x" > /tmp/played; sleep 1' &
wait_for 'wmctrl -l | grep -q Macro'
wmctrl -a Macro
sleep 1
python3 .github/workflows/features-test.py x11
sleep 2
xterm -T Last -e sleep 300 &  # в прежние окна проверка записи нажимала клавиши
wait_for 'wmctrl -l | grep -q Last'
wmctrl -a Last
sleep 1

say "разверни окно"
wait_for 'xprop -id "$(xprop -root _NET_ACTIVE_WINDOW | grep -o "0x[0-9a-f]*")" _NET_WM_STATE | grep -q MAXIMIZED'
ok "окно развёрнуто"
say "второй рабочий стол"
wait_for 'xprop -root _NET_CURRENT_DESKTOP | grep -q "= 1"'
ok "рабочий стол переключён"
say "первый рабочий стол"
wait_for 'xprop -root _NET_CURRENT_DESKTOP | grep -q "= 0"'
sleep 1
wmctrl -a Last
sleep 1
say "закрой окно"
wait_for '! wmctrl -l | grep -q Last'
ok "окно закрыто"
say "сделай скриншот"
wait_for 'ls "$HOME"/Pictures/*/*.png "$HOME"/Pictures/*.png "$HOME"/Изображения/*.png 2>/dev/null | grep -q png'
ok "снимок экрана сохранён"
jarvis quit
wait_for '! jarvis listen 2>/dev/null'
ok "завершился"
