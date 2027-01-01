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
BUILD_VARIANT="all"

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
        --gpu-only)
            BUILD_VARIANT="gpu"
            ;;
        --cpu-only)
            BUILD_VARIANT="cpu"
            ;;
        *)
            echo "Unknown argument: $arg"
            echo "Usage: $0 [--fast|--release] [--gpu-only|--cpu-only]"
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

# wasm-pack keeps the snippets of an earlier build, whose folders have another
# name after a new version or profile. The page would ship both.
[ "$BUILD_VARIANT" = "cpu" ] || rm -rf "$SCRIPT_DIR/pkg/snippets"
[ "$BUILD_VARIANT" = "gpu" ] || rm -rf "$SCRIPT_DIR/pkg/cpu/snippets"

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
    if [ "$BUILD_VARIANT" != "cpu" ]; then
        echo "Building GPU WASM module (fast dev build, no wasm-opt)..."
        (
            cd "$PLATFORM_DIR"
            "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg" --features web-shell,renderer-wgpu --no-default-features
        )
    fi
    if [ "$BUILD_VARIANT" != "gpu" ]; then
        echo "Building CPU fallback WASM module (fast dev build, no wasm-opt)..."
        (
            cd "$PLATFORM_DIR"
            "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg/cpu" --features web-shell,renderer-pixels --no-default-features
        )
    fi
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

    RELEASE_GPU_BUILT=0
    if [ "$BUILD_VARIANT" != "cpu" ]; then
        echo "Building GPU WASM module (optimized for size)..."
        set +e
        build_release
        BUILD_RESULT=$?
        set -e

        if [ $BUILD_RESULT -eq 0 ]; then
            RELEASE_GPU_BUILT=1
        else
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
            else
                exit 1
            fi
        fi
    fi
fi

if [ "$BUILD_VARIANT" != "cpu" ]; then
    # The first screen of an earlier build does not belong to this one.
    rm -f "$SCRIPT_DIR/pkg/first_screen_glsl.txt" "$SCRIPT_DIR/pkg/first_screen_webgpu.json"

    # A release records the pipelines its first screen draws with in headless
    # Chrome and embeds them into the generated JS snippet, so the page builds
    # them as it starts without recompiling the wasm module
    # (scripts/web/record_first_screen.mjs, scripts/web/embed_first_screen.mjs).
    # Beside its wasm it puts the exact GLSL of the WebGL stages they were built
    # with, which a page on WebGL fetches as it loads (cranpose-first-screen-glsl).
    # Then it moves the branches that the first screen does not run out of the
    # functions that it runs (scripts/web/move_unrun_branches.sh).
    # CRANPOSE_WEB_RECORD_FIRST_SCREEN=0 skips it. A recording that fails leaves
    # the first build, or ends the build (scripts/web/recording_failed.sh).
    if [ "${RELEASE_GPU_BUILT:-0}" = "1" ] && [ "${CRANPOSE_WEB_RECORD_FIRST_SCREEN:-1}" != "0" ]; then
        REPO_ROOT="$SCRIPT_DIR/../.."
        RECORDED="$PLATFORM_DIR/target/first-screen"
        # The page it records is the packaged one, which is what ships.
        RECORD_DIR="$(mktemp -d "${TMPDIR:-/tmp}/first-screen.XXXXXX")"
        trap 'rm -rf "$RECORD_DIR"' EXIT
        if "$SCRIPT_DIR/package-web.sh" "$RECORD_DIR/site" >/dev/null; then
            "$REPO_ROOT/scripts/web/record_and_rebuild_first_screen.sh" \
                "$REPO_ROOT" \
                "$RECORD_DIR/site" \
                index.html \
                "$RECORDED" \
                "$SCRIPT_DIR/pkg"
            # The page as it is now, with its records, runs the code to keep.
            "$SCRIPT_DIR/package-web.sh" "$RECORD_DIR/embedded" >/dev/null
            "$REPO_ROOT/scripts/web/move_unrun_branches.sh" \
                "$REPO_ROOT" \
                "$RECORD_DIR/embedded" \
                index.html \
                "$RECORDED" \
                "$SCRIPT_DIR/pkg/desktop_app_bg.wasm"
        else
            "$REPO_ROOT/scripts/web/recording_failed.sh" \
                "packaging the page to record failed; it builds its pipelines in its first frame"
        fi
    fi
fi

# Build the lazy-loaded CPU fallback module after any GPU build so wasm-pack
# does not clean pkg/cpu when rewriting pkg/.
if [ "$BUILD_MODE" = "release" ] && [ "$BUILD_VARIANT" != "gpu" ]; then
    echo "Building CPU fallback WASM module (optimized for size)..."
    set +e
    build_release_cpu
    CPU_BUILD_RESULT=$?
    set -e
    if [ $CPU_BUILD_RESULT -ne 0 ]; then
        if [ "${ALLOW_UNOPTIMIZED_WASM:-0}" = "1" ]; then
            echo "ALLOW_UNOPTIMIZED_WASM=1 set - retrying CPU fallback with --dev (unoptimized)."
            (
                cd "$PLATFORM_DIR"
                "$WASM_PACK" --log-level "$WASM_PACK_LOG_LEVEL" build --dev --target web --out-dir "$SCRIPT_DIR/pkg/cpu" --features web-shell,renderer-pixels --no-default-features
            )
        else
            exit 1
        fi
    fi
fi

if [ "$BUILD_MODE" = "release" ]; then
    MODULES=()
    [ "$BUILD_VARIANT" = "cpu" ] || MODULES+=(pkg/desktop_app_bg.wasm)
    [ "$BUILD_VARIANT" = "gpu" ] || MODULES+=(pkg/cpu/desktop_app_bg.wasm)
    "$SCRIPT_DIR/../../scripts/web/order_functions.sh" "$SCRIPT_DIR/../.." "${MODULES[@]}"
fi

# Show resulting binary sizes
if [ "$BUILD_VARIANT" != "cpu" ] && [ -f "pkg/desktop_app_bg.wasm" ]; then
    SIZE=$(du -h pkg/desktop_app_bg.wasm | cut -f1)
    echo ""
    echo "GPU WASM binary size: $SIZE"
fi
if [ "$BUILD_VARIANT" != "gpu" ] && [ -f "pkg/cpu/desktop_app_bg.wasm" ]; then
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
