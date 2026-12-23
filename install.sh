#!/bin/sh
# Установка Jarvis для Linux. Ставит всё в домашнюю папку; права администратора нужны
# только для недостающих системных пакетов и доступа к виртуальной клавиатуре, и установщик
# каждый раз показывает команду и спрашивает.
#
#   sh install.sh                поставить или обновить
#   sh install.sh --no-voice     без распознавания и голоса
#   sh install.sh --no-window    без своего окна и трея (интерфейс в браузере, на 250 МБ меньше)
#   sh install.sh --no-system    не трогать системные пакеты
#   sh install.sh --no-models    не скачивать модели (их предложит само приложение)
#   sh install.sh --yes          соглашаться со всеми вопросами
#   sh install.sh --uninstall    удалить (--purge — вместе с настройками и моделями)
set -eu

REPO=Elmortal/Jarvis-linux
REF=${JARVIS_REF:-main}
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
APP=$DATA/jarvis-linux
VENV=$APP/venv
BIN=$HOME/.local/bin
DESKTOP=$DATA/applications/jarvis-linux.desktop
ICON=$DATA/icons/hicolor/scalable/apps/jarvis-linux.svg

VOICE=1 WINDOW=1 SYSTEM=1 MODELS=1 YES='' REMOVE='' PURGE=''
for arg in "$@"; do
  case $arg in
    --no-voice) VOICE='' MODELS='' ;;
    --no-window) WINDOW='' ;;
    --no-system) SYSTEM='' ;;
    --no-models) MODELS='' ;;
    --yes|-y) YES=1 ;;
    --uninstall) REMOVE=1 ;;
    --purge) REMOVE=1 PURGE=1 ;;
    -h|--help) sed -n '2,14s/^# \{0,1\}//p' "$0"; exit 0 ;;
    *) echo "Неизвестный ключ: $arg. Список: sh install.sh --help" >&2; exit 2 ;;
  esac
done

say() { printf '\n%s\n' "$*"; }
note() { printf '  %s\n' "$*"; }
die() { printf '\n%s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

# Вопрос задаём терминалу: при запуске через curl | sh стандартный ввод занят самим скриптом
ask() {
  [ -n "$YES" ] && return 0
  if ! (: </dev/tty) 2>/dev/null; then return 1; fi
  printf '%s [Д/н] ' "$1" >/dev/tty
  read -r reply </dev/tty || return 1
  case $reply in [nNнН]*) return 1 ;; esac
}

# --- удаление

if [ -n "$REMOVE" ]; then
  if [ -x "$VENV/bin/jarvis" ]; then "$VENV/bin/jarvis" quit >/dev/null 2>&1 || true; fi
  [ -L "$BIN/jarvis" ] && rm -f "$BIN/jarvis"
  rm -rf "$VENV"
  rm -f "$DESKTOP" "$ICON" "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/jarvis-linux.desktop"
  if [ -n "$PURGE" ]; then
    rm -rf "$APP" "${XDG_CONFIG_HOME:-$HOME/.config}/jarvis-linux" "${XDG_CACHE_HOME:-$HOME/.cache}/jarvis-linux"
    say "Jarvis удалён вместе с настройками и моделями."
  else
    say "Jarvis удалён. Настройки и модели остались; убрать и их: sh install.sh --purge"
  fi
  if [ -e /etc/udev/rules.d/70-jarvis-uinput.rules ]; then
    note "Доступ к виртуальной клавиатуре убирается отдельно:"
    note "sudo rm /etc/udev/rules.d/70-jarvis-uinput.rules /etc/modules-load.d/jarvis-uinput.conf"
  fi
  exit 0
fi

# --- система

[ "$(uname -s)" = Linux ] || die "Этот установщик только для Linux."
[ "$(id -u)" -ne 0 ] || die "Запустите установщик от обычного пользователя, без sudo: он сам спросит пароль, если понадобится."

ID='' PRETTY_NAME=Linux
for f in /etc/os-release /usr/lib/os-release; do
  # shellcheck disable=SC1090
  if [ -r "$f" ]; then . "$f"; break; fi
