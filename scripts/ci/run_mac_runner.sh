#!/usr/bin/env bash
# usage: run_mac_runner.sh NODE RUNNER_DIR/runsvc.sh
# launchd starts a runner of a Mac with this in place of its runsvc.sh, which
# starts the node of the runner's version. macOS allows a program the files of
# an external disk by the program's path, so each new runner folder and each
# start after an update asked the owner again, and every runner of the Mac hung
# until the click. NODE is a node that the owner allowed. It stays the same
# whatever version the runner has. The runner's updater looks for its service
# by the path of runsvc.sh, so that path stands in the arguments.
set -uo pipefail
node="$1"
cd "$(dirname "$2")" || exit 1
if [ -f .path ]; then
    PATH="$(cat .path)"
    export PATH
fi
# The updater deletes the folders of old versions, and NODE may lie in one.
if [ ! -x "$node" ]; then
    mkdir -p "$(dirname "$node")"
    copy="$(mktemp "$(dirname "$node")/node.XXXXXX")"
    cp externals/node24/bin/node "$copy"
    chmod 755 "$copy"
    mv -f "$copy" "$node"
fi
# RunnerService.js ends its listener on SIGINT, and launchd sends SIGTERM.
trap 'kill -INT "$service"' TERM INT
"$node" ./bin/RunnerService.js &
service=$!
wait "$service"
trap - TERM INT
wait "$service"
