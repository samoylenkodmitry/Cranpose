#!/bin/bash

# The path of TOOL on PATH, else in ~/.cargo/bin, where `cargo install` puts
# it and where a non-login shell's PATH often does not reach.
find_local_tool() {
    local tool_name="$1"
    if command -v "$tool_name" >/dev/null 2>&1; then
        command -v "$tool_name"
        return 0
    fi
    if [ -x "$HOME/.cargo/bin/$tool_name" ]; then
        printf '%s\n' "$HOME/.cargo/bin/$tool_name"
        return 0
    fi
    return 1
}

sccache_real_home() {
    if [ -n "${CRANPOSE_SCCACHE_HOME:-}" ]; then
        printf '%s\n' "$CRANPOSE_SCCACHE_HOME"
        return 0
    fi
    eval echo "~$(id -un)"
}

sccache_python() {
    if command -v python3 >/dev/null 2>&1; then
        printf '%s\n' python3
    elif command -v python >/dev/null 2>&1; then
        printf '%s\n' python
    else
        return 1
    fi
}

sccache_scripts_ci_dir() {
    local src="${BASH_SOURCE[0]}"
    while [ -L "$src" ]; do
        local dir link
        dir="$(cd -P "$(dirname "$src")" && pwd)"
        link="$(readlink "$src")"
        case "$link" in
            /*) src="$link" ;;
            *) src="$dir/$link" ;;
        esac
    done
    printf '%s/ci\n' "$(cd -P "$(dirname "$src")" && pwd)"
}

sccache_probe_path() {
    printf '%s/sccache_probe.py\n' "$(sccache_scripts_ci_dir)"
}

is_sccache_wrapper() {
    case "$(basename -- "${1:-}")" in
        sccache|sccache.exe) return 0 ;;
        *) return 1 ;;
    esac
}

# Picks one pinned sccache binary per host: canonical `~/.cargo/bin/sccache`
# first so local builds and CI run the exact same client binary, falling back
# to PATH or Homebrew only when the canonical path is absent.
pinned_sccache_bin() {
    local real_home candidate
    real_home="$(sccache_real_home)"
    for candidate in "$real_home/.cargo/bin/sccache" "$real_home/.cargo/bin/sccache.exe"; do
        if [ -x "$candidate" ] && [ ! -d "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    if candidate="$(command -v sccache 2>/dev/null)" && [ -x "$candidate" ] && [ ! -d "$candidate" ]; then
        printf '%s\n' "$candidate"
        return 0
    fi
    if [ -z "${CRANPOSE_SCCACHE_HOME:-}" ]; then
        for candidate in /opt/homebrew/bin/sccache /usr/local/bin/sccache; do
            if [ -x "$candidate" ] && [ ! -d "$candidate" ]; then
                printf '%s\n' "$candidate"
                return 0
            fi
        done
    fi
    return 1
}

# Points sccache at the host's shared runner cache before starting a daemon so
# local and CI invocations share one directory instead of opening a second one.
configure_shared_sccache_env() {
    if [ -n "${SCCACHE_DIR:-}" ]; then
        return 0
    fi
    local real_home shared_dir=""
    real_home="$(sccache_real_home)"
    case "$(uname -s)" in
        Linux)
            if [ -z "${CRANPOSE_SCCACHE_HOME:-}" ] \
                && [ -d /media/data/ci-cache/cranpose ] \
                && [ -w /media/data/ci-cache/cranpose ]
            then
                shared_dir="/media/data/ci-cache/cranpose/sccache"
            elif [ -d "$real_home/ci-cache/cranpose" ]; then
                shared_dir="$real_home/ci-cache/cranpose/sccache"
            fi
            ;;
        Darwin)
            if [ -z "${CRANPOSE_SCCACHE_HOME:-}" ] \
                && [ -d /Volumes/files/ci-cache/sccache ] \
                && [ -w /Volumes/files/ci-cache/sccache ]
            then
                shared_dir="/Volumes/files/ci-cache/sccache"
            fi
            ;;
    esac
    if [ -n "$shared_dir" ]; then
        export SCCACHE_DIR="$shared_dir"
        export SCCACHE_CACHE_SIZE="${SCCACHE_CACHE_SIZE:-40G}"
    fi
}

is_ci_env() {
    [ -n "${CI:-}" ] || [ -n "${GITHUB_ACTIONS:-}" ]
}

# Pins an immutable versioned copy of `bin` and verifies a matching live daemon
# on its version-derived endpoint (ignoring inherited endpoint overrides) within
# one monotonic deadline. Prints five lines:
#   pinned_bin, client_ver, endpoint_var, endpoint_val, cache_loc.
sccache_ensure_daemon() {
    local bin="$1"
    local wait_secs="$2"
    local py probe
    py="$(sccache_python)" || {
        echo "sccache: python is required to verify daemon version" >&2
        return 1
    }
    probe="$(sccache_probe_path)"
    [ -f "$probe" ] || {
        echo "sccache: missing probe helper $probe" >&2
        return 1
    }
    "$py" "$probe" ensure "$bin" "$(sccache_real_home)" "$wait_secs"
}

disable_local_sccache() {
    local reason="$1"
    local restore_dir="${2:-0}"
    local restore_size="${3:-0}"
    echo "sccache: $reason; compiling without sccache" >&2
    unset RUSTC_WRAPPER SCCACHE_CLIENT_SIDE SCCACHE_IGNORE_SERVER_IO_ERROR
    if [ "$restore_dir" = "1" ]; then
        unset SCCACHE_DIR
    fi
    if [ "$restore_size" = "1" ]; then
        unset SCCACHE_CACHE_SIZE
    fi
}

# Runs a build step with zero per-compile overhead. If the step exits non-zero
# (excluding timeout 124 and signals >= 128) and the pinned sccache daemon no
# longer answers, waits until every compiler of the first attempt exits and
# reruns the step once unwrapped.
run_with_sccache_recovery() {
    local wrapper="${RUSTC_WRAPPER:-}"
    if [ -z "$wrapper" ] || [ "${CRANPOSE_SCCACHE_RECOVERY_ACTIVE:-0}" = "1" ] || ! is_sccache_wrapper "$wrapper"; then
        "$@"
        return $?
    fi
    local step_id scope_dir rc=0
    step_id="$$-$(date +%s)-$RANDOM"
    scope_dir="${CRANPOSE_SCCACHE_STEP_DIR:-${CARGO_TARGET_DIR:-$PWD/target}}"
    CRANPOSE_SCCACHE_RECOVERY_ACTIVE=1 CRANPOSE_SCCACHE_STEP_ID="$step_id" "$@" || rc=$?
    if [ "$rc" -eq 0 ] || [ "$rc" -eq 124 ] || [ "$rc" -ge 128 ]; then
        return "$rc"
    fi
    local py probe real_home
    py="$(sccache_python 2>/dev/null || true)"
    probe="$(sccache_probe_path)"
    real_home="$(sccache_real_home)"
    if [ -z "$py" ] || [ ! -f "$probe" ]; then
        return "$rc"
    fi
    if "$py" "$probe" alive "$wrapper" "$real_home" "${CRANPOSE_SCCACHE_CHECK_SECS:-2}" >/dev/null 2>&1; then
        return "$rc"
    fi
    if ! "$py" "$probe" wait-compilers "$step_id" "$scope_dir" "${CRANPOSE_SCCACHE_DRAIN_SECS:-60}"; then
        return "$rc"
    fi
    echo "sccache: daemon stopped answering during step; rerunning once without RUSTC_WRAPPER" >&2
    rc=0
    env -u RUSTC_WRAPPER -u SCCACHE_CLIENT_SIDE -u SCCACHE_IGNORE_SERVER_IO_ERROR \
        CRANPOSE_USE_SCCACHE=0 CRANPOSE_SCCACHE_RECOVERY_ACTIVE=1 "$@" || rc=$?
    return "$rc"
}

# Links with mold where it is installed, for builds whose output is run and
# thrown away rather than measured or shipped.
#
# sccache caches compilations and cannot cache a link, so linking is what is
# left of a warm robot build: 174 example binaries, each one the whole
# framework. Deliberately not applied workspace-wide -- `size-budget` weighs
# the bytes a linker produces against a fixed ceiling, and changing the
# linker underneath it would move the number it guards.
# Sends SIGTERM to every descendant of a process, depth first.
#
# By process id, walked from a parent this caller owns -- never by matching a
# command line. samarch-1 carries nineteen other repositories' runners, and a
# pattern kill has already reached into a neighbour's job once.
#
# Depth first so a child is signalled before the parent that would otherwise
# outlive it briefly and respawn nothing; the caller signals `parent` itself
# if it wants to, because the common case is a shell asking for its own tree
# to go while it stays alive long enough to report why.
terminate_descendants() {
    local parent="$1"
    local child

    for child in $(pgrep -P "$parent" 2>/dev/null); do
        terminate_descendants "$child"
        kill -TERM "$child" 2>/dev/null || true
    done
}

enable_fast_linker() {
    if [ -n "${CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER:-}" ]; then
        return 0
    fi
    if [ "$(uname -s)" != "Linux" ] || [ "$(uname -m)" != "x86_64" ]; then
        return 0
    fi
    if ! command -v mold >/dev/null 2>&1 || ! command -v cc >/dev/null 2>&1; then
        return 0
    fi

    local wrapper
    wrapper="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/ci/mold_cc.sh"
    if [ ! -x "$wrapper" ]; then
        return 0
    fi
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER="$wrapper"
    echo "Linking with mold via $wrapper"
}

enable_local_sccache() {
    local wrapper_env="${RUSTC_WRAPPER:-}"
    local sccache_bin=""

    if [ -z "$wrapper_env" ]; then
        if is_ci_env || [ "${CRANPOSE_USE_SCCACHE:-1}" = "0" ]; then
            return 0
        fi
        sccache_bin="$(pinned_sccache_bin || true)"
        [ -n "$sccache_bin" ] || return 0
    elif is_sccache_wrapper "$wrapper_env"; then
        case "$wrapper_env" in
            */*) sccache_bin="$wrapper_env" ;;
            *) sccache_bin="$(pinned_sccache_bin || true)" ;;
        esac
        if [ -z "$sccache_bin" ] || [ ! -x "$sccache_bin" ] || [ -d "$sccache_bin" ]; then
            disable_local_sccache "configured wrapper ${wrapper_env} is not executable"
            return 0
        fi
    else
        # Leave unrelated custom RUSTC_WRAPPER values untouched.
        return 0
    fi

    # Start the daemon before any caller opens a lock fd, pin an immutable
    # per-version copy, derive its endpoint from that version (ignoring
    # inherited endpoint overrides) and turn wrapping off on any uncertainty.
    local had_sccache_dir="${SCCACHE_DIR:+1}"
    local had_cache_size="${SCCACHE_CACHE_SIZE:+1}"
    local restore_dir=0 restore_size=0
    configure_shared_sccache_env
    [ -z "$had_sccache_dir" ] && [ -n "${SCCACHE_DIR:-}" ] && restore_dir=1
    [ -z "$had_cache_size" ] && [ -n "${SCCACHE_CACHE_SIZE:-}" ] && restore_size=1

    local wait_secs="${CRANPOSE_SCCACHE_WAIT_SECS:-5}"
    local ensure_out=""
    if ! ensure_out="$(sccache_ensure_daemon "$sccache_bin" "$wait_secs")"; then
        disable_local_sccache "daemon verification failed within ${wait_secs}s" "$restore_dir" "$restore_size"
        return 0
    fi

    local pinned_bin="" client_version="" endpoint_var="" endpoint_val=""
    {
        IFS= read -r pinned_bin || true
        IFS= read -r client_version || true
        IFS= read -r endpoint_var || true
        IFS= read -r endpoint_val || true
    } <<< "$ensure_out"
    if [ -z "$pinned_bin" ] || [ ! -x "$pinned_bin" ] || [ -z "$client_version" ] || [ -z "$endpoint_var" ] || [ -z "$endpoint_val" ]; then
        disable_local_sccache "incomplete daemon verification output" "$restore_dir" "$restore_size"
        return 0
    fi

    unset SCCACHE_SERVER_UDS SCCACHE_SERVER_PORT SCCACHE_IGNORE_SERVER_IO_ERROR
    export "$endpoint_var=$endpoint_val"
    export SCCACHE_CLIENT_SIDE=1
    export RUSTC_WRAPPER="$pinned_bin"

    # sccache cannot cache incremental builds; opt-out or failed verification
    # returns above without touching CARGO_INCREMENTAL.
    export CARGO_INCREMENTAL=0
}

