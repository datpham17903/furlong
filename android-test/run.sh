#!/bin/bash
# Builds the plugin and the test app for the connected device or emulator, and
# installs them together with sample races.
#
# Usage: ANDROID_HOME=... ANDROID_NDK_HOME=... android-test/run.sh [x86_64|aarch64] [cargo profile]
set -e
cd "$(dirname "$0")/.."
arch=${1:-x86_64}; profile=${2:-dev}
target=$arch-linux-android
[ "$arch" = aarch64 ] && abi=arm64-v8a || abi=$arch
platform=$(ls -d "$ANDROID_HOME"/platforms/android-* | sort -V | tail -1)
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
bin=$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin
linker=CARGO_TARGET_$(echo "$target" | tr a-z- A-Z_)_LINKER
export "$linker=$bin/$target""26-clang"
cargo build --profile "$profile" --target "$target" -p furlong -p furlong-android-test --lib
[ "$profile" = dev ] && folder=debug || folder=$profile
built=${CARGO_TARGET_DIR:-target}/$target/$folder
out=${CARGO_TARGET_DIR:-target}/android-test; rm -rf "$out"; mkdir -p "$out/lib/$abi" "$out/classes"
cp "$built/libfurlong.so" "$out/lib/$abi/libhachimi_furlong.so"
cp "$built/libfurlong_test.so" "$out/lib/$abi/"
"$bin/llvm-strip" "$out/lib/$abi/"*.so
javac -nowarn -source 8 -target 8 -Xlint:-options -bootclasspath "$platform/android.jar" \
    -d "$out/classes" $(find android-test/app/java -name "*.java")
"$tools/d8" --min-api 26 --lib "$platform/android.jar" --output "$out" $(find "$out/classes" -name "*.class")
"$tools/aapt2" link -o "$out/base.apk" -I "$platform/android.jar" --manifest android-test/app/AndroidManifest.xml
(cd "$out" && zip -qr base.apk classes.dex lib && "$tools/zipalign" -f -p 4 base.apk test.apk)
[ -f "$HOME/.android/debug.keystore" ] || { mkdir -p "$HOME/.android"; keytool -genkeypair \
    -keystore "$HOME/.android/debug.keystore" -storepass android -keypass android -alias debug \
    -keyalg RSA -validity 10000 -dname "CN=Debug" 2>/dev/null; }
"$tools/apksigner" sign --ks "$HOME/.android/debug.keystore" --ks-pass pass:android "$out/test.apk"
ls -l "$out/test.apk"
adb install -r -g "$out/test.apk"
