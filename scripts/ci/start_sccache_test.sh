#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
start_script="$script_dir/start_sccache.sh"
common_script="$script_dir/../dev_build_common.sh"

scratch="$(mktemp -d /tmp/sccache-test.XXXXXX)"
pids_file="$scratch/pids"
socks_file="$scratch/socks"
sock_dirs_file="$scratch/sock_dirs"
: > "$pids_file"
: > "$socks_file"
: > "$sock_dirs_file"

cleanup() {
    : > "$scratch/k.killed" 2>/dev/null || true
    : > "$scratch/r.release" 2>/dev/null || true
    : > "$scratch/to.release" 2>/dev/null || true
    while IFS=$'\t' read -r sbin spath; do
        [ -n "$sbin" ] && [ -n "$spath" ] || continue
        SCCACHE_SERVER_UDS="$spath" "$sbin" --stop-server >/dev/null 2>&1 || true
    done < "$socks_file"
    while IFS= read -r pid; do
        [ -n "$pid" ] && kill -9 "$pid" 2>/dev/null || true
    done < "$pids_file"
    while IFS= read -r sdir; do
        [ -n "$sdir" ] && rm -rf -- "$sdir" 2>/dev/null || true
    done < "$sock_dirs_file"
    rm -rf -- "$scratch"
}
trap cleanup EXIT

assert_eq() {
    if [ "$1" != "$2" ]; then
        printf 'FAIL (%s): got=%q want=%q\n' "$3" "$1" "$2" >&2
        exit 1
    fi
}

register_home() {
    local d
    d="$(python3 -c 'import os, sys, zlib; print(f"/tmp/cranpose-sccache-{os.geteuid()}-{zlib.crc32(sys.argv[1].encode()):08x}")' "$1")"
    printf '%s\n' "$d" >> "$sock_dirs_file"
    printf '%s\n' "$d"
}

find_unix_listener_pid() {
    local sock_path="$1"
    if [ -r /proc/net/unix ]; then
        python3 -c '
import os, sys
target = os.path.realpath(sys.argv[1])
inodes = set()
for line in open("/proc/net/unix", encoding="utf-8", errors="replace"):
    parts = line.split()
    if len(parts) >= 8 and os.path.realpath(parts[7]) == target and parts[5] == "01":
        inodes.add(parts[6])
my_uid = os.geteuid()
for e in os.listdir("/proc"):
    if not e.isdigit():
        continue
    fd_dir = f"/proc/{e}/fd"
    try:
        if os.stat(f"/proc/{e}").st_uid != my_uid:
            continue
        for fd in os.listdir(fd_dir):
            link = os.readlink(f"{fd_dir}/{fd}")
            if link.startswith("socket:[") and link[8:-1] in inodes:
                print(e)
                sys.exit(0)
    except OSError:
        pass
sys.exit(1)
' "$sock_path"
    else
        local canon lsof_bin
        canon="$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$sock_path")"
        lsof_bin="$(command -v lsof || echo /usr/sbin/lsof)"
        "$lsof_bin" -U -F pn 2>/dev/null | python3 -c '
import sys
targets = {sys.argv[1], sys.argv[2]}
cur_pid = ""
for line in sys.stdin:
    if line.startswith("p"):
        cur_pid = line[1:].strip()
    elif line.startswith("n") and line[1:].strip() in targets and cur_pid:
        print(cur_pid)
        sys.exit(0)
sys.exit(1)
' "$sock_path" "$canon"
    fi
}

cat > "$scratch/sock_server.py" <<'PY'
import os, socket, sys, time
mode, sock_path, ready = sys.argv[1:4]
os.makedirs(os.path.dirname(sock_path), mode=0o700, exist_ok=True)
if os.path.lexists(sock_path):
    os.unlink(sock_path)
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(32)
open(ready, "w", encoding="utf-8").write(str(os.getpid()))
held = []
while True:
    try:
        conn, _ = srv.accept()
        if mode == "stall":
            held.append(conn)
        elif mode == "drop_once":
            conn.close()
            srv.close()
            os.unlink(sock_path)
            break
        else:
            conn.close()
    except OSError:
        time.sleep(0.05)
PY

start_listener() {
    local mode="$1" path="$2" ready pid
    ready="$scratch/ready_$$_$RANDOM"
    pid="$(python3 -c 'import subprocess, sys; p=subprocess.Popen([sys.executable, *sys.argv[1:]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True); print(p.pid)' "$scratch/sock_server.py" "$mode" "$path" "$ready")"
    printf '%s\n' "$pid" >> "$pids_file"
    for ((i = 0; i < 100; i++)); do [ -f "$ready" ] && return 0; sleep 0.02; done
    echo "FAIL: listener did not bind $path" >&2; exit 1
}

# Mirrors real sccache: exits 0 with synthetic empty stats when no daemon runs.
make_fake_sccache() {
    local path="$1" version="$2"
    mkdir -p "$(dirname "$path")"
    {
        printf '#!/usr/bin/env bash\nset -euo pipefail\nversion=%q\nsock_srv=%q\npids_file=%q\n' \
            "$version" "$scratch/sock_server.py" "$pids_file"
        cat <<'SH'
mode="${FAKE_MODE:-normal}"
case "${1:-}" in
    --version) [ "$mode" = "empty_cli" ] && echo || printf 'sccache %s\n' "$version" ;;
    --start-server)
        [ "$mode" = "no_start" ] && exit 1
        sock="${SCCACHE_SERVER_UDS:-}"
        [ -n "$sock" ] || exit 1
        [ -f "${sock}.meta" ] && exit 0
        printf '%s\n' "$version" > "${sock}.meta"
        pid="$(python3 -c 'import subprocess, sys; p=subprocess.Popen([sys.executable, *sys.argv[1:]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True); print(p.pid)' "$sock_srv" accept "$sock" "${sock}.ready")"
        printf '%s\n' "$pid" >> "$pids_file"
        ;;
    --stop-server) echo STOP >> "${FAKE_LOG:-/dev/null}"; exit 99 ;;
    --show-stats)
        if [ "$mode" = "empty_srv" ]; then printf '{"version":""}\n'; exit 0; fi
        sock="${SCCACHE_SERVER_UDS:-}"
        if [ -n "$sock" ] && [ -f "${sock}.meta" ]; then
            printf '{"version":"%s","cache_location":"Local disk"}\n' "$(cat "${sock}.meta")"
        else
            printf '{"stats":{"compile_requests":0},"version":"%s","cache_location":""}\n' "$version"
        fi
        ;;
    *) exit 2 ;;