local_temp_root() {
    if [ -n "${CRANPOSE_TMPDIR:-}" ]; then
        printf '%s\n' "$CRANPOSE_TMPDIR"
        return 0
    fi

    if [ -n "${XDG_CACHE_HOME:-}" ]; then
        printf '%s\n' "$XDG_CACHE_HOME/cranpose/tmp"
        return 0
    fi

    printf '%s\n' "$HOME/.cache/cranpose/tmp"
}

ensure_local_temp_root() {
    local temp_root

    temp_root="$(local_temp_root)"
    if mkdir -p "$temp_root" >/dev/null 2>&1; then
        printf '%s\n' "$temp_root"
        return 0
    fi

    temp_root="$PWD/.cranpose-tmp"
    mkdir -p "$temp_root" >/dev/null 2>&1 || return 1
    printf '%s\n' "$temp_root"
}

enable_local_tmpdir() {
    local temp_root

    if is_ci_env; then
        return 0
    fi
    if [ "${CRANPOSE_USE_LOCAL_TMPDIR:-1}" = "0" ]; then
        return 0
    fi
    if [ -n "${TMPDIR:-}" ] && [ "$TMPDIR" != "/tmp" ]; then
        return 0
    fi

    temp_root="$(ensure_local_temp_root)"
    export TMPDIR="$temp_root"
}

