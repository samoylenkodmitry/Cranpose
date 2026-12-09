#!/usr/bin/env bash
# usage: register_runner.sh HOST SOURCE_DIR TARGET_DIR NAME LABELS
# HOST is an ssh host, or "local" for this Mac. Fetches a registration token
# with gh as the repository owner and hands it to register_runner_local.sh on
# HOST through stdin, so the token never appears in a local command line.
set -euo pipefail
host="$1"
shift
here="$(cd "$(dirname "$0")" && pwd)"
token="$(GH_TOKEN="$(gh auth token --user samoylenkodmitry)" gh api -X POST \
    repos/samoylenkodmitry/Cranpose/actions/runners/registration-token --jq .token)"
if [ "$host" = local ]; then
    printf '%s\n' "$token" | bash "$here/register_runner_local.sh" "$@"
else
    scp -q "$here/register_runner_local.sh" "$host:register_runner_local.sh"
    printf '%s\n' "$token" | ssh "$host" bash register_runner_local.sh "$(printf '%q ' "$@")"
fi
