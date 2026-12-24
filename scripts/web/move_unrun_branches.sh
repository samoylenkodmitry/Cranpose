#!/usr/bin/env bash
# Moves the branches that a web app's first screen does not run out of the
# functions that it runs, so the browser compiles less before the first
# picture (cranpose-first-screen-code). Records the code that runs in headless
# Chrome, and with it the WebGPU objects that the page creates ahead of its wasm
# (first_screen_webgpu.mjs). <module> is the app's wasm as <site-dir> serves it; its file is
# rewritten. A recording that fails leaves it as it is where a build goes on
# without one (recording_failed.sh). NODE names the node to run when it is not
# on the PATH.
set -euo pipefail

if [ "$#" -lt 5 ]; then
    echo "usage: $0 <repo-root> <site-dir> <entry-html> <recorded-dir> <module> [query...]" >&2
    exit 2
fi

REPO_ROOT="$1"
SITE_DIR="$2"
ENTRY_HTML="$3"
RECORDED_DIR="$4"
MODULE="$5"
shift 5
MARKED="$RECORDED_DIR/marked.wasm"
MARKS="$RECORDED_DIR/first_screen_code.bin"

first_screen_code() {
    cargo run -q --release --manifest-path "$REPO_ROOT/Cargo.toml" -p cranpose-first-screen-code \
        --bin cranpose-first-screen-code -- "$@"
}

echo "Recording the first screen's code..."
mkdir -p "$RECORDED_DIR"
if first_screen_code mark "$MODULE" "$MARKED" &&
    "${NODE:-node}" "$REPO_ROOT/scripts/web/record_first_screen_code.mjs" \
        "$SITE_DIR" "$ENTRY_HTML" "$MODULE" "$MARKED" "$MARKS" "$@"; then
    first_screen_code move "$MODULE" "$MARKS"
else
    "$REPO_ROOT/scripts/web/recording_failed.sh" \
        "recording the first screen's code failed; its functions keep the branches that it does not run"
fi
