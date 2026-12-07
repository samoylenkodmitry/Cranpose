#!/usr/bin/env bash
set -euo pipefail

# Reader/writer lock over "this machine's CPU", so that the jobs which MEASURE
# time never run beside the jobs which merely CONSUME it.
#
#   --shared     a build. Any number may hold this at once.
#   --exclusive  a measurement. One at a time, and no build while it runs.
#
# The wrapper is reentrant: a command that already runs under a lock which
# covers the requested mode (shared under shared or exclusive, exclusive
# under exclusive) runs directly. A nested take would otherwise queue behind
# the turnstile an exclusive waiter holds while it waits for the outer
# holder, and the two would wait for each other until the job timeout, which
# is how `just budgets` (shared) calling `size-budget` (shared) parked the
# architecture-budgets job for 45 minutes beside a queued robot suite.
#
# One Linux machine serves every `[self-hosted, Linux, cranpose-heavy]` job.
# Two runners are registered on it, so two heavy jobs land there at once, and
# a heavy job here means twelve rustc processes. The robot suite's per-frame
# assertions cannot survive that: `robot_text_handle_cycle_stability` failed
# on main at `drag work_avg_ms 0.73 -> 1.66`, then passed on the same host on
# that commit AND on the commit before it once the box was quiet. Measured
# during one such failure, the one-minute load average was 61 on twelve cores.
#
# Holding only the robot suites apart from each other is not enough, and
# letting the rest of the fleet schedule independently buys throughput at the
# cost of the answer: the neighbour it lets through is exactly what makes the
# measurement wrong, and a fast wrong answer is not throughput.
#
# Shared/exclusive rather than one exclusive lock for everything, because
# builds do not interfere with each other's correctness -- only with a
# measurement's. Builds still overlap builds; only a measurement empties the
# machine.
#
# flock is the right primitive because the kernel -- not this script -- owns
# releasing it: the lock lives on an open file descriptor, and closing that
# descriptor (script exits, errors out, or is killed by a cancelled job)
# releases it immediately. There is no PID file to go stale and no cleanup
# step that a crash can skip.
#
# Plain flock is not enough by itself, though: it only ever checks locks
# *currently held*, never ones merely queued, so a continuous stream of new
# --shared requests is granted ahead of an already-waiting --exclusive one
# forever. scripts/dev_build_common.sh's host_capacity_turnstile_* functions
# close that gap; see the comment there for the experiment that proved it and
# the fix's shape. This wrapper and run_robot_test.sh's own two-phase
# acquisition both call the same functions rather than each hand-rolling this
# logic -- a second copy is exactly the kind of drift that let the two
# diverge in the first place (this file did not take the lock at all for the
# exclusive side; run_robot_test.sh had already grown its own copy).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$SCRIPT_DIR/../dev_build_common.sh"

needs_sccache_recovery() {
  local wrapper="${RUSTC_WRAPPER:-}"
  [[ -n "$wrapper" && "${CRANPOSE_SCCACHE_RECOVERY_ACTIVE:-0}" != "1" ]] \
    && is_sccache_wrapper "$wrapper"
}

run_locked_command() {
  local held_mode="$1"
  local held_file="$2"
  shift 2
  export CRANPOSE_HOST_LOCK_HELD="$held_mode"
  export CRANPOSE_HOST_LOCK_HELD_FILE="$held_file"
  if [[ -n "${CRANPOSE_HOST_WORK_BUDGET_SECS:-}" ]]; then
    local work_budget_file="${CRANPOSE_HOST_WORK_BUDGET_FILE:-${RUNNER_TEMP:+${RUNNER_TEMP%/}/cranpose-host-work-secs}}"
    if needs_sccache_recovery; then
      run_with_sccache_recovery \
        python3 "$SCRIPT_DIR/work_timeout.py" \
        "$CRANPOSE_HOST_WORK_BUDGET_SECS" "$work_budget_file" \
        -- "$@"
    else
      exec python3 "$SCRIPT_DIR/work_timeout.py" \
        "$CRANPOSE_HOST_WORK_BUDGET_SECS" "$work_budget_file" \
        -- "$@"
    fi
  elif needs_sccache_recovery; then
    run_with_sccache_recovery "$@"
  else
    exec "$@"
  fi
}