esac
SH
    } > "$path"
    chmod +x "$path"
}

py_bin="$scratch/pybin"
mkdir -p "$py_bin"
ln -s "$(command -v python3)" "$py_bin/python3"
base_path="$py_bin:/usr/bin:/bin"

# 1. Synthetic empty JSON stats with stale socket turn wrapping off in CI & local.
h1="$scratch/h1"
sdir1="$(register_home "$h1")"
make_fake_sccache "$h1/.cargo/bin/sccache" "0.17.0"
mkdir -p "$sdir1" && chmod 0700 "$sdir1"
python3 -c 'import socket, sys; s=socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.bind(sys.argv[1]); s.close()' "$sdir1/0.17.0.sock"
env1="$scratch/env1"; : > "$env1"
env -i HOME="$h1" CRANPOSE_SCCACHE_HOME="$h1" PATH="$h1/.cargo/bin:$base_path" \
    GITHUB_ENV="$env1" CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_MODE=no_start \
    bash "$start_script" >/dev/null 2>&1
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env1" | tail -n1)" "RUSTC_WRAPPER=" "ci clears RUSTC_WRAPPER"
assert_eq "$(grep '^SCCACHE_CLIENT_SIDE=' "$env1" | tail -n1)" "SCCACHE_CLIENT_SIDE=" "ci clears SCCACHE_CLIENT_SIDE"

# shellcheck disable=SC2016
got1="$(env -i HOME="$h1" CRANPOSE_SCCACHE_HOME="$h1" PATH="$h1/.cargo/bin:$base_path" \
    CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_MODE=no_start \
    bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s|%s" "${RUSTC_WRAPPER-unset}" "${SCCACHE_CLIENT_SIDE-unset}" "${CARGO_INCREMENTAL-unset}"' _ "$common_script")"
assert_eq "$got1" "unset|unset|unset" "local fails closed on synthetic stats"

# 2. Immutable per-version client copy (single atomic publish, inode never replaced),
#    SCCACHE_CLIENT_SIDE=1 exported, inherited endpoint overrides ignored, <0.17.0 rejected.
h2="$scratch/h2"
sdir2="$(register_home "$h2")"
brew_bin="$scratch/brew/bin"
make_fake_sccache "$h2/.cargo/bin/sccache" "0.17.0"
make_fake_sccache "$brew_bin/sccache" "0.20.0"
env2="$scratch/env2"; log2="$scratch/log2"; : > "$env2"
env -i HOME="$h2" CRANPOSE_SCCACHE_HOME="$h2" PATH="$brew_bin:$h2/.cargo/bin:$base_path" \
    SCCACHE_SERVER_UDS="/tmp/must-be-ignored.sock" SCCACHE_SERVER_PORT="4226" \
    SCCACHE_IGNORE_SERVER_IO_ERROR="1" GITHUB_ENV="$env2" FAKE_LOG="$log2" \
    CRANPOSE_SCCACHE_WAIT_SECS=2 bash "$start_script" >/dev/null
pinned_017="$h2/.cache/cranpose/sccache-clients/0.17.0/sccache"
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env2" | tail -n1)" "RUSTC_WRAPPER=$pinned_017" "ci pins immutable 0.17.0 copy"
assert_eq "$(grep '^SCCACHE_CLIENT_SIDE=' "$env2" | tail -n1)" "SCCACHE_CLIENT_SIDE=1" "ci enables client-side mode"
assert_eq "$(grep '^SCCACHE_SERVER_UDS=' "$env2" | tail -n1)" "SCCACHE_SERVER_UDS=$sdir2/0.17.0.sock" "ci ignores inherited UDS"
assert_eq "$(grep '^SCCACHE_SERVER_PORT=' "$env2" | tail -n1)" "SCCACHE_SERVER_PORT=" "ci clears inherited port"
assert_eq "$(grep '^SCCACHE_IGNORE_SERVER_IO_ERROR=' "$env2" | tail -n1)" "SCCACHE_IGNORE_SERVER_IO_ERROR=" "ci clears IO error flag"
[ ! -L "$pinned_017" ] && [ -x "$pinned_017" ] || { echo "FAIL: pinned client must be regular executable" >&2; exit 1; }
[ ! -s "$log2" ] || { echo "FAIL: must never call --stop-server" >&2; exit 1; }

# Overwriting ~/.cargo/bin/sccache leaves pinned 0.17.0 inode and contents intact.
ino_before="$(python3 -c 'import os, sys; print(os.lstat(sys.argv[1]).st_ino)' "$pinned_017")"
make_fake_sccache "$h2/.cargo/bin/sccache" "0.20.0"
assert_eq "$("$pinned_017" --version)" "sccache 0.17.0" "upgrade leaves pinned 0.17.0 immutable"
assert_eq "$(python3 -c 'import os, sys; print(os.lstat(sys.argv[1]).st_ino)' "$pinned_017")" "$ino_before" "pinned 0.17.0 inode unchanged"
# shellcheck disable=SC2016
got_020="$(env -i HOME="$h2" CRANPOSE_SCCACHE_HOME="$h2" PATH="$h2/.cargo/bin:$base_path" \
    SCCACHE_SERVER_UDS="$sdir2/0.17.0.sock" \
    bash -c '. "$1"; enable_local_sccache; printf "%s|%s|%s|%s" "$RUSTC_WRAPPER" "$SCCACHE_SERVER_UDS" "$SCCACHE_CLIENT_SIDE" "$CARGO_INCREMENTAL"' _ "$common_script")"
