#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
start_script="$script_dir/start_sccache.sh"
common_script="$script_dir/../dev_build_common.sh"
wrapper_script="$script_dir/sccache_wrapper.sh"

# Short root under /tmp keeps AF_UNIX paths well under macOS's 104-byte limit.
scratch="$(mktemp -d /tmp/sccache-test.XXXXXX)"
pids_file="$scratch/pids"
real_socks_file="$scratch/real_socks"
: > "$pids_file"
: > "$real_socks_file"

cleanup() {
    if [ -f "$real_socks_file" ]; then
        while IFS=$'\t' read -r sbin spath; do
            [ -n "$sbin" ] && [ -n "$spath" ] || continue
            SCCACHE_SERVER_UDS="$spath" "$sbin" --stop-server >/dev/null 2>&1 || true
        done < "$real_socks_file"
    fi
    if [ -f "$pids_file" ]; then
        while IFS= read -r pid; do
            [ -n "$pid" ] || continue
            kill -9 "$pid" 2>/dev/null || true
        done < "$pids_file"
    fi
    rm -rf -- "$scratch"
}
trap cleanup EXIT

assert_eq() {
    local got="$1" want="$2" label="$3"
    if [ "$got" != "$want" ]; then
        printf 'FAIL (%s): got=%q want=%q\n' "$label" "$got" "$want" >&2
        exit 1
    fi
}

assert_contains() {
    local haystack="$1" needle="$2" label="$3"
    case "$haystack" in
        *"$needle"*) ;;
        *)
            printf 'FAIL (%s): expected %q in %q\n' "$label" "$needle" "$haystack" >&2
            exit 1
            ;;
    esac
}

assert_not_contains() {
    local haystack="$1" needle="$2" label="$3"
    case "$haystack" in
        *"$needle"*)
            printf 'FAIL (%s): unexpected %q in %q\n' "$label" "$needle" "$haystack" >&2
            exit 1
            ;;
    esac
}

now_ms() {
    python3 -c 'import time; print(int(time.monotonic() * 1000))'
}

# Tiny Unix-socket listener supporting normal accept+close or silent stall mode.
cat > "$scratch/sock_server.py" <<'PY'
import os, socket, sys, time

mode = sys.argv[1]
sock_path = sys.argv[2]
ready_file = sys.argv[3]
os.makedirs(os.path.dirname(sock_path), exist_ok=True)
if os.path.lexists(sock_path):
    os.unlink(sock_path)
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(32)
with open(ready_file, "w", encoding="utf-8") as fh:
    fh.write(str(os.getpid()))
held = []
while True:
    try:
        conn, _ = srv.accept()
        if mode == "stall":
            held.append(conn)
        else:
            conn.close()
    except OSError:
        time.sleep(0.05)
PY

start_unix_listener() {
    local mode="$1" sock_path="$2"
    local base ready
    base="$(basename "$sock_path")"
    ready="$scratch/ready_${base}_$$_$RANDOM"
    local pid
    pid="$(
        python3 -c '
import subprocess, sys
p = subprocess.Popen(
    [sys.executable, sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True, close_fds=True,
)
print(p.pid)
' "$scratch/sock_server.py" "$mode" "$sock_path" "$ready"
    )"
    printf '%s\n' "$pid" >> "$pids_file"
    local i
    for ((i = 0; i < 100; i++)); do
        [ -f "$ready" ] && return 0
        sleep 0.02
    done
    echo "FAIL: fake listener did not bind $sock_path" >&2
    exit 1
}

# Matches real sccache: `--show-stats --stats-format=json` exits 0 with
# synthetic zeroed JSON containing the client's own version even when NO daemon
# is running!
make_fake_sccache() {
    local path="$1"
    local version="$2"
    mkdir -p "$(dirname "$path")"
    {
        printf '#!/usr/bin/env bash\n'
        printf 'set -euo pipefail\n'
        printf 'version=%q\n' "$version"
        printf 'sock_server=%q\n' "$scratch/sock_server.py"
        printf 'pids_file=%q\n' "$pids_file"
        cat <<'SH'
mode="${FAKE_SCCACHE_MODE:-normal}"
case "${1:-}" in
    --version)
        if [ "$mode" = "empty_client_ver" ]; then
            printf '\n'
            exit 0
        fi
        printf 'sccache %s\n' "$version"
        ;;
    --start-server)
        if [ "$mode" = "no_start" ]; then
            exit 1
        fi
        sock="${SCCACHE_SERVER_UDS:-}"
        [ -n "$sock" ] || exit 1
        meta="${sock}.meta"
        if [ -f "$meta" ]; then
            exit 0
        fi
        mkdir -p "$(dirname "$sock")"
        printf '%s\t%s\n' "$version" "${SCCACHE_DIR:-default}" > "$meta"
        ready="${sock}.ready"
        pid="$(
            python3 -c '
import subprocess, sys
p = subprocess.Popen(
    [sys.executable, sys.argv[1], "accept", sys.argv[2], sys.argv[3]],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True, close_fds=True,
)
print(p.pid)
' "$sock_server" "$sock" "$ready"
        )"
        printf '%s\n' "$pid" >> "$pids_file"
        ;;
    --stop-server)
        echo "STOP_CALLED" >> "${FAKE_SCCACHE_LOG:-/dev/null}"
        exit 99
        ;;
    --show-stats)
        if [ "$mode" = "block_on_socket" ]; then
            python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(sys.argv[1])
