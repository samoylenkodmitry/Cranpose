#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$script_dir/../dev_build_common.sh"

# Keep path short so AF_UNIX fits under macOS's 104-byte sun_path cap.
scratch="$(mktemp -d /tmp/sccache-life.XXXXXX)"

cleanup() {
    if [ -f "$scratch/daemon.pid" ]; then
        kill -9 "$(cat "$scratch/daemon.pid")" 2>/dev/null || true
    fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT

cat > "$scratch/listen.py" <<'PY'
import os, socket, sys, time
sock_path, pid_file = sys.argv[1], sys.argv[2]
if os.path.exists(sock_path):
    os.unlink(sock_path)
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(8)
with open(pid_file, "w", encoding="utf-8") as fh:
    fh.write(str(os.getpid()))
while True:
    try:
        conn, _ = srv.accept()
        conn.close()
    except OSError:
        time.sleep(0.05)
PY

cat > "$scratch/sccache" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
case "${1:-}" in
    --version)
        printf 'sccache 0.17.0\n'
        ;;
    --start-server)
        printf '%s\n' "${RUNNER_TRACKING_ID-absent}" > "$SCCACHE_TEST_OUTPUT/start"
        python3 -c '
import subprocess, sys
subprocess.Popen(
    [sys.executable, sys.argv[1], sys.argv[2], sys.argv[3]],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True, close_fds=True,
)
' "$SCCACHE_TEST_OUTPUT/listen.py" "$SCCACHE_SERVER_UDS" "$SCCACHE_TEST_OUTPUT/daemon.pid"
        ;;
    --show-stats)
        printf '{"version":"0.17.0","cache_location":"Local disk: \\"test\\""}\n'
        ;;
    *)
        printf '%s\n' "${RUNNER_TRACKING_ID-absent}" > "$SCCACHE_TEST_OUTPUT/compile"
        ;;
esac
SH
chmod +x "$scratch/sccache"

export SCCACHE_TEST_OUTPUT="$scratch"
export SCCACHE_SERVER_UDS="$scratch/s.sock"
export RUSTC_WRAPPER="$scratch/sccache"
export RUNNER_TRACKING_ID=cranpose-test-job
unset CRANPOSE_SCCACHE_BIN

enable_local_sccache
"$RUSTC_WRAPPER" rustc
if [[ "$(cat "$scratch/start")" != absent ]]; then
    echo "FAIL: the shared daemon inherits a job's cleanup identity" >&2
    exit 1
fi
if [[ "$(cat "$scratch/compile")" != cranpose-test-job ]]; then
    echo "FAIL: compilation escaped its job's cleanup identity" >&2
    exit 1
fi
echo "sccache lifetime: shared daemon is independent; compilation stays tracked"
