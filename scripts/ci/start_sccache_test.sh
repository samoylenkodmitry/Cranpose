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

assert_contains() {
    case "$1" in
        *"$2"*) ;;
        *) printf 'FAIL (%s): expected %q in %q\n' "$3" "$2" "$1" >&2; exit 1 ;;
    esac
}

sock_dir_for_home() {
    python3 -c 'import os, sys, zlib; d=f"/tmp/cranpose-sccache-{os.geteuid()}-{zlib.crc32(sys.argv[1].encode()):08x}"; print(d)' "$1"
}

register_home() {
    local d
    d="$(sock_dir_for_home "$1")"
    printf '%s\n' "$d" >> "$sock_dirs_file"
    printf '%s\n' "$d"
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
        held.append(conn) if mode == "stall" else conn.close()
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

# 1. Synthetic empty JSON stats with no daemon (and stale socket) turn wrapping
#    off in both CI and local builds without forcing CARGO_INCREMENTAL=0.
h1="$scratch/h1"
sdir1="$(register_home "$h1")"
make_fake_sccache "$h1/.cargo/bin/sccache" "0.17.0"
mkdir -p "$sdir1" && chmod 0700 "$sdir1"
python3 -c 'import socket, sys; s=socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); s.bind(sys.argv[1]); s.close()' "$sdir1/0.17.0.sock"
env1="$scratch/env1"; : > "$env1"
env -i HOME="$h1" CRANPOSE_SCCACHE_HOME="$h1" PATH="$h1/.cargo/bin:$base_path" \
    GITHUB_ENV="$env1" CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_MODE=no_start \
    bash "$start_script" >/dev/null 2>&1
assert_contains "$(cat "$env1")" "RUSTC_WRAPPER=" "ci disables wrapper on stale socket"
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env1" | tail -n1)" "RUSTC_WRAPPER=" "ci clears RUSTC_WRAPPER"

# shellcheck disable=SC2016
got1="$(env -i HOME="$h1" CRANPOSE_SCCACHE_HOME="$h1" PATH="$h1/.cargo/bin:$base_path" \
    CRANPOSE_SCCACHE_WAIT_SECS=1 FAKE_MODE=no_start \
    bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s|%s" "${RUSTC_WRAPPER-unset}" "${CARGO_INCREMENTAL-unset}"' _ "$common_script")"
assert_eq "$got1" "unset|unset" "local fails closed on synthetic stats"

# 2. Immutable per-version client copy + version-derived socket ignore inherited
#    endpoint overrides and split 0.17.0 vs 0.20.0; version mismatch and empty
#    versions disable wrapping in both local and CI.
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
assert_eq "$(grep '^SCCACHE_SERVER_UDS=' "$env2" | tail -n1)" "SCCACHE_SERVER_UDS=$sdir2/0.17.0.sock" "ci ignores inherited UDS"
assert_eq "$(grep '^SCCACHE_SERVER_PORT=' "$env2" | tail -n1)" "SCCACHE_SERVER_PORT=" "ci clears inherited port"
assert_eq "$(grep '^SCCACHE_IGNORE_SERVER_IO_ERROR=' "$env2" | tail -n1)" "SCCACHE_IGNORE_SERVER_IO_ERROR=" "ci clears IO error flag"
[ ! -L "$pinned_017" ] && [ -x "$pinned_017" ] || { echo "FAIL: pinned client must be regular executable copy" >&2; exit 1; }
[ ! -s "$log2" ] || { echo "FAIL: must never call --stop-server" >&2; exit 1; }

# Overwriting ~/.cargo/bin/sccache with 0.20.0 leaves pinned 0.17.0 intact and
# isolates 0.20.0 onto its own binary copy and socket.
make_fake_sccache "$h2/.cargo/bin/sccache" "0.20.0"
assert_eq "$("$pinned_017" --version)" "sccache 0.17.0" "upgrade leaves pinned 0.17.0 immutable"
# shellcheck disable=SC2016
got_020="$(env -i HOME="$h2" CRANPOSE_SCCACHE_HOME="$h2" PATH="$h2/.cargo/bin:$base_path" \
    SCCACHE_SERVER_UDS="$sdir2/0.17.0.sock" \
    bash -c '. "$1"; enable_local_sccache; printf "%s|%s|%s" "$RUSTC_WRAPPER" "$SCCACHE_SERVER_UDS" "$CARGO_INCREMENTAL"' _ "$common_script")"
assert_eq "$got_020" "$h2/.cache/cranpose/sccache-clients/0.20.0/sccache|$sdir2/0.20.0.sock|0" "0.20.0 gets own copy and socket"

# Mismatched live server, empty server version, empty client version all disable wrapping.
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
env3="$scratch/env3"; : > "$env3"
env -i HOME="$h3" CRANPOSE_SCCACHE_HOME="$h3" PATH="$h3/.cargo/bin:$base_path" \
    GITHUB_ENV="$env3" CRANPOSE_SCCACHE_WAIT_SECS=1 bash "$start_script" >/dev/null 2>&1
assert_eq "$(grep '^RUSTC_WRAPPER=' "$env3" | tail -n1)" "RUSTC_WRAPPER=" "ci disables wrapper on version mismatch"

# Custom non-sccache wrapper stays untouched.
# shellcheck disable=SC2016
got_custom="$(env -i HOME="$h3" CRANPOSE_SCCACHE_HOME="$h3" RUSTC_WRAPPER=/custom/wrap PATH="$base_path" \
    bash -c '. "$1"; enable_local_sccache; printf "%s" "$RUSTC_WRAPPER"' _ "$common_script")"
assert_eq "$got_custom" "/custom/wrap" "custom wrapper untouched"

# 3. Real sccache + real rustc: stalling socket deadline, versioned immutable
#    copy, pipelined 4-CGU .rlib miss+hit, downstream link/run and strict
#    all-pairs compiler non-overlap check on step-level daemon-loss rerun.
# shellcheck disable=SC1090
. "$common_script"
real_sccache="${CRANPOSE_TEST_REAL_SCCACHE:-$(pinned_sccache_bin || true)}"
real_rustc="$(command -v rustc || true)"
[ -n "$real_sccache" ] && [ -x "$real_sccache" ] || { echo "FAIL: real sccache required" >&2; exit 1; }
[ -n "$real_rustc" ] && [ -x "$real_rustc" ] || { echo "FAIL: real rustc required" >&2; exit 1; }
real_ver="$("$real_sccache" --version | awk 'NR == 1 && $1 == "sccache" { print $2; exit }')"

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

# 3b. Real daemon start, immutable client copy surviving binary replacement,
#     and real 4-CGU .rlib miss + cache hit + downstream execution.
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
assert_eq "$(grep '^SCCACHE_SERVER_UDS=' "$env_r" | tail -n1)" "SCCACHE_SERVER_UDS=$real_sock" "real start uses versioned UDS"
rm -f "$h_real/.cargo/bin/sccache"

cat > "$scratch/src/lib.rs" <<'RS'
pub mod a { pub fn v() -> u32 { 20 } }
pub mod b { pub fn v() -> u32 { 22 } }
pub fn answer() -> u32 { a::v() + b::v() }
RS
compile_rlib() {
    "$real_pinned" "$real_rustc" "$scratch/src/lib.rs" --edition=2021 \
        --crate-name demo_lib --crate-type rlib --emit=dep-info,metadata,link \
        -C codegen-units=4 -C metadata=aa11 -C extra-filename=-aa11 \
        --error-format=json --json=diagnostic-rendered-ansi,artifacts \
        --out-dir "$scratch/out" 2>/dev/null
}
export CRANPOSE_SCCACHE_HOME="$h_real" SCCACHE_DIR="$scratch/rcache" SCCACHE_SERVER_UDS="$real_sock"
export RUSTC_WRAPPER="$real_pinned"
unset SCCACHE_SERVER_PORT SCCACHE_IGNORE_SERVER_IO_ERROR

compile_rlib
python3 -c 'import sys; assert open(sys.argv[1], "rb").read(8) == b"!<arch>\n"' "$scratch/out/libdemo_lib-aa11.rlib"
test -s "$scratch/out/libdemo_lib-aa11.rmeta"
rm -rf -- "$scratch/out" && mkdir -p "$scratch/out"
compile_rlib
hits="$("$real_pinned" --show-stats --stats-format=json | python3 -c 'import json, sys; print(sum(json.load(sys.stdin).get("stats",{}).get("cache_hits",{}).get("counts",{}).values()))')"
[ "$hits" -ge 1 ] || { printf 'FAIL: expected real cache hit, got %s\n' "$hits" >&2; exit 1; }
printf 'fn main() { assert_eq!(demo_lib::answer(), 42); }\n' > "$scratch/src/main.rs"
"$real_rustc" "$scratch/src/main.rs" --edition=2021 --extern "demo_lib=$scratch/out/libdemo_lib-aa11.rlib" -o "$scratch/bin/demo"
"$scratch/bin/demo"

# 3c. Normal compile failure while the daemon lives is NOT rerun.
cat > "$scratch/src/bad.rs" <<'RS'
pub fn broken() -> u32 { missing_ident }
RS
bad_count="$scratch/bad_count"; : > "$bad_count"
set +e
# shellcheck disable=SC2016
run_with_sccache_recovery bash -c 'echo x >> "$1"; "$RUSTC_WRAPPER" "$2" "$3" --edition=2021 --crate-type rlib --out-dir "$4" 2>/dev/null' \
    _ "$bad_count" "$real_rustc" "$scratch/src/bad.rs" "$scratch/out"
bad_rc=$?
set -e
[ "$bad_rc" -ne 0 ] || { echo "FAIL: broken crate unexpectedly passed" >&2; exit 1; }
assert_eq "$(wc -l < "$bad_count" | tr -d ' ')" "1" "live daemon failure runs once"

# 3d. Step-level daemon loss with real rustc + proc-macro interval tracker:
#     fails if ANY two rustc invocations ever overlap in the same output dir.
#     (Note: upstream sccache v0.17.0/v0.20.0 src/commands.rs:505 hard-codes an
#     unconditional EOF fallback after CompileStarted; here the daemon stops
#     answering before the step exits non-zero while an active real rustc from
#     attempt 1 is still writing $out_rec, proving the step waits it out and
#     reruns once unwrapped with zero overlap.)
pm_dir="$scratch/pm"; out_rec="$scratch/out_rec"; rec_log="$scratch/rec.log"
mkdir -p "$pm_dir" "$out_rec"
cat > "$scratch/src/track_pm.rs" <<'RS'
extern crate proc_macro;
use proc_macro::TokenStream;
use std::fs::OpenOptions;
use std::io::Write;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
fn ns() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos() }
#[proc_macro]
pub fn emit(_: TokenStream) -> TokenStream {
    let t0 = ns();
    let delay: u64 = std::env::var("TRACK_DELAY_MS").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    if delay > 0 { thread::sleep(Duration::from_millis(delay)); }
    let t1 = ns();
    if let Ok(pf) = std::env::var("TRACK_PPID_FILE") {
        let _ = std::fs::write(pf, format!("{}\n", std::os::unix::process::parent_id()));
    }
    let log = std::env::var("TRACK_LOG").unwrap();
    let mut fh = OpenOptions::new().create(true).append(true).open(log).unwrap();
    writeln!(fh, "{}\t{t0}\t{t1}", std::process::id()).unwrap();
    "pub mod m1 { pub fn v() -> u32 { 19 } } pub mod m2 { pub fn v() -> u32 { 23 } } pub fn answer() -> u32 { m1::v() + m2::v() }".parse().unwrap()
}
RS
"$real_rustc" "$scratch/src/track_pm.rs" --edition=2021 --crate-name track_pm --crate-type proc-macro --out-dir "$pm_dir"
pm_lib="$(find "$pm_dir" -maxdepth 1 -type f \( -name 'libtrack_pm.so' -o -name 'libtrack_pm.dylib' \) | sed -n '1p')"
printf 'track_pm::emit!();\n' > "$scratch/src/rec.rs"

