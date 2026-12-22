#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat >&2 <<'USAGE'
usage: cancel_young_main_runs.sh --repo <owner/repo> --sha <sha> --run-id <id>
                                 [--young-minutes <n>]

Cancels main's older Rust and heavy runs that a push to <sha> replaces while
they are young: the first job started under --young-minutes ago, or none has.
<id> is a run of the push itself, so every older run has a lower id.

A run on main finishes (`cancel-in-progress` is off there), so that quick
merges cannot keep main without a verdict. The newest merge then waits behind
it for its whole length. On 2026-12-22 two merges landed 4 seconds apart, and
the second one's heavy run waited over 40 minutes for the first one's. Of the
199 gaps between pushes to main from 2026-12-13 to 2026-12-22, 34 were under
10 minutes, and the longest chain of such gaps took 16 minutes. So a young
run yields to the merge behind it, and main still gets its verdict.
USAGE
}

repo=""
sha=""
run_id=""
young_minutes=10
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo) [ "$#" -ge 2 ] || { usage; exit 2; }; repo="$2"; shift 2 ;;
    --sha) [ "$#" -ge 2 ] || { usage; exit 2; }; sha="$2"; shift 2 ;;
    --run-id) [ "$#" -ge 2 ] || { usage; exit 2; }; run_id="$2"; shift 2 ;;
    --young-minutes) [ "$#" -ge 2 ] || { usage; exit 2; }; young_minutes="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; exit 2 ;;
  esac
done
if [ -z "$repo" ] || [ -z "$sha" ] || [ -z "$run_id" ]; then
  usage
  exit 2
fi

runs_json=$(gh api -H "Accept: application/vnd.github+json" \
  "repos/$repo/actions/runs?branch=main&event=push&per_page=100")

ids=$(printf '%s' "$runs_json" | python3 -c '
import datetime
import json
import subprocess
import sys

repo, sha, run_id, young = sys.argv[1], sys.argv[2], int(sys.argv[3]), float(sys.argv[4])
now = datetime.datetime.now(datetime.timezone.utc)


def minutes_of_work(run):
    listing = subprocess.run(
        ["gh", "api", "repos/" + repo + "/actions/runs/" + str(run) + "/jobs?per_page=100"],
        check=True, capture_output=True, text=True,
    ).stdout
    # A queued job carries a start time too; only a runner makes it real.
    starts = [datetime.datetime.fromisoformat(job["started_at"].replace("Z", "+00:00"))
              for job in json.loads(listing)["jobs"] if job.get("runner_name") and job.get("started_at")]
    return (now - min(starts)).total_seconds() / 60 if starts else 0.0


for run in json.load(sys.stdin)["workflow_runs"]:
    if run["path"].split("/")[-1] not in ("rust.yml", "heavy-selfhosted.yml"):
        continue
    if run["status"] == "completed" or run["head_sha"] == sha or int(run["id"]) >= run_id:
        continue
    age = minutes_of_work(run["id"])
    verdict = "replaced" if age < young else "left to finish"
    print("run %s of %s worked %.0f min: %s" % (run["id"], run["head_sha"][:9], age, verdict), file=sys.stderr)
    if age < young:
        print(run["id"])
' "$repo" "$sha" "$run_id" "$young_minutes")

if [ -z "$ids" ]; then
  echo "cancel_young_main_runs: no older run on main to replace"
  exit 0
fi
printf '%s\n' "$ids" | "$(dirname "${BASH_SOURCE[0]}")/cancel_runs.sh" "$repo"
