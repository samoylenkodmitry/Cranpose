#!/bin/bash
# Without this a failed step still reaches the success footer, which matters
# now that the release canary uses this script to prove a published release
# builds for the browser.
set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

echo "Building Cranpose Isolated Demo for Web..."
echo ""

WASM_PACK=""
if command -v wasm-pack &> /dev/null; then
    WASM_PACK="wasm-pack"
elif [ -f "$HOME/.cargo/bin/wasm-pack" ]; then
    WASM_PACK="$HOME/.cargo/bin/wasm-pack"
elif [ -f "~/.cargo/bin/wasm-pack" ]; then
    WASM_PACK="~/.cargo/bin/wasm-pack"
else
    echo "Error: wasm-pack is not installed or not in PATH"
    echo "Install it with: cargo install wasm-pack"
    echo "Or add ~/.cargo/bin to your PATH"
    exit 1
fi

echo "Using wasm-pack at: $WASM_PACK"

if command -v wasm-opt &> /dev/null; then
    echo "wasm-opt found - binary size optimization enabled"
else
    echo "Warning: wasm-opt not found. Install binaryen for smaller WASM binaries:"
    echo "  Ubuntu/Debian: sudo apt install binaryen"
    echo "  macOS: brew install binaryen"
    echo "  Arch: pacman -S binaryen"
    echo ""
fi

echo "Building WASM module (optimized for size)..."

WASM_PACK_ARGS=(build --target web --out-dir pkg --features web,renderer-wgpu --no-default-features)
set +e
"$WASM_PACK" "${WASM_PACK_ARGS[@]}"
BUILD_RESULT=$?
set -e

if [ $BUILD_RESULT -ne 0 ]; then
    echo ""
    echo "wasm-pack build failed with exit code $BUILD_RESULT"
    echo "This might be due to wasm-opt issues. Retrying without wasm-opt..."
    echo ""

    WASM_PACK_ARGS+=(--no-opt)
    set +e
    "$WASM_PACK" "${WASM_PACK_ARGS[@]}"
    BUILD_RESULT=$?
    set -e

    if [ $BUILD_RESULT -ne 0 ]; then
        echo "Build failed even without wasm-opt"
        exit 1
    fi
fi

# The first screen of an earlier build does not match a freshly built module.
rm -f "$SCRIPT_DIR/pkg/first_screen_glsl.txt" "$SCRIPT_DIR/pkg/first_screen_webgpu.json"
REPO_ROOT="$SCRIPT_DIR/../.."
RECORD_HELPER="$REPO_ROOT/scripts/web/record_and_rebuild_first_screen.sh"

# The helpers fill in the scripts that this checkout's Cranpose puts into a
# page. The release that this app uses can be an older one with other scripts.
uses_cranpose_of_this_checkout() {
    local manifest
    manifest=$(cargo metadata --format-version 1 --filter-platform wasm32-unknown-unknown |
        node -p 'JSON.parse(fs.readFileSync(0)).packages.find(({ name }) => name === "cranpose").manifest_path')
    diff -rq "$(dirname "$manifest")/src/web" "$REPO_ROOT/crates/cranpose/src/web" > /dev/null
}

if [ "${CRANPOSE_WEB_RECORD_FIRST_SCREEN:-1}" = "0" ] || [ ! -x "$RECORD_HELPER" ]; then
    :
elif ! uses_cranpose_of_this_checkout; then
    echo "The app's Cranpose is not this checkout's: the build records no first screen."
else
    "$RECORD_HELPER" \
        "$REPO_ROOT" \
        "$SCRIPT_DIR" \
        index.html \
        "$SCRIPT_DIR/target/first-screen" \
        "$SCRIPT_DIR/pkg"
    "$REPO_ROOT/scripts/web/move_unrun_branches.sh" \
        "$REPO_ROOT" \
        "$SCRIPT_DIR" \
        index.html \
        "$SCRIPT_DIR/target/first-screen" \
        "$SCRIPT_DIR/pkg/isolated_demo_bg.wasm"
fi
ORDER_HELPER="$REPO_ROOT/scripts/web/order_functions.sh"
if [ -x "$ORDER_HELPER" ]; then
    "$ORDER_HELPER" "$REPO_ROOT" "$SCRIPT_DIR/pkg/isolated_demo_bg.wasm"
fi

if [ -f "pkg/isolated_demo_bg.wasm" ]; then
    SIZE=$(du -h pkg/isolated_demo_bg.wasm | cut -f1)
    echo ""
    echo "WASM binary size: $SIZE"
fi

echo ""
echo "Build complete! 🎉"
echo ""
echo "To run the demo:"
echo "1. Start a local web server in this directory:"
echo "   python3 -m http.server 8080"
echo "   or"
echo "   npx serve ."
echo ""
echo "2. Open http://localhost:8080 in your browser"
echo ""
echo "Note: The page uses WebGPU where the browser offers it, WebGL2 otherwise. Add ?backend=gl or ?backend=webgpu to the URL to force one."
