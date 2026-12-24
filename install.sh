#!/bin/sh
# Установка Jarvis для Linux. Ставит всё в домашнюю папку; права администратора нужны
# только для недостающих системных пакетов и доступа к виртуальной клавиатуре, и установщик
# каждый раз показывает команду и спрашивает.
#
#   sh install.sh                поставить или обновить
#   sh install.sh --build        собрать из исходников (папка рядом или ветка JARVIS_REF)
#   sh install.sh --no-voice     без распознавания и голоса
#   sh install.sh --no-window    без своего окна: интерфейс откроется в браузере
#   sh install.sh --no-system    не трогать системные пакеты
#   sh install.sh --no-models    не скачивать модели (их предложит сама программа)
#   sh install.sh --yes          соглашаться со всеми вопросами
#   sh install.sh --uninstall    удалить (--purge — вместе с настройками и моделями)
set -eu

REPO=Elmortal/Jarvis-linux
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
CONFIG=${XDG_CONFIG_HOME:-$HOME/.config}
APP=$DATA/jarvis-linux
PROGRAM=$APP/bin/jarvis
BIN=$HOME/.local/bin
DESKTOP=$DATA/applications/jarvis-linux.desktop
ICON=$DATA/icons/hicolor/scalable/apps/jarvis-linux.svg

BUILD=${JARVIS_REF:+1} VOICE=1 WINDOW=1 SYSTEM=1 MODELS=1 YES='' REMOVE='' PURGE=''
for arg in "$@"; do
  case $arg in
    --build) BUILD=1 ;;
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

# До версии 0.2 программа была на Python и жила в venv
stop_running() {
  for old in "$PROGRAM" "$APP/venv/bin/jarvis"; do
    if [ -x "$old" ]; then "$old" quit >/dev/null 2>&1 || true; fi
  done
}

# --- удаление

if [ -n "$REMOVE" ]; then
  stop_running
  if [ -L "$BIN/jarvis" ]; then rm -f "$BIN/jarvis"; fi
  rm -rf "${APP:?}/bin" "$APP/venv" "$APP/python"
  rm -f "$DESKTOP" "$ICON" "$CONFIG/autostart/jarvis-linux.desktop"
  if [ -n "$PURGE" ]; then
    rm -rf "$APP" "$CONFIG/jarvis-linux" "${XDG_CACHE_HOME:-$HOME/.cache}/jarvis-linux"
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

