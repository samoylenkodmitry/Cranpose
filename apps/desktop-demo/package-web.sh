#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OUTPUT_DIR="${1:?Usage: package-web.sh OUTPUT_DIR [PACKAGE_DIR] [INDEX_HTML]}"
PACKAGE_DIR="${2:-$SCRIPT_DIR/pkg}"
INDEX_HTML="${3:-$SCRIPT_DIR/index.html}"
MODULE_FILE="$PACKAGE_DIR/desktop_app.js"
WASM_FILE="$PACKAGE_DIR/desktop_app_bg.wasm"
CPU_DIR="$PACKAGE_DIR/cpu"
CPU_MODULE_FILE="$CPU_DIR/desktop_app.js"
CPU_WASM_FILE="$CPU_DIR/desktop_app_bg.wasm"
# The exact GLSL of the first screen's WebGL stages, which a release built
# with first-screen records fetches beside its wasm.
GLSL_FILE="$PACKAGE_DIR/first_screen_glsl.txt"
# The WebGPU objects of the first screen, which such a release creates ahead of
# its wasm.
WEBGPU_FILE="$PACKAGE_DIR/first_screen_webgpu.json"
# The page's icons: the source drawing, and the 180 pixel picture iOS takes for
# a home screen shortcut, the same one the iOS app shows.
FAVICON_FILE="$SCRIPT_DIR/assets/icon/icon.svg"
TOUCH_ICON_FILE="$SCRIPT_DIR/../ios-demo/ios/CranposeDemo/AppIcon60x60@3x.png"

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$@" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$@" | awk '{print $1}'
    else
        echo "A SHA-256 tool (sha256sum or shasum) is required" >&2
        exit 1
    fi
}

hash_snippets() {
    local dir="$1"
    if [ -d "$dir/snippets" ]; then
        (
            cd "$dir"
            find snippets -type f | LC_ALL=C sort | while IFS= read -r file; do
                printf '%s\0' "$file"
                sha256 "$file"
            done
        )
    fi | sha256
}

for required_file in "$INDEX_HTML" "$MODULE_FILE" "$WASM_FILE" "$FAVICON_FILE" "$TOUCH_ICON_FILE"; do
    if [ ! -f "$required_file" ]; then
        echo "Required web release file is missing: $required_file" >&2
        exit 1
    fi
done

has_cpu=0
if [ -f "$CPU_MODULE_FILE" ] || [ -f "$CPU_WASM_FILE" ]; then
    for required_file in "$CPU_MODULE_FILE" "$CPU_WASM_FILE"; do
        if [ ! -f "$required_file" ]; then
            echo "Required CPU fallback web release file is missing: $required_file" >&2
            exit 1
        fi
    done
    has_cpu=1
fi

if [ -e "$OUTPUT_DIR" ]; then
    echo "Web release output already exists: $OUTPUT_DIR" >&2
    exit 1
fi

module_hash="$(sha256 "$MODULE_FILE")"
wasm_hash="$(sha256 "$WASM_FILE")"
snippet_hash="$(hash_snippets "$PACKAGE_DIR")"
glsl_hash="$(if [ -f "$GLSL_FILE" ]; then sha256 "$GLSL_FILE"; fi)"
webgpu_hash="$(if [ -f "$WEBGPU_FILE" ]; then sha256 "$WEBGPU_FILE"; fi)"
bundle_hash="$(printf '%s%s%s%s%s' "$module_hash" "$wasm_hash" "$snippet_hash" "$glsl_hash" "$webgpu_hash" | sha256)"
bundle_relative="assets/$bundle_hash"
bundle_dir="$OUTPUT_DIR/$bundle_relative"

mkdir -p "$bundle_dir"
cp "$FAVICON_FILE" "$OUTPUT_DIR/favicon.svg"
cp "$TOUCH_ICON_FILE" "$OUTPUT_DIR/apple-touch-icon.png"
cp "$MODULE_FILE" "$bundle_dir/desktop_app.js"
cp "$WASM_FILE" "$bundle_dir/desktop_app_bg.wasm"
if [ -d "$PACKAGE_DIR/snippets" ]; then
    cp -R "$PACKAGE_DIR/snippets" "$bundle_dir/snippets"
