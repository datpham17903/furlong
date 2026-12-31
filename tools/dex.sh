#!/bin/bash
# Translates the Java part of the Android version. The result is kept in the project,
# so that building the plugin needs no Java.
#
# Usage: ANDROID_HOME=... tools/dex.sh
set -e
cd "$(dirname "$0")/../plugin/src/android"
platform=$(ls -d "$ANDROID_HOME"/platforms/android-* | sort -V | tail -1)
tools=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
out=$(mktemp -d)
javac -nowarn -source 8 -target 8 -Xlint:-options -bootclasspath "$platform/android.jar" \
    -d "$out" java/furlong/*.java
"$tools/d8" --release --min-api 26 --lib "$platform/android.jar" --output "$out" \
    $(find "$out" -name "*.class")
mv "$out/classes.dex" layer.dex
rm -r "$out"
ls -l layer.dex
