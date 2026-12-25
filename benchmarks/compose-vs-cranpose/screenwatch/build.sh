#!/bin/sh
# Usage: build.sh FOLDER
# Builds ScreenWatch into FOLDER/screenwatch.dex with the JDK and the newest
# platform and build tools under the SDK, and writes the hash of its source
# beside it.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=$1
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}
newest() { ls -d "$sdk/$1"/* 2>/dev/null | sort -V | tail -n 1; }
rm -rf "$out/classes"
mkdir -p "$out/classes"
javac -nowarn --release 11 -cp "$(newest platforms)/android.jar" -d "$out/classes" "$here/ScreenWatch.java"
"$(newest build-tools)/d8" --min-api 29 --output "$out" "$out/classes"/*.class
mv "$out/classes.dex" "$out/screenwatch.dex"
shasum -a 256 < "$here/ScreenWatch.java" | cut -d' ' -f1 > "$out/source-sha256"
