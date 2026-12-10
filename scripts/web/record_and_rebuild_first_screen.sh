#!/usr/bin/env bash
# Records a web app's first-screen pipelines in headless Chrome, invokes the
# caller-supplied rebuild command with CRANPOSE_FIRST_SCREEN_PIPELINES set, and
# writes the matching exact WebGL stages to pkg/first_screen_glsl.txt.
set -euo pipefail

if [ "$#" -lt 5 ]; then
    echo "usage: $0 <repo-root> <site-dir> <entry-html> <recorded-dir> <glsl-out> -- <rebuild-cmd...>" >&2
    exit 2
fi

REPO_ROOT="$1"
SITE_DIR="$2"
ENTRY_HTML="$3"
RECORDED_DIR="$4"
GLSL_OUT="$5"
shift 5

if [ "${1:-}" != "--" ] || [ "$#" -lt 2 ]; then
    echo "usage: $0 <repo-root> <site-dir> <entry-html> <recorded-dir> <glsl-out> -- <rebuild-cmd...>" >&2
    exit 2
fi
shift

rm -f "$GLSL_OUT"

echo "Recording the first screen's pipelines..."
if node "$REPO_ROOT/scripts/web/record_first_screen.mjs" "$SITE_DIR" "$ENTRY_HTML" "$RECORDED_DIR"; then
    echo "Rebuilding GPU WASM module with recorded first-screen pipelines..."
    CRANPOSE_FIRST_SCREEN_PIPELINES="$RECORDED_DIR/first_screen_pipelines.bin" "$@"
    cargo run -q --manifest-path "$REPO_ROOT/Cargo.toml" -p cranpose-gl-templates \
        --bin cranpose-first-screen-glsl -- \
        "$RECORDED_DIR/first_screen_stages.txt" "$GLSL_OUT"
else
    echo "Warning: recording the first screen failed; the page builds its pipelines in its first frame"
fi
