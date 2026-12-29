#!/usr/bin/env bash
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/rustup_lock.sh"
hold_rustup_lock
exec rustup "$@"
