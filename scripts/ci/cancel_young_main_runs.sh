#!/usr/bin/env bash
set -euo pipefail

gh_api="$(dirname "${BASH_SOURCE[0]}")/gh_api.sh"

usage() {
  cat >&2 <<'USAGE'
usage: cancel_young_main_runs.sh --repo <owner/repo> --sha <sha> --run-id <id>
                                 [--young-minutes <n>] [--verdict-minutes <n>]

Cancels main's older Rust runs that a push to <sha> replaces: those with a
failed job, which is a verdict already, and those that are young: the first job
started under --young-minutes ago, or none has.
<id> is a run of the push itself, so every older run has a lower id. A board
that has passed or failed no commit for --verdict-minutes keeps its older run.

A run on main finishes (`cancel-in-progress` is off there), so that quick
merges cannot keep main without a verdict. The newest merge then waits behind
it for its whole length. On 2026-12-22 two merges landed 4 seconds apart, and
the second one's run waited over 40 minutes for the first one's. So a young run
yields to the merge behind it.

A run takes 9 to 24 minutes, so one that is replaced after nine loses half its
work. The 500 pushes from 2026-12-15 to 2026-12-24, replayed with these times,
give 90 in 100 commits a verdict within 36 minutes at a limit of 10, and within
31 at a limit of 4. When every job waits for a runner, a run stays young for
longer: five merges in 70 minutes once left main with one verdict, so the age of
the last verdict bounds the rule.
USAGE
}

repo=""
sha=""
run_id=""
young_minutes=4
verdict_minutes=30
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo) [ "$#" -ge 2 ] || { usage; exit 2; }; repo="$2"; shift 2 ;;
    --sha) [ "$#" -ge 2 ] || { usage; exit 2; }; sha="$2"; shift 2 ;;
    --run-id) [ "$#" -ge 2 ] || { usage; exit 2; }; run_id="$2"; shift 2 ;;
    --young-minutes) [ "$#" -ge 2 ] || { usage; exit 2; }; young_minutes="$2"; shift 2 ;;
    --verdict-minutes) [ "$#" -ge 2 ] || { usage; exit 2; }; verdict_minutes="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; exit 2 ;;
  esac
done
if [ -z "$repo" ] || [ -z "$sha" ] || [ -z "$run_id" ]; then
  usage
  exit 2
fi

runs_json=$("$gh_api" -H "Accept: application/vnd.github+json" \
  "repos/$repo/actions/runs?branch=main&event=push&per_page=100")

ids=$(printf '%s' "$runs_json" | python3 -c '
import datetime
import json
import subprocess
import sys

gh_api, repo, sha = sys.argv[1:4]
run_id, young, verdict_limit = int(sys.argv[4]), float(sys.argv[5]), float(sys.argv[6])
now = datetime.datetime.now(datetime.timezone.utc)


def minutes_since(stamp):
    return (now - datetime.datetime.fromisoformat(stamp.replace("Z", "+00:00"))).total_seconds() / 60


def jobs_of(run):
    listing = subprocess.run(
        [gh_api, "repos/" + repo + "/actions/runs/" + str(run) + "/jobs?per_page=100"],
        check=True, stdout=subprocess.PIPE, text=True,
    ).stdout
    return json.loads(listing)["jobs"]


def minutes_of_work(jobs):
    # A queued job carries a start time too; only a runner makes it real.
    return max((minutes_since(job["started_at"]) for job in jobs
                if job.get("runner_name") and job.get("started_at")), default=0.0)


def minutes_since_verdict(board):
    return min((minutes_since(run["updated_at"]) for run in runs
                if run["path"] == board and run["conclusion"] in ("success", "failure")), default=float("inf"))


runs = json.load(sys.stdin)["workflow_runs"]
for run in runs:
    if run["path"].split("/")[-1] != "rust.yml":
        continue
    if run["status"] == "completed" or run["head_sha"] == sha or int(run["id"]) >= run_id:
        continue
    jobs = jobs_of(run["id"])
    age, silence = minutes_of_work(jobs), minutes_since_verdict(run["path"])
    failed = [job["name"] for job in jobs if job.get("conclusion") == "failure"]
    replaced = bool(failed) or age < young and silence < verdict_limit
    print("run %s of %s worked %.0f min, last verdict %.0f min ago, failed: %s: %s" % (
        run["id"], run["head_sha"][:9], age, silence, ", ".join(failed) or "none",
        "replaced" if replaced else "left to finish"), file=sys.stderr)
    if replaced:
        print(run["id"])
' "$gh_api" "$repo" "$sha" "$run_id" "$young_minutes" "$verdict_minutes")

if [ -z "$ids" ]; then
  echo "cancel_young_main_runs: no older run on main to replace"
  exit 0
fi
printf '%s\n' "$ids" | "$(dirname "${BASH_SOURCE[0]}")/cancel_runs.sh" "$repo"
