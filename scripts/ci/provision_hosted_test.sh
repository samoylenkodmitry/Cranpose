#!/usr/bin/env bash
set -euo pipefail

# A gate must run the same version of its tool on GitHub's machines and on ours,
# and the script that calls sudo must refuse to work on ours.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/ci/provision_hosted.sh"
failures=0

if got="$(RUNNER_ENVIRONMENT=self-hosted PATH="$PATH" "$SCRIPT" lint 2>&1)"; then
    echo "FAIL: it worked on a machine of ours: $got" >&2
    failures=$((failures + 1))
else
    echo "ok: it refuses a machine of ours"
fi

python3 - "$REPO_ROOT" <<'PYTHON' || failures=$((failures + 1))
import pathlib
import re
import sys

root = pathlib.Path(sys.argv[1])
hosted = (root / "scripts/ci/provision_hosted.sh").read_text()
floor = (root / "scripts/ci/wasm_feature_floor.sh").read_text()
workflows = (root / "scripts/ci/workflow_lint.sh").read_text()
ours = dict(re.findall(r"cargo install (\S+) --locked --version ([0-9.]+)", (root / "justfile").read_text()))
ours["wasm-tools"] = re.search(r"^version=(\S+)$", floor, re.M)[1]
ours["actionlint"] = re.search(r'^VERSION="(\S+)"$', workflows, re.M)[1]

there = dict(re.findall(r"^ +build (\S+) ([0-9.]+)", hosted, re.M))
for name, address in re.findall(r"^ *fetch (\S+) [0-9a-f]{64} \\\n +(\S+)$", hosted, re.M):
    there[name] = re.search(r"/releases/download/v?([0-9.]+)/", address)[1]
shared = sorted(ours.keys() & there.keys())
wrong = [f"{name}: {there[name]} there and {ours[name]} here" for name in shared if there[name] != ours[name]]
if len(shared) < 6:
    wrong.append(f"found only {shared} in both places; this check has drifted")
if wrong:
    sys.exit("FAIL: the tools of GitHub's machines differ from ours:\n  " + "\n  ".join(wrong))
print(f"ok: {', '.join(shared)} have one version everywhere")
PYTHON

exit "$((failures > 0))"