assert_eq "$got_020" "$h2/.cache/cranpose/sccache-clients/0.20.0/sccache|$sdir2/0.20.0.sock|1|0" "0.20.0 gets own copy, socket and client-side mode"

# sccache < 0.17.0 (no SCCACHE_CLIENT_SIDE) disables wrapping in local & CI.
h_old="$scratch/h_old"
register_home "$h_old" >/dev/null
make_fake_sccache "$h_old/.cargo/bin/sccache" "0.16.0"
env_old="$scratch/env_old"; : > "$env_old"
env -i HOME="$h_old" CRANPOSE_SCCACHE_HOME="$h_old" PATH="$h_old/.cargo/bin:$base_path" \
    GITHUB_ENV="$env_old" CRANPOSE_SCCACHE_WAIT_SECS=1 bash "$start_script" >/dev/null 2>&1
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env_old" | tail -n1)" "RUSTC_WRAPPER=" "ci disables sccache < 0.17.0"
assert_eq "$(grep '^SCCACHE_CLIENT_SIDE=' "$env_old" | tail -n1)" "SCCACHE_CLIENT_SIDE=" "ci clears client-side for sccache < 0.17.0"
# shellcheck disable=SC2016
got_old="$(env -i HOME="$h_old" CRANPOSE_SCCACHE_HOME="$h_old" PATH="$h_old/.cargo/bin:$base_path" \
    CRANPOSE_SCCACHE_WAIT_SECS=1 \
    bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s|%s" "${RUSTC_WRAPPER-unset}" "${SCCACHE_CLIENT_SIDE-unset}" "${CARGO_INCREMENTAL-unset}"' _ "$common_script")"
assert_eq "$got_old" "unset|unset|unset" "local disables sccache < 0.17.0"

# Mismatch, empty server version and empty client version all disable wrapping.
h3="$scratch/h3"
sdir3="$(register_home "$h3")"
make_fake_sccache "$h3/.cargo/bin/sccache" "0.17.0"
mkdir -p "$sdir3" && chmod 0700 "$sdir3"
printf '0.19.0\n' > "$sdir3/0.17.0.sock.meta"
start_listener accept "$sdir3/0.17.0.sock"
for mode in normal empty_srv empty_cli; do
    # shellcheck disable=SC2016
    got="$(env -i HOME="$h3" CRANPOSE_SCCACHE_HOME="$h3" PATH="$h3/.cargo/bin:$base_path" \
        CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_MODE="$mode" \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s" "${RUSTC_WRAPPER-unset}" "${CARGO_INCREMENTAL-unset}"' _ "$common_script")"
    assert_eq "$got" "unset|unset" "local disables wrapper ($mode)"
done

# Windows incomplete scan & separator-normalization corner cases, plus no rename fallback.
python3 - "$script_dir/sccache_probe.py" "$scratch" <<'PY'
import errno, importlib.util, os, sys
spec = importlib.util.spec_from_file_location("sccache_probe", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
scratch = sys.argv[2]

# Incomplete Windows scans refuse recovery (return None).
for bad in [
    "",
    "not json",
    "{}",
    '{"ok":true}',
    '{"ok":false,"procs":[]}',
    '{"ok":true,"procs":[{"ProcessId":7,"Name":"rustc.exe","CommandLine":null}]}',
    '{"ok":true,"procs":[{"ProcessId":7,"Name":"rustc.exe","CommandLine":"   "}]}',
    '{"ok":true,"procs":[{"ProcessId":true,"Name":"rustc.exe","CommandLine":"rustc.exe"}]}',
]:
    assert mod._parse_windows_scan(bad, [r"C:\repo\target"]) is None, f"expected None for {bad!r}"

# Empty clean scan returns [].
assert mod._parse_windows_scan('{"ok":true,"procs":[]}', [r"C:\repo\target"]) == []
# Mixed slash / backslash and case differences still detect active compiler.
assert mod._parse_windows_scan(
    '{"ok":true,"procs":{"ProcessId":42,"Name":"rustc.exe","CommandLine":"rustc.exe --out-dir c:/Repo/Target/debug/deps"}}',
    [r"C:\repo\target"],
) == [42]
assert mod._parse_windows_scan(
    '{"ok":true,"procs":[{"ProcessId":99,"Name":"rustc.exe","CommandLine":"rustc.exe --out-dir C:\\\\Repo\\\\Target\\\\release"}]}',
    ["C:/repo/target/"],
) == [99]

# Atomic publish must fail closed (no rename fallback) when os.link raises EPERM.
if os.name != "nt":
    home = os.path.join(scratch, "nolink_home")
    src = os.path.join(scratch, "nolink_src")
    open(src, "wb").write(b"#!/bin/sh\necho sccache 0.17.0\n")
    os.chmod(src, 0o755)
    orig_link = os.link
    def deny_link(_a, _b):
        raise OSError(errno.EPERM, "hardlinks unsupported")
    os.link = deny_link
    try:
        assert mod.pin_immutable_client(src, "0.17.0", home) is None
        dest = os.path.join(home, ".cache", "cranpose", "sccache-clients", "0.17.0", "sccache")
        assert not os.path.lexists(dest)
    finally:
        os.link = orig_link
PY

# Custom non-sccache wrapper stays untouched.
# shellcheck disable=SC2016
got_custom="$(env -i HOME="$h3" CRANPOSE_SCCACHE_HOME="$h3" RUSTC_WRAPPER=/custom/wrap PATH="$base_path" \
    bash -c '. "$1"; enable_local_sccache; printf "%s" "$RUSTC_WRAPPER"' _ "$common_script")"
assert_eq "$got_custom" "/custom/wrap" "custom wrapper untouched"

# 3. Real sccache + real rustc integration tests.
#    Keep old-version fallback checks separate from the compiler cases so
#    runners with sccache < 0.17.0 (e.g. samarch 0.14.0) exercise both cleanly.
# shellcheck disable=SC1090
. "$common_script"

sccache_version_of() {
    "$1" --version 2>/dev/null | awk 'NR == 1 && $1 == "sccache" { print $2; exit }'
}

sccache_supports_client_side() {
    python3 - "$script_dir/sccache_probe.py" "$1" <<'PY'
import importlib.util, sys
spec = importlib.util.spec_from_file_location("sccache_probe", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
sv = mod.parse_semver(sys.argv[2])
raise SystemExit(0 if sv is not None and sv >= mod.MIN_CLIENT_SIDE_VERSION else 1)
PY
}

provision_supported_sccache() {
    local real_home ver cached lock_file
    real_home="$(sccache_real_home)"
    ver="0.21.0"
    cached="$real_home/.cache/cranpose/sccache-clients/${ver}/sccache"
    if [ -x "$cached" ] && [ ! -L "$cached" ] && [ "$(sccache_version_of "$cached")" = "$ver" ]; then
        printf '%s\n' "$cached"
        return 0
    fi
    command -v cargo >/dev/null 2>&1 || { echo "FAIL: cargo required to provision sccache $ver" >&2; return 1; }
    mkdir -p "$real_home/.cache/cranpose/sccache-clients"
    chmod 0700 "$real_home/.cache/cranpose/sccache-clients"
    lock_file="$real_home/.cache/cranpose/sccache-clients/.test-install-${ver}.lock"
    python3 - "$script_dir/sccache_probe.py" "$real_home" "$ver" "$lock_file" <<'PY'
import fcntl, importlib.util, os, shutil, subprocess, sys, tempfile
probe_path, real_home, ver, lock_file = sys.argv[1:5]
spec = importlib.util.spec_from_file_location("sccache_probe", probe_path)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
dest = os.path.join(real_home, ".cache", "cranpose", "sccache-clients", ver, "sccache")
with open(lock_file, "a+b") as lfh:
    fcntl.flock(lfh.fileno(), fcntl.LOCK_EX)
    if os.path.isfile(dest) and not os.path.islink(dest) and os.access(dest, os.X_OK):
        cur_ver, _ = mod.read_version(dest, dict(os.environ), mod.time.monotonic() + 5.0)
        if cur_ver == ver:
            print(dest)
            raise SystemExit(0)
        raise SystemExit(1)
    tmp_dir = tempfile.mkdtemp(prefix=f"sccache-test-inst-{ver}-")
    try:
        env = dict(os.environ)
        for k in ("RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "SCCACHE_SERVER_UDS",
                  "SCCACHE_SERVER_PORT", "SCCACHE_CLIENT_SIDE", "SCCACHE_IGNORE_SERVER_IO_ERROR"):
            env.pop(k, None)
        env["CARGO_INCREMENTAL"] = "0"
        root = os.path.join(tmp_dir, "root")
        tdir = os.path.join(tmp_dir, "target")
        repo_root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(probe_path))))
        cmd = ["cargo", "install", "--locked", "--no-default-features",
               "--version", ver, "--root", root, "--target-dir", tdir, "sccache"]
        res = subprocess.run(cmd, cwd=repo_root, env=env, stdout=subprocess.DEVNULL, check=False)
        if res.returncode != 0:
            raise SystemExit(res.returncode)
        built = os.path.join(root, "bin", "sccache")
        pinned = mod.pin_immutable_client(built, ver, real_home)
        if not pinned:
            raise SystemExit(1)
        print(pinned)
    finally:
        shutil.rmtree(tmp_dir, ignore_errors=True)
