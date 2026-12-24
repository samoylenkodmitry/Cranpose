#!/usr/bin/env bash
# usage: install_mac_runner_agent.sh RUNNER_DIR [NODE]
# Runs on a Mac. Makes launchd start the registered runner in RUNNER_DIR with
# run_mac_runner.sh and NODE, and starts it when it does not run. A runner that
# runs takes NODE at its next start. NODE is by default the node of the
# runner's present version; a new folder on an external disk needs one that
# the owner allowed there, such as that of an older runner.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
cd "$1"
dir="$(pwd -P)"
node="${2:-$(cd externals/node24/bin && pwd -P)/node}"
if [ ! -e .runner ] && [ ! -e .runner_migrated ]; then
    echo "install_mac_runner_agent: $dir is not registered" >&2
    exit 1
fi
if [ ! -x "$node" ]; then
    echo "install_mac_runner_agent: there is no node at $node" >&2
    exit 1
fi
[ -f .service ] || ./svc.sh install
agent="$(cat .service)"
# The script lies on the internal disk, which macOS asks nobody about.
launcher="$HOME/.local/share/cranpose-ci/run_mac_runner.sh"
mkdir -p "$(dirname "$launcher")"
install -m 755 "$here/run_mac_runner.sh" "$launcher"
arguments="$(printf '%s\n' /bin/bash "$launcher" "$node" "$dir/runsvc.sh" \
    | python3 -c 'import json, sys; print(json.dumps(sys.stdin.read().splitlines()))')"
plutil -replace ProgramArguments -json "$arguments" "$agent"
plutil -lint "$agent"
name="$(plutil -extract Label raw "$agent")"
if ! launchctl print "gui/$(id -u)/$name" > /dev/null 2>&1; then
    launchctl bootstrap "gui/$(id -u)" "$agent"
fi
echo "install_mac_runner_agent: $name starts with $node"
