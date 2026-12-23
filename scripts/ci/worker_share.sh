# shellcheck shell=bash
# How much of the CPU the work outside CI gets while it holds the host lock
# shared. A job of CI beside it has a work budget; a worker's build has none.
# Source this file after scripts/dev_build_common.sh.
#
# A nice value orders threads inside one CPU group. On Linux every SSH session
# is a group, and its weight equals that of the group of all runners the user
# owns, so a build at nice 19 took as much CPU as they did together. Work
# outside CI therefore runs in one slice of the user's systemd, with a low
# weight against the runners beside it. The runners that are system services
# sit in a branch of the tree that this weight does not reach. For them the
# slice also has a limit, while a job of CI works.
#
# macOS has no such groups, and a nice value does nothing there: at a load of
# 131 on 12 CPUs, six processes at nice 19 got 19.8 CPU seconds and six at nice
# 0 got 19.9. Under `taskpolicy -c utility` they got 0.7 against 20.3.

# A dash would make it a child of another slice, whose weight would then count.
readonly WORKER_SLICE="${CRANPOSE_WORKER_SLICE:-cranposeworkers.slice}"
readonly WORKER_SLICE_WEIGHT=10
readonly WORKER_CPU_PERCENT_BESIDE_CI=25
# Every job of CI that works under the shared lock holds this file shared.
readonly HOST_CI_WORK_FILE="$HOST_CAPACITY_LOCK_FILE.ci"

# How many commands of workers run at once: one for each CPU of their share
# beside CI, one for each CPU of the host without it. The others wait in the
# order of their arrival. On samarch-1 eighteen commands shared three CPUs, and
# the build that four of them waited for got a third of one.
HOST_CPUS=$(getconf _NPROCESSORS_ONLN)
readonly WORKER_COMMANDS_ALONE="${CRANPOSE_WORKER_COMMANDS_ALONE:-$HOST_CPUS}"
readonly WORKER_COMMANDS_BESIDE_CI="${CRANPOSE_WORKER_COMMANDS_BESIDE_CI:-$(((HOST_CPUS * WORKER_CPU_PERCENT_BESIDE_CI + 99) / 100))}"
readonly WORKER_QUEUE="$HOST_CAPACITY_LOCK_FILE.workers"

# A runner that is a system service has no XDG_RUNTIME_DIR.
readonly WORKER_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$UID}"

worker_slice_available() {
    command -v systemd-run >/dev/null 2>&1 && [ -S "$WORKER_RUNTIME_DIR/systemd/private" ]
}

# Sets the limit of the slice by whether a job of CI works now. A job that was
# killed leaves the limit behind; the next caller lifts it.
share_cpu_with_ci() {
    worker_slice_available || return 0
    (
        exec 5>"$HOST_CI_WORK_FILE" || exit
        limit=""
        if ! host_capacity_flock -n -x 5; then
            limit="$(( $(nproc) * WORKER_CPU_PERCENT_BESIDE_CI ))%"
        fi
        XDG_RUNTIME_DIR="$WORKER_RUNTIME_DIR" systemctl --user set-property --runtime \
            "$WORKER_SLICE" "CPUWeight=$WORKER_SLICE_WEIGHT" "CPUQuota=$limit"
    ) || echo "host lock: could not set the CPU share of $WORKER_SLICE" >&2
}

ci_work_begins() {
    exec 4>"$HOST_CI_WORK_FILE" && host_capacity_flock -s 4
    share_cpu_with_ci
}

ci_work_ends() {
    exec 4>&-
    share_cpu_with_ci
}

# Keeps a place among the commands of workers on fd 3 and returns at its turn.
# Call this before any lock of the host: a command that waits here must not keep
# a measurement waiting. A command that has waited as long as for the host's lock
# starts anyway, because the one ahead of it can wait for a lock that it holds.
#
# CRANPOSE_WORKER_TURN=none passes the queue. It is for a command that a lock of
# its own lets run alone: it mostly waits for that lock, and every command behind
# the lock waits for the one that holds it.
worker_waits_for_turn() {
    [ "${CRANPOSE_WORKER_TURN:-}" != "none" ] || return 0
    mkdir -p "$WORKER_QUEUE" && exec 3>"$WORKER_QUEUE/new.$$" &&
        python3 "${BASH_SOURCE[0]%/*}/worker_turn.py" 3 "$WORKER_QUEUE/new.$$" "$HOST_CI_WORK_FILE" \
            "$WORKER_COMMANDS_BESIDE_CI" "$WORKER_COMMANDS_ALONE" "${CRANPOSE_WORKER_QUIET_SECS:-30}" \
            "${CRANPOSE_HOST_LOCK_MAX_WAIT_SECS:-2700}" ||
        echo "host lock: the queue of the workers' commands failed; this one starts now" >&2
}

# Sets WORKER_PREFIX to the words that start a command with a worker's share.
# shellcheck disable=SC2034 # with_host_lock.sh reads it
worker_begins() {
    WORKER_PREFIX=(nice -n 19)
    if command -v taskpolicy >/dev/null 2>&1; then
        WORKER_PREFIX=(taskpolicy -c utility)
    fi
    worker_slice_available || return 0
    share_cpu_with_ci
    local weight=100
    [ "${CRANPOSE_WORKER_TURN:-}" != "none" ] || weight=1000
    WORKER_PREFIX=(
        env "XDG_RUNTIME_DIR=$WORKER_RUNTIME_DIR"
        systemd-run --user --scope --quiet --collect --expand-environment=no "--slice=$WORKER_SLICE"
        "--property=CPUWeight=$weight" --
    )
}
