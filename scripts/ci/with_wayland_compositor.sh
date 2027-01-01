#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=scripts/ci/end_child.sh
source "$(dirname "$0")/end_child.sh"

# Runs a command as a client of a Wayland compositor that shows itself on the
# current X server.
#
#   with_wayland_compositor.sh command [args...]
#
# wayland_compositor.qml is the compositor. It needs qml6 and Qt's Wayland
# module (qt6-declarative and qt6-wayland on Arch). The command gets no
# DISPLAY, since a Cranpose app takes an X server over a compositor.
# COMPOSITOR_DISPLAY names the X server: its pointer and its keys reach the
# windows of the command through the compositor. Run this on a server of its
# own.

if [[ "$#" -lt 1 ]]; then
    echo "usage: $0 command [args...]" >&2
    exit 64
fi

work_dir="$(mktemp -d)"
compositor_pid=""

cleanup() {
    if [[ -n "$compositor_pid" ]]; then
        end_child "$compositor_pid"
    fi
    rm -r -- "$work_dir" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

# The socket of the compositor lies in a folder that no other run uses.
export XDG_RUNTIME_DIR="$work_dir"
QT_QPA_PLATFORM=xcb qml6 "$(dirname "$0")/wayland_compositor.qml" >"$work_dir/compositor.log" 2>&1 &
compositor_pid=$!

for _ in $(seq 1 200); do
    if [[ -S "$work_dir/cranpose-robot" ]]; then
        env -u DISPLAY COMPOSITOR_DISPLAY="$DISPLAY" WAYLAND_DISPLAY=cranpose-robot "$@"
        exit
    fi
    if ! kill -0 "$compositor_pid" 2>/dev/null; then
        break
    fi
    sleep 0.05
done

echo "with_wayland_compositor: the compositor did not open its socket" >&2
cat "$work_dir/compositor.log" >&2
exit 1