# Capture the isolated daemon PID from a real wrapped compile before killing it.
daemon_pid_file="$scratch/daemon.pid"
TRACK_LOG="$scratch/probe.log" TRACK_PPID_FILE="$daemon_pid_file" \
    "$real_pinned" "$real_rustc" "$scratch/src/rec.rs" --edition=2021 --crate-name probe_pid \
    --crate-type rlib --emit=dep-info,metadata,link --extern "track_pm=$pm_lib" \
    --out-dir "$scratch/out" >/dev/null 2>&1
daemon_pid="$(tr -d '[:space:]' < "$daemon_pid_file")"
case "$(ps -p "$daemon_pid" -o comm= 2>/dev/null || true)" in
    *sccache*) ;;
    *) echo "FAIL: unexpected daemon pid $daemon_pid" >&2; exit 1 ;;
esac

attempts="$scratch/rec_attempts"; : > "$attempts"
cat > "$scratch/rec_step.sh" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
echo "${RUSTC_WRAPPER-unset}" >> "$REC_ATTEMPTS"
if [ -n "${RUSTC_WRAPPER:-}" ]; then
    # Start a lingering real rustc owned by this step (carrying CRANPOSE_SCCACHE_STEP_ID),
    # SIGKILL the real sccache daemon (leaving a stale .sock behind), and exit with code 2.
    TRACK_DELAY_MS=350 "$REAL_RUSTC" "$REC_SRC" --edition=2021 --crate-name rec_demo \
        --crate-type rlib --emit=dep-info,metadata,link -C codegen-units=4 \
        --extern "track_pm=$PM_LIB" --out-dir "$OUT_REC" >/dev/null 2>&1 &
    sleep 0.05
    kill -9 "$DAEMON_PID" 2>/dev/null || true
    for ((i = 0; i < 100; i++)); do kill -0 "$DAEMON_PID" 2>/dev/null || break; sleep 0.01; done
    exit 2
