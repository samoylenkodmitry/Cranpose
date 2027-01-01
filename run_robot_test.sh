#!/bin/bash

# Robot test runner with parallel execution support
# Runs all robot tests in headless mode
# Usage: ./run_robot_test.sh [--parallel N] [--sequential]
#        ./run_robot_test.sh [--example robot_name]
#        ./run_robot_test.sh [--shard INDEX/TOTAL]
# 
# Options:
#   --parallel N    Run N tests in parallel
#   --sequential    Run tests one at a time (default)
#   --example NAME  Run only the named robot example (repeatable)
#   --skip NAME     Exclude the named robot example (repeatable)
#   --shard N/M     Run the deterministic shard N of M
#   --build-only    Build the robot binary and exit
#   --skip-build    Reuse the existing robot binary
#   CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS=0
#                   Remove per-example result artifacts even when the suite fails
#   CRANPOSE_ROBOT_TIMEOUT_RETRY_ATTEMPTS=N
#                   Attempts allowed per example when a run is killed by the
#                   timeout guard (exit 124/137), default 2. A failure the
#                   example itself reports (nonzero exit, panic, FAIL/FATAL or
#                   a line marked ✗ or ⚠) is never retried — it gets exactly one attempt,
#                   because retrying it would hide a genuine failure as flake.
#   --help          Show this help message

LOG_FILE="${CRANPOSE_ROBOT_LOG_FILE:-robot_test.log}"
SUMMARY_FILE="${CRANPOSE_ROBOT_SUMMARY_FILE:-robot_test_summary.txt}"
ROBOT_DIR="apps/desktop-demo/robot-runners"
ROBOT_PROFILE="${CRANPOSE_ROBOT_PROFILE:-robot}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CARGO_RUNNER=("$SCRIPT_DIR/cargo-dev.sh")
# shellcheck disable=SC1091
. "$SCRIPT_DIR/scripts/dev_build_common.sh"
# shellcheck disable=SC1091
. "$SCRIPT_DIR/scripts/ci/worker_share.sh"

if [ ! -x "${CARGO_RUNNER[0]}" ]; then
    CARGO_RUNNER=(cargo)
fi

# Before the host lock fd below exists, not after: sccache's server is a
# long-lived daemon that inherits whatever fds are open in its parent at the
# moment cargo lazily spawns it, and a lock fd leaked into a daemon that way
# is held for the daemon's life. Calling this here means the build under the
# lock further down never has to spawn the server itself.
enable_local_sccache


# Half the cores, because a robot example is an app and a GPU queue rather
# than a compiler: the second half absorbs its render thread and the X server
# each worker now starts for itself. Only the parallel class uses this; the
# examples that measure time still run one at a time on an empty machine.
if [ -n "${CRANPOSE_ROBOT_PARALLEL:-}" ]; then
    PARALLEL_JOBS="$CRANPOSE_ROBOT_PARALLEL"
else
    PARALLEL_JOBS=$(( $(host_cpu_count) / 2 ))
    if [ "$PARALLEL_JOBS" -lt 1 ]; then
        PARALLEL_JOBS=1
    fi
fi
ROBOT_TEST_TIMEOUT_CAP_SECS="${CRANPOSE_ROBOT_TEST_TIMEOUT_CAP_SECS:-900}"
ROBOT_TIMEOUT_RETRY_ATTEMPTS="${CRANPOSE_ROBOT_TIMEOUT_RETRY_ATTEMPTS:-2}"
ROBOT_FAILURE_LOG_LINES="${CRANPOSE_ROBOT_FAILURE_LOG_LINES:-220}"
ROBOT_KEEP_FAILURE_RESULTS="${CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS:-1}"
SELECTED_EXAMPLES=()
SKIPPED_EXAMPLES=()
SHARD_INDEX=""
SHARD_COUNT=""
BUILD_ONLY=0
SKIP_BUILD=0
LIST_CLASSES=0
RUN_CLASSES=all

profile_output_dir() {
    case "$1" in
        dev)
            echo "debug"
            ;;
        release)
            echo "release"
            ;;
        *)
            echo "$1"
            ;;
    esac
}

PROFILE_DIR=$(profile_output_dir "$ROBOT_PROFILE")
# Where cargo puts the binaries, which is not always `target/`: a machine with
# a small system disk points CARGO_TARGET_DIR at a roomier one, and a suite
# that looked only in `target/` reported every example as a missing binary
# after a build that had just succeeded.
CARGO_OUT_DIR="${CARGO_TARGET_DIR:-target}"
if [ -n "${CARGO_BUILD_TARGET:-}" ]; then
    EXAMPLE_BIN_DIR="$CARGO_OUT_DIR/$CARGO_BUILD_TARGET/$PROFILE_DIR/examples"
else
    EXAMPLE_BIN_DIR="$CARGO_OUT_DIR/$PROFILE_DIR/examples"
fi
# Every runner is a module of one example binary, `robot`, which takes the
# runner's name as its argument.
ROBOT_BIN="$EXAMPLE_BIN_DIR/robot"

if ! [[ "$ROBOT_FAILURE_LOG_LINES" =~ ^[1-9][0-9]*$ ]]; then
    ROBOT_FAILURE_LOG_LINES=220
fi

enable_local_tmpdir
enable_local_cargo_job_limit
export WINIT_X11_SCALE_FACTOR="${WINIT_X11_SCALE_FACTOR:-1}"

parse_shard_spec() {
    local spec="$1"
    if [[ "$spec" =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]]; then
        SHARD_INDEX="${BASH_REMATCH[1]}"
        SHARD_COUNT="${BASH_REMATCH[2]}"
        return
    fi

    echo "Invalid shard '$spec'. Expected INDEX/TOTAL, for example 1/8."
    exit 1
}

# Parse arguments
while [[ $# -gt 0 ]]; do
    case $1 in
        --parallel)
            PARALLEL_JOBS="$2"
            shift 2
            ;;
        --sequential)
            PARALLEL_JOBS=1
            shift
            ;;
        --example)
            SELECTED_EXAMPLES+=("$2")
            shift 2
            ;;
        --skip)
            SKIPPED_EXAMPLES+=("$2")
            shift 2
            ;;
        --shard)
            parse_shard_spec "$2"
            shift 2
            ;;
        --shard-index)
            SHARD_INDEX="$2"
            shift 2
            ;;
        --shard-count)
            SHARD_COUNT="$2"
            shift 2
            ;;
        --build-only)
            BUILD_ONLY=1
            shift
            ;;
        --list-classes)
            LIST_CLASSES=1
            shift
            ;;
        --classes)
            case "$2" in
                all|parallel|serial) RUN_CLASSES="$2" ;;
                *)
                    echo "--classes takes all, parallel or serial"
                    exit 1
                    ;;
            esac
            shift 2
            ;;
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --help)
            echo "Usage: $0 [--parallel N] [--sequential] [--example robot_name] [--skip robot_name] [--shard INDEX/TOTAL] [--build-only] [--skip-build] [--list-classes]"
            echo ""
            echo "Options:"
            echo "  --parallel N    Run N tests in parallel"
            echo "  --sequential    Run tests one at a time (default)"
            echo "  --example NAME  Run only the named robot example (repeatable)"
            echo "  --skip NAME     Exclude the named robot example (repeatable)"
            echo "  --shard N/M     Run the deterministic shard N of M"
            echo "  --build-only    Build the robot binary and exit"
            echo "  --list-classes  Print each example's scheduling class and exit"
            echo "  --classes C     Run only class C: all (default), parallel, or serial, which is every"
            echo "                  example that runs one at a time, the measured ones included"
            echo "  --skip-build    Reuse the existing robot binary"
            echo "  CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS=0"
            echo "                  Remove per-example result artifacts even when the suite fails"
            echo "  CRANPOSE_ROBOT_TIMEOUT_RETRY_ATTEMPTS=N"
            echo "                  Attempts allowed per example when a run is killed by the"
            echo "                  timeout guard (exit 124/137), default 2. Failures the example"
            echo "                  itself reports are never retried."
            echo "  --help          Show this help message"
            exit 0
            ;;
        *)
            echo "Unknown option: $1"
            exit 1
            ;;
    esac