create_local_temp_dir() {
    local prefix="${1:-cranpose}"
    local temp_root

    enable_local_tmpdir
    temp_root="${TMPDIR:-$(ensure_local_temp_root)}"
    if [ -n "$temp_root" ]; then
        local temp_dir
        temp_dir="$(mktemp -d "$temp_root/${prefix}.XXXXXX" 2>/dev/null || true)"
        if [ -n "$temp_dir" ]; then
            printf '%s\n' "$temp_dir"
            return 0
        fi
    fi

    temp_root="$PWD/.cranpose-tmp"
    mkdir -p "$temp_root" >/dev/null 2>&1 || return 1
    mktemp -d "$temp_root/${prefix}.XXXXXX"
}

local_cargo_build_jobs_default() {
    printf '1\n'
}

enable_local_cargo_job_limit() {
    if is_ci_env; then
        return 0
    fi
    if [ "${CRANPOSE_LIMIT_BUILD_JOBS:-1}" = "0" ]; then
        return 0
    fi
    if [ -n "${CARGO_BUILD_JOBS:-}" ]; then
        return 0
    fi

    export CARGO_BUILD_JOBS="${CRANPOSE_BUILD_JOBS:-$(local_cargo_build_jobs_default)}"
}

local_gradle_user_home() {
    if [ -n "${CRANPOSE_GRADLE_USER_HOME:-}" ]; then
        printf '%s\n' "$CRANPOSE_GRADLE_USER_HOME"
        return 0
    fi

    if [ -n "${XDG_CACHE_HOME:-}" ]; then
        printf '%s\n' "$XDG_CACHE_HOME/gradle"
        return 0
    fi

    printf '%s\n' "$HOME/.cache/gradle"
}