s.recv(4096)
' "${SCCACHE_SERVER_UDS}"
            exit 0
        fi
        if [ "$mode" = "empty_server_ver" ]; then
            printf '{"version":"","cache_location":"Local disk: \\"empty\\""}\n'
            exit 0
        fi
        sock="${SCCACHE_SERVER_UDS:-}"
        if [ -n "$sock" ] && [ -f "${sock}.meta" ]; then
            IFS=$'\t' read -r srv_ver srv_dir < "${sock}.meta"
            printf '{"version":"%s","cache_location":"Local disk: \\"%s\\""}\n' "$srv_ver" "$srv_dir"
        else
            # Synthetic empty stats with exit 0 when no daemon listens (real sccache behavior).
            printf '{"stats":{"compile_requests":0},"version":"%s","cache_location":""}\n' "$version"
        fi
        ;;
    *)
        printf 'unexpected fake sccache invocation: %s\n' "$*" >&2
        exit 1
        ;;
esac
SH
    } > "$path"
    chmod +x "$path"
}

fake_home="$scratch/home"
cargo_bin="$fake_home/.cargo/bin"
brew_bin="$scratch/brew/bin"
py_bin="$scratch/pybin"
mkdir -p "$py_bin"
ln -s "$(command -v python3)" "$py_bin/python3"
base_path="/usr/bin:/bin"
test_path="$brew_bin:$cargo_bin:$py_bin:$base_path"

make_fake_sccache "$cargo_bin/sccache" "0.17.0"
make_fake_sccache "$brew_bin/sccache" "0.20.0"

# 1. Synthetic empty JSON stats with exit 0 and NO live daemon (including stale
#    socket file) MUST be rejected by both start_sccache.sh and enable_local_sccache.
env1="$scratch/env1"
sock1="$scratch/no_daemon.sock"
: > "$env1"
if env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    PATH="$test_path" SCCACHE_DIR="$scratch/cache1" SCCACHE_SERVER_UDS="$sock1" \
    GITHUB_ENV="$env1" CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_SCCACHE_MODE=no_start \
    bash "$start_script" >/dev/null 2>&1
then
    echo "FAIL: start_sccache.sh accepted synthetic stats with no daemon" >&2
    exit 1
fi
assert_eq "$(cat "$env1")" "" "synthetic stats leaves GITHUB_ENV empty"

# Leave a stale (closed) AF_UNIX file behind like after SIGKILL.
python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(sys.argv[1])
s.close()
' "$sock1"
# shellcheck disable=SC2016
got1="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache1" SCCACHE_SERVER_UDS="$sock1" \
        CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_SCCACHE_MODE=no_start \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s|%s" "${RUSTC_WRAPPER-unset}" "${CRANPOSE_SCCACHE_BIN-unset}" "${CARGO_INCREMENTAL-unset}"' \
        _ "$common_script"
)"
assert_eq "$got1" "unset|unset|unset" "local fails closed on stale socket + synthetic stats"

# 2. Pinned client + per-version Unix socket shared by local builds and CI, and
#    distinct sockets for 0.17.0 vs 0.20.0.
sock_dir="$scratch/socks"
log2="$scratch/log2"
# shellcheck disable=SC2016
got_local="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        CRANPOSE_SCCACHE_SOCKET_DIR="$sock_dir" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache2" FAKE_SCCACHE_LOG="$log2" \
        bash -c '. "$1"; enable_local_sccache; printf "%s|%s|%s|%s" "${RUSTC_WRAPPER:-}" "${CRANPOSE_SCCACHE_BIN:-}" "${SCCACHE_SERVER_UDS:-}" "${CARGO_INCREMENTAL:-}"' \
        _ "$common_script"
)"
assert_eq "$got_local" "$wrapper_script|$cargo_bin/sccache|$sock_dir/0.17.0.sock|0" \
    "local pins cargo 0.17.0 on versioned socket"

env2="$scratch/env2"
: > "$env2"
env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    CRANPOSE_SCCACHE_SOCKET_DIR="$sock_dir" \
    PATH="$test_path" SCCACHE_DIR="$scratch/cache2" GITHUB_ENV="$env2" \
    CRANPOSE_SCCACHE_WAIT_SECS=2 FAKE_SCCACHE_LOG="$log2" \
    bash "$start_script" >/dev/null
env2_text="$(cat "$env2")"
assert_contains "$env2_text" "SCCACHE_SERVER_UDS=$sock_dir/0.17.0.sock" "ci shares 0.17.0 socket"
assert_contains "$env2_text" "CRANPOSE_SCCACHE_BIN=$cargo_bin/sccache" "ci pins cargo 0.17.0"
assert_contains "$env2_text" "RUSTC_WRAPPER=$wrapper_script" "ci exports sccache_wrapper.sh"
assert_not_contains "$env2_text" "SCCACHE_IGNORE_SERVER_IO_ERROR" "ci omits unsafe IO error flag"
if [ -s "$log2" ]; then
    echo "FAIL: start_sccache.sh must never call --stop-server" >&2
    exit 1
