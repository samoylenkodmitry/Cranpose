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
# The slice of a command behind which other workers wait, the holder of
# fatlto.lock: with_host_lock.sh starts it there when CRANPOSE_WORKER_FIRST=1
# is set on a call inside the shared lock. It has the weight of a runner. In
# the slice of the others one thread, which is what a fat LTO link is, got 0.23
# to 0.34 of a core. Beside CI the holder takes two thirds of the workers'
# share and the others the rest, so the sum stays.
readonly HOLDER_SLICE="${WORKER_SLICE%.slice}first.slice"
# At most this many shared commands outside CI work at once; the others wait in
# the order in which they came (worker_slot.py). On 2026-12-24 seven checkouts
# built beside the jobs of CI on samarch-1, and its 12 CPUs had a load of 91.
# The workers on macm3 have a queue of their own, so macOS has no limit here.
WORKER_SLOTS="${CRANPOSE_WORKER_SLOTS:-}"
if [ -z "$WORKER_SLOTS" ] && [ "$(uname 2>/dev/null)" = "Linux" ]; then
    WORKER_SLOTS=3
fi
readonly WORKER_SLOTS
# Every job of CI that works under the shared lock holds this file shared.
readonly HOST_CI_WORK_FILE="$HOST_CAPACITY_LOCK_FILE.ci"
# The watch of worker_first.sh holds this file shared while its holder works. The
# holder's slice does not tell: a daemon that a build started can live on there.
readonly HOST_HOLDER_WORK_FILE="$HOST_CAPACITY_LOCK_FILE.holder"

# A runner that is a system service has no XDG_RUNTIME_DIR.
readonly WORKER_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$UID}"

worker_slice_available() {
    command -v systemd-run >/dev/null 2>&1 && [ -S "$WORKER_RUNTIME_DIR/systemd/private" ]
}

# Sets the limits of both slices by whether a job of CI and a holder work now, and
# prints the one of the workers as their cpu.max names it. One caller at a time:
# the last one to begin or end its work reads the state last. A job that was
# killed leaves the limits behind; the next caller lifts them.
share_cpu_with_ci() {
    worker_slice_available || return 0
    (
        export XDG_RUNTIME_DIR="$WORKER_RUNTIME_DIR"
        exec 8>"$HOST_CI_WORK_FILE.share" || exit
        host_capacity_flock -x 8 || exit
        exec 5>"$HOST_CI_WORK_FILE" || exit
        exec 6>"$HOST_HOLDER_WORK_FILE" || exit
        workers="" holder=""
        if ! host_capacity_flock -n -x 5; then
            workers=$(( $(nproc) * WORKER_CPU_PERCENT_BESIDE_CI ))
            holder=$(( workers * 2 / 3 ))
            host_capacity_flock -n -x 6 || workers=$(( workers - holder ))
        fi
        systemctl --user set-property --runtime \
            "$WORKER_SLICE" "CPUWeight=$WORKER_SLICE_WEIGHT" "CPUQuota=${workers:+$workers%}" &&
            systemctl --user set-property --runtime "$HOLDER_SLICE" "CPUQuota=${holder:+$holder%}" &&
            if [ -n "$workers" ]; then echo "$(( workers * 1000 ))"; else echo max; fi
    ) || echo "host lock: could not set the CPU share of $WORKER_SLICE" >&2
}

ci_work_begins() {
    exec 4>"$HOST_CI_WORK_FILE" && host_capacity_flock -s 4
    share_cpu_with_ci >/dev/null
}

ci_work_ends() {
    exec 4>&-
    share_cpu_with_ci >/dev/null
}

# Whether a job of CI works under the shared lock now.
ci_works() (
    exec 5>"$HOST_CI_WORK_FILE" || exit
    ! host_capacity_flock -n -x 5
)

# Whether a measurement has to leave the host. One that waits holds back every
# later build. Outside CI it would stop the jobs of CI behind the one that works
# now. Ask again once the turnstile is closed: a job may have begun before.
measurement_leaves_host() {
    [ "${GITHUB_ACTIONS:-}" != "true" ] && ci_works || return 1
    echo "host lock: a job of CI works here, so no measurement outside CI starts; run it on a quiet host" >&2
}

# Waits for a slot and holds it on fd 3. Call it before any wait for the host
# lock: a worker in the line must not keep a measurement from the host. A command
# inside a lock works in the slot of the command around it. One that first waits
# for fatlto.lock works alone behind it, so it takes no slot from the others.
worker_takes_slot() {
    if [ "${GITHUB_ACTIONS:-}" = "true" ] || [ -z "$WORKER_SLOTS" ] \
        || [ -n "${CRANPOSE_HOST_LOCK_HELD:-}${CRANPOSE_WORKER_FIRST:-}" ]; then
        return 0
    fi
    local ticket="$HOST_CAPACITY_LOCK_FILE.worker-$$"
    exec 3>"$ticket" || return
    python3 "$1/worker_slot.py" 3 "$ticket" "$HOST_CAPACITY_LOCK_FILE.workers" "$WORKER_SLOTS"
}

worker_leaves_slot() {
    exec 3>&-
}

# Sets WORKER_PREFIX to the words that start a command with a worker's share.
# shellcheck disable=SC2034 # with_host_lock.sh reads it
worker_begins() {
    WORKER_PREFIX=(nice -n 19)
    if command -v taskpolicy >/dev/null 2>&1; then
        WORKER_PREFIX=(taskpolicy -c utility)
    fi
    worker_slice_available || return 0
    share_cpu_with_ci >/dev/null
    scope_in "$WORKER_SLICE"
}

# The same for the holder of a lock behind which other workers wait, which
# waits for nothing more.
# shellcheck disable=SC2034 # with_host_lock.sh reads it
holder_begins() {
    WORKER_PREFIX=(env -u CRANPOSE_WORKER_FIRST)
    worker_slice_available || return 0
    # systemd names a scope after its process, which has the scope of a worker.
    scope_in "$HOLDER_SLICE" "--unit=${HOLDER_SLICE%.slice}-$$"
    WORKER_PREFIX+=(env -u CRANPOSE_WORKER_FIRST bash "$1/worker_first.sh")
}

# scope_in SLICE [OPTION...]
scope_in() {
    local slice=$1
    shift
    WORKER_PREFIX=(
        env "XDG_RUNTIME_DIR=$WORKER_RUNTIME_DIR"
        systemd-run --user --scope --quiet --collect --expand-environment=no "--slice=$slice" "$@" --
    )
}
