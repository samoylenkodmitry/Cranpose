#!/bin/bash
set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"
PLATFORM_DIR="$SCRIPT_DIR/../desktop-demo-platform"
# shellcheck disable=SC1091
. "$SCRIPT_DIR/../../scripts/dev_build_common.sh"

is_truthy_env() {
    local value="${1:-}"
    value="$(printf '%s' "$value" | tr '[:upper:]' '[:lower:]')"
    case "$value" in
        1|true|yes|on)
            return 0
            ;;
        *)
            return 1
            ;;
    esac
}

BUILD_MODE=""

if is_truthy_env "${CI:-}" || is_truthy_env "${GITHUB_ACTIONS:-}"; then
    BUILD_MODE="release"
else
    BUILD_MODE="fast"
fi

for arg in "$@"; do
    case "$arg" in
        --fast)
            BUILD_MODE="fast"
            ;;
        --release|--optimized)
            BUILD_MODE="release"
            ;;
        *)
            echo "Unknown argument: $arg"
            echo "Usage: $0 [--fast|--release]"
            exit 1
            ;;
    esac
done

echo "Building Cranpose Demo for Web..."
echo ""

# Check if wasm-pack is installed (check common locations)
WASM_PACK="$(find_local_tool wasm-pack || true)"
if [ -z "$WASM_PACK" ]; then
    echo "Error: wasm-pack is not installed or not in PATH"
    echo "Install it with: cargo install wasm-pack"
    echo "Or add ~/.cargo/bin to your PATH"
    exit 1
fi

echo "Using wasm-pack at: $WASM_PACK"

# Avoid version check noise in CI/profile runs.
export WASM_PACK_SKIP_UPDATE_CHECK=1
export WASM_PACK_DISABLE_UPDATE_CHECK=1
WASM_PACK_LOG_LEVEL="${WASM_PACK_LOG_LEVEL:-error}"

enable_local_tmpdir
enable_local_cargo_job_limit

if [ "$BUILD_MODE" = "fast" ]; then
    enable_local_sccache
    if [ -n "${TMPDIR:-}" ]; then
        echo "Using local tmpdir: $TMPDIR"
    fi
    if [ -n "${RUSTC_WRAPPER:-}" ]; then
        echo "Using local rustc wrapper: $RUSTC_WRAPPER"
    fi
    if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
        echo "Using local cargo build jobs: $CARGO_BUILD_JOBS"
    fi
    echo "Building GPU WASM module (fast dev build, no wasm-opt)..."
    (
        cd "$PLATFORM_DIR"
        "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg" --features web-shell,renderer-wgpu --no-default-features
    )
    echo "Building CPU fallback WASM module (fast dev build, no wasm-opt)..."
    (
        cd "$PLATFORM_DIR"
        "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg/cpu" --features web-shell,renderer-pixels --no-default-features
    )
else
    # Check if wasm-opt is available (from binaryen) for size optimization
    if command -v wasm-opt &> /dev/null; then
        echo "wasm-opt found - binary size optimization enabled"
    else
        echo "Warning: wasm-opt not found. Install binaryen for smaller WASM binaries:"
        echo "  Ubuntu/Debian: sudo apt install binaryen"
        echo "  macOS: brew install binaryen"
        echo "  Arch: pacman -S binaryen"
        echo ""
    fi

    # wasm-pack 0.13 forwards custom profile builds to cargo before applying
    # web packaging options. Use wasm-pack's release mode with wasm-oriented
    # Cargo release overrides for stable CI output.
    export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-z}"
    export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-thin}"
    export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}"
    if [ -n "${TMPDIR:-}" ]; then
        echo "Using local tmpdir: $TMPDIR"
    fi
    if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
        echo "Using local cargo build jobs: $CARGO_BUILD_JOBS"
    fi
    echo "Building GPU WASM module (optimized for size)..."
    build_release() {
        (
            cd "$PLATFORM_DIR"
            "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --release --target web --out-dir "$SCRIPT_DIR/pkg" --features web-shell,renderer-wgpu --no-default-features
        )
    }
    build_release_cpu() {
        (
            cd "$PLATFORM_DIR"
            "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --release --target web --out-dir "$SCRIPT_DIR/pkg/cpu" --features web-shell,renderer-pixels --no-default-features
        )
    }

    # Run wasm-pack build, don't exit on error so we can handle it
    set +e
    build_release
    BUILD_RESULT=$?
    RELEASE_BUILT=$((BUILD_RESULT == 0))
    set -e

    if [ $BUILD_RESULT -ne 0 ]; then
        echo ""
        echo "wasm-pack build failed with exit code $BUILD_RESULT"
        echo "WASM size optimization is required for web builds."
        echo "Install binaryen (wasm-opt) and rerun this script."
        echo ""

        if [ "${ALLOW_UNOPTIMIZED_WASM:-0}" = "1" ]; then
            echo "ALLOW_UNOPTIMIZED_WASM=1 set - retrying with --dev (unoptimized)."
            (
                cd "$PLATFORM_DIR"
                "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg" --features web-shell,renderer-wgpu --no-default-features
            )
            BUILD_RESULT=$?
            if [ $BUILD_RESULT -ne 0 ]; then
                echo "Build failed even with --dev"
                exit 1
            fi
            (
                cd "$PLATFORM_DIR"
                "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg/cpu" --features web-shell,renderer-pixels --no-default-features
            )
        else
            exit 1
        fi
    fi