fi

home_020="$scratch/home020"
make_fake_sccache "$home_020/.cargo/bin/sccache" "0.20.0"
env_020="$scratch/env020"
: > "$env_020"
env -i HOME="$home_020" CRANPOSE_SCCACHE_HOME="$home_020" \
    CRANPOSE_SCCACHE_SOCKET_DIR="$sock_dir" \
    PATH="$home_020/.cargo/bin:$py_bin:$base_path" SCCACHE_DIR="$scratch/cache2" \
    GITHUB_ENV="$env_020" CRANPOSE_SCCACHE_WAIT_SECS=2 \
    bash "$start_script" >/dev/null
assert_contains "$(cat "$env_020")" "SCCACHE_SERVER_UDS=$sock_dir/0.20.0.sock" \
    "0.20.0 gets its own distinct socket"

# 3. Fail closed on version mismatch, empty server version, empty client version;
#    preserve unrelated custom RUSTC_WRAPPER.
mismatch_sock="$scratch/mismatch.sock"
printf '0.19.0\t/foreign/cache\n' > "${mismatch_sock}.meta"
start_unix_listener accept "$mismatch_sock"
env3="$scratch/env3"
log3="$scratch/log3"
: > "$env3"
if env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    PATH="$test_path" SCCACHE_DIR="$scratch/cache3" SCCACHE_SERVER_UDS="$mismatch_sock" \
    GITHUB_ENV="$env3" CRANPOSE_SCCACHE_WAIT_SECS=2 FAKE_SCCACHE_LOG="$log3" \
    bash "$start_script" >/dev/null 2>&1
then
    echo "FAIL: start_sccache.sh accepted mismatched 0.19.0 daemon" >&2
    exit 1
fi
assert_eq "$(cat "$env3")" "" "mismatch leaves GITHUB_ENV empty"
if [ -s "$log3" ]; then
    echo "FAIL: mismatch must not call --stop-server" >&2
    exit 1
fi

# shellcheck disable=SC2016
got_mis_local="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" CI=1 \
        RUSTC_WRAPPER="$wrapper_script" CRANPOSE_SCCACHE_BIN="$cargo_bin/sccache" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache3" SCCACHE_SERVER_UDS="$mismatch_sock" \
        CRANPOSE_SCCACHE_WAIT_SECS=2 \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s|%s" "${RUSTC_WRAPPER-unset}" "${CRANPOSE_SCCACHE_BIN-unset}" "${CARGO_INCREMENTAL-unset}"' \
        _ "$common_script"
)"
assert_eq "$got_mis_local" "unset|unset|unset" "local disables wrapper on mismatched daemon"

# shellcheck disable=SC2016
got_empty_srv="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache3" SCCACHE_SERVER_UDS="$mismatch_sock" \
        CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_SCCACHE_MODE=empty_server_ver \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s" "${RUSTC_WRAPPER-unset}" "${CARGO_INCREMENTAL-unset}"' \
        _ "$common_script"
)"
assert_eq "$got_empty_srv" "unset|unset" "local disables wrapper on empty server version"

# shellcheck disable=SC2016
got_empty_cli="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache3" SCCACHE_SERVER_UDS="$mismatch_sock" \
        CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_SCCACHE_MODE=empty_client_ver \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s" "${RUSTC_WRAPPER-unset}" "${CARGO_INCREMENTAL-unset}"' \
        _ "$common_script"
)"
assert_eq "$got_empty_cli" "unset|unset" "local disables wrapper on empty client version"

# shellcheck disable=SC2016
got_custom="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        RUSTC_WRAPPER="/custom/my-wrapper" PATH="$test_path" \
        bash -c '. "$1"; enable_local_sccache; printf "%s" "$RUSTC_WRAPPER"' \
        _ "$common_script"
)"
assert_eq "$got_custom" "/custom/my-wrapper" "custom non-sccache wrapper untouched"

# 4. Strict deadline when socket accepts connections and stalls stats reads.
stall_sock="$scratch/stall.sock"
start_unix_listener stall "$stall_sock"
env4="$scratch/env4"
: > "$env4"
t0="$(now_ms)"
if env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    PATH="$test_path" SCCACHE_DIR="$scratch/cache4" SCCACHE_SERVER_UDS="$stall_sock" \
    GITHUB_ENV="$env4" CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_SCCACHE_MODE=block_on_socket \
    bash "$start_script" >/dev/null 2>&1
then
    echo "FAIL: start_sccache.sh succeeded against stalling socket" >&2
    exit 1
fi
elapsed_ms=$(( $(now_ms) - t0 ))
assert_eq "$(cat "$env4")" "" "stalling stats leaves GITHUB_ENV empty"
if [ "$elapsed_ms" -gt 4000 ]; then
    printf 'FAIL: stalling stats exceeded deadline (%dms > 4000ms)\n' "$elapsed_ms" >&2
    exit 1
fi

