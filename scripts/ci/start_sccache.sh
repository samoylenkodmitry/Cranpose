#!/usr/bin/env bash
# One sccache server per runner host, paired with a client binary of the exact
# same version.
#
# Client and server share a bincode protocol over localhost:4226 without a
# version handshake. `--show-stats` can still exit 0 across versions while
# pipelined `--json=artifacts` rustc calls fail mid-compile on an unknown
# response enum variant. When paired with `SCCACHE_IGNORE_SERVER_IO_ERROR=1`,
# the client spawns a second local rustc into the same `--out-dir` while the
# server's rustc is still writing and archiving `*-cgu.*.rcgu.o` files.
set -euo pipefail

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$script_dir/../dev_build_common.sh"

sccache_home="$(sccache_real_home)"
sccache_bin="$sccache_home/.cargo/bin/sccache"

if [ ! -x "$sccache_bin" ]; then
    # Unset the wrapper for the bootstrap build: cargo would otherwise try to
    # drive the sccache that is not installed yet.
    RUSTC_WRAPPER='' cargo install sccache --locked
fi

had_sccache_dir="${SCCACHE_DIR:+1}"
configure_shared_sccache_env

# --start-server is idempotent but not instantaneous: a second job starting
# while the first daemon is still binding sees the port taken and exits
# non-zero. Ask once, tolerate losing the race, then wait for the server to
# answer with its version before exporting RUSTC_WRAPPER.
wait_timeout_secs="${CRANPOSE_SCCACHE_WAIT_SECS:-30}"
server_info=""
wait_for_server() {
    local i info
    for ((i = 0; i < wait_timeout_secs; i++)); do
        if info="$(probe_running_sccache_server "$sccache_bin")"; then
            server_info="$info"
            return 0
        fi
        sleep 1
    done
    return 1
}

start_shared_sccache "$sccache_bin" >/dev/null 2>&1 || true

# Never stop a running server here: another job on the host may be mid-compile
# against it. If a different version already holds the port, pick a matching
# installed client; refuse to run if none matches.
if ! wait_for_server; then
    echo "sccache did not answer within ${wait_timeout_secs}s; refusing to compile without it" >&2
    exit 1
fi

tab=$'\t'
server_version="${server_info%%"$tab"*}"
server_cache="${server_info#*"$tab"}"
client_version="$(sccache_client_version "$sccache_bin")"

if [ -z "$server_version" ]; then
    echo "sccache server answered without a version field; refusing to set RUSTC_WRAPPER" >&2
    exit 1
fi

if [ "$server_version" != "$client_version" ]; then
    if matched="$(find_matching_sccache_bin "$server_version" "$sccache_bin")"; then
        echo "sccache: running server is $server_version; selecting matching client $matched (preferred $sccache_bin is ${client_version:-unknown})" >&2
        sccache_bin="$matched"
    else
        echo "sccache: running server is $server_version and no installed client matches (preferred $sccache_bin is ${client_version:-unknown}); refusing mismatched RUSTC_WRAPPER" >&2
        exit 1
    fi
fi

# Never export SCCACHE_IGNORE_SERVER_IO_ERROR=1: falling back to a local rustc
# after sending a compile to a live server runs two rustc processes in the same
# `--out-dir` and races on `*-cgu.*.rcgu.o` archive inputs while hiding the
# underlying protocol or I/O failure.
if [ -n "${GITHUB_ENV:-}" ]; then
    if [ -z "$had_sccache_dir" ] && [ -n "${SCCACHE_DIR:-}" ]; then
        echo "SCCACHE_DIR=$SCCACHE_DIR" >> "$GITHUB_ENV"
    fi
    echo "RUSTC_WRAPPER=$sccache_bin" >> "$GITHUB_ENV"
fi

"$sccache_bin" --version
if [ -n "$server_cache" ]; then
    echo "sccache server $server_version ($server_cache)"
fi
