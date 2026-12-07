#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
start_script="$script_dir/start_sccache.sh"
common_script="$script_dir/../dev_build_common.sh"

scratch="$(mktemp -d)"
cleanup() {
    rm -rf -- "$scratch"
}
trap cleanup EXIT

make_fake_sccache() {
    local path="$1"
    local version="$2"
    local fail_stats_unless_match="${3:-0}"
    mkdir -p "$(dirname "$path")"
    {
        printf '#!/usr/bin/env bash\n'
        printf 'set -euo pipefail\n'
        printf 'version=%q\n' "$version"
        printf 'fail_stats_unless_match=%q\n' "$fail_stats_unless_match"
        cat <<'SH'
state_file="$FAKE_SCCACHE_STATE"
case "${1:-}" in
    --version)
        printf 'sccache %s\n' "$version"
        ;;
    --start-server)
        if [ -f "$state_file" ]; then
            exit 1
        fi
        printf '%s\t%s\n' "$version" "${SCCACHE_DIR:-default}" > "$state_file"
        ;;
    --stop-server)
        echo "STOP_CALLED" >> "$FAKE_SCCACHE_LOG"
        exit 99
        ;;
    --show-stats)
        [ -f "$state_file" ] || exit 1
        IFS=$'\t' read -r srv_ver srv_dir < "$state_file"
        if [ "$fail_stats_unless_match" = "1" ] && [ "$srv_ver" != "$version" ]; then
            exit 2
        fi
        printf '{"version":"%s","cache_location":"Local disk: \\"%s\\""}\n' "$srv_ver" "$srv_dir"
        ;;
    *)
        printf 'unknown arg: %s\n' "${1:-}" >&2
        exit 1
        ;;
esac
SH
    } > "$path"
    chmod +x "$path"
}

assert_eq() {
    local got="$1" want="$2" label="$3"
    if [ "$got" != "$want" ]; then
        printf 'FAIL (%s): got=%q want=%q\n' "$label" "$got" "$want" >&2
        exit 1
    fi
}

fake_home="$scratch/home"
cargo_bin="$fake_home/.cargo/bin"
brew_bin="$scratch/brew/bin"
base_path="/usr/bin:/bin"
py_bin="$scratch/pybin"
mkdir -p "$py_bin"
ln -s "$(command -v python3)" "$py_bin/python3"
test_path="$brew_bin:$cargo_bin:$py_bin:$base_path"

make_fake_sccache "$cargo_bin/sccache" "0.17.0"
make_fake_sccache "$brew_bin/sccache" "0.20.0"

# 1. enable_local_sccache prefers ~/.cargo/bin/sccache (0.17.0) even when
#    a newer Homebrew binary (0.20.0) sits earlier on PATH.
state1="$scratch/state1"
log1="$scratch/log1"
# shellcheck disable=SC2016
got_wrapper="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache1" \
        FAKE_SCCACHE_STATE="$state1" FAKE_SCCACHE_LOG="$log1" \
        bash -c '. "$1"; enable_local_sccache; printf "%s|%s" "${RUSTC_WRAPPER:-}" "${CARGO_INCREMENTAL:-}"' \
        _ "$common_script"
)"
assert_eq "$got_wrapper" "$cargo_bin/sccache|0" "local prefers cargo sccache"
assert_eq "$(cut -f1 "$state1")" "0.17.0" "local starts 0.17.0 server"

# 2. start_sccache.sh switches to the matching 0.20.0 client when a foreign
#    0.20.0 daemon already holds the port, without stopping it or exporting
#    SCCACHE_IGNORE_SERVER_IO_ERROR.
state2="$scratch/state2"
env2="$scratch/env2"
log2="$scratch/log2"
printf '0.20.0\t/foreign/cache\n' > "$state2"
: > "$env2"
out2="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache2" GITHUB_ENV="$env2" \
        CRANPOSE_SCCACHE_WAIT_SECS=2 \
        FAKE_SCCACHE_STATE="$state2" FAKE_SCCACHE_LOG="$log2" \
        bash "$start_script" 2>&1
)"
assert_eq "$(cat "$env2")" "RUSTC_WRAPPER=$brew_bin/sccache" "ci selects matching 0.20.0 client"
if grep -q "SCCACHE_IGNORE_SERVER_IO_ERROR" "$env2"; then
    echo "FAIL: start_sccache.sh must not export SCCACHE_IGNORE_SERVER_IO_ERROR" >&2
    exit 1
fi
if [ -s "$log2" ]; then
    echo "FAIL: start_sccache.sh must never call --stop-server" >&2
    exit 1
fi
case "$out2" in
    *"sccache 0.20.0"*) ;;
    *) printf 'FAIL: expected 0.20.0 version output, got: %s\n' "$out2" >&2; exit 1 ;;
esac