done

if [ "$BUILD_ONLY" = "1" ] && [ "$SKIP_BUILD" = "1" ]; then
    echo "--build-only and --skip-build cannot be used together"
    exit 1
fi

# The host lock, in two phases (scripts/dev_build_common.sh owns the files
# and the turnstile fairness fix; scripts/ci/with_host_lock.sh calls the same
# functions for its own single-command case).
#
# Phase one, from here: the shared side, the same side every heavy build on
# this machine takes. The suite's own build is a build like any other, and
# holding it here is what keeps a second robot suite -- or an Android release
# -- from compiling beside the tests further down. It passes through the
# turnstile first so that an exclusive acquirer already waiting (phase two of
# some other robot job on this box) is not passed over -- see
# host_capacity_shared_admission in dev_build_common.sh.
#
# Phase two, once the build is done: this fd is CLOSED and the exclusive side
# taken on another. Converting in place would deadlock two suites that each
# hold the shared side and each want the exclusive one; releasing first cannot,
# and the worst it costs is letting a builder in during the gap, which the
# exclusive acquire then waits out.
# `--list-classes` reads source files and exits. It neither builds nor
# measures, so it takes no lock: queueing behind a robot suite to print a
# partition would make the gate that checks it wait out the job it describes.
take_shared_host_lock() {
    exec 8>&-
    if ! host_capacity_shared_admission; then
        echo "Cannot acquire host capacity turnstile; refusing to run the robot suite." >&2
        return 1
    fi
    exec 8>"$HOST_CAPACITY_LOCK_FILE"
    if ! host_capacity_flock -s 8; then
        echo "Cannot acquire shared host capacity; refusing to run the robot suite." >&2
        return 1
    fi
    host_capacity_shared_admitted
    robot_work_begins
}

robot_work_begins() {
    if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
        ci_work_begins
    fi
}

if [ "$LIST_CLASSES" = "0" ]; then
    if ! host_capacity_lock_available; then
        echo "Cannot lock host capacity; refusing to run the robot suite." >&2
        exit 1
    fi
    worker_takes_slot "$SCRIPT_DIR/scripts/ci" || exit 1
    take_shared_host_lock || exit 1
fi

# The strict frame-rate contracts inside the robot runners measure presented
# cadence, which belongs to the display the suite happens to be pointed at. A
# suite run is not that measurement: under Xvfb a present costs tens of
# milliseconds, so the cadence assertions fail on a tree that is perfectly
# healthy, and a run on a real display is measuring that display. Every real
# caller of this script therefore relaxed them by hand, which left the default
# as a trap: forget the variable and five green tests come back red.
#
# The suite owns the decision now. `perf_robot_fps.sh` is where frame-rate
# budgets are gated, and CRANPOSE_ROBOT_FORCE_HARDWARE_PERF_CONTRACTS=1 turns
# them back on here for anyone who wants them against a known display.
if [ -n "${CRANPOSE_ROBOT_FORCE_HARDWARE_PERF_CONTRACTS:-}" ]; then
    echo "Hardware frame-rate contracts: ENFORCED (CRANPOSE_ROBOT_FORCE_HARDWARE_PERF_CONTRACTS)"
else
    export CRANPOSE_ROBOT_SOFTWARE_RENDERER="${CRANPOSE_ROBOT_SOFTWARE_RENDERER:-1}"
    echo "Hardware frame-rate contracts: relaxed (presented cadence belongs to the display, not the tree)"
    echo "  set CRANPOSE_ROBOT_FORCE_HARDWARE_PERF_CONTRACTS=1 to enforce them"
fi

mkdir -p "$(dirname "$LOG_FILE")" "$(dirname "$SUMMARY_FILE")"

# Clean previous logs
rm -f "$LOG_FILE" "$SUMMARY_FILE"

echo "Cleaning up..."
# A robot test is a robot_*.rs file that defines the runner entry point,
# `pub(crate) fn main`. Anything else under robot_*.rs is a module the runners
# share. `cargo xtask test-layout` holds robot-runners/main.rs to the same
# predicate, so every file found here is a runner the `robot` binary knows.
EXAMPLES=()
RUN_EXAMPLES=()
CAPABILITY_SKIPPED_EXAMPLES=()
for file in "$ROBOT_DIR"/robot_*.rs; do
    if [ ! -f "$file" ]; then
        continue
    fi
    if ! grep -qE '^pub\(crate\) fn main\(' "$file"; then
        continue
    fi
    EXAMPLES+=("$(basename "$file" .rs)")
done

robot_source_path() {
    local candidate="$ROBOT_DIR/$1.rs"
    [ -f "$candidate" ] || return 1
    echo "$candidate"
}

# The crate-level modules a source file names: `crate::name` and every name in
# a `use crate::{a, b}` list, however rustfmt wrapped it.
robot_source_modules() {
    tr '\n' ' ' < "$1" \
        | grep -oE 'crate::(\{[^}]*\}|[a-z0-9_]+)' \
        | sed -E 's/^crate:://; s/[{} ]//g' \
        | tr ',' '\n' \
        | sed -E 's/::.*//' \
        | grep -E '^[a-z0-9_]+$' \
        | sort -u
}

