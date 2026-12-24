#!/usr/bin/env bash
# text_sizes.sh BIN-DIR   the size of the text section of each base-NAME and
#                         head-NAME in BIN-DIR, and head minus base
#
# Fewer instructions a frame can cost more code, and then the instruction cache
# misses more.
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: text_sizes.sh BIN-DIR" >&2; exit 2; }

text_bytes() {
    LC_ALL=C size -A "$1" | awk '$1 == ".text" { print $2; found = 1 } END { exit !found }'
}

echo "text section, bytes"
printf '%-28s %12s %12s %10s\n' binary base head diff
shopt -s nullglob
for base in "$1"/base-*; do
    name="${base##*/base-}"
    head="$1/head-$name"
    [ -x "$base" ] && [ -x "$head" ] || continue
    before="$(text_bytes "$base")"
    after="$(text_bytes "$head")"
    printf '%-28s %12d %12d %+10d\n' "$name" "$before" "$after" "$((after - before))"
done