PY
}

host_sccache="$(pinned_sccache_bin || true)"
host_ver=""
if [ -n "$host_sccache" ] && [ -x "$host_sccache" ]; then
    host_ver="$(sccache_version_of "$host_sccache")"
fi

# 3.0 Real old-version fallback check when the runner ships sccache < 0.17.0.
if [ -n "$host_sccache" ] && [ -n "$host_ver" ] && ! sccache_supports_client_side "$host_ver"; then
    h_real_old="$scratch/h_real_old"
    register_home "$h_real_old" >/dev/null
    mkdir -p "$h_real_old/.cargo/bin"
    cp -p "$host_sccache" "$h_real_old/.cargo/bin/sccache"
    env_ro="$scratch/env_ro"; : > "$env_ro"
    CRANPOSE_SCCACHE_HOME="$h_real_old" SCCACHE_DIR="$scratch/rcache_old" GITHUB_ENV="$env_ro" \
        CRANPOSE_SCCACHE_WAIT_SECS=2 bash "$start_script" >/dev/null 2>&1
    assert_eq "$(grep '^RUSTC_WRAPPER=' "$env_ro" | tail -n1)" "RUSTC_WRAPPER=" "real old sccache ($host_ver) clears RUSTC_WRAPPER in ci"
    assert_eq "$(grep '^SCCACHE_CLIENT_SIDE=' "$env_ro" | tail -n1)" "SCCACHE_CLIENT_SIDE=" "real old sccache ($host_ver) clears SCCACHE_CLIENT_SIDE in ci"
    # shellcheck disable=SC2016
    got_ro="$(env -i HOME="$h_real_old" CRANPOSE_SCCACHE_HOME="$h_real_old" PATH="$h_real_old/.cargo/bin:$base_path" \
        CRANPOSE_SCCACHE_WAIT_SECS=2 \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s|%s" "${RUSTC_WRAPPER-unset}" "${SCCACHE_CLIENT_SIDE-unset}" "${CARGO_INCREMENTAL-unset}"' _ "$common_script")"
    assert_eq "$got_ro" "unset|unset|unset" "real old sccache ($host_ver) disables local wrapper"
    printf 'start_sccache_test: real old sccache %s disabled wrapping in CI and local\n' "$host_ver"
fi

if [ -n "${CRANPOSE_TEST_REAL_SCCACHE:-}" ]; then
    real_sccache="$CRANPOSE_TEST_REAL_SCCACHE"
elif [ -n "$host_sccache" ] && [ -n "$host_ver" ] && sccache_supports_client_side "$host_ver"; then
    real_sccache="$host_sccache"
else
    real_sccache="$(provision_supported_sccache)"
