#!/usr/bin/env bash
set -euo pipefail

# Two merges a few seconds apart left the second one's boards waiting for the
# whole run of the first. The push replaces an older run while that run is
# young, and it must never cancel one that is close to its verdict: quick
# merges would then keep main without any.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/ci/cancel_young_main_runs.sh"

failures=0
check() {
    local description="$1"
    shift
    if "$@"; then
        echo "ok: $description"
    else
        echo "FAIL: $description" >&2
        failures=$((failures + 1))
    fi
}

work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT
mkdir -p "$work_dir/bin" "$work_dir/jobs"
export YOUNG_RUNS_TEST_DIR="$work_dir"

cat > "$work_dir/bin/gh" <<'GH'
#!/usr/bin/env bash
for arg in "$@"; do
    case "$arg" in
        *actions/runs/*/cancel)
            id="${arg%/cancel}"
            echo "${id##*/}" >> "$YOUNG_RUNS_TEST_DIR/cancelled"
            exit "${YOUNG_RUNS_TEST_CANCEL_STATUS:-0}"
            ;;
        *actions/runs/*/jobs*)
            id="${arg#*actions/runs/}"
            if [ -s "$YOUNG_RUNS_TEST_DIR/failures" ]; then
                sed -i.bak 1d "$YOUNG_RUNS_TEST_DIR/failures"
                echo "gh: HTTP 502 for run ${id%%/*}" >&2
                exit 1
            fi
            cat "$YOUNG_RUNS_TEST_DIR/jobs/${id%%/*}"
            exit 0
            ;;
        *"actions/runs?branch=main&event=push"*)
            cat "$YOUNG_RUNS_TEST_DIR/runs.json"
            exit 0
            ;;
    esac
done
exit 1
GH
chmod +x "$work_dir/bin/gh"

minutes_ago() {
    python3 -c '
import datetime, sys
then = datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(minutes=float(sys.argv[1]))
print(then.strftime("%Y-%m-%dT%H:%M:%SZ"))' "$1"
}

# The jobs of run $1, whose first job a runner started $2 minutes ago and
# ended with the conclusion $3.
started() {
    printf '{"jobs": [
      {"name": "a", "runner_name": "", "started_at": "%s", "conclusion": null},
      {"name": "b", "runner_name": "linux", "started_at": "%s", "conclusion": "%s"},
      {"name": "c", "runner_name": "mac", "started_at": "%s", "conclusion": null}]}\n' \
        "$(minutes_ago 90)" "$(minutes_ago "$2")" "${3:-success}" "$(minutes_ago 1)" > "$work_dir/jobs/$1"
}

PUSHED="1111111111111111111111111111111111111111"
OLDER="2222222222222222222222222222222222222222"
run() {
    printf '{"id": %s, "path": ".github/workflows/%s", "status": "%s", "head_sha": "%s", "conclusion": %s, "updated_at": "%s"}' \
        "$1" "$2" "$3" "$4" "${5:-null}" "$(minutes_ago "${6:-0}")"
}
# Main's runs, with the last verdict of the heavy board $1 minutes ago.
board() {
    cat > "$work_dir/runs.json" <<JSON
{"workflow_runs": [
  $(run 120 rust.yml pending "$OLDER"),
  $(run 110 rust.yml pending "$PUSHED"),
  $(run 109 heavy-selfhosted.yml pending "$PUSHED"),
  $(run 107 heavy-selfhosted.yml pending "$OLDER"),
  $(run 106 rust.yml in_progress "$OLDER"),
  $(run 105 heavy-selfhosted.yml in_progress "$OLDER"),
  $(run 104 rust.yml queued "$OLDER"),
  $(run 103 deploy.yml in_progress "$OLDER"),
  $(run 102 rust.yml completed "$OLDER" '"cancelled"' 1),
  $(run 101 rust.yml completed "$OLDER" '"failure"' 20),
  $(run 100 heavy-selfhosted.yml completed "$OLDER" '"success"' "$1")
]}
JSON
}
board 29
echo '{"jobs": []}' > "$work_dir/jobs/107"
started 106 9
started 105 11
# A queued job has a start time and no runner.
printf '{"jobs": [{"runner_name": null, "started_at": "%s"}]}\n' "$(minutes_ago 40)" > "$work_dir/jobs/104"

cancelled() {
    : > "$work_dir/cancelled"
    status=0
    PATH="$work_dir/bin:$PATH" "$SCRIPT" --repo owner/repo --sha "$PUSHED" --run-id 108 "$@" \
        > "$work_dir/out" 2> "$work_dir/err" || status=$?
    ids="$(sort -u "$work_dir/cancelled" | tr '\n' ' ')"
}

cancelled
check "a push replaces the older runs of both boards that are young or never started" \
    test "$ids" = "104 106 107 "
check "and succeeds" test "$status" -eq 0
check "a run past the limit is left to finish, and the log says so" \
    grep -q "run 105 .* 11 min, .*: left to finish" "$work_dir/err"

cancelled --young-minutes 5
check "the limit is the caller's" test "$ids" = "104 107 "

board 31
cancelled
check "a board without a verdict for half an hour keeps its young run" test "$ids" = "104 106 "
cancelled --verdict-minutes 32
check "the limit of that is the caller's too" test "$ids" = "104 106 107 "

started 105 25 failure
cancelled
check "a run with a failed job yields at any age: that is its verdict" test "$ids" = "104 105 106 "
started 105 11

export YOUNG_RUNS_TEST_CANCEL_STATUS=1
cancelled
unset YOUNG_RUNS_TEST_CANCEL_STATUS
check "a failed cancel is reported and does not stop the others" test "$status/$ids" = "1/104 106 "

echo one > "$work_dir/failures"
cancelled
check "a call that fails once is made again" test "$status/$ids" = "0/104 106 "
printf '%s\n' one two three four > "$work_dir/failures"
cancelled
check "a call that keeps failing ends the job" test "$status/$ids" = "1/"
check "and the log holds GitHub's message" grep -q "HTTP 502 for run 10" "$work_dir/err"
rm "$work_dir/failures"

echo '{"workflow_runs": []}' > "$work_dir/runs.json"
cancelled
check "an empty board is not a failure" test "$status/$ids" = "0/"
check "and says so" grep -q "no older run" "$work_dir/out"

status=0
PATH="$work_dir/bin:$PATH" "$SCRIPT" --repo owner/repo --sha "$PUSHED" > /dev/null 2>&1 || status=$?
check "a missing run id is rejected instead of guessed" test "$status" -eq 2

if [ "$failures" -ne 0 ]; then
    echo "cancel_young_main_runs_test: $failures check(s) failed" >&2
    exit 1
fi
echo "cancel_young_main_runs_test: all checks passed"
