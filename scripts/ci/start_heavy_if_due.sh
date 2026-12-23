#!/usr/bin/env bash
set -euo pipefail

here="$(dirname "${BASH_SOURCE[0]}")"

usage() {
  cat >&2 <<'USAGE'
usage: start_heavy_if_due.sh --repo <owner/repo> [--every-minutes <n>]

Starts heavy-selfhosted.yml on main when it is due: no run of it works or waits
there, and the last one did not pass or began --every-minutes ago. A run that
works and has a failed job has given its verdict: it is cancelled, and the push
behind it gets a run at once.

A push to main starts this script. The lane takes 75 minutes of the runners,
and on 2026-12-23 it began for 76 merges of a day: 2200 minutes, a third of all
CI work. A merge that comes in between waits for the next run or the nightly.
USAGE
}

repo=""
every_minutes=180
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo) [ "$#" -ge 2 ] || { usage; exit 2; }; repo="$2"; shift 2 ;;
    --every-minutes) [ "$#" -ge 2 ] || { usage; exit 2; }; every_minutes="$2"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) usage; exit 2 ;;
  esac
done
[ -n "$repo" ] || { usage; exit 2; }

runs_json=$("$here/gh_api.sh" "repos/$repo/actions/workflows/heavy-selfhosted.yml/runs?branch=main&per_page=20")

plan=$(printf '%s' "$runs_json" | python3 -c '
import datetime
import json
import subprocess
import sys

gh_api, repo, every = sys.argv[1], sys.argv[2], float(sys.argv[3])


def failed(run):
    listing = subprocess.run(
        [gh_api, "repos/" + repo + "/actions/runs/" + str(run["id"]) + "/jobs?per_page=100"],
        check=True, stdout=subprocess.PIPE, text=True,
    ).stdout
    return any(job.get("conclusion") == "failure" for job in json.loads(listing)["jobs"])


runs = [run for run in json.load(sys.stdin)["workflow_runs"] if run["event"] != "pull_request"]
alive = [run for run in runs if run["status"] != "completed"]
judged = [run for run in alive if failed(run)]
if len(alive) > len(judged):
    print("start_heavy: a run works or waits on main", file=sys.stderr)
    sys.exit()
for run in judged:
    print(run["id"])
if not judged and runs and runs[0]["conclusion"] == "success":
    began = datetime.datetime.fromisoformat(runs[0]["created_at"].replace("Z", "+00:00"))
    age = (datetime.datetime.now(datetime.timezone.utc) - began).total_seconds() / 60
    if age < every:
        print("start_heavy: run %s of %s passed and began %.0f min ago" % (
            runs[0]["id"], runs[0]["head_sha"][:9], age), file=sys.stderr)
        sys.exit()
print("start")
' "$here/gh_api.sh" "$repo" "$every_minutes")

[ -n "$plan" ] || exit 0
printf '%s\n' "$plan" | sed '/^start$/d' | "$here/cancel_runs.sh" "$repo"
"$here/gh_api.sh" -X POST "repos/$repo/actions/workflows/heavy-selfhosted.yml/dispatches" -f ref=main
echo "start_heavy: started the heavy lane on main"
