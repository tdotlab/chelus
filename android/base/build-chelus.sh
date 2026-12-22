#!/usr/bin/env bash
# Builds Chelus itself for Android, with Google's NDK, into the app.
#
#     build-chelus.sh [arm64|arm32|x64]...      all three when none is named
#
# Writes app/src/<name>/jniLibs/<abi>/libchelus.so: Android only unpacks and runs files named like a
# library from an app. Needs ANDROID_NDK_HOME (or an ndk folder under ANDROID_HOME), cargo and the
# Rust target (rustup target add ...).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK_LATEST_HOME:-}}
if [ -z "$ndk" ]; then
    ndk=$(ls -d "${ANDROID_HOME:?set ANDROID_HOME or ANDROID_NDK_HOME}"/ndk/* | sort -V | tail -1)
fi
tools="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
out=${CARGO_TARGET_DIR:-$repo/target}

[ $# -gt 0 ] || set -- arm64 arm32 x64
for name in "$@"; do
    case "$name" in
        arm64) abi=arm64-v8a target=aarch64-linux-android clang=aarch64-linux-android26-clang ;;
        arm32) abi=armeabi-v7a target=armv7-linux-androideabi clang=armv7a-linux-androideabi26-clang ;;
        x64) abi=x86_64 target=x86_64-linux-android clang=x86_64-linux-android26-clang ;;
        *) echo "unknown: $name (arm64, arm32 or x64)" >&2; exit 2 ;;
    esac
    low=${target//-/_}
    env "CC_$low=$tools/$clang" "AR_$low=$tools/llvm-ar" "CARGO_TARGET_${low^^}_LINKER=$tools/$clang" \
        cargo build --manifest-path "$repo/Cargo.toml" --release --locked --target "$target"
    to="$here/../app/src/$name/jniLibs/$abi"
    mkdir -p "$to"
    cp "$out/$target/release/chelus" "$to/libchelus.so"
    ls -l "$to/libchelus.so"
done
