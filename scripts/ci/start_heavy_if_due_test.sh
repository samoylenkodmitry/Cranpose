#!/usr/bin/env bash
set -euo pipefail

# The heavy lane must run after a quiet stretch and after a failure, and must
# not run again for each merge of a busy hour.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/ci/start_heavy_if_due.sh"

work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT
mkdir -p "$work_dir/bin"
export HEAVY_TEST_DIR="$work_dir"
cat > "$work_dir/bin/gh" <<'GH'
#!/usr/bin/env bash
for arg in "$@"; do
    case "$arg" in
        *actions/runs/*/cancel) id="${arg%/cancel}"; echo "cancel ${id##*/}" >> "$HEAVY_TEST_DIR/calls"; exit 0 ;;
        *actions/runs/*/jobs*)
            conclusion=null
            [ ! -e "$HEAVY_TEST_DIR/failed" ] || conclusion='"failure"'
            echo "{\"jobs\": [{\"conclusion\": \"success\"}, {\"conclusion\": $conclusion}]}"
            exit 0 ;;
        *heavy-selfhosted.yml/dispatches) echo "start" >> "$HEAVY_TEST_DIR/calls"; exit 0 ;;
        *"heavy-selfhosted.yml/runs?branch=main"*) cat "$HEAVY_TEST_DIR/runs.json"; exit 0 ;;
    esac
done
exit 1
GH
chmod +x "$work_dir/bin/gh"

# A run: its id, status, conclusion, age in minutes and event.
run() {
    printf '{"id": %s, "status": "%s", "conclusion": %s, "created_at": "%s", "event": "%s", "head_sha": "1111111111"}' \
        "$1" "$2" "$3" "$(python3 -c '
import datetime, sys
then = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(minutes=float(sys.argv[1]))
print(then.strftime("%Y-%m-%dT%H:%M:%SZ"))' "$4")" "${5:-workflow_dispatch}"
}

failures=0
expect() {
    local description="$1" want="$2" got
    shift 2
    local IFS=,
    echo "{\"workflow_runs\": [$*]}" > "$work_dir/runs.json"
    : > "$work_dir/calls"
    PATH="$work_dir/bin:$PATH" "$SCRIPT" --repo owner/repo > "$work_dir/out" 2>&1 || echo "exit $?" >> "$work_dir/calls"
    got="$(tr '\n' ' ' < "$work_dir/calls")"
    if [ "$got" = "$want" ]; then
        echo "ok: $description"
    else
        echo "FAIL: $description: got '$got', wanted '$want'" >&2
        cat "$work_dir/out" >&2
        failures=$((failures + 1))
    fi
}

expect "main's first run starts" "start "
expect "a lane that passed an hour ago is not due" "" "$(run 9 completed '"success"' 60)"
expect "one that passed four hours ago is" "start " "$(run 9 completed '"success"' 240)"
expect "a push after a failure starts it at once" "start " "$(run 9 completed '"failure"' 60)" "$(run 8 completed '"success"' 90)"
expect "so does one after a cancelled run" "start " "$(run 9 completed '"cancelled"' 60)"
expect "a run that works or waits is left alone" "" "$(run 9 in_progress null 400)"
expect "a pull request's run says nothing about main" "start " \
    "$(run 9 in_progress null 5 pull_request)" "$(run 8 completed '"success"' 240)"
touch "$work_dir/failed"
expect "a working run with a failed job yields to the push" "cancel 9 start " "$(run 9 in_progress null 20)"

exit "$((failures > 0))"
