# shellcheck shell=bash
# Sourced: `end_child PID` ends a child of this shell and waits for it. A child
# that ignores the end signal for two seconds is killed. xfwm4 did so once
# after its display had gone, and held the host lock for four hours.
end_child() {
    kill "$1" 2>/dev/null || true
    for _ in $(seq 1 40); do
        kill -0 "$1" 2>/dev/null || break
        sleep 0.05
    done
    if kill -0 "$1" 2>/dev/null; then
        kill -KILL "$1" 2>/dev/null || true
    fi
    wait "$1" 2>/dev/null || true
}