done
ARCH=$(uname -m)
say "Jarvis для Linux"
note "Система: $PRETTY_NAME, $ARCH"

if [ "$ID" = nixos ]; then
  die "В NixOS готовые библиотеки Python не запускаются без прослойки. Поставьте Jarvis в контейнер Distrobox
(например, distrobox create -i ubuntu:24.04 jarvis) и запустите установщик внутри него."
fi

MUSL=''
for f in /lib/ld-musl-*; do [ -e "$f" ] && MUSL=1; done
if [ -n "$MUSL" ] && ! ls /lib*/ld-linux* /lib/*/ld-linux* >/dev/null 2>&1; then
  if [ -n "$VOICE$WINDOW" ]; then
    note "Система на musl: для неё нет готовых библиотек голоса и окна. Ставлю текстовый режим с интерфейсом в браузере."
    note "Чтобы был голос, поставьте Jarvis в контейнер Distrobox с Ubuntu или Fedora."
  fi
  VOICE='' WINDOW='' MODELS=''
fi
case $ARCH in
  x86_64|aarch64) ;;
  *) if [ -n "$WINDOW" ]; then note "Для $ARCH нет готовой библиотеки окон, интерфейс откроется в браузере."; WINDOW=''; fi ;;
esac

# --- системные пакеты

PM=''
for p in apt-get dnf pacman zypper xbps-install apk emerge eopkg; do
  if have "$p"; then PM=$p; break; fi
done
FROZEN=''  # системный раздел только для чтения
if have rpm-ostree; then PM=rpm-ostree FROZEN=1; fi
if have transactional-update; then PM=transactional-update FROZEN=1; fi
if [ "$ID" = steamos ]; then FROZEN=1; fi

# pkg <имя по умолчанию> [менеджер=имя …]
WANT=''
pkg() {
  name=$1; shift
  for pair in "$@"; do
    if [ "${pair%%=*}" = "$PM" ]; then name=${pair#*=}; fi
  done
  case " $WANT " in *" $name "*) ;; *) WANT="$WANT $name" ;; esac
}
lib() { { ldconfig -p 2>/dev/null || /sbin/ldconfig -p 2>/dev/null; } | grep -q "$1"; }

# Подходит ли этот Python: версия с готовыми библиотеками и рабочий модуль venv
python_ok() {
  "$1" - "$VOICE$WINDOW" >/dev/null 2>&1 <<'PY'
import sys, venv, ensurepip
top = (3, 14) if sys.argv[1] else (3, 99)
sys.exit(not (3, 9) <= sys.version_info[:2] <= top)
PY
}
find_python() {
  PYTHON=''
  for p in python3 python3.13 python3.12 python3.14 python3.11 python3.10 python3.9; do
    if have "$p" && python_ok "$p"; then PYTHON=$(command -v "$p"); return 0; fi
  done
  return 1
}

find_python || pkg python3 "apt-get=python3-venv" "pacman=python" "emerge=dev-lang/python"
if [ -n "$VOICE" ]; then
  if ! have parec && ! have pw-record && ! have arecord; then pkg pulseaudio-utils "pacman=libpulse" "emerge=media-libs/libpulse"; fi
  if ! have paplay && ! have pw-play && ! have aplay; then pkg pulseaudio-utils "pacman=libpulse" "emerge=media-libs/libpulse"; fi
fi
have xdg-open || pkg xdg-utils "emerge=x11-misc/xdg-utils"
if [ "${XDG_SESSION_TYPE:-}" = wayland ] || [ -n "${WAYLAND_DISPLAY:-}" ]; then
  have wl-copy || pkg wl-clipboard "emerge=gui-apps/wl-clipboard"
elif [ -n "${DISPLAY:-}" ]; then
  have xclip || have xsel || pkg xclip "emerge=x11-misc/xclip"
fi
if [ -n "$WINDOW" ]; then
  # Без этих библиотек Qt не открывает окно
  lib libxcb-cursor.so.0 || pkg xcb-util-cursor "apt-get=libxcb-cursor0" "zypper=libxcb-cursor0" "emerge=x11-libs/xcb-util-cursor"
  lib libnss3.so || pkg nss "apt-get=libnss3" "zypper=mozilla-nss" "emerge=dev-libs/nss"
fi

if [ -n "$WANT" ]; then
  case $PM in
    apt-get) CMD="apt-get install -y$WANT" ;;
    dnf) CMD="dnf install -y$WANT" ;;
    pacman) CMD="pacman -S --needed --noconfirm$WANT" ;;
    zypper) CMD="zypper --non-interactive install$WANT" ;;
    xbps-install) CMD="xbps-install -Sy$WANT" ;;
    apk) CMD="apk add$WANT" ;;
    emerge) CMD="emerge --noreplace$WANT" ;;
    eopkg) CMD="eopkg install -y$WANT" ;;
    rpm-ostree) CMD="rpm-ostree install$WANT" ;;
    transactional-update) CMD="transactional-update pkg install$WANT" ;;
    *) CMD='' ;;
  esac
  ROOT=''
  for r in sudo doas; do if have "$r"; then ROOT=$r; break; fi; done
  say "Не хватает системных пакетов:$WANT"
  if [ -z "$CMD" ]; then
    note "Не узнал менеджер пакетов. Поставьте их сами, если что-то не заработает."
  elif [ -n "$FROZEN" ] || [ -z "$SYSTEM" ] || [ -z "$ROOT" ]; then
    note "Продолжаю без них. При желании: ${ROOT:-sudo} $CMD"
  else
    note "Команда: $ROOT $CMD"
    if ask "Выполнить?"; then
      # Списки пакетов в Debian и Ubuntu часто пустые или старые
      if [ "$PM" = apt-get ]; then $ROOT apt-get update || true; fi
      # shellcheck disable=SC2086
      $ROOT $CMD || note "Не получилось, продолжаю без них. Что осталось сделать, покажет jarvis doctor."
    else
      note "Пропускаю. Что осталось сделать, покажет jarvis doctor."
    fi
  fi
fi

# --- исходники

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
trap 'exit 130' INT TERM
fetch() {
  if have curl; then curl -fL --retry 3 --progress-bar -o "$2" "$1"
  elif have wget; then wget -q -O "$2" "$1"
  else die "Нужен curl или wget."; fi
}

HERE=$(dirname "$0")
if [ -f "$HERE/pyproject.toml" ] && [ -f "$HERE/jarvis/cli.py" ]; then
  SRC=$TMP/src
  mkdir "$SRC"
  cp -R "$HERE/jarvis" "$HERE/pyproject.toml" "$HERE/README.md" "$SRC/"
else
  say "Скачиваю Jarvis"
  fetch "https://codeload.github.com/$REPO/tar.gz/$REF" "$TMP/src.tar.gz" || die "Не удалось скачать исходники."
  mkdir "$TMP/unpacked"
  tar -xzf "$TMP/src.tar.gz" -C "$TMP/unpacked"
  SRC=$(echo "$TMP"/unpacked/*)
  [ -f "$SRC/pyproject.toml" ] || die "В $REPO, ветка $REF, нет программы. Другую ветку можно указать так: JARVIS_REF=имя"
fi

# --- своё окружение Python: системные пакеты не затрагиваются

mkdir -p "$APP" "$BIN"
UV=''
if ! find_python; then
  say "Подходящего Python в системе нет, ставлю отдельный (программа uv, без прав администратора)"
  if have uv; then UV=$(command -v uv); else
    fetch "https://github.com/astral-sh/uv/releases/latest/download/uv-$ARCH-unknown-linux-musl.tar.gz" "$TMP/uv.tar.gz" \
      || die "Не удалось скачать uv. Поставьте Python 3.9–3.14 с модулем venv и запустите установщик снова."
    tar -xzf "$TMP/uv.tar.gz" -C "$TMP"
    UV=$(echo "$TMP"/uv-*/uv)
  fi