LIBC=''
for f in /lib/ld-musl-*; do if [ -e "$f" ]; then LIBC=-musl; fi; done
if ls /lib*/ld-linux* /lib/*/ld-linux* >/dev/null 2>&1; then LIBC=''; fi
if [ -n "$LIBC" ] && [ -n "$VOICE" ]; then
  note "Система на musl: библиотеки голоса для неё нет, остаются команды с клавиатуры, окно и телефон."
  note "Чтобы был голос, поставьте Jarvis в контейнер Distrobox с Ubuntu или Fedora."
  VOICE='' MODELS=''
fi

PM=''
for p in rpm-ostree transactional-update apt-get dnf pacman zypper xbps-install apk emerge eopkg; do
  if have "$p"; then PM=$p; break; fi
done
FROZEN=''  # системный раздел только для чтения: пакеты появятся после перезагрузки, поэтому сами не ставим
case $PM in rpm-ostree|transactional-update) FROZEN=1 ;; esac
if [ "$ID" = steamos ]; then FROZEN=1; fi

# Спрашивает и ставит системные пакеты
packages() {
  LIST=" $*"
  case $PM in
    apt-get) CMD='apt-get install -y' ;;
    dnf) CMD='dnf install -y' ;;
    pacman) CMD='pacman -S --needed --noconfirm' ;;
    zypper) CMD='zypper --non-interactive install' ;;
    xbps-install) CMD='xbps-install -Sy' ;;
    apk) CMD='apk add' ;;
    emerge) CMD='emerge --noreplace' ;;
    eopkg) CMD='eopkg install -y' ;;
    rpm-ostree) CMD='rpm-ostree install' ;;
    transactional-update) CMD='transactional-update pkg install' ;;
    *) CMD='' ;;
  esac
  ROOT=''
  for r in sudo doas; do if have "$r"; then ROOT=$r; break; fi; done
  say "Не хватает системных пакетов:$LIST"
  if [ -z "$CMD" ]; then
    note "Не узнал менеджер пакетов. Поставьте их сами, если что-то не заработает."
  elif [ -n "$FROZEN" ] || [ -z "$SYSTEM" ] || [ -z "$ROOT" ]; then
    note "Продолжаю без них. При желании: ${ROOT:-sudo} $CMD$LIST"
  else
    note "Команда: $ROOT $CMD$LIST"
    if ! ask "Выполнить?"; then
      note "Пропускаю. Что осталось сделать, покажет jarvis doctor."
      return 0
    fi
    if [ "$PM" = apt-get ]; then $ROOT apt-get update || true; fi  # списки пакетов часто пустые или старые
    # shellcheck disable=SC2086
    if ! $ROOT $CMD$LIST; then
      # Одно незнакомое имя отменяет всю команду, поэтому пробуем по одному
      for p in $LIST; do $ROOT $CMD "$p" || note "Не поставился пакет $p. Что осталось сделать, покажет jarvis doctor."; done
      if [ "$PM" = pacman ]; then
        UPDATE='sudo pacman -Syu'
        if have furros-update; then UPDATE=furros-update; fi
        note "Если pacman не нашёл файлы на сервере, списки пакетов устарели: обновите систему ($UPDATE) и запустите установщик снова."
      fi
    fi
  fi
}

# --- программа

mkdir -p "$APP" "$BIN"
TMP=$(mktemp -d "$APP/install-XXXXXX")  # не /tmp: там бывает мало места и запрещён запуск
trap 'rm -rf "$TMP"' EXIT
trap 'exit 130' INT TERM
fetch() {
  if have curl; then curl -fL --retry 3 --progress-bar -o "$2" "$1"
  elif have wget; then wget -q -O "$2" "$1"
  else die "Нужен curl или wget."; fi
}
unpack() { mkdir "$TMP/new" && tar -xzf "$1" -C "$TMP/new"; }
starts() {
  "$TMP/new/jarvis" --version >/dev/null 2>&1 && return 0
  rm -rf "$TMP/new"
  return 1
}

build() {
  HERE=$(dirname "$0")
  if [ -z "${JARVIS_REF:-}" ] && [ -f "$HERE/Cargo.toml" ] && [ -f "$HERE/src/main.rs" ]; then
    SRC=$HERE
  else
    say "Скачиваю исходники"
    fetch "https://codeload.github.com/$REPO/tar.gz/${JARVIS_REF:-main}" "$TMP/src.tar.gz" || die "Не удалось скачать исходники."
    mkdir "$TMP/src"
    tar -xzf "$TMP/src.tar.gz" -C "$TMP/src"
    SRC=$(echo "$TMP"/src/*)
    [ -f "$SRC/Cargo.toml" ] || die "В $REPO, ветка ${JARVIS_REF:-main}, нет программы на Rust. Другую ветку можно указать так: JARVIS_REF=имя"
  fi
  # Компилятору нужны компоновщик и заголовки системы
  if ! have cc; then
    case $PM in apt-get) packages gcc libc6-dev ;; apk) packages gcc musl-dev ;; *) packages gcc ;; esac
  fi
  have cc || die "Для сборки нужен компилятор C (пакет gcc)."
  CARGO=''
  if have cargo; then
    minor=$(cargo --version | sed -n 's/^cargo 1\.\([0-9]*\)\..*/\1/p')
    if [ "${minor:-0}" -ge 88 ]; then CARGO=cargo; fi
  fi
  if [ -z "$CARGO" ]; then
    say "Скачиваю компилятор Rust. Он нужен только для сборки и потом удалится"
    export RUSTUP_HOME="$TMP/rustup" CARGO_HOME="$TMP/cargo"
    fetch "https://static.rust-lang.org/rustup/dist/$ARCH-unknown-linux-$([ -n "$LIBC" ] && echo musl || echo gnu)/rustup-init" "$TMP/rustup-init" || die "Для $ARCH нет готового Rust. Поставьте cargo 1.88 или новее и повторите."
    chmod +x "$TMP/rustup-init"
    "$TMP/rustup-init" -y -q --profile minimal --no-modify-path --default-toolchain stable || die "Rust не установился."
    CARGO=$CARGO_HOME/bin/cargo
  fi
  say "Собираю Jarvis, это несколько минут"
  # Библиотеки окна и голоса подключаются на ходу, поэтому программа не должна быть статической
  if [ -n "$LIBC" ]; then export RUSTFLAGS='-C target-feature=-crt-static'; fi
  "$CARGO" build --release --locked --manifest-path "$SRC/Cargo.toml" --target-dir "$TMP/target" || die "Сборка не удалась. Сообщение об ошибке выше."
  mkdir "$TMP/new"
  cp "$TMP/target/release/jarvis" "$SRC/web/icon.svg" "$TMP/new/"
  "$TMP/new/jarvis" --version >/dev/null || die "Собранная программа не запускается."
}