fi

# The first-screen GLSL of an earlier build does not belong to this one.
rm -f "$SCRIPT_DIR/pkg/first_screen_glsl.txt"

# A release records the pipelines its first screen draws with in headless
# Chrome and builds again embedding them, so the page builds them as it
# starts (scripts/web/record_first_screen.mjs). Beside its wasm it puts the
# exact GLSL of the WebGL stages they were built with, which a page on WebGL
# fetches as it loads (cranpose-first-screen-glsl).
# CRANPOSE_WEB_RECORD_FIRST_SCREEN=0 skips it; a recording that fails leaves
# the first build.
if [ "${RELEASE_BUILT:-0}" = "1" ] && [ "${CRANPOSE_WEB_RECORD_FIRST_SCREEN:-1}" != "0" ]; then
    RECORDED="$PLATFORM_DIR/target/first-screen"
    # The page starts only from a packaged site, whose asset-manifest.json
    # names the bundle.
    RECORD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/first-screen.XXXXXX")"
    trap 'rm -rf "$RECORD_DIR"' EXIT
    echo "Recording the first screen's pipelines..."
    if "$SCRIPT_DIR/package-web.sh" "$RECORD_DIR/site" >/dev/null \
        && node "$SCRIPT_DIR/../../scripts/web/record_first_screen.mjs" "$RECORD_DIR/site" index.html "$RECORDED"; then
        echo "Building GPU WASM module with them..."
        CRANPOSE_FIRST_SCREEN_PIPELINES="$RECORDED/first_screen_pipelines.bin" build_release
        cargo run -q --manifest-path "$SCRIPT_DIR/../../Cargo.toml" -p cranpose-gl-templates \
            --bin cranpose-first-screen-glsl -- \
            "$RECORDED/first_screen_stages.txt" "$SCRIPT_DIR/pkg/first_screen_glsl.txt"
    else
        echo "Warning: recording the first screen failed; the page builds its pipelines in its first frame"
    fi
fi

# Build the lazy-loaded CPU fallback module after any GPU rebuild so wasm-pack
# does not clean pkg/cpu when rewriting pkg/.
if [ "${RELEASE_BUILT:-0}" = "1" ]; then
    echo "Building CPU fallback WASM module (optimized for size)..."
    build_release_cpu
fi

# Show resulting binary sizes
if [ -f "pkg/desktop_app_bg.wasm" ]; then
    SIZE=$(du -h pkg/desktop_app_bg.wasm | cut -f1)
    echo ""
    echo "GPU WASM binary size: $SIZE"
fi
if [ -f "pkg/cpu/desktop_app_bg.wasm" ]; then
    CPU_SIZE=$(du -h pkg/cpu/desktop_app_bg.wasm | cut -f1)
    echo "CPU WASM binary size: $CPU_SIZE"
fi

echo ""
echo "Build complete! 🎉"
echo ""
if [ "$BUILD_MODE" = "fast" ]; then
    echo "Mode: fast local verification build"
    echo "For optimized output, rerun with: ./build-web.sh --release"
else
    echo "Mode: optimized release build"
fi
echo ""
echo "To run the demo:"
echo "1. Start a local web server in this directory:"
echo "   python3 -m http.server 8080"
echo "   or"
echo "   npx serve ."
echo ""
echo "2. Open http://localhost:8080 in your browser"
echo ""
echo "Note: The browser demo uses WebGPU where available, WebGL2 next, and CPU 2D canvas otherwise."
echo "      Add ?backend=webgpu, ?backend=gl, or ?backend=cpu to the URL to force one."
