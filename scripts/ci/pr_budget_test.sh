#!/usr/bin/env bash
set -euo pipefail

# A pull request's answer must stay within twenty minutes of actual work and
# must not occupy Mac runners. Waiting for the host capacity lock on samarch-1
# does not count against work time: jobs wrapped in `with_host_lock.sh` enforce
# a 20-minute work budget (1200s) and allow up to 65 minutes wall time (45m max
# lock wait + 20m work) so a queued measurement never cancels a waiting job.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

python3 - "$REPO_ROOT" <<'PYTHON_BUDGET'
import sys, pathlib, re

# The standard library only. PyYAML is present on some machines in this fleet
# and absent on others, and a gate that runs both in `precommit` and in CI
# must not depend on which one it landed on.
WORK_BUDGET_MIN = 20
WORK_BUDGET_SECS = WORK_BUDGET_MIN * 60
LOCK_WALL_BUDGET_MIN = 65
NOT_ON_PR_GUARDS = {
    "github.event_name != 'pull_request'",
    "github.event_name != 'pull_request' || (github.event.pull_request.head.repo.full_name == github.repository && contains(github.event.pull_request.labels.*.name, 'ci-full'))",
}
JOB = re.compile(r"^  ([A-Za-z0-9_-]+):\s*$")
ATTR = re.compile(r"^    ([a-z-]+):\s*(.*)$")
ENV_VAR = re.compile(r"^\s+([A-Z0-9_]+):\s*(.*)$")
ON_PULL_REQUEST = re.compile(r"^  pull_request:\s*$")

root = pathlib.Path(sys.argv[1])
failures = []
checked = 0


def parse_env_block(lines):
    env = {}
    in_env = False
    env_indent = 0
    for line in lines:
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = len(line) - len(line.lstrip(" "))
        if not in_env:
            if stripped == "env:":
                in_env = True
                env_indent = indent
            continue
        if indent <= env_indent:
            in_env = False
            continue
        match = ENV_VAR.match(line)
        if match:
            env[match.group(1)] = match.group(2).strip().strip('"').strip("'")
    return env


def judge(path, name, attrs, job_lines, workflow_env):
    global checked
    # Only an exact guard that excludes normal pull requests (or gates on the
    # opt-in `ci-full` label) removes a job from the pull-request lane.
    guard = " ".join(attrs.get("if", "").split())
    if guard in NOT_ON_PR_GUARDS:
        return
    checked += 1

    runs_on = attrs.get("runs-on", "")
    if "macOS" in runs_on or "cranpose-mac" in runs_on:
        failures.append(f"{path.name}:{name} runs on macOS in the pull-request lane ({runs_on})")

    timeout = attrs.get("timeout-minutes")
    if timeout is None:
        failures.append(f"{path.name}:{name} has no timeout-minutes")
        return

    job_text = "\n".join(job_lines)
    uses_host_lock = "with_host_lock.sh" in job_text
    job_env = {**workflow_env, **parse_env_block(job_lines)}

    if uses_host_lock:
        budget_secs_raw = job_env.get("CRANPOSE_HOST_WORK_BUDGET_SECS")
        budget_file = job_env.get("CRANPOSE_HOST_WORK_BUDGET_FILE")
        if budget_secs_raw is None or not budget_secs_raw.isdigit():
            failures.append(
                f"{path.name}:{name} uses with_host_lock.sh without an integer CRANPOSE_HOST_WORK_BUDGET_SECS"
            )
        elif int(budget_secs_raw) > WORK_BUDGET_SECS:
            failures.append(
                f"{path.name}:{name} allows {budget_secs_raw}s of work (max {WORK_BUDGET_SECS}s)"
            )
        if not budget_file:
            failures.append(
                f"{path.name}:{name} uses with_host_lock.sh without CRANPOSE_HOST_WORK_BUDGET_FILE"
            )
        max_wall = LOCK_WALL_BUDGET_MIN
    else:
        max_wall = WORK_BUDGET_MIN

    if timeout.isdigit():
        if int(timeout) > max_wall:
            failures.append(f"{path.name}:{name} allows {timeout} minutes (max {max_wall})")
        return
    found = re.search(r"pull_request'\s*&&\s*(\d+)", timeout)
    if not found:
        failures.append(f"{path.name}:{name} has a timeout this check cannot read: {timeout}")
    elif int(found.group(1)) > max_wall:
        failures.append(f"{path.name}:{name} allows {found.group(1)} minutes on a pull request (max {max_wall})")


for path in sorted((root / ".github/workflows").glob("*.yml")):
    lines = path.read_text().split("\n")
    try:
        jobs_at = next(i for i, line in enumerate(lines) if line.rstrip() == "jobs:")
    except StopIteration:
        failures.append(f"{path.name} has no `jobs:` block; this check cannot read it")
        continue

    if not any(ON_PULL_REQUEST.match(line) for line in lines[:jobs_at]):
        continue

    workflow_env = parse_env_block(lines[:jobs_at])

    parsed = 0
    name, attrs, job_lines = None, {}, []
    for line in lines[jobs_at + 1:]:
        if line.strip() and not line.startswith(" "):
            break
        job = JOB.match(line)
        if job:
            if name is not None:
                parsed += 1
                judge(path, name, attrs, job_lines, workflow_env)
            name, attrs, job_lines = job.group(1), {}, [line]
            continue
        if name is not None:
            job_lines.append(line)
        attr = ATTR.match(line)
        if attr and name is not None:
            attrs.setdefault(attr.group(1), attr.group(2).strip())
    if name is not None:
        parsed += 1
        judge(path, name, attrs, job_lines, workflow_env)

    if parsed == 0:
        failures.append(f"{path.name} triggers on pull_request but no job was parsed")

if checked == 0:
    failures.append("no pull-request job was checked at all")

if failures:
    print(
        f"FAIL: pull-request lane checks must stay Linux-only and within {WORK_BUDGET_MIN}m of work:",
        file=sys.stderr,
    )
    for line in failures:
        print(f"  {line}", file=sys.stderr)
    sys.exit(1)

print(
    f"pull-request budget: all {checked} Linux job(s) capped at {WORK_BUDGET_MIN}m of work "
    f"(up to {LOCK_WALL_BUDGET_MIN}m wall time when waiting on the host lock)"
)
PYTHON_BUDGET