if [ -n "$LIBC" ] && ! ls /lib/libgcc_s.so.1 /usr/lib/libgcc_s.so.1 >/dev/null 2>&1; then packages libgcc; fi
if [ -n "${JARVIS_FILE:-}" ]; then
  unpack "$JARVIS_FILE"
  starts || die "Программа из $JARVIS_FILE здесь не запускается."
elif [ -n "$BUILD" ]; then
  build
else
  say "Скачиваю Jarvis"
  if ! { fetch "https://github.com/$REPO/releases/latest/download/jarvis-$ARCH-linux$LIBC.tar.gz" "$TMP/jarvis.tar.gz" && unpack "$TMP/jarvis.tar.gz" && starts; }; then
    note "Готовой программы для этой системы нет."
    if [ "$ID" = nixos ]; then
      die "В NixOS чужие программы не запускаются без прослойки. Включите programs.nix-ld.enable = true
или поставьте Jarvis в контейнер Distrobox (distrobox create -i ubuntu:24.04 jarvis) и запустите установщик внутри него."
    fi
    ask "Собрать из исходников? Временно займёт около гигабайта" || die "Установка отменена."
    build
  fi
fi

stop_running
mkdir -p "$APP/bin"
mv -f "$TMP/new/jarvis" "$PROGRAM"
chmod 755 "$PROGRAM"
rm -rf "$APP/venv" "$APP/python"

# --- системные пакеты: чего не хватает, знает сама программа

# shellcheck disable=SC2046
WANT=$("$PROGRAM" packages $([ -n "$VOICE" ] || echo voice) $([ -n "$WINDOW" ] || echo window))
# shellcheck disable=SC2086
if [ -n "$WANT" ]; then packages $WANT; fi

# --- меню программ

mkdir -p "$(dirname "$DESKTOP")" "$(dirname "$ICON")"
cp "$TMP/new/icon.svg" "$ICON"
# Последняя строка разрешает печатать в Plasma до 6.8: там KWin пускает к клавиатуре только названные программы
cat > "$DESKTOP" <<ENTRY
[Desktop Entry]
Type=Application
Name=Jarvis
GenericName=Voice Assistant
GenericName[ru]=Голосовой ассистент
Comment=Control the computer by voice
Comment[ru]=Управление компьютером голосом
Exec="$PROGRAM"
Icon=jarvis-linux
Categories=Utility;Accessibility;
Keywords=voice;assistant;джарвис;голос;
StartupWMClass=jarvis-linux
Actions=listen;quit;
X-KDE-Wayland-Interfaces=org_kde_kwin_fake_input

[Desktop Action listen]
Name=Listen
Name[ru]=Говорить
Exec="$PROGRAM" listen

[Desktop Action quit]
Name=Quit
Name[ru]=Завершить
Exec="$PROGRAM" quit
ENTRY
if have update-desktop-database; then update-desktop-database "$(dirname "$DESKTOP")" >/dev/null 2>&1 || true; fi

if [ -e "$BIN/jarvis" ] && [ ! -L "$BIN/jarvis" ]; then
  note "$BIN/jarvis занят другой программой, команду jarvis не создаю."
else
  ln -sf "$PROGRAM" "$BIN/jarvis"
fi
# В записи автозапуска мог остаться путь прежней версии
if [ -e "$CONFIG/autostart/jarvis-linux.desktop" ]; then "$PROGRAM" autostart on >/dev/null || true; fi

# --- модели и клавиатура

if [ -n "$MODELS" ]; then
  say "Скачиваю распознавание речи и голос (от 57 до 196 МБ, зависит от мощности компьютера)"
  "$PROGRAM" models install || note "Не получилось. Программа предложит скачать их при первом запуске."
fi

if [ -n "$SYSTEM" ] && ! "$PROGRAM" can-type; then
  say "Чтобы Jarvis мог печатать текст и нажимать клавиши, ему нужен доступ к виртуальной клавиатуре."
  note "Доступ получат все ваши программы, не только Jarvis. Без него работает всё, кроме печати и части управления окнами."
  if ask "Разрешить?"; then "$PROGRAM" setup-keys || true; else note "Позже: jarvis setup-keys"; fi
fi

say "Готово. Запустите Jarvis из меню программ${VOICE:+ и скажите: «Джарвис, который час?»}"
note "Проверить, что работает на этом компьютере: jarvis doctor"
case ":$PATH:" in
  *":$BIN:"*) ;;
  *) note "Папки $BIN нет в PATH, поэтому команда jarvis появится после повторного входа или так: $BIN/jarvis" ;;
esac
