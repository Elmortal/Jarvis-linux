#!/bin/sh
# Готовая программа для выпуска: собирается в системе со старой glibc (или в Alpine — для musl),
# поэтому запускается и в новых, и в старых дистрибутивах.
# Запуск в контейнере: build.sh <имя архива>. Результат — dist/<имя>.tar.gz
set -eu
cd /src
if command -v apk >/dev/null; then
  apk add -q curl gcc musl-dev
  export RUSTFLAGS='-C target-feature=-crt-static'  # статическая программа не смогла бы подключать библиотеки окна
else
  dnf install -yq gcc tar gzip
fi
curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --release --locked --target-dir /tmp/target

# Лицензии библиотек, которые попали внутрь программы
cargo vendor --locked -q /tmp/vendor >/dev/null
mkdir -p /tmp/pack dist
cp /tmp/target/release/jarvis web/icon.svg LICENSE /tmp/pack/
{
  cat web/LICENSES.txt
  for name in $(cargo tree --locked --prefix none --edges normal --format '{lib}|{p}' | grep -v 'jarvis' | sed 's/.*|\([^ ]*\) .*/\1/' | sort -u); do
    for file in /tmp/vendor/"$name"/LICEN* /tmp/vendor/"$name"/COPYING*; do
      if [ -f "$file" ]; then printf '\n===== %s: %s\n\n' "$name" "$(basename "$file")"; cat "$file"; fi
    done
  done
} > /tmp/pack/LICENSES.txt
tar -czf "dist/$1.tar.gz" -C /tmp/pack jarvis icon.svg LICENSE LICENSES.txt
ls -l "dist/$1.tar.gz"
/tmp/pack/jarvis --version
grep -c '=====' /tmp/pack/LICENSES.txt