if [[ "${1:-}" == "--run-locked" ]]; then
  shift
  if [[ "$#" -lt 6 || "$5" != "--" ]]; then
    echo "with_host_lock: invalid internal --run-locked invocation" >&2
    exit 64
  fi
  locked_mode="$1"
  locked_file="$2"
  unlock_turnstile="$3"
  started_at="$4"
  shift 5
  if [[ "$unlock_turnstile" == "1" ]]; then
    command flock -u 7
    exec 7>&-
  fi
  if [[ "$started_at" != "none" ]]; then
    printf '1\n' >&6
    exec 6>&-
    locked_label="the $locked_mode lock on $locked_file"
    if [[ -z "$started_at" ]]; then
      echo "host lock: took $locked_label immediately"
    else
      echo "host lock: took $locked_label after $(( $(date +%s) - started_at ))s"
    fi
  fi
  rc=0
  run_locked_command "$locked_mode" "$locked_file" "$@" || rc=$?
  exit "$rc"
fi

# Long enough for a neighbour's Android or wasm build to finish, short enough
# to stay inside the robot job's 90-minute cap.
readonly max_wait_seconds="${CRANPOSE_HOST_LOCK_MAX_WAIT_SECS:-2700}"

mode=""
case "${1:-}" in
  --shared) mode="shared"; shift ;;
  --exclusive) mode="exclusive"; shift ;;
  *)
    echo "usage: $0 --shared|--exclusive <command> [args...]" >&2
    exit 64
    ;;
esac

if [[ "$#" -eq 0 ]]; then
  echo "usage: $0 --shared|--exclusive <command> [args...]" >&2
  exit 64
fi

if ! host_capacity_lock_available; then
  echo "with_host_lock: cannot lock this host; refusing to run the $mode command" >&2
  exit 1
fi
same_lock_file=0
if [[ -z "${CRANPOSE_HOST_LOCK_HELD_FILE:-}" || "${CRANPOSE_HOST_LOCK_HELD_FILE:-}" == "$HOST_CAPACITY_LOCK_FILE" ]]; then
  same_lock_file=1
fi
if [[ "$same_lock_file" -eq 1 && ( "${CRANPOSE_HOST_LOCK_HELD:-}" == "exclusive" || ( "${CRANPOSE_HOST_LOCK_HELD:-}" == "shared" && "$mode" == "shared" ) ) ]]; then
  echo "with_host_lock: already inside the $CRANPOSE_HOST_LOCK_HELD lock; running the nested $mode command under it"
  exec "$@"
fi

# Before the lock fd below exists, not after: this wrapper's whole job is to
# run a build (`--shared`) or a measurement (`--exclusive`) underneath it,
# and that command is frequently `cargo`. sccache's server is a long-lived
# daemon that cargo spawns lazily on the first wrapped rustc call, and a
# daemon spawned while a lock fd is open inherits a copy of it that it then
# holds for as long as it lives -- which is indefinite. Since flock's shared
# and exclusive modes are enforced across every open file description on the
# file, not just the one this script itself still holds, that inherited copy
# alone is enough to block every later exclusive acquire, even long after
# this script has exited. See run_robot_test.sh for the reproduction; the
# mechanism here is identical, just reached through the android/web/budgets
# `--shared` builds instead of the robot suite's own build step.
enable_local_sccache

flock_mode="-s"
fail_on_timeout=0
if [[ "$mode" == "exclusive" ]]; then
  flock_mode="-x"
  fail_on_timeout=1
fi
label="the $mode lock on $HOST_CAPACITY_LOCK_FILE"

