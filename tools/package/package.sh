#!/bin/sh
# Builds the release binary and assembles the signed Gust.app around it.
#
#   tools/package/package.sh                 release app at target/release/Gust.app
#   tools/package/package.sh --test-hooks    app with the test-only trust hooks compiled in, at
#                                            target/test-hooks/release/Gust.app
#
# The test hooks let the app-driving scripts in tools/ trust a loopback fixture certificate
# (GUST_TEST_FIXTURE_ROOT). They are a security-relevant difference, so that app is built in its own
# target directory and must never be distributed. An ordinary release app ignores the variable.
set -eu

cd "$(dirname "$0")/../.."
features=""
case "${1:-}" in
"") ;;
--test-hooks)
    features="--features test-hooks"
    CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/test-hooks"
    export CARGO_TARGET_DIR
    ;;
*)
    printf 'usage: %s [--test-hooks]\n' "$0" >&2
    exit 2
    ;;
esac

# shellcheck disable=SC2086
cargo build --release --locked -p gust $features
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
if [ -n "$features" ]; then
    printf 'WARNING: built with test hooks. Use it for scripted tests only; do not distribute it.\n'
fi