fi
real_rustc="$(command -v rustc || true)"
[ -n "$real_sccache" ] && [ -x "$real_sccache" ] || { echo "FAIL: real sccache >= 0.17.0 required" >&2; exit 1; }
[ -n "$real_rustc" ] && [ -x "$real_rustc" ] || { echo "FAIL: real rustc required" >&2; exit 1; }
sysroot_rustc="$("$real_rustc" --print sysroot)/bin/rustc"
[ -x "$sysroot_rustc" ] && real_rustc="$sysroot_rustc"
real_ver="$(sccache_version_of "$real_sccache")"
if [ -z "$real_ver" ] || ! sccache_supports_client_side "$real_ver"; then
    printf 'FAIL: real compiler tests require sccache >= 0.17.0, got %s (%s)\n' "${real_ver:-unknown}" "$real_sccache" >&2
    exit 1
fi

# 3a. Stalling AF_UNIX socket against real sccache respects deadline and turns wrapping off.
h_stall="$scratch/h_stall"
sdir_stall="$(register_home "$h_stall")"
mkdir -p "$h_stall/.cargo/bin"
cp -p "$real_sccache" "$h_stall/.cargo/bin/sccache"
start_listener stall "$sdir_stall/${real_ver}.sock"
env_st="$scratch/env_st"; : > "$env_st"
t0="$(python3 -c 'import time; print(int(time.monotonic()*1000))')"
CRANPOSE_SCCACHE_HOME="$h_stall" SCCACHE_DIR="$scratch/rcache" GITHUB_ENV="$env_st" \
    CRANPOSE_SCCACHE_WAIT_SECS=1 bash "$start_script" >/dev/null 2>&1
elapsed=$(( $(python3 -c 'import time; print(int(time.monotonic()*1000))') - t0 ))
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env_st" | tail -n1)" "RUSTC_WRAPPER=" "real stall disables wrapper"
[ "$elapsed" -le 4000 ] || { printf 'FAIL: real stall took %dms\n' "$elapsed" >&2; exit 1; }

# 3b. Real daemon start, immutable client surviving source deletion, client-side
#     mode 4-CGU .rlib miss + cache hit + downstream execution.
h_real="$scratch/h_real"
sdir_real="$(register_home "$h_real")"
mkdir -p "$h_real/.cargo/bin" "$scratch/rcache" "$scratch/src" "$scratch/out" "$scratch/bin"
cp -p "$real_sccache" "$h_real/.cargo/bin/sccache"
env_r="$scratch/env_r"; : > "$env_r"
CRANPOSE_SCCACHE_HOME="$h_real" SCCACHE_DIR="$scratch/rcache" \
    SCCACHE_SERVER_UDS="/tmp/ignored-real.sock" GITHUB_ENV="$env_r" \
    CRANPOSE_SCCACHE_WAIT_SECS=15 bash "$start_script" >/dev/null
real_pinned="$h_real/.cache/cranpose/sccache-clients/${real_ver}/sccache"
real_sock="$sdir_real/${real_ver}.sock"
printf '%s\t%s\n' "$real_pinned" "$real_sock" >> "$socks_file"
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env_r" | tail -n1)" "RUSTC_WRAPPER=$real_pinned" "real start pins immutable client"
assert_eq "$(grep '^SCCACHE_CLIENT_SIDE=' "$env_r" | tail -n1)" "SCCACHE_CLIENT_SIDE=1" "real start enables client-side mode"
assert_eq "$(grep '^SCCACHE_SERVER_UDS=' "$env_r" | tail -n1)" "SCCACHE_SERVER_UDS=$real_sock" "real start uses versioned UDS"
rm -f "$h_real/.cargo/bin/sccache"

cat > "$scratch/src/lib.rs" <<'RS'
pub mod a { pub fn v() -> u32 { 20 } }
pub mod b { pub fn v() -> u32 { 22 } }
pub fn answer() -> u32 { a::v() + b::v() }
RS
export CRANPOSE_SCCACHE_HOME="$h_real" SCCACHE_DIR="$scratch/rcache" SCCACHE_SERVER_UDS="$real_sock"
export RUSTC_WRAPPER="$real_pinned" SCCACHE_CLIENT_SIDE=1
unset SCCACHE_SERVER_PORT SCCACHE_IGNORE_SERVER_IO_ERROR \
    CRANPOSE_SCCACHE_RECOVERY_ACTIVE CRANPOSE_SCCACHE_STEP_ID

compile_rlib() {
    "$real_pinned" "$real_rustc" "$scratch/src/lib.rs" --edition=2021 \
        --crate-name demo_lib --crate-type rlib --emit=dep-info,metadata,link \
        -C codegen-units=4 -C metadata=aa11 -C extra-filename=-aa11 \
        --error-format=json --json=diagnostic-rendered-ansi,artifacts \
        --out-dir "$scratch/out" 2>/dev/null
}
compile_rlib
python3 -c 'import sys; assert open(sys.argv[1], "rb").read(8) == b"!<arch>\n"' "$scratch/out/libdemo_lib-aa11.rlib"
test -s "$scratch/out/libdemo_lib-aa11.rmeta"
rm -rf -- "$scratch/out" && mkdir -p "$scratch/out"
compile_rlib
hits="$("$real_pinned" --show-stats --stats-format=json | python3 -c 'import json, sys; print(sum(json.load(sys.stdin).get("stats",{}).get("cache_hits",{}).get("counts",{}).values()))')"
[ "$hits" -ge 1 ] || { printf 'FAIL: expected real client-side cache hit, got %s\n' "$hits" >&2; exit 1; }
printf 'fn main() { assert_eq!(demo_lib::answer(), 42); }\n' > "$scratch/src/main.rs"
"$real_rustc" "$scratch/src/main.rs" --edition=2021 --extern "demo_lib=$scratch/out/libdemo_lib-aa11.rlib" -o "$scratch/bin/demo"
"$scratch/bin/demo"

