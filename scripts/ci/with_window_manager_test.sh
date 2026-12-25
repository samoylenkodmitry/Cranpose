#!/usr/bin/env bash
# with_window_manager.sh passes on the status of its command and ends, also
# when its window manager ignores the end signal, and leaves no process.
set -uo pipefail

script="$(cd "$(dirname "$0")" && pwd)/with_window_manager.sh"
work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir"' EXIT

mkdir "$work_dir/bin"
cat > "$work_dir/bin/xfwm4" <<'FAKE'
#!/usr/bin/env bash
trap '' TERM
echo "$$" > "$WM_PID_FILE"
while :; do sleep 0.2; done
FAKE
cat > "$work_dir/bin/xprop" <<'FAKE'
#!/usr/bin/env bash
[ -s "$WM_PID_FILE" ] && echo "_NET_SUPPORTING_WM_CHECK(WINDOW): window id # 0x1"
FAKE
chmod +x "$work_dir/bin/xfwm4" "$work_dir/bin/xprop"

export WM_PID_FILE="$work_dir/wm.pid"
PATH="$work_dir/bin:$PATH" bash "$script" bash -c 'exit 7' &
run=$!
for _ in $(seq 1 200); do
    kill -0 "$run" 2>/dev/null || break
    sleep 0.05
done
if kill -0 "$run" 2>/dev/null; then
    kill -KILL "$run" "$(cat "$WM_PID_FILE")"
    echo "FAIL: the script waits for a window manager that ignores the end signal"
    exit 1
fi
wait "$run"
status=$?
if [ "$status" -ne 7 ]; then
    echo "FAIL: the script ends with $status, not with the 7 of its command"
    exit 1
fi
if kill -0 "$(cat "$WM_PID_FILE")" 2>/dev/null; then
    kill -KILL "$(cat "$WM_PID_FILE")"
    echo "FAIL: the window manager still runs"
    exit 1
fi
echo "with_window_manager: all checks passed"
