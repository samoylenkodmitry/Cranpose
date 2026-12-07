#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$script_dir/../dev_build_common.sh"

scratch="$(mktemp -d /tmp/sccache-life.XXXXXX)"
cleanup() {
    [ -f "$scratch/daemon.pid" ] && kill -9 "$(cat "$scratch/daemon.pid")" 2>/dev/null || true
    [ -n "${SCCACHE_SERVER_UDS:-}" ] && rm -rf -- "$(dirname "$SCCACHE_SERVER_UDS")" 2>/dev/null || true
    rm -rf -- "$scratch"
}
trap cleanup EXIT

cat > "$scratch/listen.py" <<'PY'
import os, socket, sys, time
sock_path, pid_file = sys.argv[1], sys.argv[2]
if os.path.lexists(sock_path):
    os.unlink(sock_path)
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)
open(pid_file, "w", encoding="utf-8").write(str(os.getpid()))
while True:
    try:
        srv.accept()[0].close()
    except OSError:
        time.sleep(0.05)
PY

pinned_fake="$(python3 "$script_dir/sccache_probe.py" path "$scratch/home")"
mkdir -p "$(dirname "$pinned_fake")"
cat > "$pinned_fake" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
    --version) printf 'sccache 0.21.0\n' ;;
    --start-server)
        printf '%s\n' "${RUNNER_TRACKING_ID-absent}" > "$SCCACHE_TEST_OUTPUT/start"
        python3 -c 'import subprocess, sys; subprocess.Popen([sys.executable, *sys.argv[1:]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)' \
            "$SCCACHE_TEST_OUTPUT/listen.py" "$SCCACHE_SERVER_UDS" "$SCCACHE_TEST_OUTPUT/daemon.pid"
        ;;
    --show-stats) printf '{"version":"0.21.0","cache_location":"Local disk: \\"test\\""}\n' ;;
    *) printf '%s\n' "${RUNNER_TRACKING_ID-absent}" > "$SCCACHE_TEST_OUTPUT/compile" ;;
esac
SH
chmod 0555 "$pinned_fake"

export CRANPOSE_SCCACHE_HOME="$scratch/home"
export SCCACHE_TEST_OUTPUT="$scratch"
export RUSTC_WRAPPER="$pinned_fake"
export RUNNER_TRACKING_ID=cranpose-test-job

enable_local_sccache
"$RUSTC_WRAPPER" rustc
[[ "$(cat "$scratch/start")" == absent ]] || { echo "FAIL: daemon inherited RUNNER_TRACKING_ID" >&2; exit 1; }
[[ "$(cat "$scratch/compile")" == cranpose-test-job ]] || { echo "FAIL: compile lost RUNNER_TRACKING_ID" >&2; exit 1; }
echo "sccache lifetime: shared daemon is independent; compilation stays tracked"