# 3c. Normal compile failure while daemon lives runs once.
printf 'pub fn broken() -> u32 { missing_ident }\n' > "$scratch/src/bad.rs"
bad_count="$scratch/bad_count"; : > "$bad_count"
set +e
# shellcheck disable=SC2016
run_with_sccache_recovery bash -c 'echo x >> "$1"; "$RUSTC_WRAPPER" "$2" "$3" --edition=2021 --crate-type rlib --out-dir "$4" 2>/dev/null' \
    _ "$bad_count" "$real_rustc" "$scratch/src/bad.rs" "$scratch/out"
bad_rc=$?
set -e
[ "$bad_rc" -ne 0 ] || { echo "FAIL: broken crate unexpectedly passed" >&2; exit 1; }
assert_eq "$(wc -l < "$bad_count" | tr -d ' ')" "1" "live daemon failure runs once"

# Full-lifetime compiler probe passed to real sccache: brackets the entire
# sysroot rustc process (before spawn through after exit/archiving). Name it
# `rustc` inside its own dir because sccache identifies rustc by basename too.
mkdir -p "$scratch/tbin"
timed_rustc="$scratch/tbin/rustc"
cat > "$timed_rustc" <<'PY'
#!/usr/bin/env python3
import os, subprocess, sys, time
real_rustc = os.environ["TIMED_REAL_RUSTC"]
log_path = os.environ.get("TIMED_LOG", "")
args = sys.argv[1:]
out_dir = ""
for i, tok in enumerate(args):
    if tok == "--out-dir" and i + 1 < len(args):
        out_dir = args[i + 1]
        break
    if tok.startswith("--out-dir="):
        out_dir = tok.split("=", 1)[1]
        break
is_print = any(tok == "--print" or tok.startswith("--print=") for tok in args)
t_start = time.monotonic_ns()
rc = subprocess.run([real_rustc, *args], check=False).returncode
t_end = time.monotonic_ns()
if log_path and out_dir and not is_print:
    with open(log_path, "a", encoding="utf-8") as fh:
        fh.write(f"{os.getpid()}\t{os.getppid()}\t{t_start}\t{t_end}\t{out_dir}\t{rc}\n")
        fh.flush()
raise SystemExit(rc)
PY
chmod +x "$timed_rustc"

pm_dir="$scratch/pm"; mkdir -p "$pm_dir"
cat > "$scratch/src/gate_pm.rs" <<'RS'
extern crate proc_macro;
use proc_macro::TokenStream;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};
#[proc_macro]
pub fn emit(_: TokenStream) -> TokenStream {
    let has_out = std::env::args().any(|a| a == "--out-dir" || a.starts_with("--out-dir="));
    if has_out {
        if let Ok(sf) = std::env::var("PM_STARTED") {
            let p = PathBuf::from(&sf);
            if !p.exists() {
                let _ = fs::write(&p, format!("{}\n", std::process::id()));
            }
        }
        if let Ok(wf) = std::env::var("PM_WAIT_FOR") {
            let p = PathBuf::from(wf);
            let dl = Instant::now() + Duration::from_secs(15);
            while !p.exists() && Instant::now() < dl {
                thread::sleep(Duration::from_millis(10));
            }
        }
        let ms: u64 = std::env::var("PM_DELAY_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
        if ms > 0 { thread::sleep(Duration::from_millis(ms)); }
    }
    "pub mod m1 { pub fn v() -> u32 { 19 } } pub mod m2 { pub fn v() -> u32 { 23 } } pub fn answer() -> u32 { m1::v() + m2::v() }".parse().unwrap()
}
RS
"$real_rustc" "$scratch/src/gate_pm.rs" --edition=2021 --crate-name gate_pm --crate-type proc-macro --out-dir "$pm_dir"
pm_lib="$(find "$pm_dir" -maxdepth 1 -type f \( -name 'libgate_pm.so' -o -name 'libgate_pm.dylib' \) | sed -n '1p')"
printf 'gate_pm::emit!();\n' > "$scratch/src/gated.rs"

assert_no_overlap() {
    local log_file="$1" min_count="$2"
    python3 -c '
import sys
rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    if not line.strip():
        continue
    pid, ppid, s, e, out_d, rc = line.strip().split("\t")
    rows.append((int(pid), int(ppid), int(s), int(e), out_d, int(rc)))
min_n = int(sys.argv[2])
assert len(rows) >= min_n, f"expected >= {min_n} compiler runs, got {rows}"
rows.sort(key=lambda r: r[2])
for a, b in zip(rows, rows[1:]):
    if a[4] == b[4]:
        assert a[3] <= b[2], f"OVERLAP in {a[4]}: pid {a[0]} [{a[2]},{a[3]}] vs pid {b[0]} [{b[2]},{b[3]}]"
' "$log_file" "$min_count"
}

# 3d. SIGKILL the REAL sccache daemon mid-compile during a REAL wrapped compile:
#     under SCCACHE_CLIENT_SIDE=1 only one compiler executes (owned by the CLI,
#     zero daemon-side orphan, zero EOF fallback overlap).
out_k="$scratch/out_kill"; log_k="$scratch/kill.log"; mkdir -p "$out_k"
dpid="$(find_unix_listener_pid "$real_sock")"
[ -n "$dpid" ] || { echo "FAIL: could not locate isolated sccache daemon pid" >&2; exit 1; }
TIMED_REAL_RUSTC="$real_rustc" TIMED_LOG="$log_k" \
    PM_STARTED="$scratch/k.started" PM_WAIT_FOR="$scratch/k.killed" PM_DELAY_MS=200 \
    "$real_pinned" "$timed_rustc" "$scratch/src/gated.rs" --edition=2021 \
    --crate-name kill_demo --crate-type rlib --emit=dep-info,metadata,link \
    -C codegen-units=4 --extern "gate_pm=$pm_lib" \
    --error-format=json --json=diagnostic-rendered-ansi,artifacts \
    --out-dir "$out_k" 2>/dev/null &
cpid=$!
for ((i = 0; i < 200; i++)); do [ -f "$scratch/k.started" ] && break; kill -0 "$cpid" 2>/dev/null || break; sleep 0.02; done
[ -f "$scratch/k.started" ] || { wait "$cpid" || true; echo "FAIL: wrapped compile never started" >&2; exit 1; }
kill -9 "$dpid"
for ((i = 0; i < 100; i++)); do kill -0 "$dpid" 2>/dev/null || break; sleep 0.01; done
: > "$scratch/k.killed"
wait "$cpid"
assert_eq "$(wc -l < "$log_k" | tr -d ' ')" "1" "mid-compile SIGKILL runs exactly one compiler"
assert_eq "$(cut -f2 "$log_k")" "$cpid" "compiler owned by sccache client, not daemon"
assert_no_overlap "$log_k" 1
python3 -c 'import sys; assert open(sys.argv[1], "rb").read(8) == b"!<arch>\n"' "$out_k/libkill_demo.rlib"
printf 'fn main() { assert_eq!(kill_demo::answer(), 42); }\n' > "$scratch/src/use_kill.rs"
"$real_rustc" "$scratch/src/use_kill.rs" --edition=2021 -L "dependency=$pm_dir" --extern "kill_demo=$out_k/libkill_demo.rlib" -o "$scratch/bin/use_kill"
"$scratch/bin/use_kill"

# 3e. Step-level daemon-loss recovery on a REAL wrapped sccache failing path
#     with a signal-driven barrier held across the failed step AND alive check:
#     the barrier opens only after run_with_sccache_recovery invokes
#     `sccache_probe.py wait-compilers` and that drain stays blocked while the
#     first compiler is still alive. Removing or short-circuiting the drain
#     causes this test to fail immediately.
"$real_pinned" --start-server >/dev/null
dpid2="$(find_unix_listener_pid "$real_sock")"
[ -n "$dpid2" ] || { echo "FAIL: could not locate restarted daemon pid" >&2; exit 1; }
out_rec="$scratch/out_rec"; log_rec="$scratch/rec.log"; attempts="$scratch/rec_attempts"
mkdir -p "$out_rec"; : > "$attempts"

real_py3="$(command -v python3)"
drain_watch_bin="$scratch/drain_watch_bin"
mkdir -p "$drain_watch_bin"
cat > "$drain_watch_bin/python3" <<'SH'
#!/bin/sh
case "${1:-}" in
    *sccache_probe.py)
        if [ "${2:-}" = "wait-compilers" ] && [ -n "${DRAIN_SIGNAL_FILE:-}" ]; then
            printf '%s\n' "$$" > "${DRAIN_SIGNAL_FILE}.tmp.$$"
            mv -f "${DRAIN_SIGNAL_FILE}.tmp.$$" "$DRAIN_SIGNAL_FILE"
        fi
        ;;
