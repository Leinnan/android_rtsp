#!/usr/bin/env bash
# Builds the Rust part of the Android app: Kotlin bindings and the native
# library. Gradle then packages both.
#
#   ./build-android.sh [device|emulator|all] [debug|release]
#
# device    arm64-v8a: phones, and emulators on Apple silicon (default)
# emulator  x86_64: emulators on Intel
# all       every ABI the app supports
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$root"

case "${1:-device}" in
    device) targets=(-t arm64-v8a) ;;
    emulator) targets=(-t x86_64) ;;
    all) targets=(-t arm64-v8a -t armeabi-v7a -t x86_64) ;;
    *) echo "unknown target: $1 (use device, emulator or all)" >&2; exit 1 ;;
esac
case "${2:-debug}" in
    debug) profile=() ;;
    release) profile=(--release) ;;
    *) echo "unknown build type: $2 (use debug or release)" >&2; exit 1 ;;
esac

# The CLI must match the crate, or it finds no bindings in the build.
locked="$(awk '/^name = "boltffi"$/ { found = 1; next } found && /^version = / { gsub(/"/, "", $3); print $3; exit }' Cargo.lock)"
installed="$(boltffi --version 2>/dev/null | awk '{ print $2 }' || true)"
if [[ "$installed" != "$locked" ]]; then
    echo "error: boltffi CLI $locked is needed (found: ${installed:-none})" >&2
    echo "       cargo install boltffi_cli --version $locked --locked --force" >&2
    exit 1
fi

if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "error: cargo-ndk is needed (cargo install cargo-ndk)" >&2
    exit 1
fi

if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
    ANDROID_NDK_HOME="$(find "$sdk/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V | tail -1 || true)"
    if [[ -z "$ANDROID_NDK_HOME" ]]; then
        echo "error: ANDROID_NDK_HOME is not set and no NDK was found under $sdk/ndk" >&2
        exit 1
    fi
    export ANDROID_NDK_HOME
fi

echo "==> Kotlin bindings"
rm -rf android/generated
# A target directory of its own: an ordinary build must not pick up the
# records this one leaves behind.
(cd crates/android_bridge && CARGO_TARGET_DIR="$root/target/boltffi-generate" boltffi generate kotlin)

echo "==> Native library"
libs=android/app/src/main/jniLibs
rm -rf "$libs"
# API 26 is the app's minSdk.
cargo ndk "${targets[@]}" --platform 26 -o "$libs" build --locked -p android_bridge ${profile[@]+"${profile[@]}"}
# cargo-ndk also copies shared libraries of dependencies, which the bridge
# already contains.
find "$libs" -name '*.so' ! -name libandroid_bridge.so -delete
find "$libs" -name '*.so' -exec ls -lh {} \;
