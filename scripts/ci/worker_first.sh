#!/usr/bin/env bash
# worker_first.sh COMMAND...   runs COMMAND, which holds a lock behind which other
#                              workers wait, with the CPU limits for it.
#                              with_host_lock.sh starts it in the holder's slice
#                              (worker_share.sh).
# worker_first.sh --watch PID  sets these limits and keeps them until PID ends,
#                              then sets those without a holder. It runs as a
#                              service of the user's systemd, which no kill of
#                              the holder reaches.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/dev_build_common.sh
. "$HERE/../dev_build_common.sh"
# shellcheck source=scripts/ci/worker_share.sh
. "$HERE/worker_share.sh"

if [ "$1" = --watch ]; then
    exec 3>"$HOST_HOLDER_WORK_FILE"
    host_capacity_flock -s 3
    cpu_max="/sys/fs/cgroup/user.slice/user-$UID.slice/user@$UID.service/$WORKER_SLICE/cpu.max"
    limit=$(share_cpu_with_ci)
    while kill -0 "$2" 2>/dev/null; do
        sleep 1
        # An older checkout sets the workers' limit as if there were no holder. It
        # can do so just before this reads the file, so `limit` is what was set here.
        { read -r now _ <"$cpu_max"; } 2>/dev/null || continue
        [ "$now" = "$limit" ] || limit=$(share_cpu_with_ci)
    done
    exec 3>&-
    share_cpu_with_ci >/dev/null
    exit
fi
systemd-run --user --quiet --collect --property=Type=exec "--setenv=PATH=$PATH" \
    "--setenv=CRANPOSE_WORKER_SLICE=$WORKER_SLICE" "--setenv=CRANPOSE_HOST_LOCK_FILE=$HOST_CAPACITY_LOCK_FILE" \
    bash "$HERE/worker_first.sh" --watch $$ ||
    echo "host lock: the other workers keep their share beside this command" >&2
exec "$@"