# Every source unit an example reaches: itself and, transitively, each shared
# module it names through `crate::`.
robot_example_units() {
    local pending=("$1")
    local seen=" "
    local unit source

    while [ ${#pending[@]} -gt 0 ]; do
        unit="${pending[0]}"
        pending=("${pending[@]:1}")
        case "$seen" in
            *" $unit "*) continue ;;
        esac
        source="$(robot_source_path "$unit")" || continue
        seen="$seen$unit "
        echo "$unit"
        while IFS= read -r dependency; do
            pending+=("$dependency")
        done < <(robot_source_modules "$source")
    done
}

# The tokens that make an example's result depend on how busy the machine is.
#
# A clock read or a frame statistic derived from one measures time: such an
# example runs alone on a host the exclusive lock has emptied.
#
# A wait with a budget -- `settle`, `wait_for_text`, `scroll_until_...` --
# gives the application a fixed number of attempts to reach a state, and five
# neighbours of the same suite, each an app with a GPU queue, spend that
# budget without arriving. `robot_glass_tiles` came back "a tile must settle
# back once the pointer leaves it" and `robot_hacker_news_scroll` came back
# "long mock comment body 3 did not become visible", both six-wide, both
# passing alone on the same commit. These run one at a time, but beside the
# host's builds: alone on the host, they would stop every other job of it for
# eleven minutes.
#
# `wait_for_idle` is deliberately absent. It pumps frames until the
# application says it is idle, with no budget to overrun, and the 109
# examples that call it run in parallel without trouble.
#
# An example that names none of these asserts on pixels and structure alone,
# and a neighbour on another core cannot change its answer. Neither can it for
# one that says `robot-class: parallel` with its reason: a clock that only ends
# a wait far past the time a busy host takes, or a rate it prints. The jobs of a
# push run this class alone, so a fault that another class finds stays on main
# until the night.
ROBOT_MEASURING_SURFACE='Instant::now|\.elapsed\(|work_avg_ms|work_p95_ms|avg_ms|p95_ms|fps|frame_time'
ROBOT_WAITING_SURFACE='settle\(|wait_for_text|wait_for_no_text|scroll_until_'

# An example's class -- measured, serial or parallel -- by its source and the
# shared runner modules it reaches: a runner that reads its frame statistics
# through perf_robot_stats measures time whether or not it spells the field
# names itself.
robot_example_class() {
    local unit source
    local sources=()
    if grep -q 'robot-class: parallel' "$(robot_source_path "$1")"; then
        echo parallel
        return
    fi
    while IFS= read -r unit; do
        source="$(robot_source_path "$unit")" && sources+=("$source")
    done < <(robot_example_units "$1")
    if grep -qE "$ROBOT_MEASURING_SURFACE" "${sources[@]}"; then
        echo measured
    elif grep -qE "$ROBOT_WAITING_SURFACE" "${sources[@]}"; then
        echo serial
    else
        echo parallel
    fi
}

# Whether the suite can hand a windowed example a display server of its own.
robot_private_display_available() {
    [ -n "${ROBOT_PRIVATE_DISPLAY_SCREEN:-}" ] && command -v Xvfb >/dev/null 2>&1
}

# Whether an example draws into a real window on the display server rather
# than rendering offscreen. Such an example owns the pointer, the focus and
# the root window for as long as it runs, so two of them on one display read
# each other's input and screenshot each other's windows.
robot_example_needs_real_window() {
    case "$1" in
        robot_controls_after_room|robot_present_thread_moves|robot_glass_backdrop_scroll_stability|robot_hacker_news_scroll_exact_external_contract|robot_leetcodedaily_full_layout_scroll_stability|robot_liquid_*_cheatsheet|robot_liquid_scroll_exact_external_contract|robot_markdown_default_visual_contract|robot_markdown_scroll_exact_external_contract|robot_presented_window_geometry|robot_presented_window_hidpi_geometry|robot_presented_window_redraw|robot_renderer_micro_contract|robot_regression_shader_visual_contract|robot_window_resize|robot_shader_external_x11_drag|robot_shader_rect_external_animation|robot_shortcut_over_own_window|robot_tab_walk_text_visual_contract|robot_text_scroll_exact_external_contract|robot_text_strikeout_presented|robot_underline_screenshot|robot_drag_over_focus_loss|robot_drag_over_new_window|robot_press_during_slow_frame|robot_window_opens_on_top|robot_wayland_input|robot_wsz_native_window_geometry)
            return 0
            ;;
    esac
    return 1
}

# Whether an example checks what a window manager does with its windows. Such
# an example gets one on a display server of its own.
robot_example_needs_window_manager() {
    case "$1" in
        robot_drag_over_new_window|robot_window_opens_on_top)
            return 0
            ;;
    esac
    return 1
}

# Whether an example runs under a Wayland compositor, which shows itself on a
# display server of its own.
robot_example_needs_wayland_compositor() {
    [ "$1" = robot_wayland_input ]
}

# Whether the host can currently present a frame to a real, awake display.
#
# A DPMS-blanked panel leaves DISPLAY set and the X connection alive while
# every present silently stalls: the app is the one that eventually times out
# and reports "the window is occluded, off-screen, or on a display that is
# not compositing" (see TIME_WASTERS.md), which names the symptom, not the
# cause. `xset q` reads the DPMS monitor state directly, so this probe skips
# the affected tests before they pay for a build and a multi-second present
# timeout only to fail with that opaque message.
#
# Xvfb (what CI gives every robot example) has no DPMS
# extension, so `xset q` there prints no "Monitor is ..." line at all and
# this probe reports presentable — CI behavior is unchanged by this check.
robot_display_can_present() {
    if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
        return 1
    fi
    if [ -n "${DISPLAY:-}" ] && command -v xset >/dev/null 2>&1; then
        local dpms_state
        dpms_state=$(xset q 2>/dev/null) || return 1
        case "$dpms_state" in
            *"Monitor is Off"*|*"Monitor is Standby"*|*"Monitor is Suspend"*)
                return 1
                ;;
        esac
    fi
    return 0
}

robot_capability_skip_reason() {
    local example="$1"
    robot_source_path "$example" >/dev/null || return 1

    if ! command -v xdotool >/dev/null 2>&1; then
        case "$example" in
            robot_counter_button_release_external_visual|robot_drag_over_focus_loss|robot_drag_over_new_window|robot_glass_backdrop_scroll_stability|robot_hacker_news_scroll_exact_external_contract|robot_leetcodedaily_full_layout_scroll_stability|robot_liquid_scroll_exact_external_contract|robot_liquid_*_cheatsheet|robot_markdown_default_visual_contract|robot_markdown_full_demo_code_block_visual_contract|robot_markdown_scroll_exact_external_contract|robot_presented_window_geometry|robot_press_during_slow_frame|robot_presented_window_hidpi_geometry|robot_presented_window_redraw|robot_regression_hn_markdown_visual_contract|robot_regression_layout_jitter_contract|robot_regression_shader_visual_contract|robot_renderer_micro_contract|robot_shader_external_x11_drag|robot_shader_full_demo_external_perf|robot_shader_rect_external_animation|robot_shortcut_over_own_window|robot_tab_walk_text_visual_contract|robot_text_indent_scroll_stability|robot_text_scroll_exact_external_contract|robot_text_strikeout_presented|robot_underline_screenshot|robot_window_opens_on_top|robot_wayland_input|robot_wsz_native_window_geometry)
                echo "requires an X11 session and xdotool"
                return 0
                ;;
        esac
    fi

    # On CI a missing package fails these examples, so a lost check shows.
    if [ -z "${CI:-}" ]; then
        if robot_example_needs_window_manager "$example" \
            && ! { robot_private_display_available && command -v xfwm4 >/dev/null 2>&1; }; then
            echo "requires a private display and xfwm4"
            return 0
        fi
        if robot_example_needs_wayland_compositor "$example" \
            && ! { robot_private_display_available && command -v qml6 >/dev/null 2>&1; }; then
            echo "requires a private display and Qt 6's Wayland compositor"
            return 0
        fi
    fi

    if ! robot_display_can_present; then
        case "$example" in
            robot_shader_backdrop_drag|robot_shader_rect)
                echo "requires a display that can present a frame (no DISPLAY/WAYLAND_DISPLAY, or the panel is asleep)"
                return 0
                ;;
        esac
    fi

    if [ -z "${DISPLAY:-}" ]; then
        case "$example" in
            robot_xwayland_display_backend)
                echo "requires an X display to choose over Wayland"
                return 0
                ;;
        esac
    fi

    if robot_example_units "$example" | grep -qx scroll_stability_external_helpers \
        && ! python3 -c 'from PIL import Image' >/dev/null 2>&1; then
        echo "requires Python Pillow for pixel comparison"
        return 0
    fi

    return 1
}

