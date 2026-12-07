#!/usr/bin/env bash
# RUSTC_WRAPPER around the pinned host sccache binary.
#
# Never enables SCCACHE_IGNORE_SERVER_IO_ERROR: on daemon loss (connection
# reset, broken pipe, early EOF, or sccache's built-in mid-compile EOF warning)
# this wrapper delegates to sccache_retry.py, which waits for any orphaned
# compiler on the same target output and recompiles cleanly in a private
# staging directory before atomically replacing the output files.
# Protocol / deserialization mismatches are never masked or retried.
set -euo pipefail

resolve_script_dir() {
    local src="${BASH_SOURCE[0]}"
    while [ -L "$src" ]; do
        local dir link
        dir="$(cd -P "$(dirname "$src")" && pwd)"
        link="$(readlink "$src")"
        case "$link" in
            /*) src="$link" ;;
            *) src="$dir/$link" ;;
        esac
    done
    cd -P "$(dirname "$src")" && pwd
}

sccache_bin="${CRANPOSE_SCCACHE_BIN:-}"

# Forward flag calls (`"$RUSTC_WRAPPER" --show-stats`, `--version`, etc.).
if [ "$#" -eq 0 ] || [ "${1#-}" != "$1" ]; then
    if [ -z "$sccache_bin" ]; then
        echo "sccache_wrapper: CRANPOSE_SCCACHE_BIN is unset" >&2
        exit 1
    fi
    exec env -u SCCACHE_IGNORE_SERVER_IO_ERROR "$sccache_bin" "$@"
fi

if [ -z "$sccache_bin" ] || [ ! -x "$sccache_bin" ]; then
    exec "$@"
fi

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/cranpose-sccache-wrap.XXXXXX")"
# shellcheck disable=SC2329
cleanup() {
    rm -rf -- "$tmp_dir"
}
trap cleanup EXIT
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

out_file="$tmp_dir/out"
err_file="$tmp_dir/err"
in_file=""

# Preserve stdin only for probes reading from `-` (e.g. `rustc - --print=...`).
arg=""
for arg in "$@"; do
    if [ "$arg" = "-" ]; then
        in_file="$tmp_dir/in"
        cat > "$in_file"
        break
    fi
done

set +e
if [ -n "$in_file" ]; then
    env -u SCCACHE_IGNORE_SERVER_IO_ERROR "$sccache_bin" "$@" < "$in_file" > "$out_file" 2> "$err_file"
else
    env -u SCCACHE_IGNORE_SERVER_IO_ERROR "$sccache_bin" "$@" > "$out_file" 2> "$err_file"
fi
rc=$?
set -e

needs_retry=0
if [ -s "$err_file" ] && grep -Fq "sccache: warning: The server looks like it shut down unexpectedly" "$err_file"; then
    # sccache ran its own uncoordinated local fallback directly into --out-dir;
    # re-run once cleanly after any orphaned daemon compiler exits.
    needs_retry=1
elif [ "$rc" -ne 0 ] && [ -s "$err_file" ] && grep -Eq '^sccache: error:' "$err_file"; then
    sccache_diag="$tmp_dir/diag"
    grep -E '^(sccache:[[:space:]]+)?(error|caused by):' "$err_file" > "$sccache_diag" || true
    if ! grep -Eiq 'invalid value:|expected variant index|unknown variant|bincode|deserializ|invalid type:|invalid bool|invalid char|invalid utf-8|invalid tag|size limit|trailing bytes' "$sccache_diag"; then
        if grep -Eiq "connection reset|connection refused|broken pipe|failed to fill whole buffer|unexpected end of file|unexpectedeof|failed to send data to or receive data from server|failed to read response header|error reading compile response from server|couldn't connect to server|failed to connect to server|server startup failed|server shut down|forcibly closed|os error 104|os error 54|os error 32|os error 61|os error 111|os error 10054" "$sccache_diag"; then
            needs_retry=1
        fi
    fi
fi

if [ "$needs_retry" -eq 0 ]; then
    [ -s "$out_file" ] && cat "$out_file"
    [ -s "$err_file" ] && cat "$err_file" >&2
    exit "$rc"
fi

script_dir="$(resolve_script_dir)"
py_bin=""
if command -v python3 >/dev/null 2>&1; then
    py_bin="python3"
elif command -v python >/dev/null 2>&1; then
    py_bin="python"
else
    echo "sccache_wrapper: daemon lost and python is unavailable for safe staged retry" >&2
    [ -s "$out_file" ] && cat "$out_file"
    [ -s "$err_file" ] && cat "$err_file" >&2
    exit "$rc"
fi

echo "sccache_wrapper: warning: daemon lost; recompiling cleanly in isolated staging dir" >&2
set +e
if [ -n "$in_file" ]; then
    "$py_bin" "$script_dir/sccache_retry.py" -- "$@" < "$in_file"
else
    "$py_bin" "$script_dir/sccache_retry.py" -- "$@"
fi
retry_rc=$?
set -e

# Respawn the pinned daemon detached outside RUNNER_TRACKING_ID and lock fds.
"$py_bin" "$script_dir/sccache_probe.py" respawn "$sccache_bin" 7>&- 8>&- 9>&- || true
exit "$retry_rc"