# 5. Protocol mismatch (bincode variant 13) is NOT retried or masked.
mock_proto="$scratch/mock_proto_sccache"
mock_cc="$scratch/mock_cc"
proto_marker="$scratch/proto_retried"
cat > "$mock_proto" <<'SH'
#!/usr/bin/env bash
cat >&2 <<'ERR'
sccache: error: failed to execute compile
sccache: caused by: Failed to send data to or receive data from server
sccache: caused by: Failed to read response header
sccache: caused by: invalid value: integer `13`, expected variant index 0 <= i < 13
ERR
exit 2
SH
cat > "$mock_cc" <<'SH'
#!/usr/bin/env bash
echo "CALLED" > "$MOCK_MARKER"
exit 0
SH
chmod +x "$mock_proto" "$mock_cc"
proto_err="$scratch/proto.err"
set +e
CRANPOSE_SCCACHE_BIN="$mock_proto" MOCK_MARKER="$proto_marker" \
    "$wrapper_script" "$mock_cc" --out-dir "$scratch/unused" 2>"$proto_err"
proto_rc=$?
set -e
assert_eq "$proto_rc" "2" "protocol mismatch keeps exit 2"
assert_contains "$(cat "$proto_err")" "expected variant index" "protocol mismatch preserves error"
if [ -e "$proto_marker" ]; then
    echo "FAIL: protocol mismatch must not trigger fallback compile" >&2
    exit 1
fi

# 6. Normal compiler error is NOT retried.
mock_err="$scratch/mock_err_sccache"
err_marker="$scratch/err_retried"
cat > "$mock_err" <<'SH'
#!/usr/bin/env bash
echo "error[E0425]: cannot find value \`x\` in this scope" >&2
exit 1
SH
chmod +x "$mock_err"
set +e
err_out="$(CRANPOSE_SCCACHE_BIN="$mock_err" MOCK_MARKER="$err_marker" \
    "$wrapper_script" "$mock_cc" --out-dir "$scratch/unused" 2>&1)"
err_rc=$?
set -e
assert_eq "$err_rc" "1" "compiler error keeps exit 1"
assert_contains "$err_out" "E0425" "compiler error preserved"
if [ -e "$err_marker" ]; then
    echo "FAIL: normal compiler error must not trigger retry" >&2
    exit 1
fi

# 7. Connection-reset daemon loss with a live overlapping compiler:
#    - strips SCCACHE_IGNORE_SERVER_IO_ERROR=1
#    - waits for orphan targeting same (--out-dir, --crate-name)
#    - does NOT block on `-L dependency=<out>` reader or sibling `--crate-name other`
#    - compiles into a disjoint staging --out-dir
#    - rewrites .d and --json=artifacts paths and atomically installs clean archive
out7="$scratch/out7"
mkdir -p "$out7"
cat > "$scratch/hold_proc.py" <<'PY'
import os, sys, time
duration = float(sys.argv[1])
done_file = sys.argv[2]
corrupt_file = sys.argv[3]
time.sleep(duration)
if corrupt_file != "-":
    with open(corrupt_file, "wb") as fh:
        fh.write(b"CORRUPT_ORPHAN")
if done_file != "-":
    with open(done_file, "w", encoding="utf-8") as fh:
        fh.write(str(time.monotonic_ns()))
PY

# Launch long-lived unrelated reader and sibling crate (must NOT stall retry!).
reader_pid="$(
    python3 -c '
import subprocess, sys
p = subprocess.Popen(
    [sys.executable, sys.argv[1], "30", "-", "-", "-L", "dependency=" + sys.argv[2]],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True, close_fds=True,
)
print(p.pid)
' "$scratch/hold_proc.py" "$out7"
)"
sibling_pid="$(
    python3 -c '
import subprocess, sys
p = subprocess.Popen(
    [sys.executable, sys.argv[1], "30", "-", "-", "--out-dir", sys.argv[2], "--crate-name", "other_crate"],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True, close_fds=True,
)
print(p.pid)
' "$scratch/hold_proc.py" "$out7"
)"
printf '%s\n%s\n' "$reader_pid" "$sibling_pid" >> "$pids_file"

orphan_done="$scratch/orphan_done_ns"
retry_start="$scratch/retry_start_ns"
retry_outdir="$scratch/retry_outdir"
io_env_seen="$scratch/io_env_seen"
mock_reset="$scratch/mock_reset_sccache"
mock_stage_cc="$scratch/mock_stage_cc"
cat > "$mock_reset" <<SH
#!/usr/bin/env bash
set -euo pipefail
if [ "\${1:-}" = "--start-server" ]; then
    exit 0
fi
printf '%s' "\${SCCACHE_IGNORE_SERVER_IO_ERROR-unset}" > "$io_env_seen"
python3 -c '
import subprocess, sys
subprocess.Popen(
    [sys.executable, sys.argv[1], "0.35", sys.argv[2], sys.argv[3], "--out-dir", sys.argv[4], "--crate-name", "demo"],
    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    start_new_session=True, close_fds=True,
)
' "$scratch/hold_proc.py" "$orphan_done" "$out7/libdemo.rlib" "$out7"
cat >&2 <<'ERR'
sccache: error: failed to execute compile
caused by: Connection reset by peer (os error 104)
ERR
exit 2
SH
cat > "$mock_stage_cc" <<SH
#!/usr/bin/env bash
set -euo pipefail
python3 -c 'import time; print(time.monotonic_ns())' > "$retry_start"
dir=""
while [ "\$#" -gt 0 ]; do
    case "\$1" in
        --out-dir) dir="\$2"; shift 2 ;;
        --out-dir=*) dir="\${1#--out-dir=}"; shift ;;
        *) shift ;;
    esac