fi
"$REAL_RUSTC" "$REC_SRC" --edition=2021 --crate-name rec_demo \
    --crate-type rlib --emit=dep-info,metadata,link -C codegen-units=4 \
    --extern "track_pm=$PM_LIB" --out-dir "$OUT_REC"
SH
chmod +x "$scratch/rec_step.sh"

CRANPOSE_SCCACHE_STEP_DIR="$out_rec" TRACK_LOG="$rec_log" REC_ATTEMPTS="$attempts" \
    DAEMON_PID="$daemon_pid" REAL_RUSTC="$real_rustc" REC_SRC="$scratch/src/rec.rs" \
    PM_LIB="$pm_lib" OUT_REC="$out_rec" \
    run_with_sccache_recovery "$scratch/rec_step.sh" 2>/dev/null

assert_eq "$(wc -l < "$attempts" | tr -d ' ')" "2" "daemon loss reruns step exactly once"
assert_eq "$(sed -n '2p' "$attempts")" "unset" "rerun executes without RUSTC_WRAPPER"
python3 -c '
import sys
rows = [tuple(map(int, line.split("\t"))) for line in open(sys.argv[1]) if line.strip()]
assert len(rows) == 2, f"expected 2 compiler invocations, got {rows}"
rows.sort(key=lambda r: r[1])
for (p1, s1, e1), (p2, s2, e2) in zip(rows, rows[1:]):
    assert e1 <= s2, f"overlapping compilers in one output dir: pid {p1} [{s1},{e1}] vs pid {p2} [{s2},{e2}]"
