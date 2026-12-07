#!/usr/bin/env bash
# Pins one immutable sccache client copy per version and derives its endpoint
# from that version (ignoring inherited endpoint overrides). Any uncertainty
# disables wrapping so CI continues unwrapped instead of risking a mismatch.
set -euo pipefail

script_dir="$(cd -P "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck disable=SC1091
. "$script_dir/../dev_build_common.sh"

disable_ci_sccache() {
    echo "sccache: $1; compiling without sccache" >&2
    unset RUSTC_WRAPPER SCCACHE_CLIENT_SIDE SCCACHE_IGNORE_SERVER_IO_ERROR
    if [ -n "${GITHUB_ENV:-}" ]; then
        printf 'RUSTC_WRAPPER=\nSCCACHE_CLIENT_SIDE=\nSCCACHE_IGNORE_SERVER_IO_ERROR=\n' >> "$GITHUB_ENV"
    fi
    exit 0
}

sccache_home="$(sccache_real_home)"
sccache_bin="$sccache_home/.cargo/bin/sccache"
if [ ! -x "$sccache_bin" ] && [ -x "$sccache_home/.cargo/bin/sccache.exe" ]; then
    sccache_bin="$sccache_home/.cargo/bin/sccache.exe"
fi

if [ ! -x "$sccache_bin" ] || [ -d "$sccache_bin" ]; then
    if ! RUSTC_WRAPPER='' cargo install sccache --locked; then
        disable_ci_sccache "failed to install sccache"
    fi
    if [ ! -x "$sccache_bin" ] && [ -x "$sccache_home/.cargo/bin/sccache.exe" ]; then
        sccache_bin="$sccache_home/.cargo/bin/sccache.exe"
    fi
fi
[ -x "$sccache_bin" ] && [ ! -d "$sccache_bin" ] || disable_ci_sccache "missing sccache binary"

had_sccache_dir="${SCCACHE_DIR:+1}"
had_cache_size="${SCCACHE_CACHE_SIZE:+1}"
configure_shared_sccache_env

wait_timeout_secs="${CRANPOSE_SCCACHE_WAIT_SECS:-30}"
if ! ensure_out="$(sccache_ensure_daemon "$sccache_bin" "$wait_timeout_secs")"; then
    disable_ci_sccache "no verified matching daemon within ${wait_timeout_secs}s"
fi

pinned_bin="" client_version="" endpoint_var="" endpoint_val="" server_cache=""
{
    IFS= read -r pinned_bin || true
    IFS= read -r client_version || true
    IFS= read -r endpoint_var || true
    IFS= read -r endpoint_val || true
    IFS= read -r server_cache || true
} <<< "$ensure_out"

if [ -z "$pinned_bin" ] || [ ! -x "$pinned_bin" ] || [ -z "$client_version" ] || [ -z "$endpoint_var" ] || [ -z "$endpoint_val" ]; then
    disable_ci_sccache "incomplete daemon verification output"
fi

unset SCCACHE_SERVER_UDS SCCACHE_SERVER_PORT SCCACHE_IGNORE_SERVER_IO_ERROR
export "$endpoint_var=$endpoint_val"
# Client-side mode (>= 0.17.0) runs rustc inside the CLI process and uses the
# daemon solely as a storage proxy, bypassing handle_compile_response's
# unconditional UnexpectedEof local fallback so a daemon crash never spawns a
# second compiler into the same --out-dir.
export SCCACHE_CLIENT_SIDE=1
export RUSTC_WRAPPER="$pinned_bin"

if [ -n "${GITHUB_ENV:-}" ]; then
    if [ -z "$had_sccache_dir" ] && [ -n "${SCCACHE_DIR:-}" ]; then
        printf 'SCCACHE_DIR=%s\n' "$SCCACHE_DIR" >> "$GITHUB_ENV"
    fi
    if [ -z "$had_cache_size" ] && [ -n "${SCCACHE_CACHE_SIZE:-}" ]; then
        printf 'SCCACHE_CACHE_SIZE=%s\n' "$SCCACHE_CACHE_SIZE" >> "$GITHUB_ENV"
    fi
    if [ "$endpoint_var" = "SCCACHE_SERVER_UDS" ]; then
        printf 'SCCACHE_SERVER_PORT=\n' >> "$GITHUB_ENV"
    else
        printf 'SCCACHE_SERVER_UDS=\n' >> "$GITHUB_ENV"
    fi
    printf 'SCCACHE_IGNORE_SERVER_IO_ERROR=\nSCCACHE_CLIENT_SIDE=1\n%s=%s\nRUSTC_WRAPPER=%s\n' \
        "$endpoint_var" "$endpoint_val" "$pinned_bin" >> "$GITHUB_ENV"
fi

printf 'sccache %s (%s -> %s)\n' "$client_version" "$pinned_bin" "$endpoint_val"
if [ -n "$server_cache" ]; then
    printf 'sccache server %s (%s)\n' "$client_version" "$server_cache"
fi