esac
exec "$REAL_PYTHON3" "$@"
SH
chmod +x "$drain_watch_bin/python3"

cat > "$scratch/rec_step.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
echo "${RUSTC_WRAPPER-unset}|${SCCACHE_CLIENT_SIDE-unset}" >> "$REC_ATTEMPTS"
if [ -n "${RUSTC_WRAPPER:-}" ]; then
    printf '%s\n' "$$" > "$SCRATCH/r.step_pid"
    PM_STARTED="$SCRATCH/r.started" PM_WAIT_FOR="$SCRATCH/r.release" \
        "$RUSTC_WRAPPER" "$TIMED_RUSTC" "$SCRATCH/src/gated.rs" --edition=2021 \
        --crate-name rec_demo --crate-type rlib --emit=dep-info,metadata,link \
        -C codegen-units=4 --extern "gate_pm=$PM_LIB" --out-dir "$OUT_REC" </dev/null >/dev/null 2>&1 &
    for ((i = 0; i < 200; i++)); do [ -f "$SCRATCH/r.started" ] && break; sleep 0.02; done
    [ -f "$SCRATCH/r.started" ] || exit 91
    kill -9 "$DPID2"
    for ((i = 0; i < 100; i++)); do kill -0 "$DPID2" 2>/dev/null || break; sleep 0.01; done
    # One-shot socket drops StorageHandshake on a second real sccache compile, then unlinks.
    "$REAL_PYTHON3" -c 'import subprocess, sys; subprocess.Popen([sys.executable, *sys.argv[1:]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)' \
        "$SCRATCH/sock_server.py" drop_once "$SCCACHE_SERVER_UDS" "$SCRATCH/drop.ready"
    for ((i = 0; i < 100; i++)); do [ -f "$SCRATCH/drop.ready" ] && break; sleep 0.01; done
    rc=0
    "$RUSTC_WRAPPER" "$TIMED_RUSTC" "$SCRATCH/src/lib.rs" --edition=2021 \
        --crate-name rec_peer --crate-type rlib --out-dir "$OUT_REC" </dev/null >/dev/null 2>&1 || rc=$?
    printf '%s\n' "$rc" > "$SCRATCH/r.step_failed"
    exit "$rc"
fi
"$TIMED_RUSTC" "$SCRATCH/src/gated.rs" --edition=2021 \
    --crate-name rec_demo --crate-type rlib --emit=dep-info,metadata,link \
    -C codegen-units=4 --extern "gate_pm=$PM_LIB" --out-dir "$OUT_REC"
SH
chmod +x "$scratch/rec_step.sh"

barrier_pid="$("$real_py3" -c 'import subprocess, sys; p=subprocess.Popen([sys.executable, "-c", sys.argv[1], *sys.argv[2:]], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True); print(p.pid)' '
import os, sys, time
scratch, attempts_path = sys.argv[1], sys.argv[2]
step_pid_f = os.path.join(scratch, "r.step_pid")
step_fail_f = os.path.join(scratch, "r.step_failed")
started_f = os.path.join(scratch, "r.started")
signal_f = os.path.join(scratch, "r.drain_signal")
release_f = os.path.join(scratch, "r.release")
release_ns_f = os.path.join(scratch, "r.release_ns")
ok_f = os.path.join(scratch, "r.barrier_ok")

def pid_alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True

def attempt_count():
    try:
        with open(attempts_path, encoding="utf-8") as fh:
            return sum(1 for line in fh if line.strip())
    except OSError:
        return 0

