#!/usr/bin/env bash
# Sourced by the scripts that change toolchains. hold_rustup_lock takes the lock
# of this host's toolchains for the shell that calls it, until that shell ends.
hold_rustup_lock() {
    local real_home
    real_home="$(eval echo "~$(id -un)")"
    export RUSTUP_HOME="${RUSTUP_HOME:-$real_home/.rustup}"
    mkdir -p "$RUSTUP_HOME"
    exec 9> "$RUSTUP_HOME/cranpose-install.lock"
    python3 "$(dirname "${BASH_SOURCE[0]}")/host_flock.py" -x 9
}
