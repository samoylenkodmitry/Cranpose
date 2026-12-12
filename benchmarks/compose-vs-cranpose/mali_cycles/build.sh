#!/bin/sh
# Builds mali_cycles for 64-bit Android phones into the given folder
# (default ~/.cache/cranpose/mali_cycles) with the NDK that ANDROID_NDK_HOME
# names, or else the newest under the SDK, and writes the hash of its sources
# beside it. The first build fetches Arm's HWCPipe.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$HOME/.cache/cranpose/mali_cycles}
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Library/Android/sdk}}
ndk=${ANDROID_NDK_HOME:-$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -n 1)}
if [ ! -f "$ndk/build/cmake/android.toolchain.cmake" ]; then
    echo "mali_cycles: no NDK at '$ndk'" >&2
    exit 1
fi
mkdir -p "$out"
cmake -S "$here" -B "$out/build" -G Ninja -DCMAKE_BUILD_TYPE=MinSizeRel \
    -DCMAKE_TOOLCHAIN_FILE="$ndk/build/cmake/android.toolchain.cmake" \
    -DANDROID_ABI=arm64-v8a -DANDROID_PLATFORM=android-29 -DANDROID_STL=c++_static > "$out/build.log"
cmake --build "$out/build" >> "$out/build.log"
"$ndk"/toolchains/llvm/prebuilt/*/bin/llvm-strip -o "$out/mali_cycles" "$out/build/mali_cycles"
cat "$here/mali_cycles.cpp" "$here/CMakeLists.txt" | shasum -a 256 | cut -d' ' -f1 > "$out/source-sha256"
echo "$out/mali_cycles"
