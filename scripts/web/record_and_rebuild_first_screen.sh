#!/usr/bin/env bash
# Records a web app's first-screen pipelines in headless Chrome, embeds them
# into the wasm-bindgen snippet under <pkg-dir>/snippets/, puts the snippets
# into the page's module, and writes the matching exact WebGL stages to
# <pkg-dir>/first_screen_glsl.txt.
set -euo pipefail

if [ "$#" -ne 5 ]; then
    echo "usage: $0 <repo-root> <site-dir> <entry-html> <recorded-dir> <pkg-dir>" >&2
    exit 2
fi

REPO_ROOT="$1"
SITE_DIR="$2"
ENTRY_HTML="$3"
RECORDED_DIR="$4"
PKG_DIR="$5"
GLSL_OUT="$PKG_DIR/first_screen_glsl.txt"

rm -f "$GLSL_OUT"

echo "Recording the first screen's pipelines..."
if node "$REPO_ROOT/scripts/web/record_first_screen.mjs" "$SITE_DIR" "$ENTRY_HTML" "$RECORDED_DIR"; then
    echo "Embedding recorded first-screen pipelines into web package..."
    node "$REPO_ROOT/scripts/web/embed_first_screen.mjs" \
        "$PKG_DIR" \
        "$RECORDED_DIR/first_screen_pipelines.bin"
    cargo run -q --manifest-path "$REPO_ROOT/Cargo.toml" -p cranpose-shader-precompile \
        --bin cranpose-first-screen-glsl -- \
        "$RECORDED_DIR/first_screen_stages.txt" "$GLSL_OUT"
else
    "$REPO_ROOT/scripts/web/recording_failed.sh" \
        "recording the first screen failed; the page builds its pipelines in its first frame"
fi