# Hold the lock inside an external parent (`flock -o` or `host_flock.py` with
# O_CLOEXEC/FD_CLOEXEC and close_fds=True) instead of a bash fd closed on a
# shell function call: bash 3.2 saves a redirected fd onto fd 10 without
# FD_CLOEXEC, so background daemons such as `git fsmonitor--daemon` kept the
# host lock alive long after the step exited.
if command -v flock >/dev/null 2>&1; then
  if [[ "$mode" == "exclusive" ]]; then
    host_capacity_turnstile_hold
  else
    host_capacity_turnstile_pass
  fi

  flock_once_started=""
  flock_once_rc=0
  run_with_flock_once() {
    local wait_flag="$1"
    local wait_arg="$2"
    local started_at="$3"
    shift 3
    local unlock_turnstile=0
    [[ "$mode" == "exclusive" ]] && unlock_turnstile=1
    local -a flock_args=(-o "$wait_flag")
    if [[ -n "$wait_arg" ]]; then
      flock_args+=("$wait_arg")
    fi
    flock_args+=("$flock_mode" "$HOST_CAPACITY_LOCK_FILE")
    local started="" rc=0
    {
      started="$(
        command flock "${flock_args[@]}" \
          bash "$SCRIPT_DIR/with_host_lock.sh" --run-locked \
          "$mode" "$HOST_CAPACITY_LOCK_FILE" "$unlock_turnstile" "$started_at" -- "$@" \
          6>&1 1>&8 2>&9 8>&- 9>&-
      )" || rc=$?
    } 8>&1 9>&2
    flock_once_started="$started"
    flock_once_rc="$rc"
  }

  release_turnstile_if_exclusive() {
    if [[ "$mode" == "exclusive" ]]; then
      host_capacity_turnstile_release
    fi
  }

  run_with_flock_once -n "" "" "$@"
  if [[ "$flock_once_started" == "1" ]]; then
    release_turnstile_if_exclusive
    exit "$flock_once_rc"
  fi
  if [[ "$flock_once_rc" -ne 1 ]]; then
    release_turnstile_if_exclusive
    echo "host lock: backend failed for $label (status $flock_once_rc)" >&2
    exit "$flock_once_rc"
  fi

  echo "host lock: busy -- waiting for $label..."
  wait_started_at="$(date +%s)"
  run_with_flock_once -w "$max_wait_seconds" "$wait_started_at" "$@"
  release_turnstile_if_exclusive
  if [[ "$flock_once_started" == "1" ]]; then
    exit "$flock_once_rc"
  fi
  if [[ "$flock_once_rc" -ne 1 ]]; then
    echo "host lock: backend failed for $label (status $flock_once_rc)" >&2
    exit "$flock_once_rc"
  fi
  if [[ "$fail_on_timeout" -eq 1 ]]; then
    echo "host lock: gave up waiting for $label after ${max_wait_seconds}s." \
      "Refusing to measure beside a build instead of reporting an unmeasured number." >&2
    exit 1
  fi
  echo "host lock: gave up waiting for $label after ${max_wait_seconds}s" \
    "and started anyway. TREAT ANY TIMING RESULT BELOW AS UNMEASURED."
  rc=0
  run_locked_command "$mode" "$HOST_CAPACITY_LOCK_FILE" "$@" || rc=$?
  exit "$rc"
fi

py_args=(
  "$flock_mode"
  -w "$max_wait_seconds"
  --turnstile "$HOST_CAPACITY_TURNSTILE_FILE"
  --label "$label"
)
if [[ "$fail_on_timeout" -eq 1 ]]; then
  py_args+=(--fail-on-timeout)
fi
if needs_sccache_recovery; then
  set -- bash "$SCRIPT_DIR/with_host_lock.sh" --run-locked \
    "$mode" "$HOST_CAPACITY_LOCK_FILE" 0 none -- "$@"
elif [[ -n "${CRANPOSE_HOST_WORK_BUDGET_SECS:-}" ]]; then
  work_budget_file="${CRANPOSE_HOST_WORK_BUDGET_FILE:-${RUNNER_TEMP:+${RUNNER_TEMP%/}/cranpose-host-work-secs}}"
  set -- python3 "$SCRIPT_DIR/work_timeout.py" \
    "$CRANPOSE_HOST_WORK_BUDGET_SECS" "$work_budget_file" -- "$@"
fi
export CRANPOSE_HOST_LOCK_HELD="$mode"
export CRANPOSE_HOST_LOCK_HELD_FILE="$HOST_CAPACITY_LOCK_FILE"
exec python3 "$SCRIPT_DIR/host_flock.py" "${py_args[@]}" "$HOST_CAPACITY_LOCK_FILE" -- "$@"