done
printf '%s' "\$dir" > "$retry_outdir"
printf '!<arch>\nCLEAN_ARCHIVE\n' > "\$dir/libdemo.rlib"
printf '%s/libdemo.rlib: src/lib.rs\n' "\$dir" > "\$dir/demo.d"
printf '{"\$message_type":"artifact","artifact":"%s/libdemo.rlib","emit":"link"}\n' "\$dir" >&2
SH
chmod +x "$mock_reset" "$mock_stage_cc"

reset_err="$scratch/reset.err"
SCCACHE_IGNORE_SERVER_IO_ERROR=1 \
    SCCACHE_SERVER_UDS="$scratch/unused_respawn.sock" \
    CRANPOSE_SCCACHE_BIN="$mock_reset" \
    CRANPOSE_SCCACHE_RETRY_WAIT_SECS=5 \
    "$wrapper_script" "$mock_stage_cc" --crate-name demo --out-dir "$out7" 2>"$reset_err"

assert_eq "$(cat "$io_env_seen")" "unset" "wrapper strips SCCACHE_IGNORE_SERVER_IO_ERROR"
got_stage="$(cat "$retry_outdir")"
if [ "$got_stage" = "$out7" ] || [ -z "$got_stage" ]; then
    printf 'FAIL: retry compiled directly into %s instead of staging dir\n' "$got_stage" >&2
    exit 1
fi
python3 -c '
import sys
orphan_ns = int(open(sys.argv[1]).read().strip())
retry_ns = int(open(sys.argv[2]).read().strip())
assert retry_ns >= orphan_ns, f"retry ({retry_ns}) started before orphan exited ({orphan_ns})"
' "$orphan_done" "$retry_start"
kill -0 "$reader_pid" || { echo "FAIL: unrelated -L reader should still be alive" >&2; exit 1; }
kill -0 "$sibling_pid" || { echo "FAIL: unrelated sibling crate should still be alive" >&2; exit 1; }
assert_eq "$(cat "$out7/libdemo.rlib")" $'!<arch>\nCLEAN_ARCHIVE' "clean archive promoted over orphan output"
assert_eq "$(cat "$out7/demo.d")" "$out7/libdemo.rlib: src/lib.rs" "dep-info rewritten to real out-dir"
assert_contains "$(cat "$reset_err")" "\"artifact\":\"$out7/libdemo.rlib\"" "json artifact rewritten to real out-dir"
assert_not_contains "$(cat "$reset_err")" ".cranpose-sccache-retry." "no staging leak in stderr"
if find "$scratch" -maxdepth 2 -name '.cranpose-sccache-retry.*' | grep -q .; then
    echo "FAIL: leftover staging directory after connection-reset recovery" >&2
    exit 1
fi

# 8. Built-in EOF fallback warning (even with rc=0) triggers clean staged rebuild,
#    and stdin (`-`) probes keep piped input on retry.
out8="$scratch/out8"
mkdir -p "$out8"
mock_eof="$scratch/mock_eof_sccache"
cat > "$mock_eof" <<SH
#!/usr/bin/env bash
set -euo pipefail
if [ "\${1:-}" = "--start-server" ]; then exit 0; fi
printf 'RACED_OUTPUT' > "$out8/libdemo.rlib"
echo "sccache: warning: The server looks like it shut down unexpectedly, compiling locally instead" >&2
exit 0
SH
chmod +x "$mock_eof"
SCCACHE_SERVER_UDS="$scratch/unused_respawn.sock" \
    CRANPOSE_SCCACHE_BIN="$mock_eof" \
    "$wrapper_script" "$mock_stage_cc" --crate-name demo --out-dir "$out8" 2>/dev/null
assert_eq "$(cat "$out8/libdemo.rlib")" $'!<arch>\nCLEAN_ARCHIVE' "built-in EOF warning replaced with clean build"

mock_stdin_reset="$scratch/mock_stdin_reset"
mock_stdin_cc="$scratch/mock_stdin_cc"
cat > "$mock_stdin_reset" <<'SH'
#!/usr/bin/env bash
if [ "${1:-}" = "--start-server" ]; then exit 0; fi
cat >/dev/null
echo "sccache: error: failed to execute compile" >&2
echo "caused by: Broken pipe (os error 32)" >&2
exit 2
SH
cat > "$mock_stdin_cc" <<'SH'
#!/usr/bin/env bash
cat
SH
chmod +x "$mock_stdin_reset" "$mock_stdin_cc"
stdin_got="$(
    printf 'fn main() {}\n' | SCCACHE_SERVER_UDS="$scratch/unused_respawn.sock" \
        CRANPOSE_SCCACHE_BIN="$mock_stdin_reset" \
        "$wrapper_script" "$mock_stdin_cc" - --print=file-names 2>/dev/null
)"
assert_eq "$stdin_got" "fn main() {}" "stdin preserved across daemon-loss retry"

