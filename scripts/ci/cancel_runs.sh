#!/usr/bin/env bash
# usage: cancel_runs.sh OWNER/REPO < run ids, one a line
# Cancels each run. Exits 1 when any cancel failed: that run still holds its
# runners.
set -euo pipefail

gh_api="$(dirname "${BASH_SOURCE[0]}")/gh_api.sh"

if [ "$#" -ne 1 ]; then
  echo "usage: cancel_runs.sh OWNER/REPO < run ids" >&2
  exit 2
fi
failed=0
while IFS= read -r id; do
  [ -n "$id" ] || continue
  echo "cancel_runs: cancelling run $id"
  if ! "$gh_api" -X POST "repos/$1/actions/runs/$id/cancel"; then
    echo "cancel_runs: could not cancel run $id" >&2
    failed=1
  fi
done
exit "$failed"