enable_local_gradle_home() {
    local gradle_home

    if is_ci_env; then
        return 0
    fi
    if [ "${CRANPOSE_USE_LOCAL_GRADLE_HOME:-1}" = "0" ]; then
        return 0
    fi
    if [ -n "${GRADLE_USER_HOME:-}" ]; then
        return 0
    fi

    gradle_home="$(local_gradle_user_home)"
    mkdir -p "$gradle_home" >/dev/null 2>&1 || return 1
    export GRADLE_USER_HOME="$gradle_home"
}

host_cpu_min_mhz() {
    awk '
        /cpu MHz/ {
            mhz = $4
            if (count == 0 || mhz < min) {
                min = mhz
            }
            count++
        }
        END {
            if (count > 0) {
                printf "%.0f\n", min
            }
        }
    ' /proc/cpuinfo 2>/dev/null || true
}

host_cpu_freq_summary() {
    awk '
        /cpu MHz/ {
            mhz = $4
            if (count == 0 || mhz < min) {
                min = mhz
            }
            if (mhz > max) {
                max = mhz
            }
            sum += mhz
            count++
        }
        END {
            if (count > 0) {
                printf "cpu_mhz=min:%.0f avg:%.0f max:%.0f", min, sum / count, max
            } else {
                printf "cpu_mhz=unknown"
            }
        }
    ' /proc/cpuinfo 2>/dev/null || printf 'cpu_mhz=unknown'
}