deadline = time.monotonic() + 12.0
status = "timeout_no_drain_signal"
try:
    while time.monotonic() < deadline:
        if not os.path.isfile(signal_f) and attempt_count() >= 2:
            time.sleep(0.05)
            status = "no_drain_rerun_before_signal"
            break
        if os.path.isfile(signal_f) and os.path.isfile(step_fail_f) and os.path.isfile(step_pid_f) and os.path.isfile(started_f):
            step_pid = int(open(step_pid_f, encoding="utf-8").read().strip())
            rustc_pid = int(open(started_f, encoding="utf-8").read().strip())
            wait_pid = int(open(signal_f, encoding="utf-8").read().strip())
            if pid_alive(step_pid):
                status = f"drain_before_step_exit={step_pid}"
                break
            # Confirm wait-compilers stays blocked across multiple 50ms polls.
            time.sleep(0.15)
            att = attempt_count()
            if att != 1:
                status = f"early_rerun_attempts={att}"
            elif not pid_alive(wait_pid):
                status = f"wait_exited_early={wait_pid}"
            elif not pid_alive(rustc_pid):
                status = f"compiler_died_early={rustc_pid}"
            else:
                status = "ok"
            break
        time.sleep(0.01)
finally:
    with open(release_ns_f, "w", encoding="utf-8") as fh:
        fh.write(f"{time.monotonic_ns()}\n")
    with open(ok_f, "w", encoding="utf-8") as fh:
        fh.write(f"{status}\n")
    open(release_f, "w", encoding="utf-8").close()
' "$scratch" "$attempts")"
printf '%s\n' "$barrier_pid" >> "$pids_file"

PATH="$drain_watch_bin:$PATH" REAL_PYTHON3="$real_py3" DRAIN_SIGNAL_FILE="$scratch/r.drain_signal" \
    CRANPOSE_SCCACHE_STEP_DIR="$out_rec" TIMED_REAL_RUSTC="$real_rustc" TIMED_RUSTC="$timed_rustc" \
    TIMED_LOG="$log_rec" \
    REC_ATTEMPTS="$attempts" SCRATCH="$scratch" PM_LIB="$pm_lib" OUT_REC="$out_rec" DPID2="$dpid2" \
    run_with_sccache_recovery "$scratch/rec_step.sh" 2>/dev/null

for ((i = 0; i < 100; i++)); do [ -f "$scratch/r.barrier_ok" ] && break; sleep 0.01; done
assert_eq "$(cat "$scratch/r.barrier_ok")" "ok" "barrier opened only on wait-compilers drain signal"
assert_eq "$(wc -l < "$attempts" | tr -d ' ')" "2" "real wrapped failure reruns once"
assert_eq "$(sed -n '2p' "$attempts")" "unset|unset" "rerun clears wrapper and client-side var"
"$real_py3" - "$log_rec" "$scratch/r.release_ns" "$out_rec" <<'PY'
import sys
rows = []
for line in open(sys.argv[1], encoding="utf-8"):
    if not line.strip():
        continue
    pid, ppid, s, e, out_d, rc = line.strip().split("\t")
    rows.append((int(pid), int(ppid), int(s), int(e), out_d, int(rc)))
release_ns = int(open(sys.argv[2], encoding="utf-8").read().strip())
target_out = sys.argv[3]
same = sorted((r for r in rows if r[4] == target_out), key=lambda r: r[2])
assert len(same) == 2, f"expected 2 compilers in {target_out}, got {same}"
first, second = same
assert first[2] < release_ns <= first[3], (
    f"first compiler [{first[2]}, {first[3]}] did not span barrier release {release_ns}"
)
assert first[3] <= second[2], (
    f"OVERLAP in {target_out}: first end {first[3]} > second start {second[2]}"
)
PY
"$real_py3" -c 'import sys; assert open(sys.argv[1], "rb").read(8) == b"!<arch>\n"' "$out_rec/librec_demo.rlib"
printf 'fn main() { assert_eq!(rec_demo::answer(), 42); }\n' > "$scratch/src/use_rec.rs"
"$real_rustc" "$scratch/src/use_rec.rs" --edition=2021 -L "dependency=$pm_dir" --extern "rec_demo=$out_rec/librec_demo.rlib" -o "$scratch/bin/use_rec"
"$scratch/bin/use_rec"

# 3f. Fail-closed drain timeout: refuses unwrapped rerun while a real rustc is held on a barrier.
out_to="$scratch/out_to"; mkdir -p "$out_to"
to_attempts="$scratch/to_attempts"; to_pid="$scratch/to.pid"; : > "$to_attempts"
set +e
# shellcheck disable=SC2016
CRANPOSE_SCCACHE_STEP_DIR="$out_to" CRANPOSE_SCCACHE_DRAIN_SECS=0.2 \
    PM_STARTED="$scratch/to.started" PM_WAIT_FOR="$scratch/to.release" \
    run_with_sccache_recovery bash -c \
    'echo x >> "$1"; "$2" "$3" --edition=2021 --crate-name to_demo --crate-type rlib --extern "gate_pm=$4" --out-dir "$5" </dev/null >/dev/null 2>&1 & echo $! > "$6"; for ((i=0;i<200;i++)); do [ -f "$7" ] && break; sleep 0.01; done; exit 2' \
    _ "$to_attempts" "$real_rustc" "$scratch/src/gated.rs" "$pm_lib" "$out_to" "$to_pid" "$scratch/to.started" 2>/dev/null
to_rc=$?
set -e
assert_eq "$to_rc" "2" "drain timeout keeps original exit code"
assert_eq "$(wc -l < "$to_attempts" | tr -d ' ')" "1" "drain timeout refuses rerun"
: > "$scratch/to.release"
if [ -f "$to_pid" ]; then
    tpid="$(cat "$to_pid")"
    for ((i = 0; i < 100; i++)); do kill -0 "$tpid" 2>/dev/null || break; sleep 0.05; done
fi

echo "start_sccache_test: all scenarios passed (real sccache $real_ver)"
