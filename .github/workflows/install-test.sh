#!/bin/sh
# Чистый контейнер: заводим обычного пользователя с sudo и ставим от его имени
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
sh /src/install.sh --yes
J=$HOME/.local/bin/jarvis
"$J" --version
"$J" doctor
"$J" do "сколько будет двенадцать умножить на двенадцать" | tee /tmp/answer
grep -q 144 /tmp/answer
if ls "$HOME/.local/share/jarvis-linux/models/piper-dmitri/.ok" >/dev/null 2>&1; then
  # Голос говорит, распознавание понимает: полный круг без микрофона
  "$HOME/.local/share/jarvis-linux/venv/bin/python" - <<'PY'
import numpy as np
from jarvis import config, voice
s = config.Settings()
x, rate = voice.Speaker(s.get("voice.tts")).render("открой браузер и сделай громче", 1.0)
assert len(x) > rate and float(np.abs(x).max()) > 0.05
print("голос:", round(len(x) / rate, 1), "с")
PY
else
  test -e /lib/ld-musl-x86_64.so.1
fi
PY=$HOME/.local/share/jarvis-linux/venv/bin/python
"$PY" --version
"$PY" - <<'PY'
import os
from pathlib import Path
from jarvis import window
if not Path("/lib/ld-musl-x86_64.so.1").exists():
    assert window.qt_installed()
    parts = list(window._qt_folder().glob("plugins/platforms/libq*.so"))
    assert {"libqxcb.so", "libqwayland.so"} <= {p.name for p in parts} or any("wayland" in p.name for p in parts), parts
    lost = window.missing_libraries()
    assert not lost, lost
    # В контейнере нет экрана и песочницы Chromium, проверяем сам Qt
    os.environ.update(QT_QPA_PLATFORM="offscreen", QTWEBENGINE_DISABLE_SANDBOX="1")
    problem = window.qt_problem()
    assert not problem, problem
    print("окно: Qt открывает страницу")
PY
"$PY" -m pip --version >/dev/null 2>&1 || "$PY" -m ensurepip >/dev/null  # окружение от uv бывает без pip
"$PY" -m pip install -q pytest
(cd /tmp && "$PY" -m pytest -q -p no:cacheprovider /src/tests)
sh /src/install.sh --uninstall
test ! -e "$HOME/.local/bin/jarvis"
RUN
chmod 755 /tmp/run.sh
sudo -H -u tester sh /tmp/run.sh
