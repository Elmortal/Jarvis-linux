#!/bin/sh
# Чистый контейнер: заводим обычного пользователя с sudo и ставим от его имени.
# JARVIS_FILE — готовая программа; без него установщик собирает её сам.
set -eu
if command -v apt-get >/dev/null; then apt-get update -q && apt-get install -yq sudo curl
elif command -v dnf >/dev/null; then dnf install -yq sudo shadow-utils curl --allowerasing
elif command -v pacman >/dev/null; then pacman -Syu --noconfirm sudo curl
elif command -v zypper >/dev/null; then zypper -n install sudo shadow curl tar gzip || [ $? = 106 ]  # 106 — одно из зеркал не ответило
elif command -v xbps-install >/dev/null; then xbps-install -Syu xbps && xbps-install -Sy sudo shadow curl mesa-dri  # видеодрайвер есть на любом рабочем столе
elif command -v apk >/dev/null; then apk add sudo shadow curl
fi
useradd -m tester
echo 'tester ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/tester

cat > /tmp/run.sh <<'RUN'
set -eu
export WAYLAND_DISPLAY=wayland-0
J=$HOME/.local/bin/jarvis
# Настройки от версии на Python и сама она: обновление должно забрать первое и убрать второе
mkdir -p "$HOME/.config/jarvis-linux" "$HOME/.local/share/jarvis-linux/venv/bin"
echo '{"assistant": {"address": "капитан"}}' > "$HOME/.config/jarvis-linux/settings.json"

sh /src/install.sh --yes ${JARVIS_BUILD:+--build}
test ! -e "$HOME/.local/share/jarvis-linux/venv"
"$J" --version
"$J" doctor
"$J" do "сколько будет двенадцать умножить на двенадцать" | tee /tmp/answer
grep -q 144 /tmp/answer
if [ -e /lib/ld-musl-x86_64.so.1 ]; then echo "голос: на musl его нет"
else
  # Голос говорит; понимает ли его распознавание, проверяет задание speech
  "$J" say --file /tmp/voice.wav "открой браузер и сделай громче"
  test "$(wc -c < /tmp/voice.wav)" -gt 40000
  echo "голос: $(wc -c < /tmp/voice.wav) байт"
fi

# Своё окно: оба вида, каждый с пакетом, который называет сама программа
"$J" demo --port 9100 >/tmp/demo.log 2>&1 &
demo=$!
sleep 2
for kind in gtk qt; do
  export JARVIS_WINDOW=$kind
  sh /src/install.sh --yes --no-models ${JARVIS_BUILD:+--build} > /tmp/again.log 2>&1 || { tail -n 20 /tmp/again.log; exit 1; }
  if ! "$J" window $kind --check; then
    case $kind-$(. /etc/os-release; echo "$ID") in
      qt-rocky) echo "окно $kind: в RHEL 9 пакета нет, есть WebKitGTK"; continue ;;
      *) echo "✗ окно $kind: нет библиотек"; "$J" packages; tail -n 20 /tmp/again.log; exit 1 ;;
    esac
  fi
  echo "окно $kind: библиотеки есть"
done
# В контейнере нет экрана и песочницы Chromium, поэтому смотрим, что Qt держит страницу открытой
if "$J" window qt --check; then
  set +e
  JARVIS_URL=http://127.0.0.1:9100/ QT_QPA_PLATFORM=offscreen QTWEBENGINE_DISABLE_SANDBOX=1 JARVIS_LOG=debug timeout 15 "$J" window qt > /tmp/window.log 2>&1
  code=$?
  set -e
  [ $code = 124 ] || [ $code = 143 ] || { echo "✗ окно Qt закрылось с кодом $code"; tail -n 20 /tmp/window.log; exit 1; }
  echo "окно qt: страница открыта"
fi
kill "$demo"
sh /src/install.sh --uninstall
test ! -e "$HOME/.local/bin/jarvis"
grep -q капитан "$HOME/.config/jarvis-linux/settings.json"
sh /src/install.sh --purge
test ! -e "$HOME/.config/jarvis-linux"
RUN
chmod 755 /tmp/run.sh
sudo -H -u tester env JARVIS_FILE="${JARVIS_FILE:-}" JARVIS_BUILD="${JARVIS_BUILD:-}" sh /tmp/run.sh
