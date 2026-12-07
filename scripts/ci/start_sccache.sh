#!/usr/bin/env bash
# One pinned sccache client per runner host, bound to a version-specific socket
# (or port on Windows) shared by local builds and CI.
#
# Client and server share a bincode protocol without a version handshake.
# Isolating each version on its own endpoint ensures a daemon restart during a
# job cannot place a different version behind the exported wrapper. Wrapping
# through sccache_wrapper.sh recovers from daemon loss via a single-writer
# staged retry instead of SCCACHE_IGNORE_SERVER_IO_ERROR=1.
set -euo pipefail

script_dir="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$script_dir/../dev_build_common.sh"

sccache_home="$(sccache_real_home)"
sccache_bin="$sccache_home/.cargo/bin/sccache"
if [ ! -x "$sccache_bin" ] && [ -x "$sccache_home/.cargo/bin/sccache.exe" ]; then
    sccache_bin="$sccache_home/.cargo/bin/sccache.exe"
fi

if [ ! -x "$sccache_bin" ] || [ -d "$sccache_bin" ]; then
    # Unset the wrapper for the bootstrap build: cargo would otherwise try to
    # drive the sccache that is not installed yet.
    RUSTC_WRAPPER='' cargo install sccache --locked
    if [ ! -x "$sccache_bin" ] && [ -x "$sccache_home/.cargo/bin/sccache.exe" ]; then
        sccache_bin="$sccache_home/.cargo/bin/sccache.exe"
    fi
fi

wrapper_bin="$(sccache_wrapper_path)"
if [ ! -x "$wrapper_bin" ]; then
    echo "sccache: missing executable wrapper $wrapper_bin" >&2
    exit 1
fi

had_sccache_dir="${SCCACHE_DIR:+1}"
had_cache_size="${SCCACHE_CACHE_SIZE:+1}"
configure_shared_sccache_env

# Never stop a running server here: another job on the host may be mid-compile
# against it. Enforce one monotonic deadline across --version, --start-server,
# listener check and --show-stats, and fail unless both versions are known and
# identical.
wait_timeout_secs="${CRANPOSE_SCCACHE_WAIT_SECS:-30}"
if ! ensure_out="$(sccache_ensure_daemon "$sccache_bin" "$wait_timeout_secs")"; then
    echo "sccache did not verify a matching live daemon within ${wait_timeout_secs}s; refusing to export RUSTC_WRAPPER" >&2
    exit 1
fi

client_version=""
server_version=""
endpoint_var=""
endpoint_val=""
server_cache=""
{
    IFS= read -r client_version || true
    IFS= read -r server_version || true
    IFS= read -r endpoint_var || true
    IFS= read -r endpoint_val || true
    IFS= read -r server_cache || true
} <<< "$ensure_out"
if [ -z "$client_version" ] || [ -z "$server_version" ] || [ "$client_version" != "$server_version" ]; then
    echo "sccache: refusing mismatched or empty versions (client=${client_version:-unknown}, server=${server_version:-unknown})" >&2
    exit 1
fi

if [ -n "$endpoint_var" ] && [ -n "$endpoint_val" ]; then
    export "$endpoint_var=$endpoint_val"
fi

# Never export SCCACHE_IGNORE_SERVER_IO_ERROR=1: sccache_wrapper.sh owns
# single-writer staged recovery when the daemon disappears mid-compile.
if [ -n "${GITHUB_ENV:-}" ]; then
    if [ -z "$had_sccache_dir" ] && [ -n "${SCCACHE_DIR:-}" ]; then
        printf 'SCCACHE_DIR=%s\n' "$SCCACHE_DIR" >> "$GITHUB_ENV"
    fi
    if [ -z "$had_cache_size" ] && [ -n "${SCCACHE_CACHE_SIZE:-}" ]; then
        printf 'SCCACHE_CACHE_SIZE=%s\n' "$SCCACHE_CACHE_SIZE" >> "$GITHUB_ENV"
    fi
    if [ -n "$endpoint_var" ] && [ -n "$endpoint_val" ]; then
        printf '%s=%s\n' "$endpoint_var" "$endpoint_val" >> "$GITHUB_ENV"
    fi
    printf 'CRANPOSE_SCCACHE_BIN=%s\n' "$sccache_bin" >> "$GITHUB_ENV"
    printf 'RUSTC_WRAPPER=%s\n' "$wrapper_bin" >> "$GITHUB_ENV"
fi

active_endpoint="${SCCACHE_SERVER_UDS:-127.0.0.1:${SCCACHE_SERVER_PORT:-4226}}"
printf 'sccache %s (%s)\n' "$client_version" "$active_endpoint"
if [ -n "$server_cache" ]; then
    printf 'sccache server %s (%s)\n' "$server_version" "$server_cache"
fi