host_max_temp_c() {
    if ! command -v sensors >/dev/null 2>&1; then
        return 0
    fi

    sensors 2>/dev/null | awk '
        match($0, /:[[:space:]]*\+?([0-9]+(\.[0-9]+)?)[^0-9]*C/, parts) {
            temp = parts[1] + 0
            if (count == 0 || temp > max) {
                max = temp
            }
            count++
        }
        END {
            if (count > 0) {
                printf "%.1f\n", max
            }
        }
    '
}

host_cpu_count() {
    if command -v nproc >/dev/null 2>&1; then
        nproc
    elif command -v sysctl >/dev/null 2>&1; then
        sysctl -n hw.ncpu 2>/dev/null || echo 1
    else
        echo 1
    fi
}

# The one-minute load average, or empty where the kernel does not publish one.
host_load_1m() {
    if [ -r /proc/loadavg ]; then
        awk '{ printf "%.2f\n", $1 }' /proc/loadavg
    elif command -v sysctl >/dev/null 2>&1; then
        sysctl -n vm.loadavg 2>/dev/null | awk '{ gsub(/[{}]/, ""); printf "%.2f\n", $1 }'
    fi
}

host_state_summary() {
    local temp load
    temp="$(host_max_temp_c)"
    load="$(host_load_1m)"
    if [ -n "$temp" ]; then
        printf '%s temp_c=max:%s' "$(host_cpu_freq_summary)" "$temp"
    else
        printf '%s temp_c=unknown' "$(host_cpu_freq_summary)"
    fi
    if [ -n "$load" ]; then
        printf ' load_1m=%s/%s' "$load" "$(host_cpu_count)"
    fi
}

number_lt() {
    awk -v left="$1" -v right="$2" 'BEGIN { exit !(left < right) }'
}

number_gt() {
    awk -v left="$1" -v right="$2" 'BEGIN { exit !(left > right) }'
}

# Waits until the machine is quiet enough for a timing measurement to mean
# something, then returns.
#
# This runs in CI, unlike `wait_for_host_capacity`, because CI is where the
# problem is. `with_host_lock.sh` keeps this fleet's builds off the machine
# while the suite measures, but the same box also carries nineteen other
# repositories' runners, and none of them know the robot suite exists. A Rust build next door
# saturates twelve cores, the frame the suite is timing takes twice as long,
# and the suite reports a per-frame regression that reproduces nowhere -- the
# text-handle cycle test failed on `main` at `drag work_avg_ms 0.73 -> 1.66`
# and then passed on the same host, on the same commit AND on the commit
# before it, with nothing else running.
#
# It never refuses to run. A gate that will not start is worse than one that
# starts late, so after `CRANPOSE_HOST_QUIET_MAX_WAIT_SECS` it goes ahead and
# says on stdout that it did -- which puts the host's load in the log above
# any failure it then reports, so a red is attributable instead of mysterious.
wait_for_host_quiet() {
    local label="${1:-the timing suite}"

    if [ "${CRANPOSE_HOST_QUIET_GUARD:-1}" = "0" ]; then
        return 0
    fi

    local load cpus allowed elapsed
    load="$(host_load_1m)"
    if [ -z "$load" ]; then
        return 0
    fi

    cpus="$(host_cpu_count)"
    # Per core, so the same number means the same thing on a 4-core laptop and
    # a 12-core runner. At 0.6 the machine still has room for the suite's own
    # process; at 1.0 it is already fully committed to somebody else's build.
    allowed="$(awk -v cpus="$cpus" -v per="${CRANPOSE_HOST_MAX_LOAD_PER_CPU:-0.6}" \
        'BEGIN { printf "%.2f", cpus * per }')"
    local poll_secs="${CRANPOSE_HOST_QUIET_POLL_SECS:-15}"
    local max_wait_secs="${CRANPOSE_HOST_QUIET_MAX_WAIT_SECS:-600}"
    elapsed=0

    while number_gt "$load" "$allowed"; do
        if [ "$elapsed" -ge "$max_wait_secs" ]; then
            echo "host quiet guard: gave up after ${elapsed}s and started $label" \
                 "on a busy host (load_1m=$load over $allowed on $cpus cpus)." \
                 "TREAT ANY TIMING FAILURE BELOW AS UNMEASURED."
            return 0
        fi
        echo "host quiet guard: waiting for $label -- load_1m=$load over $allowed on $cpus cpus"
        sleep "$poll_secs"
        elapsed=$((elapsed + poll_secs))
        load="$(host_load_1m)"
        [ -n "$load" ] || return 0
    done

    if [ "$elapsed" -gt 0 ]; then
        echo "host quiet guard: host settled after ${elapsed}s (load_1m=$load of $allowed on $cpus cpus)"
    fi
    return 0
}

