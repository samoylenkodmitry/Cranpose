#!/usr/bin/env bash
set -euo pipefail

gh_api="$(dirname "${BASH_SOURCE[0]}")/gh_api.sh"

usage() {
  cat >&2 <<'USAGE'
usage: cancel_pr_runs.sh --repo <owner/repo> --head-sha <sha> [--exclude-run-id <id>]
       cancel_pr_runs.sh --repo <owner/repo> --closed

Cancels every workflow run still occupying a runner for a pull request head
commit that no longer needs one. GitHub keeps pull_request runs going after the
pull request is merged or closed, so on this repository's five self-hosted
runners a merged branch can hold every slot for the length of a robot build.

--closed takes the runs of every pull request that is not open any more: one
that conflicts with main sends no event when it closes, so the call for its
head commit never comes.
USAGE
}

repo=""
head_sha=""
exclude_run_id=""
closed=false
while [ "$#" -gt 0 ]; do
  case "$1" in
    --repo)
      [ "$#" -ge 2 ] || { usage; exit 2; }
      repo="$2"
      shift 2
      ;;
    --head-sha)
      [ "$#" -ge 2 ] || { usage; exit 2; }
      head_sha="$2"
      shift 2
      ;;
    --exclude-run-id)
      [ "$#" -ge 2 ] || { usage; exit 2; }
      exclude_run_id="$2"
      shift 2
      ;;
    --closed)
      closed=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      usage
      exit 2
      ;;
  esac
done

if [ -z "$repo" ] || { [ -z "$head_sha" ] && [ "$closed" = false ]; }; then
  usage
  exit 2
fi

query="event=pull_request&per_page=100"
[ -z "$head_sha" ] || query="$query&head_sha=$head_sha"
runs_json=$("$gh_api" -H "Accept: application/vnd.github+json" "repos/$repo/actions/runs?$query")
open_heads=""
if [ "$closed" = true ]; then
  open_heads=$("$gh_api" --paginate "repos/$repo/pulls?state=open&per_page=100" \
    --jq '.[].head | (.repo.full_name // "") + ":" + .ref')
fi

ids=$(printf '%s' "$runs_json" | python3 -c '
import json
import sys

head_sha, exclude_run_id, closed, open_heads = sys.argv[1], sys.argv[2], sys.argv[3] == "true", sys.argv[4].split()
for run in json.load(sys.stdin)["workflow_runs"]:
    if run["event"] != "pull_request" or run["status"] == "completed" or str(run["id"]) == exclude_run_id:
        continue
    if closed:
        # A fork that was deleted has no repository left to name.
        head = "%s:%s" % ((run["head_repository"] or {}).get("full_name"), run["head_branch"])
        # The run that frees the runners of a closing pull request has work left.
        if head in open_heads or run["path"].endswith("/cancel-superseded.yml"):
            continue
    elif run["head_sha"] != head_sha:
        continue
    print(run["id"])
' "$head_sha" "$exclude_run_id" "$closed" "$open_heads")

if [ -z "$ids" ]; then
  echo "cancel_pr_runs: nothing still running for ${head_sha:-a closed pull request}"
  exit 0
fi

printf '%s\n' "$ids" | "$(dirname "${BASH_SOURCE[0]}")/cancel_runs.sh" "$repo"
