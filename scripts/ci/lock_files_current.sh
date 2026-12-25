#!/usr/bin/env bash
# Fails when a lock file with Cranpose's crates misses a dependency of them.
# The benchmark apps and the demos hold workspaces of their own, and a change
# of a crate's dependencies leaves their files behind. A build with `--locked`
# refuses such a file.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

stale=()
while IFS= read -r lock; do
    grep -q '^name = "cranpose' "$lock" || continue
    manifest="${lock%lock}toml"
    if error="$(cargo metadata --locked --format-version 1 --manifest-path "$manifest" 2>&1 >/dev/null)"; then
        echo "current: $lock"
    else
        echo "$error" >&2
        stale+=("$manifest")
    fi
done < <(git ls-files '*Cargo.lock')

if [ "${#stale[@]}" -gt 0 ]; then
    for manifest in "${stale[@]}"; do
        echo "run: cargo metadata --format-version 1 --manifest-path $manifest > /dev/null" >&2
    done
    exit 1
fi