fi
if [ -f "$GLSL_FILE" ]; then
    cp "$GLSL_FILE" "$bundle_dir/first_screen_glsl.txt"
fi
if [ -f "$WEBGPU_FILE" ]; then
    cp "$WEBGPU_FILE" "$bundle_dir/first_screen_webgpu.json"
fi

cpu_bundle_relative=""
if [ "$has_cpu" -eq 1 ]; then
    cpu_module_hash="$(sha256 "$CPU_MODULE_FILE")"
    cpu_wasm_hash="$(sha256 "$CPU_WASM_FILE")"
    cpu_snippet_hash="$(hash_snippets "$CPU_DIR")"
    cpu_bundle_hash="$(printf '%s%s%s' "$cpu_module_hash" "$cpu_wasm_hash" "$cpu_snippet_hash" | sha256)"
    cpu_bundle_relative="assets/$cpu_bundle_hash"
    cpu_bundle_dir="$OUTPUT_DIR/$cpu_bundle_relative"
    mkdir -p "$cpu_bundle_dir"
    cp "$CPU_MODULE_FILE" "$cpu_bundle_dir/desktop_app.js"
    cp "$CPU_WASM_FILE" "$cpu_bundle_dir/desktop_app_bg.wasm"
    if [ -d "$CPU_DIR/snippets" ]; then
        cp -R "$CPU_DIR/snippets" "$cpu_bundle_dir/snippets"
    fi
fi

# The page names the files of its own build, so it loads them without a question
# about their names. A build without the CPU module has null in its place.
if [ "$has_cpu" -eq 1 ]; then
    cpu_names="s|\./pkg/cpu/|./$cpu_bundle_relative/|g"
    cpu_early=(--cpu "$OUTPUT_DIR/$cpu_bundle_relative/desktop_app_bg.wasm")
else
    cpu_names="s|= .*\./pkg/cpu/.*|= null;|"
    cpu_early=()
fi
sed -e "$cpu_names" -e "s|\./pkg/|./$bundle_relative/|g" "$INDEX_HTML" > "$OUTPUT_DIR/index.html"
"$SCRIPT_DIR/../../scripts/web/request_early.sh" "$SCRIPT_DIR/../.." \
    --per-build ${cpu_early[@]+"${cpu_early[@]}"} \
    "$OUTPUT_DIR/index.html" \
    "$bundle_dir/desktop_app_bg.wasm" \
    "$bundle_dir/first_screen_glsl.txt" \
    "$bundle_dir/first_screen_webgpu.json"

VIDEO_ASSETS_DIR="$SCRIPT_DIR/../player-demo/assets"
if [ -d "$VIDEO_ASSETS_DIR" ]; then
    mkdir -p "$OUTPUT_DIR/assets/video"
    for clip in "$VIDEO_ASSETS_DIR"/feed_clip_*.mp4; do
        [ -f "$clip" ] && cp "$clip" "$OUTPUT_DIR/assets/video/"
    done
fi
touch "$OUTPUT_DIR/.nojekyll"

if [ -n "$cpu_bundle_relative" ]; then
    printf '{\n  "version": 1,\n  "module": "%s/desktop_app.js",\n  "wasm": "%s/desktop_app_bg.wasm",\n  "cpu_module": "%s/desktop_app.js",\n  "cpu_wasm": "%s/desktop_app_bg.wasm"\n}\n' \
        "$bundle_relative" \
        "$bundle_relative" \
        "$cpu_bundle_relative" \
        "$cpu_bundle_relative" \
        > "$OUTPUT_DIR/asset-manifest.json"
    echo "Packaged content-addressed web bundles: $bundle_relative (GPU), $cpu_bundle_relative (CPU)"
else
    printf '{\n  "version": 1,\n  "module": "%s/desktop_app.js",\n  "wasm": "%s/desktop_app_bg.wasm"\n}\n' \
        "$bundle_relative" \
        "$bundle_relative" \
        > "$OUTPUT_DIR/asset-manifest.json"
    echo "Packaged content-addressed web bundle: $bundle_relative"
fi
