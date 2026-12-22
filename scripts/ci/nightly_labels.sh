#!/usr/bin/env bash
# Prints `linux=<label>` and `mac=<label>` for $GITHUB_OUTPUT: the runner labels
# that the nightly's jobs ask for. At night they name two Linux runners and every
# Mac runner. By day `cranpose-night` names one runner of each system, so a push
# keeps the others.
set -euo pipefail

hour="$(date -u +%H)"
if [ "$((10#$hour))" -lt 5 ]; then
    echo "linux=cranpose-night-pair"
    echo "mac=cranpose-mac"
else
    echo "linux=cranpose-night"
    echo "mac=cranpose-night"
fi