' "$rec_log"
python3 -c 'import sys; assert open(sys.argv[1], "rb").read(8) == b"!<arch>\n"' "$out_rec/librec_demo.rlib"
printf 'fn main() { assert_eq!(rec_demo::answer(), 42); }\n' > "$scratch/src/use_rec.rs"
"$real_rustc" "$scratch/src/use_rec.rs" --edition=2021 -L "dependency=$pm_dir" --extern "rec_demo=$out_rec/librec_demo.rlib" -o "$scratch/bin/use_rec"
"$scratch/bin/use_rec"

# 3e. Fail-closed drain timeout: refuses unwrapped rerun while a real rustc still runs.
out_to="$scratch/out_to"; mkdir -p "$out_to"
to_attempts="$scratch/to_attempts"; to_pid="$scratch/to.pid"; : > "$to_attempts"
set +e
# shellcheck disable=SC2016
CRANPOSE_SCCACHE_STEP_DIR="$out_to" CRANPOSE_SCCACHE_DRAIN_SECS=0.15 \
    TRACK_LOG="$scratch/to.log" TRACK_DELAY_MS=500 \
    run_with_sccache_recovery bash -c \
    'echo x >> "$1"; "$2" "$3" --edition=2021 --crate-name to_demo --crate-type rlib --extern "track_pm=$4" --out-dir "$5" >/dev/null 2>&1 & echo $! > "$6"; exit 2' \
    _ "$to_attempts" "$real_rustc" "$scratch/src/rec.rs" "$pm_lib" "$out_to" "$to_pid" 2>/dev/null
to_rc=$?
set -e
assert_eq "$to_rc" "2" "drain timeout keeps original exit code"
assert_eq "$(wc -l < "$to_attempts" | tr -d ' ')" "1" "drain timeout refuses rerun"
if [ -f "$to_pid" ]; then
    tpid="$(cat "$to_pid")"
    for ((i = 0; i < 100; i++)); do kill -0 "$tpid" 2>/dev/null || break; sleep 0.05; done
fi

echo "start_sccache_test: all scenarios passed (real sccache $real_ver)"