# 9. Real sccache + real rustc integration tests (isolated UDS + temp cache).
# shellcheck disable=SC1090
. "$common_script"
real_sccache="${CRANPOSE_TEST_REAL_SCCACHE:-$(pinned_sccache_bin || true)}"
real_rustc="$(command -v rustc || true)"
if [ -z "$real_sccache" ] || [ ! -x "$real_sccache" ]; then
    echo "FAIL: real sccache binary is required for integration tests" >&2
    exit 1
fi
if [ -z "$real_rustc" ] || [ ! -x "$real_rustc" ]; then
    echo "FAIL: real rustc binary is required for integration tests" >&2
    exit 1
fi

real_home="$scratch/real_home"
mkdir -p "$real_home/.cargo/bin"
ln -s "$real_sccache" "$real_home/.cargo/bin/sccache"
real_ver="$("$real_sccache" --version | awk 'NR == 1 && $1 == "sccache" { print $2; exit }')"
real_cache="$scratch/real_cache"
real_sock_dir="$scratch/rsocks"
mkdir -p "$real_cache"

# 9a. Real sccache client against stalling AF_UNIX socket respects deadline.
env9a="$scratch/env9a"
: > "$env9a"
t_real0="$(now_ms)"
if CRANPOSE_SCCACHE_HOME="$real_home" SCCACHE_DIR="$real_cache" \
    SCCACHE_SERVER_UDS="$stall_sock" GITHUB_ENV="$env9a" \
    CRANPOSE_SCCACHE_WAIT_SECS=1 \
    bash "$start_script" >/dev/null 2>&1
then
    echo "FAIL: real sccache succeeded against stalling AF_UNIX socket" >&2
    exit 1
fi
real_stall_ms=$(( $(now_ms) - t_real0 ))
assert_eq "$(cat "$env9a")" "" "real sccache stall leaves GITHUB_ENV empty"
if [ "$real_stall_ms" -gt 4000 ]; then
    printf 'FAIL: real sccache stall exceeded deadline (%dms > 4000ms)\n' "$real_stall_ms" >&2
    exit 1
fi

# 9b. Start real isolated sccache daemon via start_sccache.sh.
env9b="$scratch/env9b"
: > "$env9b"
unset SCCACHE_SERVER_UDS SCCACHE_SERVER_PORT SCCACHE_IGNORE_SERVER_IO_ERROR RUSTC_WRAPPER CRANPOSE_SCCACHE_BIN
CRANPOSE_SCCACHE_HOME="$real_home" CRANPOSE_SCCACHE_SOCKET_DIR="$real_sock_dir" \
    SCCACHE_DIR="$real_cache" GITHUB_ENV="$env9b" CRANPOSE_SCCACHE_WAIT_SECS=15 \
    bash "$start_script" >/dev/null

env9b_text="$(cat "$env9b")"
real_sock="$real_sock_dir/${real_ver}.sock"
printf '%s\t%s\n' "$real_sccache" "$real_sock" >> "$real_socks_file"
assert_contains "$env9b_text" "SCCACHE_SERVER_UDS=$real_sock" "real start exports versioned UDS"
assert_contains "$env9b_text" "CRANPOSE_SCCACHE_BIN=$real_home/.cargo/bin/sccache" "real start exports pinned client"
assert_contains "$env9b_text" "RUSTC_WRAPPER=$wrapper_script" "real start exports wrapper"
assert_not_contains "$env9b_text" "SCCACHE_IGNORE_SERVER_IO_ERROR" "real start omits IO error flag"

export SCCACHE_SERVER_UDS="$real_sock"
export SCCACHE_DIR="$real_cache"
export CRANPOSE_SCCACHE_BIN="$real_home/.cargo/bin/sccache"
export RUSTC_WRAPPER="$wrapper_script"

"$RUSTC_WRAPPER" --show-stats >/dev/null

# 9c. Real pipelined multi-CGU rlib compile (miss + hit) + downstream link/run.
src_dir="$scratch/src"
out_miss="$scratch/out_miss"
out_bin="$scratch/out_bin"
mkdir -p "$src_dir" "$out_miss" "$out_bin"
cat > "$src_dir/demo_lib.rs" <<'RS'
pub mod a { pub fn val() -> u32 { 10 } }
pub mod b { pub fn val() -> u32 { 11 } }
pub mod c { pub fn val() -> u32 { 12 } }
pub mod d { pub fn val() -> u32 { 9 } }
pub fn total() -> u32 { a::val() + b::val() + c::val() + d::val() }
RS

miss_err="$scratch/miss.err"
"$RUSTC_WRAPPER" "$real_rustc" "$src_dir/demo_lib.rs" \
    --edition=2021 --crate-name demo_lib --crate-type rlib \
    --emit=dep-info,metadata,link -C codegen-units=4 -C metadata=abc123 -C extra-filename=-abc123 \
    --error-format=json --json=diagnostic-rendered-ansi,artifacts \
    --out-dir "$out_miss" 2>"$miss_err"