# 3. start_sccache.sh still discovers a 0.20.0 daemon even if 0.17.0 fails
#    to decode `--show-stats`.
cargo_strict="$scratch/home_strict/.cargo/bin"
make_fake_sccache "$cargo_strict/sccache" "0.17.0" "1"
state3="$scratch/state3"
env3="$scratch/env3"
log3="$scratch/log3"
printf '0.20.0\t/foreign/cache\n' > "$state3"
: > "$env3"
env -i HOME="$scratch/home_strict" CRANPOSE_SCCACHE_HOME="$scratch/home_strict" \
    PATH="$brew_bin:$cargo_strict:$py_bin:$base_path" SCCACHE_DIR="$scratch/cache3" \
    GITHUB_ENV="$env3" CRANPOSE_SCCACHE_WAIT_SECS=2 \
    FAKE_SCCACHE_STATE="$state3" FAKE_SCCACHE_LOG="$log3" \
    bash "$start_script" >/dev/null 2>&1
assert_eq "$(cat "$env3")" "RUSTC_WRAPPER=$brew_bin/sccache" "ci discovers 0.20.0 across schema break"

# 4. start_sccache.sh refuses when no installed client matches the running
#    server version, leaving GITHUB_ENV empty and the server alive.
state4="$scratch/state4"
env4="$scratch/env4"
log4="$scratch/log4"
printf '0.19.0\t/foreign/cache\n' > "$state4"
: > "$env4"
if env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    PATH="$test_path" SCCACHE_DIR="$scratch/cache4" GITHUB_ENV="$env4" \
    CRANPOSE_SCCACHE_WAIT_SECS=2 \
    FAKE_SCCACHE_STATE="$state4" FAKE_SCCACHE_LOG="$log4" \
    bash "$start_script" >/dev/null 2>&1
then
    echo "FAIL: start_sccache.sh must fail on unmatched 0.19.0 server" >&2
    exit 1
fi
assert_eq "$(cat "$env4")" "" "unmatched server leaves GITHUB_ENV empty"
if [ -s "$log4" ]; then
    echo "FAIL: unmatched server must not call --stop-server" >&2
    exit 1
fi

# 5. enable_local_sccache switches to matching 0.20.0 mid-job and unsets
#    RUSTC_WRAPPER when no client matches 0.19.0.
# shellcheck disable=SC2016
got_switch="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" CI=1 \
        RUSTC_WRAPPER="$cargo_bin/sccache" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache5" \
        FAKE_SCCACHE_STATE="$state2" FAKE_SCCACHE_LOG="$log2" \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s" "${RUSTC_WRAPPER:-}"' \
        _ "$common_script"
)"
assert_eq "$got_switch" "$brew_bin/sccache" "mid-job switch to 0.20.0"

# shellcheck disable=SC2016
got_unset="$(
    env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
        PATH="$test_path" SCCACHE_DIR="$scratch/cache6" \
        FAKE_SCCACHE_STATE="$state4" FAKE_SCCACHE_LOG="$log4" \
        bash -c '. "$1"; enable_local_sccache 2>/dev/null; printf "%s" "${RUSTC_WRAPPER-unset}"' \
        _ "$common_script"
)"
assert_eq "$got_unset" "unset" "local disables wrapper on unmatched server"

# 6. start_sccache.sh starts canonical 0.17.0 cleanly when no daemon runs.
state6="$scratch/state6"
env6="$scratch/env6"
log6="$scratch/log6"
: > "$env6"
env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    PATH="$test_path" SCCACHE_DIR="$scratch/cache6" GITHUB_ENV="$env6" \
    CRANPOSE_SCCACHE_WAIT_SECS=2 \
    FAKE_SCCACHE_STATE="$state6" FAKE_SCCACHE_LOG="$log6" \
    bash "$start_script" >/dev/null
assert_eq "$(cat "$env6")" "RUSTC_WRAPPER=$cargo_bin/sccache" "fresh start uses canonical 0.17.0"
assert_eq "$(cut -f1 "$state6")" "0.17.0" "fresh start launches 0.17.0 server"

# 7. Unmatched server with unset SCCACHE_DIR still leaves GITHUB_ENV untouched,
#    and enable_local_sccache never mutates GITHUB_ENV.
if [ "$(uname -s)" = "Linux" ]; then
    mkdir -p "$fake_home/ci-cache/cranpose"
fi
env7="$scratch/env7"
: > "$env7"
if env -i HOME="$fake_home" CRANPOSE_SCCACHE_HOME="$fake_home" \
    PATH="$test_path" GITHUB_ENV="$env7" CRANPOSE_SCCACHE_WAIT_SECS=2 \
    FAKE_SCCACHE_STATE="$state4" FAKE_SCCACHE_LOG="$log4" \
    bash "$start_script" >/dev/null 2>&1
then
    echo "FAIL: expected failure on unmatched server without SCCACHE_DIR" >&2
    exit 1
fi
assert_eq "$(cat "$env7")" "" "failed start leaves GITHUB_ENV empty even when SCCACHE_DIR was defaulted"

echo "start_sccache_test: all 7 scenarios passed"