fi

# Окружение прошлой установки могло остаться от удалённой версии Python
if [ -e "$VENV" ] && ! "$VENV/bin/python" -c 'import sys' >/dev/null 2>&1; then rm -rf "$VENV"; fi
if [ ! -e "$VENV" ]; then
  if [ -n "$UV" ]; then "$UV" venv --quiet --python '>=3.10,<3.15' "$VENV"; else "$PYTHON" -m venv "$VENV"; fi
fi
if [ -x "$VENV/bin/jarvis" ]; then "$VENV/bin/jarvis" quit >/dev/null 2>&1 || true; fi

pip_install() {
  if [ -n "$UV" ]; then "$UV" pip install --python "$VENV/bin/python" --reinstall-package jarvis-linux "$@"
  else "$VENV/bin/python" -m pip install --disable-pip-version-check --upgrade "$@"; fi
}
if [ -z "$UV" ] && ! "$VENV/bin/python" -m pip --version >/dev/null 2>&1; then
  "$VENV/bin/python" -m ensurepip >/dev/null
fi

say "Ставлю Jarvis${VOICE:+ с голосом}"
pip_install "$SRC${VOICE:+[voice]}" || die "Не удалось поставить библиотеки. Сообщение об ошибке выше."
if [ -n "$WINDOW" ]; then
  say "Ставлю окно и значок в трее (около 250 МБ)"
  pip_install 'PySide6>=6.5' || note "Не получилось: интерфейс будет открываться в браузере."