if [ ${#EXAMPLES[@]} -eq 0 ]; then
    echo "No robot tests found in $ROBOT_DIR" | tee -a "$LOG_FILE"
    exit 1
fi

if [ ${#SELECTED_EXAMPLES[@]} -gt 0 ]; then
    FILTERED_EXAMPLES=()
    for requested in "${SELECTED_EXAMPLES[@]}"; do
        found=false
        for example in "${EXAMPLES[@]}"; do
            if [ "$example" = "$requested" ]; then
                FILTERED_EXAMPLES+=("$example")
                found=true
                break
            fi
        done
        if [ "$found" = false ]; then
            echo "Unknown robot example: $requested" | tee -a "$LOG_FILE"
            exit 1
        fi
    done
    EXAMPLES=("${FILTERED_EXAMPLES[@]}")
fi

if [ ${#SKIPPED_EXAMPLES[@]} -gt 0 ]; then
    UNSKIPPED_EXAMPLES=()
    for example in "${EXAMPLES[@]}"; do
        skipped=false
        for skip in "${SKIPPED_EXAMPLES[@]}"; do
            if [ "$example" = "$skip" ]; then
                skipped=true
                break
            fi
        done
        if [ "$skipped" = false ]; then
            UNSKIPPED_EXAMPLES+=("$example")
        else
            echo "Skipping robot example: $example" | tee -a "$LOG_FILE"
        fi
    done
    EXAMPLES=("${UNSKIPPED_EXAMPLES[@]}")
fi

if [ -n "$SHARD_INDEX" ] || [ -n "$SHARD_COUNT" ]; then
    if ! [[ "$SHARD_INDEX" =~ ^[1-9][0-9]*$ ]] || ! [[ "$SHARD_COUNT" =~ ^[1-9][0-9]*$ ]]; then
        echo "Shard index and count must be positive integers"
        exit 1
    fi
    if [ "$SHARD_INDEX" -gt "$SHARD_COUNT" ]; then
        echo "Shard index must be less than or equal to shard count"
        exit 1
    fi

    SHARDED_EXAMPLES=()
    for example_index in "${!EXAMPLES[@]}"; do
        if [ $((example_index % SHARD_COUNT + 1)) -eq "$SHARD_INDEX" ]; then
            SHARDED_EXAMPLES+=("${EXAMPLES[$example_index]}")
        fi
    done
    if [ ${#SHARDED_EXAMPLES[@]} -eq 0 ]; then
        echo "Shard $SHARD_INDEX/$SHARD_COUNT has no robot examples"
        exit 1
    fi
    EXAMPLES=("${SHARDED_EXAMPLES[@]}")
fi

# Before the capability filter: an example's scheduling class is a property of
# its source, so the gate that checks this partition must read the same answer
# on a machine that cannot run half of them.
if [ "$LIST_CLASSES" = "1" ]; then
    for example in "${EXAMPLES[@]}"; do
        echo "$(robot_example_class "$example") $example"
    done
    exit 0
fi

CAPABLE_EXAMPLES=()
for example in "${EXAMPLES[@]}"; do
    if reason=$(robot_capability_skip_reason "$example"); then
        CAPABILITY_SKIPPED_EXAMPLES+=("$example")
        echo "Skipping robot example: $example ($reason)" | tee -a "$LOG_FILE"
    else
        CAPABLE_EXAMPLES+=("$example")
    fi
done
EXAMPLES=("${CAPABLE_EXAMPLES[@]}")

if [ ${#EXAMPLES[@]} -eq 0 ]; then
    echo "No selected robot tests can run with the available host capabilities." | tee -a "$LOG_FILE"
    exit 0
fi

PARALLEL_EXAMPLES=()
SERIAL_EXAMPLES=()
MEASURED_EXAMPLES=()
for example in "${EXAMPLES[@]}"; do
    class="$(robot_example_class "$example")"
    if [ "$class" = measured ]; then
        MEASURED_EXAMPLES+=("$example")
    elif [ "$class" = serial ]; then
        SERIAL_EXAMPLES+=("$example")
    elif robot_example_needs_real_window "$example" \
        && ! robot_private_display_available; then
        # One display has one pointer, one focus and one root window, so two
        # examples drawing into real windows would read each other's input
        # and screenshot each other's windows. Where the suite can give each
        # of them a server of its own that stops being true and they run in
        # parallel like everything else; where it cannot -- a developer's
        # desktop has one display and it is theirs -- they run one at a time.
        SERIAL_EXAMPLES+=("$example")
    else
        PARALLEL_EXAMPLES+=("$example")
    fi
done

# The class filter decides what gets built, not just what gets run.
#
# Every example is its own crate, and at opt-level 2 each one codegens its own
# copy of everything it instantiates out of the engine: 178 of them took 10m12s
# of the robot job's 11m41s build on samarch-1, and the pull-request half then
# ran 100 of them in 55 seconds. Compiling the other 78 bought nothing. It did
# not even buy compile coverage -- `just clippy-robot` type-checks all 178 with
# `--features robot-app` on the mac board, which is where a robot runner that
# stopped compiling gets caught.
CLASSIFIED_EXAMPLES=("${EXAMPLES[@]}")
if [ "$RUN_CLASSES" = "serial" ]; then
    PARALLEL_EXAMPLES=()
fi
if [ "$RUN_CLASSES" = "parallel" ]; then
    SERIAL_EXAMPLES=()
    MEASURED_EXAMPLES=()
fi
if [ "$RUN_CLASSES" != "all" ]; then
    EXAMPLES=(
        ${PARALLEL_EXAMPLES[@]+"${PARALLEL_EXAMPLES[@]}"}
        ${SERIAL_EXAMPLES[@]+"${SERIAL_EXAMPLES[@]}"}
        ${MEASURED_EXAMPLES[@]+"${MEASURED_EXAMPLES[@]}"}
    )
fi

# A class filter that removes everything is legitimate -- `robot-captures`
# asked for the parallel class and all four of its examples measure -- but a
# run that reports "Total: 0, Passed: 0" and exits zero reads exactly like a
# run that checked something. It did not, and CI believed it for a whole
# board. Say so in a line nobody can mistake for a pass, and say it before
# spending a build on it.
if [ ${#EXAMPLES[@]} -eq 0 ]; then
    {
        echo "============================================"
        echo "NOTHING RAN: none of the ${#CLASSIFIED_EXAMPLES[@]} selected example(s) are in class"
        echo "'$RUN_CLASSES', so this invocation checked nothing at all."
        echo "This is not a pass. The examples it would have run are:"
        for example in "${CLASSIFIED_EXAMPLES[@]}"; do
            echo "  $example"
        done
        echo "============================================"
    } | tee -a "$LOG_FILE"
    exit 0
fi

BUILD_ARGS=(--profile "$ROBOT_PROFILE" --package desktop-app --features robot-app --example robot)

if [ "$SKIP_BUILD" = "1" ]; then
    echo "Skipping the robot build; reusing the profile '$ROBOT_PROFILE' robot binary." | tee -a "$LOG_FILE"
else
    echo "Building the robot binary with profile '$ROBOT_PROFILE'..."
    enable_fast_linker
    if ! wait_for_host_capacity "robot build"; then
        echo "Host was not ready for robot build." | tee -a "$LOG_FILE"
        exit 1
    fi
    WORKER_PREFIX=()
    if [ "${GITHUB_ACTIONS:-}" != "true" ]; then
        worker_begins
    fi
    # 3>&- 4>&- 7>&- 8>&- 9>&-: never let the build inherit the host-capacity lock fds. If
    # sccache's server is not already running (enable_local_sccache above
    # failed to start it, or something else killed it), cargo spawning it
    # here must not hand it a copy of the lock to hold open forever.
    ${WORKER_PREFIX[@]+"${WORKER_PREFIX[@]}"} "${CARGO_RUNNER[@]}" build "${BUILD_ARGS[@]}" \
        3>&- 4>&- 7>&- 8>&- 9>&- 2>&1 | tee -a "$LOG_FILE"

    if [ ${PIPESTATUS[0]} -ne 0 ]; then
        echo "Build failed!" | tee -a "$LOG_FILE"
        exit 1
    fi
fi

if [ ! -x "$ROBOT_BIN" ] && [ -x "$ROBOT_BIN.exe" ]; then
    ROBOT_BIN="$ROBOT_BIN.exe"
fi

if [ "$BUILD_ONLY" = "1" ]; then
    echo "Build-only robot gate completed for ${#EXAMPLES[@]} runner(s)." | tee -a "$LOG_FILE"
    exit 0
fi

# Phase two of the host lock is taken below, immediately before the measured
# examples and nothing else. The examples that precede it assert on pixels,
# structure and reached states, so they keep the shared side the build already
# holds:
# emptying the machine for them bought isolation their answers never needed,
# and paid for it with the whole suite's wall time and with the exclusive
# wait every other robot job on this box then queued behind.
take_exclusive_host_lock() {
    # host_capacity_turnstile_hold is taken first and held across the wait: a
    # continuous stream of new --shared builds would otherwise keep this
    # acquire waiting forever, because plain flock only ever checks locks
    # currently held, never ones merely queued -- see that function's comment
    # in dev_build_common.sh for the experiment that proved it.
    #
    # The file descriptor is the lock. It is released when this script exits,
    # by the kernel, however it exits. On timeout this FAILS the suite instead
    # of measuring anyway: a build's correctness never depended on isolation,
    # but a measurement's does, so proceeding here would reproduce the exact
    # phantom regression this lock exists to prevent, just reported as a
    # failed timing assertion instead of an honest lock timeout.
    if ! host_capacity_lock_available; then
        echo "Cannot lock host capacity; refusing to measure the robot suite." >&2
        return 1
    fi
    exec 8>&-
    worker_leaves_slot
    # The suite only waits now. As a job that works it would hold the builds for
    # which it waits to a part of the CPU.
    ci_work_ends
    if measurement_leaves_host; then return 75; fi
    if ! host_capacity_turnstile_hold; then
        echo "Cannot acquire host capacity turnstile; refusing to measure the robot suite." >&2
        return 1
    fi
    if measurement_leaves_host; then
        host_capacity_turnstile_release
        return 75
    fi
    exec 9>"$HOST_CAPACITY_LOCK_FILE"
    host_capacity_flock_wait 9 -x "${CRANPOSE_HOST_LOCK_MAX_WAIT_SECS:-2700}" \
        "the exclusive host lock" 1 | tee -a "$LOG_FILE"
    if [ "${PIPESTATUS[0]}" -ne 0 ]; then
        echo "Aborting: could not get exclusive host capacity for the robot suite." \
            | tee -a "$LOG_FILE"
        return 1
    fi
    # Before the turnstile opens: a measurement outside CI behind it looks for a
    # job that works, and leaves.
    robot_work_begins
    host_capacity_turnstile_release

    # The lock covers this fleet. It does not cover the nineteen other
    # repositories' runners on the same box, so also wait for the load average
    # itself -- our own build's, and any stranger's that is still running.
    wait_for_host_quiet "the robot suite" | tee -a "$LOG_FILE"
}

# After a failed take_exclusive_host_lock with this status. A suite that left
# the host to CI still reports the examples that ran.
stop_without_host() {
    [ "$1" -eq 75 ] || exit 1
    STOPPED_EARLY=1
}

# How long the measured examples keep the host from the jobs that wait for it.
readonly MEASURED_BATCH_SECS="${CRANPOSE_ROBOT_MEASURED_BATCH_SECS:-120}"

# Between two measured examples: once a batch is over, the jobs that wait for
# the shared side go in, and the suite takes the host back after them.
let_waiting_jobs_in() {
    if [ "$((SECONDS - MEASURED_SINCE))" -lt "$MEASURED_BATCH_SECS" ] || ! host_capacity_shared_waits; then
        return 0
    fi
    echo "Letting the jobs that wait for this host in" | tee -a "$LOG_FILE"
    exec 9>&-
    while host_capacity_shared_waits; do
        sleep 0.2
    done
    # The wait for a quiet host holds the lock, so the next jobs wait it out
    # too.
    CRANPOSE_HOST_QUIET_MAX_WAIT_SECS=60 take_exclusive_host_lock || return
    MEASURED_SINCE=$SECONDS
}

echo "============================================" | tee -a "$LOG_FILE"
echo "Running Robot Test Suite" | tee -a "$LOG_FILE"
echo "Found ${#EXAMPLES[@]} robot tests" | tee -a "$LOG_FILE"
if [ -n "$SHARD_INDEX" ]; then
    echo "Shard: $SHARD_INDEX/$SHARD_COUNT" | tee -a "$LOG_FILE"
fi
if [ "$PARALLEL_JOBS" -gt 1 ]; then
    echo "Running $PARALLEL_JOBS tests in parallel (headless mode)" | tee -a "$LOG_FILE"
else
    echo "Running tests sequentially" | tee -a "$LOG_FILE"
fi
echo "Log file: $LOG_FILE" | tee -a "$LOG_FILE"
echo "============================================" | tee -a "$LOG_FILE"

# Create temp directory for individual test results
RESULTS_DIR="$(create_local_temp_dir cranpose-robot-results)"
cleanup_results_dir() {
    local status=$?
    ci_work_ends
    if [ -d "$RESULTS_DIR" ]; then
        if [ "$status" -ne 0 ] && [ "$ROBOT_KEEP_FAILURE_RESULTS" != "0" ]; then
            echo "Preserving robot result artifacts after status $status: $RESULTS_DIR" | tee -a "$LOG_FILE"
            return
        fi
        rm -r -- "$RESULTS_DIR"
    fi
}
trap cleanup_results_dir EXIT

# What a cancelled job leaves behind, if nothing does this.
#
# GitHub cancels a run by signalling the step, not the tree under it. The
# suite's own children -- xargs, its workers, each example, each private X
# server -- are not signalled, so they run on: a cancelled robot job held the
# exclusive host lock for a hundred minutes on samarch-1 while the next job
# sat behind it, and cancelled jobs on this board reached twenty-four minutes
# of runner time apiece. The lock lives on a file descriptor, so the kernel
# releases it the moment this process actually exits; the work is getting
# there promptly.
#
# `terminate_descendants` lives in scripts/dev_build_common.sh, where it can
# be tested against a real process tree.
on_cancelled() {
    trap - INT TERM
    echo "Robot suite cancelled; stopping its children." | tee -a "$LOG_FILE"
    terminate_descendants $$
    # 128 + SIGTERM, which is what a shell killed by one reports.
    exit 143
}
trap on_cancelled INT TERM

run_with_portable_timeout() {
    local timeout_secs="$1"
    local kill_after_secs="$2"
    local output_file="$3"
    shift 3

    python3 - "$timeout_secs" "$kill_after_secs" "$output_file" "$@" <<'PY'
import subprocess
import sys

timeout_secs = float(sys.argv[1])
kill_after_secs = float(sys.argv[2])
output_file = sys.argv[3]
command = sys.argv[4:]

with open(output_file, "wb") as output:
    process = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT)
    try:
        exit_code = process.wait(timeout=timeout_secs)
    except subprocess.TimeoutExpired:
        process.terminate()
        try:
            process.wait(timeout=kill_after_secs)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        sys.exit(124)

sys.exit(exit_code if exit_code >= 0 else 128 - exit_code)
PY
}

# Function to run a single test
run_test() {
    local example="$1"
    local result_file="$RESULTS_DIR/$example.result"
    local output_file="$RESULTS_DIR/$example.output"

    if [ ! -x "$ROBOT_BIN" ]; then
        echo "FAIL:missing_binary" > "$result_file"
        {
            echo "Expected robot binary not found:"
            echo "  $ROBOT_BIN"
        } > "$output_file"
        return
    fi
    
    # Run with timeout, capture exit code and output
    local timeout_secs=60
    case "$example" in
        robot_text_input)
            timeout_secs=120
            ;;
        robot_text_handle_cycle_stability)
            # 30 select/sweep/release cycles with per-cycle stat sampling.
            timeout_secs=480
            ;;
        robot_text_loupe)
            # High-scale keyframe captures exercise the full loupe lifecycle
            # and need more than the generic budget on software rendering.
            timeout_secs=90
            ;;
        robot_liquid_bar_alignment)
            # Far-anchor selection sweeps across two bars with settled
            # captures per cell.
            timeout_secs=180
            ;;
        robot_controls_after_room)
            # Twelve switches between two tabs, with clicks, presented frames
            # and damage reads, and long stays on the Room tab, on a window
            # that presents at the display's pace.
            timeout_secs=150
            ;;
        robot_room_walk)
            # Walks the 3D room through two rooms with held keys checked
            # frame by frame and settled captures; a busy host draws fewer,
            # longer frames.
            timeout_secs=150
            ;;
        robot_hacker_news_scroll_exact_external_contract|robot_markdown_scroll_exact_external_contract|robot_text_scroll_exact_external_contract)
            timeout_secs=180
            ;;
        robot_presented_window_geometry|robot_presented_window_hidpi_geometry|robot_presented_window_redraw|robot_renderer_micro_contract)
            timeout_secs=120
            ;;
        robot_leetcodedaily_code_scroll_pixel_drift)
            timeout_secs=180
            ;;
        robot_liquid_visual)
            # The full liquid walkthrough (toggle keyframes, tab drag, menus,
            # segmented, sliders) needs headroom on CI's software vulkan.
            timeout_secs=180
            ;;
        robot_leetcodedaily_full_layout_scroll_stability)
            timeout_secs=540
            ;;
        robot_fling_edge_cases)
            timeout_secs=240
            ;;
        robot_regression_fused_viewport_contract)
            # Multiple shader screenshots plus two three-position Liquid tab
            # sweeps exceed the generic one-minute budget on Metal runners.
            timeout_secs=180
            ;;
        robot_fling_precise)
            timeout_secs=180
            ;;
        robot_fling_interrupt)
            timeout_secs=180
            ;;
        robot_hacker_news_scroll)
            timeout_secs=240
            ;;
        robot_hacker_news_back_drag_scroll)
            timeout_secs=420
            ;;
        robot_markdown_end_drag_up)
            timeout_secs=600
            ;;
        robot_markdown_default_visual_contract)
            timeout_secs=180
            ;;
        robot_markdown_full_demo_code_block_visual_contract)
            timeout_secs=240
            ;;
        robot_lazy_varheight_lifecycle)
            timeout_secs=150
            ;;
        robot_lazy_max_jump)
            timeout_secs=180
            ;;
        robot_lazy_scroll_edge_cases)
            timeout_secs=240
            ;;
        robot_no_fling_recording2)
            timeout_secs=240
            ;;
        robot_lazy_list_after_modifiers|robot_tab_navigation)
            timeout_secs=120
            ;;
        robot_tab_scroll)
            timeout_secs=120
            ;;
        robot_tab_screenshot_dump)
            # Captures every demo tab and writes 23 full-size PNG files.
            timeout_secs=180
            ;;
        robot_measure_shaders)
            timeout_secs=180
            ;;
        robot_shader_backdrop_drag)
            timeout_secs=300
            ;;
        robot_shader_external_x11_drag)
            timeout_secs=180
            ;;
        robot_shader_rect_external_animation)
            timeout_secs=180
            ;;
        robot_present_thread_moves)
            timeout_secs=180
            ;;
        robot_shader_rect)
            timeout_secs=180
            ;;
        robot_shadow_fields)
            timeout_secs=180
            ;;
        robot_scroll_decoration_invariance)
            timeout_secs=180
            ;;
        robot_modifier_render|robot_offset_test)
            timeout_secs=180
            ;;
        robot_render_translation_contract)
            timeout_secs=120
            ;;
        robot_double_click|robot_multiline_click|robot_multiline_nav)
            timeout_secs=90
            ;;
        robot_liquid_scroll_exact_external_contract)
            timeout_secs=480
            ;;
        robot_memory_leak)
            timeout_secs=900
            ;;
    esac

    # The limit ends a robot that hangs. A robot that works takes longer beside
    # the host's builds, and a timeout stops the whole suite.
    if [ "${ROBOT_PHASE:-serial}" = "serial" ]; then
        timeout_secs=$((timeout_secs * 2))
    fi

    if [[ "$ROBOT_TEST_TIMEOUT_CAP_SECS" =~ ^[1-9][0-9]*$ ]] \
        && [ "$timeout_secs" -gt "$ROBOT_TEST_TIMEOUT_CAP_SECS" ]; then
        timeout_secs="$ROBOT_TEST_TIMEOUT_CAP_SECS"
    fi

    local max_timeout_retry_attempts="$ROBOT_TIMEOUT_RETRY_ATTEMPTS"
    if ! [[ "$max_timeout_retry_attempts" =~ ^[1-9][0-9]*$ ]]; then
        max_timeout_retry_attempts=1
    fi

    local headless_env="CRANPOSE_HEADLESS=1"
    if robot_example_needs_real_window "$example"; then
        headless_env="CRANPOSE_HEADLESS=0"
    fi

    local example_env=()
    case "$example" in
        robot_font_scale_first_frame)
            example_env+=(CRANPOSE_FONT_SCALE=1.5)
            ;;
        robot_liquid_scroll_exact_external_contract)
            example_env+=(WINIT_X11_SCALE_FACTOR=1.3541667)
            ;;
        robot_presented_window_hidpi_geometry)
            example_env+=(WINIT_X11_SCALE_FACTOR=2)
            ;;
    esac

    : > "$output_file"

    local attempt=1
    while [ "$attempt" -le "$max_timeout_retry_attempts" ]; do
        local attempt_output="$RESULTS_DIR/$example.attempt.$attempt.output"
        {
            echo "Attempt $attempt/$max_timeout_retry_attempts for $example (timeout=${timeout_secs}s)"
            echo "Host before attempt: $(host_state_summary)"
        } >> "$output_file"

        # Only an example that runs by itself waits for a cool machine. In the
        # parallel phase every worker is the load this would wait out, so the
        # wait never ends and each worker is the reason the others are stuck.
        if [ "${ROBOT_PHASE:-serial}" != "parallel" ]; then
            if ! wait_for_host_capacity "robot $example attempt $attempt" >> "$output_file" 2>&1; then
                echo "FAIL:host_not_ready" > "$result_file"
                return 75
            fi
        fi

        local robot_env_args=()
        while IFS= read -r -d '' entry; do
            robot_env_args+=("$entry")
        done < <(robot_process_env "$headless_env" "${example_env[@]}")

        # 8>&- 9>&-: the same reasoning as the build above, for the example
        # binary itself. fd 8 is already closed process-wide by this point
        # (the exclusive phase closed it), but closing both here as well
        # means no lock fd survives into this child even if that ever
        # changes, and even if the exclusive holder below dies mid-run.
        # A windowed example gets a server of its own so that it can run
        # beside its neighbours; inside the timeout, so that killing the
        # example takes the server with it.
        local launch=("$ROBOT_BIN" "$example")
        if robot_example_needs_window_manager "$example"; then
            launch=(dbus-run-session -- "$SCRIPT_DIR/scripts/ci/with_window_manager.sh" "${launch[@]}")
        elif robot_example_needs_wayland_compositor "$example"; then
            launch=("$SCRIPT_DIR/scripts/ci/with_wayland_compositor.sh" dbus-run-session -- "${launch[@]}")
        fi
        if robot_private_display_available && robot_example_needs_real_window "$example"; then
            launch=("$SCRIPT_DIR/scripts/ci/with_private_display.sh" \
                "$ROBOT_PRIVATE_DISPLAY_SCREEN" "${launch[@]}")
        fi

        if command -v timeout >/dev/null 2>&1; then
            env -i "${robot_env_args[@]}" timeout --kill-after=15s "${timeout_secs}s" "${launch[@]}" > "$attempt_output" 2>&1 8>&- 9>&-
            local exit_code=$?
        else
            run_with_portable_timeout "$timeout_secs" 15 "$attempt_output" \
                env -i "${robot_env_args[@]}" "${launch[@]}" 8>&- 9>&-
            local exit_code=$?
        fi

        if [ "$headless_env" = "CRANPOSE_HEADLESS=0" ]; then
            sleep "${CRANPOSE_ROBOT_VISIBLE_TEARDOWN_SECS:-1}"
        fi

        cat "$attempt_output" >> "$output_file" 2>/dev/null

        # A robot that marks a line with a cross or a warning sign did not see
        # what it looked for, whatever its exit code says. A desktop program
        # beside the robot prints Xlib's `fatal IO error` when its server ends.
        local fail_in_log=false
        if [ -n "$(grep -iE '\bFAIL\b|\bFATAL\b|panicked|✗|⚠' "$attempt_output" \
            | grep -vE '^[[:space:]]*0 failed|test result:.*0 failed|fatal IO error [0-9]+ \(')" ]; then
            fail_in_log=true
        fi

        if [ $exit_code -eq 0 ] && [ "$fail_in_log" = false ]; then
            echo "PASS" > "$result_file"
            return 0
        fi

        local reason=""
        [ $exit_code -ne 0 ] && reason="exit=$exit_code"
        [ "$fail_in_log" = true ] && reason="${reason:+$reason, }fail_in_log"
        if [ "$exit_code" = "124" ] || [ "$exit_code" = "137" ]; then
            reason="${reason:+$reason, }timeout=${timeout_secs}s"
            {
                echo "Attempt $attempt timed out or was killed."
                echo "Host after timeout: $(host_state_summary)"
            } >> "$output_file"
            if [ "$attempt" -lt "$max_timeout_retry_attempts" ]; then
                attempt=$((attempt + 1))
                continue
            fi
            echo "FAIL:$reason" > "$result_file"
            return 75
        fi

        # Any other failure (nonzero exit, panic, a failure in the log) is
        # the example reporting its own result, not the timeout guard cutting
        # it off — retrying it would risk turning a genuine failure into a
        # flake-shaped pass. It gets exactly one attempt.
        echo "FAIL:$reason" > "$result_file"
        return 0
    done
}

