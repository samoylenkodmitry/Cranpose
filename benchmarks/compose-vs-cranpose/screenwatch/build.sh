#!/bin/sh
# Usage: build.sh FOLDER
# Builds ScreenWatch into FOLDER/screenwatch.dex with the JDK and the newest
# platform and build tools under the SDK, and writes the hash of its source
# beside it. Two boards on one machine may build it at the same time.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=$1
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}
newest() { ls -d "$sdk/$1"/* 2>/dev/null | sort -V | tail -n 1; }
mkdir -p "$out"
work=$(mktemp -d "$out/build.XXXXXX")
trap 'rm -rf "$work"' EXIT
javac -nowarn --release 11 -cp "$(newest platforms)/android.jar" -d "$work" "$here/ScreenWatch.java"
"$(newest build-tools)/d8" --min-api 29 --output "$work" "$work"/*.class
mv "$work/classes.dex" "$out/screenwatch.dex"
shasum -a 256 < "$here/ScreenWatch.java" | cut -d' ' -f1 > "$out/source-sha256"
