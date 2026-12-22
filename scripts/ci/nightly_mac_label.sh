#!/usr/bin/env bash
# Prints `mac=<label>` for $GITHUB_OUTPUT: the runner label that the nightly's
# Mac jobs ask for. At night that is the label of every Mac runner. By day one
# runner on macm3 carries it, so a push keeps the others.
set -euo pipefail

hour="$(date -u +%H)"
if [ "$((10#$hour))" -lt 5 ]; then
    echo "mac=cranpose-mac"
else
    echo "mac=cranpose-night"
fi
