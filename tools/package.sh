#!/bin/bash
# Builds the release files for Windows and Android on Linux and puts them into dist/.
#
# Needs mingw-w64, the Rust targets x86_64-pc-windows-gnu and
# aarch64-linux-android, and the Android NDK in ANDROID_NDK_HOME.
#
# Usage: tools/package.sh windows|android
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in
    windows)
        target=x86_64-pc-windows-gnu built=furlong.dll file=furlong.dll ;;
    android)
        target=aarch64-linux-android built=libfurlong.so file=libhachimi_furlong.so
        bin=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
        export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=$bin/aarch64-linux-android26-clang ;;
    *)
        echo "usage: $0 windows|android" >&2; exit 2 ;;
esac
cargo build --release --locked -p furlong --lib --target "$target"
mkdir -p dist
cp "${CARGO_TARGET_DIR:-target}/$target/release/$built" "dist/$file"
echo "dist/$file"
