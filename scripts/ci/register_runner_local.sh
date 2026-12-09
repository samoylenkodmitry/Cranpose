#!/usr/bin/env bash
# usage: register_runner_local.sh SOURCE_DIR TARGET_DIR NAME LABELS < token
# Runs on the host that will own the runner. Copies an existing Cranpose
# runner folder without its registration, work, logs or service file, then
# registers the copy with GitHub under NAME with only LABELS (no default
# labels, so no job that asks for self-hosted, Linux or macOS can match it).
# The registration token arrives on stdin.
set -euo pipefail
src="$1"
dst="$2"
name="$3"
labels="$4"
repo=samoylenkodmitry/Cranpose
if [ -e "$dst/.runner" ] || [ -e "$dst/.runner_migrated" ]; then
    echo "register_runner: $dst is already registered; nothing changed" >&2
    exit 1
fi
rsync -a \
    --exclude _work --exclude _diag \
    --exclude .runner --exclude .runner_migrated \
    --exclude .credentials --exclude .credentials_rsaparams --exclude .credentials_migrated \
    --exclude .service --exclude .run-now --exclude '*.log' \
    "$src/" "$dst/"
cd "$dst"
# An updated runner keeps bin and externals as absolute links to its own
# versioned folders; the copy must run its own copies, or config.sh reads the
# source runner's registration.
for link in bin externals; do
    if [ -L "$link" ]; then
        target="$(basename "$(readlink "$link")")"
        if [ ! -d "$target" ]; then
            echo "register_runner: $dst/$target is missing; nothing registered" >&2
            exit 1
        fi
        ln -sfn "$dst/$target" "$link"
    fi
done
read -r token
./config.sh --unattended --url "https://github.com/$repo" --token "$token" \
    --name "$name" --labels "$labels" --no-default-labels --work _work
echo "register_runner: $name registered in $dst with labels $labels"
