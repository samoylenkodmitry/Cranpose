#!/usr/bin/env bash
set -euo pipefail

gh_api="$(dirname "${BASH_SOURCE[0]}")/gh_api.sh"

usage() {
  cat >&2 <<'USAGE'
usage: rerun_unacquired.sh --repo <owner/repo> --run-id <id> --attempt <n>
                           [--max-attempts <n>]

Restarts the jobs of a completed run that GitHub cancelled because no hosted
machine took them. The annotation of the job names that reason. A job that
failed for any other reason stays as it is.

GitHub restarts all unfinished jobs of a run at once or a single one. So a run
whose every unfinished job lacked a machine restarts as a whole, and beside a
real failure one job restarts at each end of the run.

A run of a push or of a pull request restarts only while it is the newest one
of its workflow and branch. On main an older run would also take the place of
the newest merge, which waits there.

--attempt is the attempt that just ended. No restart follows attempt number
--max-attempts (6): each takes up to 15 minutes, so a day without machines
ends as a red run after about 90 minutes.
USAGE
}

repo=""
run_id=""
attempt=""
max_attempts=6
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo) [ "$#" -ge 2 ] || { usage; exit 2; }; repo="$2"; shift 2 ;;
    --run-id) [ "$#" -ge 2 ] || { usage; exit 2; }; run_id="$2"; shift 2 ;;
    --attempt) [ "$#" -ge 2 ] || { usage; exit 2; }; attempt="$2"; shift 2 ;;
    --max-attempts) [ "$#" -ge 2 ] || { usage; exit 2; }; max_attempts="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; exit 2 ;;
  esac
done
if [ -z "$repo" ] || [ -z "$run_id" ] || [ -z "$attempt" ]; then
  usage
  exit 2
fi

annotations() {
  "$gh_api" "repos/$repo/check-runs/$1/annotations" --jq '.[].message'
}

# A restart of one job copies the others into the new attempt. A copy has no
# annotation, so the last attempt that holds one names the reason.
earlier_annotations() {
  local name="$1" before="$attempt" jobs id notes=""
  while [ -z "$notes" ] && [ "$before" -gt 1 ]; do
    before=$((before - 1))
    jobs="$("$gh_api" --paginate "repos/$repo/actions/runs/$run_id/attempts/$before/jobs?per_page=100" \
      --jq '.jobs[] | "\(.id)\t\(.name)"')"
    id="$(awk -F '\t' -v name="$name" '$2 == name { print $1; exit }' <<< "$jobs")"
    if [ -n "$id" ]; then
      notes="$(annotations "$id")"
    fi
  done
  printf '%s' "$notes"
}

unfinished="$("$gh_api" --paginate "repos/$repo/actions/runs/$run_id/jobs?per_page=100" \
  --jq '.jobs[] | select(.conclusion == "failure" or .conclusion == "cancelled") | "\(.id)\t\(.name)"')"
unacquired=()
copied=""
others=0
while IFS=$'\t' read -r job name; do
  [ -n "$job" ] || continue
  notes="$(annotations "$job")"
  copy=""
  if [ -z "$notes" ]; then
    notes="$(earlier_annotations "$name")"
    copy="$job"
  fi
  if grep -q "not acquired by Runner of type hosted" <<< "$notes"; then
    unacquired+=("$job")
    copied="${copied:-$copy}"
  else
    others=$((others + 1))
  fi
done <<< "$unfinished"
echo "rerun_unacquired: ${#unacquired[@]} jobs got no machine, $others ended red for another reason" >&2

if [ "${#unacquired[@]}" -eq 0 ]; then
  exit 0
fi
run="$("$gh_api" "repos/$repo/actions/runs/$run_id" --jq '"\(.event) \(.workflow_id) \(.head_branch | @uri)"')"
read -r event workflow branch <<< "$run"
case "$event" in
  push | pull_request)
    newest="$("$gh_api" "repos/$repo/actions/workflows/$workflow/runs?event=$event&branch=$branch&per_page=1" \
      --jq '.workflow_runs[0].id')"
    if [ "$newest" != "$run_id" ]; then
      echo "rerun_unacquired: run $newest replaced this one" >&2
      exit 0
    fi
    ;;
esac
if [ "$attempt" -ge "$max_attempts" ]; then
  echo "rerun_unacquired: attempt $attempt was the last one" >&2
  exit 1
fi
if [ "$others" -eq 0 ]; then
  "$gh_api" -X POST "repos/$repo/actions/runs/$run_id/rerun-failed-jobs"
else
  # A copy waited for its turn while another job had one.
  "$gh_api" -X POST "repos/$repo/actions/jobs/${copied:-${unacquired[0]}}/rerun"
fi
