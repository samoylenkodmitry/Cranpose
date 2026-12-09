#!/usr/bin/env bash
# usage: install_user_runner_unit.sh RUNNER_DIR UNIT_NAME
# Runs on a Linux host with lingering on. Writes a user systemd unit that
# runs the registered runner in RUNNER_DIR (the shape of the cranboard runner
# units on samarch-1), then enables and starts it.
set -euo pipefail
dir="$1"
unit="$2"
if [ ! -e "$dir/.runner" ] && [ ! -e "$dir/.runner_migrated" ]; then
    echo "install_user_runner_unit: $dir is not registered" >&2
    exit 1
fi
mkdir -p "$HOME/.config/systemd/user"
file="$HOME/.config/systemd/user/$unit.service"
if [ -e "$file" ]; then
    echo "install_user_runner_unit: $file exists; nothing changed" >&2
    exit 1
fi
cat > "$file" <<EOF
[Unit]
Description=GitHub Actions runner $unit for samoylenkodmitry/Cranpose
After=network-online.target

[Service]
ExecStart=$dir/runsvc.sh
WorkingDirectory=$dir
KillMode=process
KillSignal=SIGTERM
TimeoutStopSec=5min
Restart=always

[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload
systemctl --user enable --now "$unit.service"
systemctl --user is-active "$unit.service"
