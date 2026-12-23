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
# Every command in the slice has weight 100, except one that says so with
# CRANPOSE_WORKER_FIRST=1. It is for the holder of a lock behind which other
# commands wait: they get no further before it ends.
readonly WORKER_FIRST_WEIGHT=1000
# Every job of CI that works under the shared lock holds this file shared.
readonly HOST_CI_WORK_FILE="$HOST_CAPACITY_LOCK_FILE.ci"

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
    worker_slice_available || return 0
    exec 4>"$HOST_CI_WORK_FILE" && host_capacity_flock -s 4
    share_cpu_with_ci
}

ci_work_ends() {
    worker_slice_available || return 0
    exec 4>&-
    share_cpu_with_ci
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
    WORKER_PREFIX=(
        env "XDG_RUNTIME_DIR=$WORKER_RUNTIME_DIR"
        systemd-run --user --scope --quiet --collect --expand-environment=no "--slice=$WORKER_SLICE"
    )
    [ -z "${CRANPOSE_WORKER_FIRST:-}" ] || WORKER_PREFIX+=("--property=CPUWeight=$WORKER_FIRST_WEIGHT")
    WORKER_PREFIX+=(--)
}