verify_archive() {
    local rlib="$1" dfile="$2" err_log="$3" expected_dir="$4"
    # shellcheck disable=SC2016
    python3 -c '
import json, os, sys
rlib, dfile, err_log, exp_dir = sys.argv[1:5]
with open(rlib, "rb") as fh:
    magic = fh.read(8)
assert magic == b"!<arch>\n", f"bad archive magic for {rlib}: {magic!r}"
assert os.path.getsize(rlib) > 64, f"truncated archive {rlib}"
dep = open(dfile, "r", encoding="utf-8").read()
assert ".cranpose-sccache-retry." not in dep, f"staging path leaked in {dfile}: {dep}"
assert exp_dir in dep, f"expected {exp_dir} in {dfile}: {dep}"
artifacts = []
for line in open(err_log, "r", encoding="utf-8"):
    line = line.strip()
    assert ".cranpose-sccache-retry." not in line, f"staging path leaked in stderr: {line}"
    if line.startswith("{"):
        obj = json.loads(line)
        if obj.get("$message_type") == "artifact":
            artifacts.append(obj["artifact"])
assert any(a == rlib for a in artifacts), f"missing {rlib} in artifacts {artifacts}"
' "$rlib" "$dfile" "$err_log" "$expected_dir"
}

verify_archive "$out_miss/libdemo_lib-abc123.rlib" "$out_miss/demo_lib-abc123.d" "$miss_err" "$out_miss"
test -s "$out_miss/libdemo_lib-abc123.rmeta"

hits_before="$(
    "$RUSTC_WRAPPER" --show-stats --stats-format=json | python3 -c '
import json, sys
d = json.load(sys.stdin)
hits = d.get("stats", {}).get("cache_hits", {}).get("counts", {})
print(sum(hits.values()) if isinstance(hits, dict) else 0)
'
)"
hit_err="$scratch/hit.err"
rm -rf -- "$out_miss"
mkdir -p "$out_miss"
"$RUSTC_WRAPPER" "$real_rustc" "$src_dir/demo_lib.rs" \
    --edition=2021 --crate-name demo_lib --crate-type rlib \
    --emit=dep-info,metadata,link -C codegen-units=4 -C metadata=abc123 -C extra-filename=-abc123 \
    --error-format=json --json=diagnostic-rendered-ansi,artifacts \
    --out-dir "$out_miss" 2>"$hit_err"
verify_archive "$out_miss/libdemo_lib-abc123.rlib" "$out_miss/demo_lib-abc123.d" "$hit_err" "$out_miss"

hits_after="$(
    "$RUSTC_WRAPPER" --show-stats --stats-format=json | python3 -c '
import json, sys
d = json.load(sys.stdin)
hits = d.get("stats", {}).get("cache_hits", {}).get("counts", {})
print(sum(hits.values()) if isinstance(hits, dict) else 0)
'
)"
if [ "$hits_after" -le "$hits_before" ]; then
    printf 'FAIL: expected real sccache hit (%s -> %s)\n' "$hits_before" "$hits_after" >&2
    exit 1
fi

cat > "$src_dir/use_demo.rs" <<'RS'
fn main() { assert_eq!(demo_lib::total(), 42); }
RS
"$real_rustc" "$src_dir/use_demo.rs" --edition=2021 --extern demo_lib="$out_miss/libdemo_lib-abc123.rlib" -o "$out_bin/use_demo"
"$out_bin/use_demo"

# 9d. Deterministic mid-build SIGKILL of the REAL sccache daemon while real
#     rustc is compiling a 4-CGU rlib inside it (driven via a real proc-macro).
pm_dir="$scratch/pm"
out_kill="$scratch/out_kill"
kill_state="$scratch/kill_state"
mkdir -p "$pm_dir" "$out_kill" "$kill_state"

cat > "$src_dir/kill_hook.rs" <<'RS'
extern crate proc_macro;
use proc_macro::TokenStream;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn now_ns() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

#[proc_macro]
pub fn make_crate(_input: TokenStream) -> TokenStream {
    let dir = PathBuf::from(std::env::var("CRANPOSE_KILL_STATE").expect("state dir"));
    let started = dir.join("started");
    let killed = dir.join("killed");
    let log_path = dir.join("invocations.log");
    let orphan_done = dir.join("orphan_done_ns");

    let args: Vec<String> = std::env::args().collect();
    let mut out_dir = String::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--out-dir" && i + 1 < args.len() {
            out_dir = args[i + 1].clone();
            break;
        }
        if let Some(rest) = args[i].strip_prefix("--out-dir=") {
            out_dir = rest.to_string();
            break;
        }
        i += 1;
    }

    let pid = std::process::id();
    let t_start = now_ns();
    if let Ok(mut fh) = OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(fh, "{t_start}\t{pid}\t{out_dir}\t{args:?}");
    }

    // Trigger only on the real `--out-dir` compile inside the live sccache
    // daemon (skip sccache's initial `--emit dep-info -o .../deps.d` hash pass):
    // publish daemon ppid, wait until SIGKILL lands, then linger briefly so the
    // orphaned rustc stays alive while client recovery waits it out.
    if !out_dir.is_empty() && !killed.exists() {
        let ppid = std::os::unix::process::parent_id();
        let tmp = dir.join("started.tmp");
        let _ = fs::write(&tmp, format!("{ppid}\n"));
        let _ = fs::rename(&tmp, &started);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !killed.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(15));
        }
        thread::sleep(Duration::from_millis(250));
        let _ = fs::write(&orphan_done, format!("{}\n", now_ns()));
    }

    "pub mod m1 { pub fn v() -> u32 { 10 } }
     pub mod m2 { pub fn v() -> u32 { 12 } }
     pub mod m3 { pub fn v() -> u32 { 11 } }
     pub mod m4 { pub fn v() -> u32 { 9 } }
     pub fn answer() -> u32 { m1::v() + m2::v() + m3::v() + m4::v() }"
        .parse()
        .unwrap()
}
RS