wait_for_host_capacity() {
    local label="${1:-work}"

    if is_ci_env; then
        return 0
    fi
    if [ "${CRANPOSE_HOST_GUARD:-1}" = "0" ]; then
        return 0
    fi

    # Frequency-scaled CPUs commonly idle below 1GHz and boost as soon as work
    # starts. A minimum is therefore opt-in; temperature remains the default
    # capacity guard.
    local min_cpu_mhz="${CRANPOSE_HOST_MIN_CPU_MHZ:-0}"
    local max_temp_c="${CRANPOSE_HOST_MAX_TEMP_C:-95}"
    local resume_temp_c="${CRANPOSE_HOST_RESUME_TEMP_C:-94}"
    local cooldown_secs="${CRANPOSE_HOST_COOLDOWN_SECS:-10}"
    local max_wait_secs="${CRANPOSE_HOST_MAX_WAIT_SECS:-900}"
    local elapsed=0
    local waiting_for_temp=0

    while true; do
        local min_mhz max_temp unhealthy reason
        min_mhz="$(host_cpu_min_mhz)"
        max_temp="$(host_max_temp_c)"
        unhealthy=0
        reason=""

        if number_gt "$min_cpu_mhz" "0" \
            && [ -n "$min_mhz" ] \
            && number_lt "$min_mhz" "$min_cpu_mhz"; then
            echo "host capacity guard refusing $label: cpu below ${min_cpu_mhz}MHz; $(host_state_summary)" >&2
            return 1
        fi

        if [ -n "$max_temp" ] && number_gt "$max_temp" "$max_temp_c"; then
            waiting_for_temp=1
        fi
        if [ "$waiting_for_temp" = "1" ]; then
            if [ -n "$max_temp" ] && number_gt "$max_temp" "$resume_temp_c"; then
                unhealthy=1
                reason="${reason:+$reason, }temperature above ${resume_temp_c}C resume"
            else
                waiting_for_temp=0
            fi
        fi

        if [ "$unhealthy" = "0" ]; then
            return 0
        fi

        if [ "$elapsed" -ge "$max_wait_secs" ]; then
            echo "host capacity guard timed out before $label after ${elapsed}s: $reason; $(host_state_summary)" >&2
            return 1
        fi

        echo "host capacity guard cooling before $label: $reason; $(host_state_summary)" >&2
        sleep "$cooldown_secs"
        elapsed=$((elapsed + cooldown_secs))
    done
}

