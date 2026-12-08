#!/usr/bin/env bash
# usage: side_by_side.sh [--] COMMAND [ARG...] [-- COMMAND [ARG...]]...
# Runs the commands, which `--` separates, at once and waits for all of them.
# The last command prints as it runs; the output of each other one follows,
# under a line that names it. Exits 1, naming each command that failed, when
# any failed.
set -uo pipefail

commands=()
current=()
for arg in "$@"; do
    if [[ $arg == -- ]]; then
        if (( ${#current[@]} > 0 )); then
            commands+=("$(printf '%q ' "${current[@]}")")
        fi
        current=()
    else
        current+=("$arg")
    fi
done
if (( ${#current[@]} > 0 )); then
    commands+=("$(printf '%q ' "${current[@]}")")
fi
if (( ${#commands[@]} == 0 )); then
    echo "usage: $0 [--] COMMAND [ARG...] [-- COMMAND [ARG...]]..." >&2
    exit 64
fi

logs="$(mktemp -d "${TMPDIR:-/tmp}/side-by-side.XXXXXX")"
last=$(( ${#commands[@]} - 1 ))
pids=()
for (( index = 0; index < last; index++ )); do
    bash -c "${commands[index]}" > "$logs/$index.log" 2>&1 < /dev/null &
    pids+=("$!")
done
statuses=()
bash -c "${commands[last]}"
statuses[last]=$?
for (( index = 0; index < last; index++ )); do
    wait "${pids[index]}"
    statuses[index]=$?
    echo "--- ${commands[index]}"
    cat "$logs/$index.log"
done
rm -rf "$logs"

failed=0
for (( index = 0; index <= last; index++ )); do
    if (( statuses[index] != 0 )); then
        echo "side_by_side: ${commands[index]}exited ${statuses[index]}" >&2
        failed=1
    fi
done
exit "$failed"
