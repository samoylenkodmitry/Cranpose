#!/usr/bin/env bash
# Contract test for `just workflow-lint`: checks that all repository workflows
# pass cleanly and that a fixture workflow with a colon in a plain job name
# fails with the offending line number.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. All checked-in workflows must pass silently.
main_out="$(cd "$REPO_ROOT" && just workflow-lint 2>&1)"
if [[ -n "$main_out" ]]; then
    echo "FAIL: expected no output from \`just workflow-lint\` on main, got:" >&2
    echo "$main_out" >&2
    exit 1
fi
echo "ok: checked-in workflows pass workflow-lint with no output"

# 2. A plain job name containing ': ' must fail with the exact line number.
fixture="$TMP_DIR/bad-job-name.yml"
cat > "$fixture" <<'YAML'
name: Bad job name fixture
on: push
jobs:
  broken:
    name: feature tests: mac
    runs-on: [self-hosted, Linux, cranpose-linux]
    steps:
      - run: echo ok
YAML

set +e
bad_out="$(cd "$REPO_ROOT" && just workflow-lint "$fixture" 2>&1)"
bad_rc=$?
set -e

if [[ $bad_rc -eq 0 ]]; then
    echo "FAIL: expected \`just workflow-lint\` to reject colon in plain job name" >&2
    exit 1
fi
if [[ "$bad_out" != *"$fixture:5:"* ]]; then
    echo "FAIL: expected failure output to cite line 5 ($fixture:5:), got:" >&2
    echo "$bad_out" >&2
    exit 1
fi
echo "ok: fixture with colon in plain job name fails at line 5"
echo "workflow lint: all checks passed"
