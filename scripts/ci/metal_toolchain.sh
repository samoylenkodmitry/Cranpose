#!/usr/bin/env bash
set -euo pipefail

# Ends a job at once on a Mac that cannot compile Metal shaders. An update of
# Xcode drops its Metal toolchain. On 2026-12-24 the runners of macm3 failed four
# jobs that way, each of them minutes into its build with the output of another
# build script.

if ! xcrun -sdk macosx --find metallib >/dev/null 2>&1; then
    echo "::error::Xcode on $(hostname) has no Metal toolchain; run there: xcodebuild -downloadComponent MetalToolchain"
    exit 1
fi
