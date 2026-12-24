#!/bin/bash
# Конец журнала — в заметки проверки: они видны сразу, без захода в журнал.
# notes.sh <success|…> <заголовок> <сколько строк> <файл>
set -u
[ -f "$4" ] || exit 0
kind=error
if [ "$1" = success ]; then kind=notice; fi
work=$(mktemp -d)
# Одна заметка вмещает 4 КБ
tr '\r' '\n' < "$4" | grep -v '━\|^[a-z0-9.-]*: [0-9]*%$\|^dbus-daemon\|xdg-desktop-portal' | grep . | cut -c1-600 | tail -n "$3" | split -C 3300 - "$work/part-"
n=0
for part in "$work"/part-*; do
  n=$((n + 1))
  echo "::$kind title=$2 $n::$(sed 's/%/%25/g' "$part" | awk '{printf "%s%%0A", $0}')"
done
