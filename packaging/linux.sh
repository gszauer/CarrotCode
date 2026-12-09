#!/bin/sh
# Builds Carrot Code for Linux and stages an install tree under PREFIX (default /usr/local), inside DESTDIR when set:
#   bin/carrotcode
#   share/applications/carrotcode.desktop
#   share/icons/hicolor/<size>/apps/carrotcode.png   (16 to 512 pixels)
#   share/licenses/carrotcode/                       (LICENSE, NOTICE and the font licence)
# Usage: ./packaging/linux.sh [PREFIX]. SKIP_BUILD=1 stages an existing release build; CARGO_TARGET_DIR is honoured.
# Carrot Code has no file format of its own, so there is no shared-mime-info package: the desktop file lists the
# standard text and source types it opens.
set -eu
cd "$(dirname "$0")/.."

prefix=${1:-${PREFIX:-/usr/local}}
root="${DESTDIR:-}$prefix"

if [ "${SKIP_BUILD:-0}" != 1 ]; then
    cargo build --locked --release
fi

install -Dm755 "${CARGO_TARGET_DIR:-target}/release/carrotcode" "$root/bin/carrotcode"
install -Dm644 packaging/linux/carrotcode.desktop "$root/share/applications/carrotcode.desktop"
for size in 16 32 48 64 128 256 512; do
    install -Dm644 "packaging/linux/icons/${size}x${size}/carrotcode.png" "$root/share/icons/hicolor/${size}x${size}/apps/carrotcode.png"
done
for file in LICENSE NOTICE assets/fonts/Monaspace-LICENSE.txt; do
    install -Dm644 "$file" "$root/share/licenses/carrotcode/$(basename "$file")"
done
printf '%s\n' "$root"
