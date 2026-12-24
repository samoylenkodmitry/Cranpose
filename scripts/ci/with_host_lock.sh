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
# shellcheck disable=SC1091
. "$SCRIPT_DIR/worker_share.sh"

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
  if [[ -n "${CRANPOSE_WORKER_FIRST:-}" && "$CRANPOSE_HOST_LOCK_HELD" == "shared" && "${GITHUB_ACTIONS:-}" != "true" ]]; then
    holder_begins "$SCRIPT_DIR"
    set -- "${WORKER_PREFIX[@]}" "$@"
  fi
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

# A measurement that waits holds back every later build of the host. Outside
# CI it would stop the jobs of CI behind the one that works now.
leave_the_host_to_ci() {
  if [[ "${GITHUB_ACTIONS:-}" != "true" ]] && ci_works; then
    echo "with_host_lock: a job of CI works here, so no measurement outside CI starts; run it on a quiet host" >&2
    exit 75
  fi
}

flock_mode="-s"
fail_on_timeout=0
if [[ "$mode" == "exclusive" ]]; then
  leave_the_host_to_ci
  flock_mode="-x"
  fail_on_timeout=1
  host_capacity_turnstile_hold
  # A job of CI may have worked again before it opened the turnstile.
  leave_the_host_to_ci
else
  worker_takes_slot "$SCRIPT_DIR"
  host_capacity_shared_admission
fi

exec 9>"$HOST_CAPACITY_LOCK_FILE"

if ! host_capacity_flock_wait 9 "$flock_mode" "$max_wait_seconds" \
    "the $mode lock on $HOST_CAPACITY_LOCK_FILE" "$fail_on_timeout"; then
  exit 1
fi

if [[ "$mode" == "exclusive" ]]; then
  host_capacity_turnstile_release
else
  host_capacity_shared_admitted
  # Shared holders run side by side. A worker's build at full parallelism took
  # the CPU from the CI job beside it and ran the job out of its work budget.
  # A measurement runs alone and keeps its priority.
  if [[ "${GITHUB_ACTIONS:-}" == "true" ]]; then
    ci_work_begins
    trap ci_work_ends EXIT
  else
    worker_begins
    set -- "${WORKER_PREFIX[@]}" "$@"
  fi
fi

# Close lock descriptors with bare `exec` inside a forked subshell (not as a
# redirection on the shell function `run_with_sccache_recovery`, which makes
# Bash 3.2 duplicate fd 9 onto fd 10 without FD_CLOEXEC). Give the subshell
# its own process group so TERM/INT cancels the whole foreground tree, and
# keep fd 9 open until that tree exits.
# When CRANPOSE_HOST_WORK_BUDGET_SECS is set, time the command AFTER acquiring
# the host lock so waiting for the lock never consumes the job's work cap.
child_pid=""
cancel_signal=""
cancel_code=0
draining=0

signal_child() {
  kill "-$1" -- "-$child_pid" 2>/dev/null || true
  kill "-$1" "$child_pid" 2>/dev/null || true
}

drain_and_exit() {
  draining=1
  set +m
  signal_child "$cancel_signal"
  # Allow work_timeout.py its grace + 5s kill wait (+1s integer SECONDS slack) to kill its session and log survivors.
  grace_secs="${CRANPOSE_HOST_STOP_GRACE_SECS:-5}"
  if [[ -n "${CRANPOSE_HOST_WORK_BUDGET_SECS:-}" ]]; then grace_secs=$((grace_secs + 6)); fi
  grace_end=$((SECONDS + grace_secs))
  kill_end=$((grace_end + 5))
  killed_group=0
  while kill -0 -- "-$child_pid" 2>/dev/null || kill -0 "$child_pid" 2>/dev/null; do
    if (( !killed_group && SECONDS >= grace_end )); then
      signal_child KILL
      killed_group=1
    elif (( killed_group && SECONDS >= kill_end )); then
      echo "with_host_lock: process group $child_pid survived SIGKILL after cancel drain; releasing lock" >&2
      break
    fi
    sleep 0.05 2>/dev/null || python3 -c 'import time; time.sleep(0.05)' 2>/dev/null || read -r -t 1 </dev/null || true
  done
  exit "$cancel_code"
}

forward_cancel() {
  cancel_signal="$1"
  cancel_code="$2"
  [[ -n "$child_pid" ]] || return 0
  if (( draining )); then signal_child "$cancel_signal"; else drain_and_exit; fi
}

trap 'forward_cancel TERM 143' TERM
trap 'forward_cancel INT 130' INT

set -m
(
  exec 3>&- 4>&- 7>&- 8>&- 9>&-
  # Catch TERM/INT so the recovery shell waits for its foreground command to
  # finish cleaning up before exiting and never starts an unwrapped rerun.
  # execve(2) resets caught signals to SIG_DFL for the child command itself.
  trap 'exit 143' TERM
  trap 'exit 130' INT
  export CRANPOSE_HOST_LOCK_HELD="$mode"
  export CRANPOSE_HOST_LOCK_HELD_FILE="$HOST_CAPACITY_LOCK_FILE"
  if [[ -n "${CRANPOSE_HOST_WORK_BUDGET_SECS:-}" ]]; then
    work_budget_file="${CRANPOSE_HOST_WORK_BUDGET_FILE:-${RUNNER_TEMP:+${RUNNER_TEMP%/}/cranpose-host-work-secs}}"
    run_with_sccache_recovery \
      python3 "$SCRIPT_DIR/work_timeout.py" \
      "$CRANPOSE_HOST_WORK_BUDGET_SECS" "$work_budget_file" \
      -- "$@"
  else
    run_with_sccache_recovery "$@"
  fi
) &
child_pid=$!
set +m

if [[ -n "$cancel_signal" ]]; then forward_cancel "$cancel_signal" "$cancel_code"; fi
child_status=0
wait "$child_pid" 2>/dev/null || child_status=$?
exit "$child_status"
