#!/usr/bin/env bash
# Puts the functions of each <module> that are alike next to each other, so the
# page downloads less (cranpose-first-screen-code). This is the last step on a
# release module. wasm-bindgen adds debug names even when rustc strips its own.
# The marks of move_unrun_branches.sh belong to the module as it was
# built, and wasm-opt sorts the functions by their calls.
set -euo pipefail

if [ "$#" -lt 2 ]; then
    echo "usage: $0 <repo-root> <module>..." >&2
    exit 2
fi

REPO_ROOT="$1"
shift
for module in "$@"; do
    cargo run -q --release --manifest-path "$REPO_ROOT/Cargo.toml" -p cranpose-first-screen-code \
        --bin cranpose-first-screen-code -- order --strip-names "$module"
done
