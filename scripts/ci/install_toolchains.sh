#!/usr/bin/env bash
# Installs the pinned stable and nightly toolchains with the components CI
# uses. The arguments name more components for the nightly. A toolchain that
# already has them is left alone, so a job never asks static.rust-lang.org for a
# channel it holds: one failed download there once failed every Mac job of a
# merge (cd56ae67e, 2026-12-18). An install that fails is tried again. A
# toolchain that an ended install left without its compiler goes first, because
# rustup adds nothing to it.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/rustup_lock.sh"
stable="$(sed -n 's/^channel = "\(.*\)"/\1/p' "$SCRIPT_DIR/../../rust-toolchain.toml")"
nightly="$(sed -n 's/^channel = "\(.*\)"/\1/p' "$SCRIPT_DIR/../../rust-toolchain-nightly.toml")"
attempts="${CRANPOSE_TOOLCHAIN_INSTALL_ATTEMPTS:-3}"
retry_secs="${CRANPOSE_TOOLCHAIN_RETRY_SECS:-10}"

has_components() {
    local toolchain=$1 installed component
    shift
    installed="$(rustup component list --toolchain "$toolchain" --installed 2> /dev/null)" || return 1
    [ -n "$installed" ] || return 1
    for component in "$@"; do
        grep -q "^$component" <<< "$installed" || return 1
    done
}

is_whole() {
    has_components "$1" cargo rustc rust-std
}

# Runs in a shell of its own, which holds the lock: another job may have
# installed the toolchain in the meantime.
install() (
    local toolchain=$1 component args=()
    shift
    hold_rustup_lock || return 1
    if ! is_whole "$toolchain"; then
        rustup toolchain uninstall "$toolchain" || true
    elif has_components "$toolchain" "$@"; then
        return 0
    fi
    for component in "$@"; do
        args+=(--component "$component")
    done
    rustup toolchain install --no-self-update "$toolchain" --profile minimal "${args[@]}"
)

ensure() {
    local toolchain=$1 attempt
    if is_whole "$toolchain" && has_components "$@"; then
        return 0
    fi
    for attempt in $(seq 1 "$attempts"); do
        if install "$@"; then
            return 0
        fi
        echo "install_toolchains: installing $toolchain failed (attempt $attempt of $attempts)" >&2
        [ "$attempt" -lt "$attempts" ] && sleep $((attempt * retry_secs))
    done
    return 1
}

ensure "$stable" clippy rustfmt rust-src
ensure "$nightly" rustfmt rust-src "$@"
