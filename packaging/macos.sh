#!/bin/sh
# Builds "build/Carrot Code.app" for this Mac's architecture: a release build, the bundle, an icon made from
# carrotcode.png, and an ad-hoc signature (or the identity in MACOS_SIGN_IDENTITY).
set -eu
cd "$(dirname "$0")/.."

export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --locked --release

app="build/Carrot Code.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "${CARGO_TARGET_DIR:-target}/release/carrotcode" "$app/Contents/MacOS/carrotcode"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"

# The icon, at each size the icon set takes up to the source's 256 pixels.
work=$(mktemp -d)
iconset="$work/CarrotCode.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256; do
    sips -z "$size" "$size" carrotcode.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
done
for size in 16 32 128; do
    double=$((size * 2))
    sips -z "$double" "$double" carrotcode.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/CarrotCode.icns"
rm -rf "$work"

cp LICENSE NOTICE assets/fonts/Monaspace-LICENSE.txt "$app/Contents/Resources/"

codesign --force --sign "${MACOS_SIGN_IDENTITY:--}" "$app"
printf '%s\n' "$app"
