#!/usr/bin/env bash
# usage: cancel_runs.sh OWNER/REPO < run ids, one a line
# Cancels each run. Exits 1 when any run still holds its runners: GitHub refuses
# to cancel a run that ended since the caller listed it, or that another cancel
# is ending, and those hold none.
set -euo pipefail

gh_api="$(dirname "${BASH_SOURCE[0]}")/gh_api.sh"

if [ "$#" -ne 1 ]; then
  echo "usage: cancel_runs.sh OWNER/REPO < run ids" >&2
  exit 2
fi
# Whether run $2 of repository $1 ends within 30 seconds: one that another
# cancel is ending counts as running until its jobs have stopped.
ends_soon() {
  local pause
  for pause in 2 4 8 16 ""; do
    if [ "$("$gh_api" "repos/$1/actions/runs/$2" --jq .status)" = completed ]; then
      return 0
    fi
    [ -z "$pause" ] || sleep "$pause"
  done
  return 1
}

failed=0
while IFS= read -r id; do
  [ -n "$id" ] || continue
  echo "cancel_runs: cancelling run $id"
  if "$gh_api" -X POST "repos/$1/actions/runs/$id/cancel"; then
    continue
  fi
  if ends_soon "$1" "$id"; then
    echo "cancel_runs: run $id ended by itself"
  else
    echo "cancel_runs: could not cancel run $id" >&2
    failed=1
  fi
done
exit "$failed"
