#!/usr/bin/env bash
set -euo pipefail

# shellcheck source=scripts/ci/end_child.sh
source "$(dirname "$0")/end_child.sh"

# Runs a command on the current X server with xfwm4 as its window manager.
#
#   with_window_manager.sh command [args...]
#
# Xvfb alone has no window manager, so nobody gives the focus to a new window
# there or reads its level. Run this on a server and a session bus of its own:
# the window manager takes the whole server, and a daemon on the bus reads its
# settings.

if [[ "$#" -lt 1 ]]; then
    echo "usage: $0 command [args...]" >&2
    exit 64
fi

work_dir="$(mktemp -d)"
wm_pid=""

cleanup() {
    if [[ -n "$wm_pid" ]]; then
        end_child "$wm_pid"
    fi
    rm -r -- "$work_dir" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

# The user of this machine may have settings of xfwm4. An empty folder keeps
# them out, so a run gets the defaults.
mkdir "$work_dir/config"
env -u SESSION_MANAGER XDG_CONFIG_HOME="$work_dir/config" GIO_USE_VFS=local \
    xfwm4 --compositor=off >"$work_dir/xfwm4.log" 2>&1 &
wm_pid=$!

for _ in $(seq 1 200); do
    if xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q "window id"; then
        "$@"
        exit
    fi
    if ! kill -0 "$wm_pid" 2>/dev/null; then
        break
    fi
    sleep 0.05
done

echo "with_window_manager: xfwm4 did not take the display" >&2
cat "$work_dir/xfwm4.log" >&2
exit 1