# --- host capacity lock: shared (build) / exclusive (measurement) ----------
#
# The single implementation of both halves of this lock. scripts/ci/with_host_lock.sh
# and run_robot_test.sh's own two-phase acquisition both call these instead of
# each hand-rolling flock logic: a second copy is exactly the kind of drift
# that let the two implementations diverge in the first place.
#
# flock(2) on Linux only ever checks locks *currently held*, never ones
# merely queued, so a shared request that arrives while an exclusive request
# is still waiting is granted immediately, ahead of it, every time. A
# continuous stream of new builds can therefore starve a measurement's
# exclusive acquire forever. Confirmed on samarch-1 (util-linux flock
# 2.42.2): fifteen seconds of overlapping shared holders, a new one arriving
# every 500ms and each held 1.5s, kept a waiting exclusive acquirer out for
# the entire fifteen seconds -- it was granted only once the stream stopped.
#
# The fix is a turnstile: a second, plain mutex lock file every acquirer --
# reader or writer -- passes through before touching the real lock. A reader
# taps it and lets go. A writer holds it from the moment it starts waiting
# for the real lock until the moment it gets it, so no new reader can even
# begin waiting on the real lock during that window; the writer's wait is
# then bounded by the readers already in flight, not by how long new ones
# keep arriving. Exclusive-against-exclusive contention on the turnstile
# itself does not reproduce the same starvation -- the same experiment run
# against a continuous stream of quick exclusive turnstile taps let a
# mid-stream exclusive waiter in within ~2.7s of joining, an order of
# magnitude under the stream's own length -- so the turnstile needs no
# turnstile of its own.
#
# One pair of paths per machine is the whole point: every job on the box has
# to meet on the same two files or the lock guards nothing. That also means a
# test of this logic cannot use them -- proving the turnstile above works
# takes creating, deleting and locking these exact files while real CI jobs on
# the same machine are holding them, which is how the fix was verified and is
# not a thing to repeat. The two overrides point a test at a private pair
# instead; scripts/ci/tests/test_host_lock.py is the only caller that sets them,
# so every real build and measurement still meets on the defaults.
readonly HOST_CAPACITY_LOCK_FILE="${CRANPOSE_HOST_LOCK_FILE:-/tmp/cranpose-host-capacity.lock}"
readonly HOST_CAPACITY_TURNSTILE_FILE="${CRANPOSE_HOST_LOCK_TURNSTILE_FILE:-/tmp/cranpose-host-capacity.turnstile.lock}"
# Every shared acquirer holds this file shared while it waits for the lock, so
# that a measurement of many parts sees it and lets it in between two of them
# (run_robot_test.sh).
readonly HOST_CAPACITY_WAITERS_FILE="$HOST_CAPACITY_LOCK_FILE.waiters"
# A measurement that has waited host_capacity_overdue_secs holds this file until
# it has the lock. A step of CI works for 20 minutes at most, so a measurement
# that no new job passes any more gets the lock within its 45 minutes.
readonly HOST_CAPACITY_OVERDUE_FILE="$HOST_CAPACITY_LOCK_FILE.overdue"

# How long a job of a push goes ahead of a waiting measurement. The nightly names
# a shorter time for the hours from 1 to 5 UTC: pushes kept samarch-1 busy all
# through its night of 2026-12-23, so each of the robot suite's three waits took
# the whole 20 minutes. The hour counts when a wait begins, so a nightly that
# works into the day waits as long there as one that starts by day.
host_capacity_overdue_secs() {
    local hour
    hour=$(date -u +%H)
    if [ -n "${CRANPOSE_HOST_LOCK_NIGHT_OVERDUE_SECS:-}" ] && [ "$((10#$hour))" -ge 1 ] && [ "$((10#$hour))" -lt 5 ]; then
        echo "$CRANPOSE_HOST_LOCK_NIGHT_OVERDUE_SECS"
    else
        echo "${CRANPOSE_HOST_LOCK_OVERDUE_SECS:-1200}"
    fi
}

host_capacity_lock_available() {
    { command -v flock >/dev/null 2>&1 || command -v python3 >/dev/null 2>&1; } \
        && : >>"$HOST_CAPACITY_LOCK_FILE" 2>/dev/null \
        && : >>"$HOST_CAPACITY_TURNSTILE_FILE" 2>/dev/null
}

# The last argument is the descriptor to lock. The child gets no other lock
# descriptor: it outlives a caller that is killed while it waits, and would keep
# the turnstile shut until its wait ends.
host_capacity_flock() (
    for fd in 3 4 5 6 7 8 9; do
        [ "$fd" = "${!#}" ] || eval "exec $fd>&-"
    done
    if command -v flock >/dev/null 2>&1; then
        exec flock "$@"
    else
        exec python3 "${BASH_SOURCE[0]%/*}/ci/host_flock.py" "$@"
    fi
)

# Reader side: call this before requesting the real lock in shared mode, and
# host_capacity_shared_admitted once that request ends. The reader taps a gate
# on fd 7, then marks its wait on fd 6.
#
# The gate is the turnstile. A job of a push or a pull request
# (`CRANPOSE_HOST_LOCK_FIRST=1` in rust.yml and heavy-selfhosted.yml) taps the
# gate of the overdue measurement instead, so it goes ahead of a measurement
# that has not waited long. On 2026-12-22 the four steps of main's robot job
# waited 26 minutes for the nightly's measurements, 19 of them at the turnstile.
host_capacity_shared_admission() {
    local gate="$HOST_CAPACITY_TURNSTILE_FILE"
    if [ "${CRANPOSE_HOST_LOCK_FIRST:-}" = "1" ]; then
        gate="$HOST_CAPACITY_OVERDUE_FILE"
    fi
    host_capacity_gate_hold "$gate" || return
    exec 7>&-
    exec 6>"$HOST_CAPACITY_WAITERS_FILE" && host_capacity_flock -s 6
}

