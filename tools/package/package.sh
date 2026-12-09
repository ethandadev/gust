#!/bin/sh
set -eu

cd "$(dirname "$0")/../.."
cargo build --release --locked
target=${CARGO_TARGET_DIR:-target}
app="$target/release/Gust.app"
helper="$app/Contents/XPCServices/GustRenderer.xpc"

mkdir -p "$app/Contents/MacOS" "$helper/Contents/MacOS"
install -m 755 "$target/release/gust" "$app/Contents/MacOS/Gust"
install -m 755 "$target/release/gust" "$helper/Contents/MacOS/GustRenderer"
install -m 644 platform/macos/resources/Info.plist "$app/Contents/Info.plist"
install -m 644 platform/macos/resources/Renderer-Info.plist "$helper/Contents/Info.plist"

codesign --force --sign - --options runtime --entitlements platform/macos/resources/renderer.entitlements "$helper"
codesign --force --sign - --options runtime "$app"
codesign --verify --deep --strict "$app"
printf 'Gust app: %s\n' "$app"