fi

# --- меню программ

mkdir -p "$(dirname "$DESKTOP")" "$(dirname "$ICON")"
cp "$SRC/jarvis/web/icon.svg" "$ICON"
cat > "$DESKTOP" <<ENTRY
[Desktop Entry]
Type=Application
Name=Jarvis
GenericName=Voice Assistant
GenericName[ru]=Голосовой ассистент
Comment=Control the computer by voice
Comment[ru]=Управление компьютером голосом
Exec="$VENV/bin/jarvis"
Icon=jarvis-linux
Categories=Utility;Accessibility;
Keywords=voice;assistant;джарвис;голос;
StartupWMClass=jarvis-linux
Actions=listen;quit;

[Desktop Action listen]
Name=Listen
Name[ru]=Говорить
Exec="$VENV/bin/jarvis" listen

[Desktop Action quit]
Name=Quit
Name[ru]=Завершить
Exec="$VENV/bin/jarvis" quit
ENTRY
if have update-desktop-database; then update-desktop-database "$(dirname "$DESKTOP")" >/dev/null 2>&1 || true; fi

if [ -e "$BIN/jarvis" ] && [ ! -L "$BIN/jarvis" ]; then
  note "$BIN/jarvis занят другой программой, команду jarvis не создаю."
else
  ln -sf "$VENV/bin/jarvis" "$BIN/jarvis"
fi

# --- модели и клавиатура

if [ -n "$MODELS" ]; then
  say "Скачиваю распознавание речи и голос (от 46 до 185 МБ, зависит от мощности компьютера)"
  "$VENV/bin/jarvis" models install || note "Не получилось. Приложение предложит скачать их при первом запуске."
fi

# В X11 клавиши нажимаются и без этого
if [ ! -w /dev/uinput ] && [ -n "$SYSTEM" ] && { [ -n "${WAYLAND_DISPLAY:-}" ] || [ "${XDG_SESSION_TYPE:-}" = wayland ] || [ -z "${DISPLAY:-}" ]; }; then
  say "Чтобы Jarvis мог печатать текст и нажимать клавиши, ему нужен доступ к виртуальной клавиатуре."
  note "Доступ получат все ваши программы, не только Jarvis. Без него работает всё, кроме печати и части управления окнами."
  if ask "Разрешить?"; then "$VENV/bin/jarvis" setup-keys || true; else note "Позже: jarvis setup-keys"; fi
fi

say "Готово. Запустите Jarvis из меню программ${VOICE:+ и скажите: «Джарвис, который час?»}"
note "Проверить, что работает на этом компьютере: jarvis doctor"
case ":$PATH:" in
  *":$BIN:"*) ;;
  *) note "Папки $BIN нет в PATH, поэтому команда jarvis появится после повторного входа или так: $BIN/jarvis" ;;
esac
