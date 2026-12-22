#!/usr/bin/env bash
# usage: gh_api.sh ARGUMENTS OF `gh api`
# Runs `gh api` up to three times: a call can fail with nothing wrong, and a red
# job for it costs a look. Prints the answer of the call that worked, and on
# stderr GitHub's message of each call that failed.
set -uo pipefail

for pause in 1 3 ""; do
  if answer="$(gh api "$@")"; then
    [ -z "$answer" ] || printf '%s\n' "$answer"
    exit 0
  fi
  echo "gh_api: failed: gh api $*: $answer" >&2
  [ -z "$pause" ] || sleep "$pause"
done
exit 1