"$real_rustc" "$src_dir/kill_hook.rs" --edition 2021 --crate-name kill_hook \
    --crate-type proc-macro --out-dir "$pm_dir"
pm_lib="$(find "$pm_dir" -maxdepth 1 -type f \( -name 'libkill_hook.so' -o -name 'libkill_hook.dylib' \) | sed -n '1p')"
if [ -z "$pm_lib" ]; then
    echo "FAIL: failed to locate compiled proc-macro library" >&2
    exit 1
fi

cat > "$src_dir/sigkill_demo.rs" <<'RS'
kill_hook::make_crate!();
RS

kill_err="$scratch/kill.err"
CRANPOSE_KILL_STATE="$kill_state" \
    "$RUSTC_WRAPPER" "$real_rustc" "$src_dir/sigkill_demo.rs" \
    --edition=2021 --crate-name sigkill_demo --crate-type rlib \
    --emit=dep-info,metadata,link -C codegen-units=4 -C metadata=deadbeef -C extra-filename=-deadbeef \
    --extern "kill_hook=$pm_lib" \
    --error-format=json --json=diagnostic-rendered-ansi,artifacts \
    --out-dir "$out_kill" 2>"$kill_err" &
wrap_pid=$!

for ((i = 0; i < 200; i++)); do
    [ -f "$kill_state/started" ] && break
    if ! kill -0 "$wrap_pid" 2>/dev/null; then
        break
    fi
    sleep 0.05
done
if [ ! -f "$kill_state/started" ]; then
    wait "$wrap_pid" || true
    printf 'FAIL: proc-macro did not signal compile start (stderr: %s)\n' "$(cat "$kill_err")" >&2
    exit 1
fi

daemon_pid="$(tr -d '[:space:]' < "$kill_state/started")"
daemon_cmd="$(ps -p "$daemon_pid" -o comm= 2>/dev/null || true)"
case "$daemon_cmd" in
    *sccache*) ;;
    *)
        printf 'FAIL: expected rustc parent to be sccache daemon, got pid=%s comm=%q\n' "$daemon_pid" "$daemon_cmd" >&2
        exit 1
        ;;
esac

kill -9 "$daemon_pid"
for ((i = 0; i < 100; i++)); do
    kill -0 "$daemon_pid" 2>/dev/null || break
    sleep 0.02
done
: > "$kill_state/killed"

wait "$wrap_pid"

verify_archive "$out_kill/libsigkill_demo-deadbeef.rlib" "$out_kill/sigkill_demo-deadbeef.d" "$kill_err" "$out_kill"
test -s "$out_kill/libsigkill_demo-deadbeef.rmeta"
assert_contains "$(cat "$kill_err")" "sccache_wrapper: warning: daemon lost" "wrapper ran daemon-loss recovery"
if find "$scratch" -maxdepth 2 -name '.cranpose-sccache-retry.*' | grep -q .; then
    echo "FAIL: leftover staging directory after real SIGKILL recovery" >&2
    exit 1
fi

python3 -c '
import os, sys
orphan_path, log_path = sys.argv[1], sys.argv[2]
log_text = open(log_path, "r", encoding="utf-8").read()
if not os.path.exists(orphan_path):
    raise AssertionError(f"orphan_done_ns missing! log=\n{log_text}")
orphan_ns = int(open(orphan_path, "r", encoding="utf-8").read().strip())
rows = [line.rstrip("\n").split("\t") for line in log_text.splitlines() if line.strip()]
staged = [(int(r[0]), r[2]) for r in rows if len(r) >= 3 and ".cranpose-sccache-retry." in r[2]]
assert staged, f"expected isolated staged retry invocation, got:\n{log_text}"
last_ts, _ = staged[-1]
assert last_ts >= orphan_ns, f"staged retry ({last_ts}) started before orphaned rustc finished ({orphan_ns}); log=\n{log_text}"
' "$kill_state/orphan_done_ns" "$kill_state/invocations.log"

cat > "$src_dir/use_sigkill.rs" <<'RS'
fn main() { assert_eq!(sigkill_demo::answer(), 42); }
RS
"$real_rustc" "$src_dir/use_sigkill.rs" --edition=2021 \
    -L "dependency=$pm_dir" \
    --extern sigkill_demo="$out_kill/libsigkill_demo-deadbeef.rlib" \
    -o "$out_bin/use_sigkill"
"$out_bin/use_sigkill"

echo "start_sccache_test: all 9 scenarios passed (real sccache $real_ver)"