robot_process_env() {
    local headless_env="$1"
    shift
    local example_env=("$@")
    local env_args=()
    local name value

    while IFS='=' read -r name value; do
        case "$name" in
            BASH_FUNC_*|RESULTS_DIR|ROBOT_BIN|ROBOT_TEST_TIMEOUT_CAP_SECS|ROBOT_TIMEOUT_RETRY_ATTEMPTS)
                ;;
            PATH|HOME|USER|LOGNAME|SHELL|DISPLAY|XAUTHORITY|WAYLAND_DISPLAY|XDG_RUNTIME_DIR|LD_LIBRARY_PATH|LIBGL_ALWAYS_SOFTWARE|LIBGL_DRIVERS_PATH|VK_ICD_FILENAMES|VK_LAYER_PATH|MESA_LOADER_DRIVER_OVERRIDE|MESA_VK_DEVICE_SELECT|RUST_BACKTRACE|RUST_LOG|ROBOT_SHOT_DIR|WINIT_*|WGPU_*|CRANPOSE_*|TMPDIR|REFERENCE_CONTENT|REFERENCE_MATERIAL_PROFILE|REFERENCE_INITIAL_DESTINATION)
                env_args+=("$name=$value")
                ;;
        esac
    done < <(env)

    env_args+=("$headless_env")
    env_args+=("${example_env[@]}")
    printf '%s\0' "${env_args[@]}"
}

