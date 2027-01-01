#!/usr/bin/env bash
set -euo pipefail

# A restart that comes for a real failure hides it, and one without a bound
# never ends. So each case below states the jobs of a run and the one request
# that may follow.

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/rerun_unacquired.sh"
work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT
mkdir "$work_dir/bin"
# The stand-in answers from files: `jobs` holds the ids and the names of the
# red jobs, `attempt-<n>` those of an earlier attempt, `notes-<id>` the
# annotations of one, `run` the event, the workflow and the branch of the run,
# and `newest` the last run of them.
cat > "$work_dir/bin/gh" <<'GH'
#!/usr/bin/env bash
case "$*" in
    *"-X POST"*) echo "${*: -1}" >> "$FAKE_GH/requests" ;;
    *annotations*) [[ "$*" =~ check-runs/([0-9]+)/ ]]; cat "$FAKE_GH/notes-${BASH_REMATCH[1]}" ;;
    *"/actions/runs/9/jobs?"*) cat "$FAKE_GH/jobs" ;;
    *"/actions/runs/9/attempts/"*"/jobs?"*)
        [[ "$*" =~ attempts/([0-9]+)/ ]]; cat "$FAKE_GH/attempt-${BASH_REMATCH[1]}" ;;
    *"/actions/runs/9 "*) cat "$FAKE_GH/run" ;;
    *"/actions/workflows/7/runs?event=push&branch=main&"*) cat "$FAKE_GH/newest" ;;
    *) exit 1 ;;
esac
GH
chmod +x "$work_dir/bin/gh"
export FAKE_GH="$work_dir" PATH="$work_dir/bin:$PATH"

no_machine="The job was not acquired by Runner of type hosted even after multiple attempts"
echo "$no_machine" | tee "$work_dir/notes-1" > "$work_dir/notes-2"
echo "Process completed with exit code 1." > "$work_dir/notes-3"
echo "The operation was canceled." > "$work_dir/notes-4"
# The jobs 5, 6 and 7 are copies that a restart of another job left.
touch "$work_dir/notes-5" "$work_dir/notes-6" "$work_dir/notes-7"
printf '1\tjob 5\n3\tjob 6\n4\tjob 2\n' > "$work_dir/attempt-1"
printf '6\tjob 6\n7\tjob 5\n' > "$work_dir/attempt-2"
echo "workflow_dispatch 7 main" > "$work_dir/run"
echo 10 > "$work_dir/newest"

failures=0
# expect DESCRIPTION REQUESTS EXIT ATTEMPT JOB...
expect() {
    local description="$1" requests="$2" status="$3" attempt="$4" got=0
    shift 4
    printf '%s\n' "$@" | sed $'s/.*/&\tjob &/' > "$work_dir/jobs"
    : > "$work_dir/requests"
    bash "$SCRIPT" --repo owner/repo --run-id 9 --attempt "$attempt" 2> /dev/null || got=$?
    if [ "$(cat "$work_dir/requests")" = "$requests" ] && [ "$got" -eq "$status" ]; then
        echo "ok: $description"
    else
        echo "FAIL: $description (exit $got): $(cat "$work_dir/requests")" >&2
        failures=$((failures + 1))
    fi
}

expect "a run that lacked only machines restarts as a whole" \
    "repos/owner/repo/actions/runs/9/rerun-failed-jobs" 0 1 1 2
expect "beside a real failure only a job without a machine restarts" \
    "repos/owner/repo/actions/jobs/2/rerun" 0 1 3 2 4
expect "a real failure and a cancelled job stay as they are" "" 0 1 3 4
expect "the last attempt but one restarts" \
    "repos/owner/repo/actions/runs/9/rerun-failed-jobs" 0 5 1
expect "the last attempt ends red" "" 1 6 1
expect "a copied job without a machine restarts before one that had its turn" \
    "repos/owner/repo/actions/jobs/5/rerun" 0 2 3 2 5
expect "the reason of a job copied twice comes from the first attempt" \
    "repos/owner/repo/actions/runs/9/rerun-failed-jobs" 0 3 5
expect "the copy of a real failure stays as it is" "" 0 2 6
echo "push 7 main" > "$work_dir/run"
expect "a run that a newer push replaced stays ended" "" 0 1 1 2
echo 9 > "$work_dir/newest"
expect "the newest run of a push restarts" \
    "repos/owner/repo/actions/runs/9/rerun-failed-jobs" 0 1 1 2

exit "$((failures > 0))"