host_capacity_shared_admitted() {
    exec 6>&-
}

# Whether a shared acquirer waits for the lock.
host_capacity_shared_waits() {
    local status=0
    exec 6>"$HOST_CAPACITY_WAITERS_FILE" || return 1
    host_capacity_flock -n -x 6 || status=$?
    exec 6>&-
    [ "$status" -eq 1 ]
}

# Writer side: fd 7, held open on return. Call this before requesting the
# real lock in exclusive mode, and call host_capacity_turnstile_release once
# that exclusive acquire succeeds.
host_capacity_turnstile_hold() {
    host_capacity_gate_hold "$HOST_CAPACITY_TURNSTILE_FILE"
}

host_capacity_gate_hold() {
    local started_at
    exec 7>"$1" || return
    if host_capacity_flock -n -x 7; then
        return 0
    fi
    started_at=$(date +%s)
    echo "host lock: busy -- waiting behind another measurement..."
    if host_capacity_flock -x 7; then
        echo "host lock: passed the other measurement after $(( $(date +%s) - started_at ))s"
    else
        exec 7>&-
        return 1
    fi
}

host_capacity_turnstile_release() {
    exec 7>&-
}

# Acquires flock mode $2 (-s or -x) on already-open fd $1: non-blocking
# first, then blocking up to $3 seconds, narrating both attempts the same
# way for every caller.
#
# On timeout, the two modes disagree on purpose. A build's correctness never
# depended on exclusivity, only its neighbours' *timing* did, so --shared
# gives up and runs anyway ($5 = 0): a gate that will not start is worse
# than one that starts late. A measurement's correctness *is* the isolation,
# so --exclusive fails instead ($5 = 1): running the measurement beside a
# build is the exact bug this lock exists to prevent, and a clearly-failed
# gate beats a silently-wrong number that gets diagnosed as a regression.
host_capacity_flock_wait() {
    local fd="$1" flock_mode="$2" max_wait_secs="$3" label="$4" fail_on_timeout="${5:-0}"
    local status

    if host_capacity_flock -n "$flock_mode" "$fd"; then
        echo "host lock: took $label immediately"
        return 0
    else
        status=$?
    fi
    if [ "$status" -ne 1 ]; then
        echo "host lock: backend failed for $label (status $status)" >&2
        return "$status"
    fi

    echo "host lock: busy -- waiting for $label..."
    local started_at overdue_secs
    started_at=$(date +%s)
    overdue_secs=$(host_capacity_overdue_secs)
    status=1
    if [ "$flock_mode" = "-x" ] && [ "$max_wait_secs" -gt "$overdue_secs" ]; then
        status=0
        host_capacity_flock -w "$overdue_secs" -x "$fd" || status=$?
        max_wait_secs=$((max_wait_secs - overdue_secs))
        if [ "$status" -eq 1 ]; then
            exec 5>"$HOST_CAPACITY_OVERDUE_FILE" && host_capacity_flock -x 5
            echo "host lock: $label is overdue; no other job goes ahead of it now"
        fi
    fi
    if [ "$status" -eq 1 ]; then
        status=0
        host_capacity_flock -w "$max_wait_secs" "$flock_mode" "$fd" || status=$?
    fi
    exec 5>&-
    if [ "$status" -eq 0 ]; then
        echo "host lock: took $label after $(( $(date +%s) - started_at ))s"
        return 0
    fi
    if [ "$status" -ne 1 ]; then
        echo "host lock: backend failed for $label (status $status)" >&2
        return "$status"
    fi

    if [ "$fail_on_timeout" = "1" ]; then
        echo "host lock: gave up waiting for $label after $(( $(date +%s) - started_at ))s." \
             "Refusing to measure beside a build instead of reporting an unmeasured number." >&2
        return 1
    fi

    echo "host lock: gave up waiting for $label after $(( $(date +%s) - started_at ))s" \
         "and started anyway. TREAT ANY TIMING RESULT BELOW AS UNMEASURED."
    return 0
}