# What a worker needs from THIS file. Everything it needs from
# scripts/dev_build_common.sh it gets by sourcing that file, not from a list
# here: a list is a hand-copied call graph, and a name missing from it is not
# a missing command but every example in the parallel phase failing at once.
# `run_with_portable_timeout` went missing that way (exit 127 on any host
# without GNU timeout), and so did `host_load_1m`, two levels down through
# `host_state_summary`.
export -f run_test
export -f robot_process_env
export -f run_with_portable_timeout
export -f robot_example_needs_real_window
export -f robot_example_needs_window_manager
export -f robot_example_needs_wayland_compositor
export -f robot_private_display_available
export SCRIPT_DIR
export ROBOT_COMMON_SH="$SCRIPT_DIR/scripts/dev_build_common.sh"
export RESULTS_DIR
export ROBOT_PHASE
export ROBOT_BIN
export ROBOT_TEST_TIMEOUT_CAP_SECS
export ROBOT_TIMEOUT_RETRY_ATTEMPTS

print_failure_excerpt() {
    local example="$1"
    local output_file="$RESULTS_DIR/$example.output"

    echo "" | tee -a "$LOG_FILE"
    echo "First failed test output ($example, first $ROBOT_FAILURE_LOG_LINES lines):" | tee -a "$LOG_FILE"
    echo "--------------------------------------------------" | tee -a "$LOG_FILE"
    if [ -s "$output_file" ]; then
        head -n "$ROBOT_FAILURE_LOG_LINES" "$output_file" | tee -a "$LOG_FILE"
    else
        echo "No captured output for $example" | tee -a "$LOG_FILE"
    fi
    echo "--------------------------------------------------" | tee -a "$LOG_FILE"
}

