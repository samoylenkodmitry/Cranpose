#!/usr/bin/env bash
set -euo pipefail

# The nightly skips its copy of a heavy-lane job only when that job passed on
# the nightly's own commit. A wrong answer either skips a check that never
# passed or keeps the nightly repeating an hour of finished work.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/ci/heavy_passed.sh"

failures=0
expect() {
    local description="$1" want="$2" got="$3"
    if [ "$got" = "$want" ]; then
        echo "ok: $description"
    else
        echo "FAIL: $description: want $want, got $got" >&2
        failures=$((failures + 1))
    fi
}

work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT
bin_dir="$work_dir/bin"
mkdir -p "$bin_dir"

cat > "$bin_dir/gh" <<'GH'
#!/usr/bin/env bash
[ -n "${HEAVY_TEST_FAIL:-}" ] && exit 1
case "$*" in
    */runs/1/jobs*) cat "$HEAVY_TEST_DIR/jobs-1.json" ;;
    */runs/2/jobs*) cat "$HEAVY_TEST_DIR/jobs-2.json" ;;
    *) cat "$HEAVY_TEST_DIR/runs.json" ;;
esac
GH
chmod +x "$bin_dir/gh"
export HEAVY_TEST_DIR="$work_dir"

run() { PATH="$bin_dir:$PATH" "$SCRIPT" --repo o/r --sha abc 2>/dev/null; }

# A cancelled run and its rerun: a job counts when any attempt passed it.
echo '{"workflow_runs": [{"id": 1}, {"id": 2}]}' > "$work_dir/runs.json"
echo '{"jobs": [{"name": "tests (mac)", "conclusion": "cancelled"}, {"name": "clippy + docs (mac)", "conclusion": "failure"}]}' > "$work_dir/jobs-1.json"
echo '{"jobs": [{"name": "tests (mac)", "conclusion": "success"}, {"name": "iOS build (self-hosted)", "conclusion": "success"}, {"name": "clippy + docs (mac)", "conclusion": "skipped"}]}' > "$work_dir/jobs-2.json"
expect "only jobs that passed count, once each" \
    'heavy_passed=["iOS build (self-hosted)","tests (mac)"]' "$(run)"

echo '{"workflow_runs": []}' > "$work_dir/runs.json"
expect "a commit the heavy lane never ran passes nothing" 'heavy_passed=[]' "$(run)"

expect "an API failure makes the nightly run everything" 'heavy_passed=[]' "$(HEAVY_TEST_FAIL=1 run)"

[ "$failures" -eq 0 ] || exit 1
