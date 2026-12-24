#!/usr/bin/env bash
set -euo pipefail

# Merging a pull request does not stop its pull_request runs. On five
# self-hosted runners those runs hold every slot while main waits, so the
# selection below decides whether a merge frees the board or blocks it. It must
# reach queued and running work at the merged head, and it must never touch the
# push run that main is waiting on.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/ci/cancel_pr_runs.sh"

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

not_matched() {
    ! grep -q "$1" "$2"
}

work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT

bin_dir="$work_dir/bin"
mkdir -p "$bin_dir"
calls_file="$work_dir/calls"
runs_file="$work_dir/runs.json"

cat > "$bin_dir/gh" <<'GH'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$CANCEL_PR_RUNS_TEST_CALLS"
for arg in "$@"; do
    case "$arg" in
        *actions/runs/*/cancel)
            if [ -n "${CANCEL_PR_RUNS_TEST_CANCEL_FAILS:-}" ]; then
                echo "simulated cancel failure" >&2
                exit 1
            fi
            exit 0
            ;;
    esac
done
case "$*" in
    *"/pulls?state=open"*) printf 'owner/repo:open-branch\nfork/repo:other-branch\n' ;;
    # Each look at the run gives its next status, and the last one stays.
    *"actions/runs/101 --jq .status")
        looks="$(grep -c 'actions/runs/101 --jq .status' "$CANCEL_PR_RUNS_TEST_CALLS")"
        read -ra statuses <<< "$CANCEL_PR_RUNS_TEST_STATUSES"
        [ "$looks" -le "${#statuses[@]}" ] || looks="${#statuses[@]}"
        echo "${statuses[looks - 1]}"
        ;;
    *) cat "$CANCEL_PR_RUNS_TEST_RUNS" ;;
esac
GH
printf '#!/bin/sh\n' > "$bin_dir/sleep"
chmod +x "$bin_dir/gh" "$bin_dir/sleep"

export CANCEL_PR_RUNS_TEST_CALLS="$calls_file"
export CANCEL_PR_RUNS_TEST_RUNS="$runs_file"

MERGED_SHA="1111111111111111111111111111111111111111"
OTHER_SHA="2222222222222222222222222222222222222222"

cat > "$runs_file" <<JSON
{"workflow_runs": [
  {"id": 101, "event": "pull_request", "status": "queued", "head_sha": "$MERGED_SHA"},
  {"id": 102, "event": "pull_request", "status": "in_progress", "head_sha": "$MERGED_SHA"},
  {"id": 103, "event": "pull_request", "status": "completed", "head_sha": "$MERGED_SHA"},
  {"id": 104, "event": "push", "status": "in_progress", "head_sha": "$MERGED_SHA"},
  {"id": 105, "event": "pull_request", "status": "in_progress", "head_sha": "$OTHER_SHA"},
  {"id": 106, "event": "pull_request", "status": "in_progress", "head_sha": "$MERGED_SHA"}
]}
JSON

run_script() {
    : > "$calls_file"
    PATH="$bin_dir:$PATH" bash "$SCRIPT" --repo owner/repo --head-sha "$MERGED_SHA" --exclude-run-id 106 \
        > "$work_dir/out" 2> "$work_dir/err"
}

status=0
run_script || status=$?
cancelled="$(grep -c 'actions/runs/[0-9]*/cancel' "$calls_file" || true)"

check "a merged pull request's runs are cancelled without error" test "$status" -eq 0
check "the list call really happened, so the assertions below read a live instrument" \
    grep -q 'actions/runs?event=pull_request' "$calls_file"
check "a queued run at the merged head is cancelled" \
    grep -q 'actions/runs/101/cancel' "$calls_file"
check "a running run at the merged head is cancelled" \
    grep -q 'actions/runs/102/cancel' "$calls_file"
check "an already finished run is left alone" \
    not_matched 'actions/runs/103/cancel' "$calls_file"
check "the push run main is waiting on is left alone" \
    not_matched 'actions/runs/104/cancel' "$calls_file"
check "another commit's run is left alone" \
    not_matched 'actions/runs/105/cancel' "$calls_file"
check "the excluded cancel run itself is left alone" \
    not_matched 'actions/runs/106/cancel' "$calls_file"
check "exactly the two superseded runs were cancelled" test "$cancelled" -eq 2


this_repository='{"full_name": "owner/repo"}'
of_branch() {
    printf '{"id": %s, "event": "%s", "status": "%s", "head_sha": "%s", "head_branch": "%s", "path": ".github/workflows/%s", "head_repository": %s}' \
        "$1" "$2" "$3" "$OTHER_SHA" "$4" "$5" "${6:-$this_repository}"
}
cat > "$runs_file" <<JSON
{"workflow_runs": [
  $(of_branch 201 pull_request in_progress closed-branch rust.yml),
  $(of_branch 202 pull_request queued other-branch rust.yml),
  $(of_branch 203 pull_request in_progress open-branch rust.yml),
  $(of_branch 204 pull_request completed closed-branch rust.yml),
  $(of_branch 205 push in_progress main rust.yml),
  $(of_branch 206 pull_request in_progress closed-branch cancel-superseded.yml),
  $(of_branch 207 pull_request queued open-branch rust.yml null)
]}
JSON
: > "$calls_file"
status=0
PATH="$bin_dir:$PATH" bash "$SCRIPT" --repo owner/repo --closed > "$work_dir/out" 2> "$work_dir/err" || status=$?
check "the sweep succeeds" test "$status" -eq 0
check "the sweep takes the runs of closed pull requests and nothing else" \
    test "$(sed -n 's#.*actions/runs/\([0-9]*\)/cancel.*#\1#p' "$calls_file" | tr '\n' ' ')" = "201 202 207 "

cat > "$runs_file" <<'JSON'
{"workflow_runs": []}
JSON
status=0
run_script || status=$?
check "an empty board is not a failure" test "$status" -eq 0
check "an empty board says so instead of staying silent" \
    grep -q 'nothing still running' "$work_dir/out"

cat > "$runs_file" <<JSON
{"workflow_runs": [
  {"id": 101, "event": "pull_request", "status": "queued", "head_sha": "$MERGED_SHA"}
]}
JSON
export CANCEL_PR_RUNS_TEST_CANCEL_FAILS=1
status=0
CANCEL_PR_RUNS_TEST_STATUSES=in_progress run_script || status=$?
check "a runner left holding a slot is reported as a failure" test "$status" -ne 0
status=0
CANCEL_PR_RUNS_TEST_STATUSES=completed run_script || status=$?
check "a run that ended after the list was read is no failure" test "$status" -eq 0
status=0
CANCEL_PR_RUNS_TEST_STATUSES="in_progress completed" run_script || status=$?
check "a run that another cancel is ending is no failure" test "$status" -eq 0
unset CANCEL_PR_RUNS_TEST_CANCEL_FAILS

status=0
PATH="$bin_dir:$PATH" bash "$SCRIPT" --repo owner/repo > /dev/null 2>&1 || status=$?
check "a missing head commit is rejected instead of guessed" test "$status" -eq 2

status=0
PATH="$bin_dir:$PATH" bash "$SCRIPT" --head-sha "$MERGED_SHA" > /dev/null 2>&1 || status=$?
check "a missing repository is rejected instead of guessed" test "$status" -eq 2

if [ "$failures" -ne 0 ]; then
    echo "cancel_pr_runs_test: $failures check(s) failed" >&2
    exit 1
fi
echo "cancel_pr_runs_test: all checks passed"