STOPPED_EARLY=0

run_example_list() {
    local phase="$1"
    shift
    if [ "$#" -eq 0 ]; then
        return 0
    fi

    export ROBOT_PHASE="$phase"
    if [ "$phase" = "parallel" ] && [ "$PARALLEL_JOBS" -gt 1 ]; then
        echo "Running $# $phase-class examples, $PARALLEL_JOBS at a time" | tee -a "$LOG_FILE"
        RUN_EXAMPLES+=("$@")
        if ! printf '%s\n' "$@" \
            | xargs -P "$PARALLEL_JOBS" -I {} \
                bash -c '. "$ROBOT_COMMON_SH"; run_test "$@"' _ {}; then
            echo "One or more robot workers stopped before completing their assigned examples" | tee -a "$LOG_FILE"
            STOPPED_EARLY=1
        fi
        return 0
    fi

    echo "Running $# $phase-class examples one at a time" | tee -a "$LOG_FILE"
    local example run_status
    for example in "$@"; do
        case "$phase" in
            # A measurement that waits goes in between two serial examples:
            # they take minutes, and every other job waits behind it.
            serial) take_shared_host_lock || exit 1 ;;
            measured) let_waiting_jobs_in || { stop_without_host $?; return 0; } ;;
        esac
        RUN_EXAMPLES+=("$example")
        echo "Running $example..." | tee -a "$LOG_FILE"
        if run_test "$example"; then
            run_status=0
        else
            run_status=$?
        fi
        if [ "$run_status" -eq 75 ]; then
            echo "Stopping robot suite after host or timeout limit for $example" | tee -a "$LOG_FILE"
            STOPPED_EARLY=1
            return 0
        fi
        if [ "$run_status" -ne 0 ]; then
            echo "Robot runner returned status $run_status for $example" | tee -a "$LOG_FILE"
        fi
        sleep 0.1
    done
}

