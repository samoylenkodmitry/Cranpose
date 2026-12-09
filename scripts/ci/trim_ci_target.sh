#!/usr/bin/env bash
# Drops the profile directories of a runner's lasting CI target that no build
# wrote for DAYS days, at the start of a job that builds into it.
#
# A runner keeps its Android target between jobs (android_env.sh), so builds
# stay incremental. Nothing trimmed it: a profile or a target triple that the
# jobs stopped building, or the layout of an older cargo, stays forever. On
# 2026-12-09 macm3's two targets held 462 GB, most of it profile directories
# no job had written since 2026-11-15.
#
# usage: trim_ci_target.sh TARGET DAYS
set -euo pipefail

target="${1:?usage: trim_ci_target.sh TARGET DAYS}"
days="${2:?usage: trim_ci_target.sh TARGET DAYS}"
readonly CACHEDIR_SIGNATURE='Signature: 8a477f597d28d172789f06886806bc55'

[ -d "$target" ] || exit 0
if ! grep -qF "$CACHEDIR_SIGNATURE" "$target/CACHEDIR.TAG" 2>/dev/null; then
    echo "trim_ci_target: $target carries no cargo cache tag; left alone" >&2
    exit 0
fi

# A profile directory holds what one cargo profile built for one target
# triple: TARGET/<profile> or TARGET/<triple>/<profile>.
is_profile_dir() {
    [ -e "$1/.cargo-lock" ] || [ -d "$1/.fingerprint" ] || [ -d "$1/build" ] || [ -d "$1/deps" ]
}

# Whether a build wrote into DIR within DAYS days: cargo writes each unit it
# builds into its own directory at most three levels down.
built_lately() {
    [ -n "$(find "$1" -maxdepth 3 -mtime "-$days" -print -quit 2>/dev/null)" ]
}

kept=0
while IFS= read -r dir; do
    is_profile_dir "$dir" || continue
    if built_lately "$dir"; then
        kept=$((kept + 1))
        continue
    fi
    echo "trim_ci_target: dropping $dir, which no build wrote for ${days} days" >&2
    rm -rf "$dir"
done < <(find "$target" -mindepth 1 -maxdepth 2 -type d -not -name '.*' 2>/dev/null | sort)
echo "trim_ci_target: kept $kept profile directories built in the last ${days} days" >&2
