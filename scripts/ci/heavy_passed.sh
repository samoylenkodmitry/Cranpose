#!/usr/bin/env bash
set -euo pipefail

gh_api="$(dirname "${BASH_SOURCE[0]}")/gh_api.sh"

usage() {
  cat >&2 <<'USAGE'
usage: heavy_passed.sh --repo <owner/repo> --sha <sha>

Prints `heavy_passed=<JSON list>` on stdout for $GITHUB_OUTPUT: the names of
the jobs of heavy-selfhosted.yml that passed on <sha>, in any run or attempt.

The nightly repeats most of main's heavy lane, because a newer merge cancels
the heavy run of an older one and a day could pass without those checks. When
the heavy lane already passed a job on the nightly's own commit, the nightly
skips its copy of that job. Any failure to ask GitHub prints an empty list, so
the nightly then runs everything.
USAGE
}

repo=""
sha=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo) [ "$#" -ge 2 ] || { usage; exit 2; }; repo="$2"; shift 2 ;;
    --sha) [ "$#" -ge 2 ] || { usage; exit 2; }; sha="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; exit 2 ;;
  esac
done
if [ -z "$repo" ] || [ -z "$sha" ]; then
  usage
  exit 2
fi

empty() {
  echo "heavy_passed: $1; the nightly runs every job" >&2
  echo 'heavy_passed=[]'
  exit 0
}

runs_json=$("$gh_api" -H "Accept: application/vnd.github+json" \
  "repos/$repo/actions/workflows/heavy-selfhosted.yml/runs?head_sha=$sha&per_page=20") \
  || empty "listing the heavy runs of $sha failed"
run_ids=$(printf '%s' "$runs_json" | python3 -c '
import json, sys
for run in json.load(sys.stdin).get("workflow_runs", []):
    print(run["id"])
') || empty "the heavy runs of $sha did not parse"

passed=()
for run_id in $run_ids; do
  jobs_json=$("$gh_api" -H "Accept: application/vnd.github+json" \
    "repos/$repo/actions/runs/$run_id/jobs?filter=all&per_page=100") \
    || empty "listing the jobs of heavy run $run_id failed"
  while IFS= read -r name; do
    [ -n "$name" ] && passed+=("$name")
  done < <(printf '%s' "$jobs_json" | python3 -c '
import json, sys
for job in json.load(sys.stdin).get("jobs", []):
    if job.get("conclusion") == "success":
        print(job["name"])
') || empty "the jobs of heavy run $run_id did not parse"
done

python3 - "${passed[@]+"${passed[@]}"}" <<'PY'
import json, sys
names = sorted(set(sys.argv[1:]))
print("heavy_passed: " + (", ".join(names) or "no heavy job passed this commit"), file=sys.stderr)
print("heavy_passed=" + json.dumps(names, separators=(",", ":")))
PY