run_example_list parallel ${PARALLEL_EXAMPLES[@]+"${PARALLEL_EXAMPLES[@]}"}
if [ "$STOPPED_EARLY" = "0" ]; then
    run_example_list serial ${SERIAL_EXAMPLES[@]+"${SERIAL_EXAMPLES[@]}"}
fi

# The exclusive lock is taken here and not a moment earlier: everything above
# ran beside the fleet's builds, and only what follows needs the machine to
# itself.
if [ ${#MEASURED_EXAMPLES[@]} -gt 0 ] && [ "$STOPPED_EARLY" = "0" ]; then
    if take_exclusive_host_lock; then
        MEASURED_SINCE=$SECONDS
        run_example_list measured "${MEASURED_EXAMPLES[@]}"
    else
        stop_without_host $?
    fi
fi

# Wait for all tests to complete and gather results
PASSED=0
FAILED=0
FAILED_TESTS=()
RETRYABLE_FAILURE=0

for example in "${RUN_EXAMPLES[@]}"; do
    result_file="$RESULTS_DIR/$example.result"
    output_file="$RESULTS_DIR/$example.output"
    
    # Wait for result file (in case of race condition)
    wait_count=0
    while [ ! -f "$result_file" ] && [ $wait_count -lt 600 ]; do
        sleep 0.1
        ((wait_count++))
    done
    
    # Append output to main log
    echo "--------------------------------------------------" >> "$LOG_FILE"
    echo "Test: $example" >> "$LOG_FILE"
    echo "--------------------------------------------------" >> "$LOG_FILE"
    cat "$output_file" >> "$LOG_FILE" 2>/dev/null
    
    if [ -f "$result_file" ]; then
        result=$(cat "$result_file")
        if [ "$result" = "PASS" ]; then
            echo "  [PASS] $example" | tee -a "$LOG_FILE"
            # Threshold gates print their measurements as `robot-metric:`
            # lines. Surface them on pass as well: a gate whose inputs only
            # appear in the failure dump cannot be trended, and the first
            # number anyone sees is the one already over the bound.
            grep -h '^robot-metric:' "$output_file" 2>/dev/null | sed 's/^/    /'
            ((PASSED++))
        else
            reason="${result#FAIL:}"
            echo "  [FAIL] $example ($reason)" | tee -a "$LOG_FILE"
            ((FAILED++))
            FAILED_TESTS+=("$example")
            case "$reason" in
                host_not_ready|*timeout=*|*exit=124*|*exit=137*)
                    RETRYABLE_FAILURE=1
                    ;;
            esac
        fi
    else
        echo "  [FAIL] $example (no result)" | tee -a "$LOG_FILE"
        ((FAILED++))
        FAILED_TESTS+=("$example")
    fi
done

# Generate summary
echo "" | tee -a "$LOG_FILE"
echo "============================================" | tee -a "$LOG_FILE"
echo "Test Suite Summary" | tee -a "$LOG_FILE"
echo "============================================" | tee -a "$LOG_FILE"
echo "Total: $((PASSED + FAILED))" | tee -a "$LOG_FILE"
echo "Passed: $PASSED" | tee -a "$LOG_FILE"
echo "Failed: $FAILED" | tee -a "$LOG_FILE"
echo "Skipped (host capability): ${#CAPABILITY_SKIPPED_EXAMPLES[@]}" | tee -a "$LOG_FILE"

# Write summary file for easy parsing
{
    echo "TOTAL=$((PASSED + FAILED))"
    echo "PASSED=$PASSED"
    echo "FAILED=$FAILED"
    echo "FAILED_TESTS=${FAILED_TESTS[*]}"
    echo "CAPABILITY_SKIPPED=${#CAPABILITY_SKIPPED_EXAMPLES[@]}"
    echo "CAPABILITY_SKIPPED_TESTS=${CAPABILITY_SKIPPED_EXAMPLES[*]}"
    echo "STOPPED_EARLY=$STOPPED_EARLY"
} > "$SUMMARY_FILE"

if [ $FAILED -eq 0 ] && [ "$STOPPED_EARLY" -eq 1 ]; then
    echo "" | tee -a "$LOG_FILE"
    echo "[STOPPED] $PASSED tests passed; the measured ones wait for a host without jobs of CI (--skip-build)" |
        tee -a "$LOG_FILE"
    exit 75
elif [ $FAILED -eq 0 ]; then
    echo "" | tee -a "$LOG_FILE"
    echo "[OK] All $PASSED tests PASSED!" | tee -a "$LOG_FILE"
    exit 0
else
    echo "" | tee -a "$LOG_FILE"
    echo "[ERROR] $FAILED tests FAILED:" | tee -a "$LOG_FILE"
    for test in "${FAILED_TESTS[@]}"; do
        echo "  - $test" | tee -a "$LOG_FILE"
    done
    for test in "${FAILED_TESTS[@]}"; do
        print_failure_excerpt "$test"
    done
    echo "" | tee -a "$LOG_FILE"
    echo "See $LOG_FILE for full output" | tee -a "$LOG_FILE"
    if [ "$RETRYABLE_FAILURE" -eq 1 ] || [ "$STOPPED_EARLY" -eq 1 ]; then
        exit 75
    fi
    exit 1
fi
