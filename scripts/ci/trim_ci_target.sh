#!/usr/bin/env bash
# Drops the profile directories of a runner's lasting CI target that no build
# wrote for DAYS days, at the start of a job that builds into it. Of the others
# the largest go until the rest takes at most MAX_MB together.
#
# A runner keeps its Android target between jobs (android_env.sh), so builds
# stay incremental. Nothing trimmed it: a profile or a target triple that the
# jobs stopped building, or the layout of an older cargo, stays forever. On
# 2026-12-09 macm3's two targets held 462 GB, most of it profile directories
# no job had written since 2026-11-15. cargo never deletes the units of an older
# Cargo.lock either: on 2026-12-23 the `debug` of one runner, built every day,
# held 123 GB. What goes comes back from sccache.
#
# usage: trim_ci_target.sh TARGET DAYS MAX_MB
set -euo pipefail

target="${1:?usage: trim_ci_target.sh TARGET DAYS MAX_MB}"
days="${2:?usage: trim_ci_target.sh TARGET DAYS MAX_MB}"
max_kb=$((${3:?usage: trim_ci_target.sh TARGET DAYS MAX_MB} * 1024))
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

kept=()
while IFS= read -r dir; do
    is_profile_dir "$dir" || continue
    if built_lately "$dir"; then
        kept+=("$dir")
        continue
    fi
    echo "trim_ci_target: dropping $dir, which no build wrote for ${days} days" >&2
    rm -rf "$dir"
done < <(find "$target" -mindepth 1 -maxdepth 2 -type d -not -name '.*' 2>/dev/null | sort)
[ "${#kept[@]}" -gt 0 ] || exit 0

sizes="$(du -sk "${kept[@]}" | sort -rn)"
total_kb="$(awk '{ kb += $1 } END { print kb }' <<< "$sizes")"
while IFS=$'\t' read -r kb dir; do
    [ "$total_kb" -gt "$max_kb" ] || break
    echo "trim_ci_target: dropping $dir with $((kb / 1024)) MB: the target takes $((total_kb / 1024)) MB of $((max_kb / 1024))" >&2
    rm -rf "$dir"
    total_kb=$((total_kb - kb))
done <<< "$sizes"
echo "trim_ci_target: kept $((total_kb / 1024)) MB built in the last ${days} days" >&2
