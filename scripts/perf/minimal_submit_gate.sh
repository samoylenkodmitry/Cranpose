#!/usr/bin/env bash
# Per-frame instruction gate for the minimal single-node submit bench (#2192).
#
# Runs the bench's draw/upload assertions and measures, a frame of
# measure_minimal_frames across uncached, cached-layer, retained-chunk and segment-mix,
# the Callgrind instructions of every object less the allocator calls', and
# the frees, against scripts/perf/minimal_submit_budget.txt. The total, the
# allocator's instructions, and the self instructions of BIN
# (wall_full_repaint) and cranpose_render_wgpu print beside them as
# diagnostics.
#
#   minimal_submit_gate.sh                 build, assert, measure, compare
#   minimal_submit_gate.sh --build         build and stop
#   minimal_submit_gate.sh --binary PATH   gate an existing bench binary
#   minimal_submit_gate.sh --repeats N     measure N repeats and print budget lines
#   minimal_submit_gate.sh --compare R B   compare rows file R against budget B
#   minimal_submit_gate.sh --parse-out M F P [BIN]
#                                          parse one Callgrind output file
set -euo pipefail

readonly WARMUP_FRAMES=4
readonly COUNTED_FRAMES=200
readonly MODES=(uncached cached-layer retained-chunk segment-mix)
readonly SHARED="${STEADY_LEDGER_SHARED:-$HOME/hotpath}"

tools="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$tools/../.." && pwd)"
budget="$tools/minimal_submit_budget.txt"
dir="$root/target/minimal-submit-gate"
binary=""
repeats=0
skip_assert=0
build_only=0

die() {
    echo "minimal_submit_gate: $*" >&2
    exit 2
}

while [ "$#" -gt 0 ]; do
    case "$1" in
    --compare)
        [ "$#" -eq 3 ] || die "--compare takes ROWS BUDGET"
        exec python3 "$tools/minimal_submit_gate.py" compare "$2" "$3"
        ;;
    --parse-out)
        shift
        exec python3 "$tools/minimal_submit_gate.py" parse-out "$@"
        ;;
    --binary)
        [ "$#" -ge 2 ] || die "--binary takes PATH"
        binary="$2"
        shift 2
        ;;
    --budget)
        [ "$#" -ge 2 ] || die "--budget takes PATH"
        budget="$2"
        shift 2
        ;;
    --dir)
        [ "$#" -ge 2 ] || die "--dir takes DIR"
        dir="$2"
        shift 2
        ;;
    --repeats)
        [ "$#" -ge 2 ] || die "--repeats takes N"
        repeats="$2"
        shift 2
        ;;
    --skip-assert)
        skip_assert=1
        shift
        ;;
    --build)
        build_only=1
        shift
        ;;
    *)
        die "unknown argument: $1"
        ;;
    esac
done

command -v valgrind > /dev/null || die "valgrind (callgrind) is needed on Linux"

fatlto() {
    local run=("$@")
    if [ -z "${STEADY_LEDGER_FATLTO:-}" ] && command -v flock > /dev/null; then
        mkdir -p "$SHARED"
        run=(env STEADY_LEDGER_FATLTO=held flock -o "$SHARED/fatlto.lock" "${run[@]}")
        local -x CRANPOSE_WORKER_FIRST=1
    fi
    local lock="$root/scripts/ci/with_host_lock.sh"
    if [ -x "$lock" ] && [ -z "${CRANPOSE_HOST_LOCK_HELD:-}" ]; then
        "$lock" --shared "${run[@]}"
    else
        "${run[@]}"
    fi
}

build_bench() {
    mkdir -p "$dir"
    local json="$dir/build.json"
    (
        cd "$root"
        export CARGO_PROFILE_BENCH_DEBUG=line-tables-only
        export CARGO_PROFILE_BENCH_STRIP=none
        # With the package's feature `desktop` cargo also builds the desktop-app
        # binary, and all crates again for its other panic strategy. These are
        # the default features without it, so the bench links the same code.
        fatlto "$root/scripts/ci/with_host_lock.sh" --shared \
            cargo bench -p desktop-app --bench wall_full_repaint --no-run --no-default-features \
            --features renderer-wgpu,webview,video,localization,cranpose/desktop,cranpose-audio/cpal-backend,cranpose-services/http-native \
            --message-format=json-render-diagnostics
    ) > "$json"
    local exe
    exe=$(grep '"name":"wall_full_repaint"' "$json" |
        grep -o '"executable":"[^"]*"' | tail -1 | cut -d'"' -f4)
    [ -n "$exe" ] && [ -x "$exe" ] || die "build produced no wall_full_repaint executable"
    binary="$exe"
}

# A build beside the pass moves the GPU's timing, and with it the frees and
# the instructions a frame: the passes run under the host's exclusive lock,
# taken once for all of them.
measure_alone() {
    local lock="$root/scripts/ci/with_host_lock.sh"
    if [ "${CRANPOSE_HOST_LOCK_HELD:-}" = exclusive ] || [ ! -x "$lock" ]; then
        return
    fi
    if [ "${CRANPOSE_HOST_LOCK_HELD:-}" = shared ]; then
        die "the callgrind pass needs the exclusive host lock: run the gate outside a shared one"
    fi
    exec "$lock" --exclusive "$tools/minimal_submit_gate.sh" --skip-assert \
        --binary "$binary" --budget "$budget" --dir "$dir" --repeats "$repeats"
}

# Run modes sequentially so GPU fences do not contend across concurrent
# Valgrind processes and force extra UploadRing staging chunks.
run_one_callgrind_pass() {
    local out_dir=$1
    mkdir -p "$out_dir"
    local mode
    for mode in "${MODES[@]}"; do
        if ! env CRANPOSE_BACKGROUND_PIPELINES=0 valgrind --tool=callgrind \
            --callgrind-out-file="$out_dir/${mode}.out" \
            --collect-atstart=no --toggle-collect="*measure_minimal_frames*" \
            "$binary" --screen=minimal --mode="$mode" \
            --frames="$COUNTED_FRAMES" --warmup="$WARMUP_FRAMES" --no-assert \
            > "$out_dir/${mode}.log" 2>&1; then
            echo "--- $mode log ---" >&2
            cat "$out_dir/${mode}.log" >&2 || true
            die "callgrind measurement failed for $mode"
        fi
    done
}

if [ -z "$binary" ]; then
    build_bench
elif [ ! -x "$binary" ]; then
    die "binary is not executable: $binary"
fi
if [ "$build_only" -eq 1 ]; then
    exit 0
fi

bin_basename="$(basename "$binary")"
mkdir -p "$dir"

if [ "$skip_assert" -eq 0 ] && [ "$repeats" -eq 0 ]; then
    "$binary" --screen=minimal --frames="$COUNTED_FRAMES" --warmup="$WARMUP_FRAMES"
fi

measure_alone

if [ "$repeats" -gt 0 ]; then
    run_dirs=()
    for ((rep = 1; rep <= repeats; rep++)); do
        run_dir="$dir/rep-$rep"
        run_one_callgrind_pass "$run_dir"
        run_dirs+=("$run_dir")
    done
    python3 "$tools/minimal_submit_gate.py" budget "$COUNTED_FRAMES" "$bin_basename" "${run_dirs[@]}"
    exit 0
fi

run_dir="$dir/latest"
run_one_callgrind_pass "$run_dir"
python3 "$tools/minimal_submit_gate.py" rows "$run_dir" "$COUNTED_FRAMES" "$bin_basename" > "$dir/rows.txt"
python3 "$tools/minimal_submit_gate.py" compare "$dir/rows.txt" "$budget"
