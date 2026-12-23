#!/usr/bin/env python3
"""Workspace clippy with a budget for each lint that still has hits.

    clippy_budget.py            # fail on any warning outside the budget, or a count over it
    clippy_budget.py --lower    # also write the counts that fell below their budget
    clippy_budget.py --count    # print every budgeted lint's count and change nothing

Optional `--platform macos|linux` selects which budget table applies (default:
the host OS). Linux adds the signed per-lint delta from `[linux_offset]` onto
the base count in `[lints]`. `--lower` lowers `[lints]` by the drop while
leaving `[linux_offset]` intact so cross-platform cleanups keep both tables
aligned.

A lint with no hits left belongs in `[workspace.lints]` of Cargo.toml, where
every clippy run of every target denies it. A lint that still has hits is
listed in clippy_budget.toml with today's count: this script turns it on as a
warning for one workspace run, counts each site once (a site linted in the
library and again in its test target is one site) and fails when the count is
over the budget, naming the sites that this target's last run within that
budget did not have. Without such a run it names the sites in files the branch
changed. A lower count passes with a note. Any other warning fails as
`-D warnings` would.
"""

import collections
import json
import pathlib
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
BUDGET_FILE = ROOT / "scripts/ci/clippy_budget.toml"
# Beside the build, because a target that CI keeps loses every other file.
PASSED_SITES = ROOT / "target/debug/clippy-budget-passed.json"


def load_budgets() -> tuple[dict[str, int], dict[str, int]]:
    data = tomllib.loads(BUDGET_FILE.read_text())
    return data["lints"], data.get("linux_offset", {})


def write_budgets(budgets: dict[str, int]) -> None:
    text = BUDGET_FILE.read_text()
    start = text.index("[lints]")
    head = text[:start]
    after = text[start + len("[lints]") :]
    next_section = after.find("\n[")
    tail = after[next_section:] if next_section != -1 else ""
    body = "".join(f'"{lint}" = {count}\n' for lint, count in sorted(budgets.items()))
    BUDGET_FILE.write_text(f"{head}[lints]\n{body}{tail}")


def parse_args(argv: list[str]) -> tuple[str, str]:
    mode = ""
    platform = "linux" if sys.platform == "linux" else "macos"
    args = iter(argv[1:])
    for arg in args:
        if arg in ("--lower", "--count") and not mode:
            mode = arg
        elif arg == "--platform":
            value = next(args, "")
            if value not in ("macos", "linux"):
                print(__doc__, file=sys.stderr)
                raise SystemExit(2)
            platform = value
        else:
            print(__doc__, file=sys.stderr)
            raise SystemExit(2)
    return mode, platform


def lint_flag(lint: str) -> list[str]:
    return ["-W", lint]


def run_clippy(lints: list[str]) -> list[dict]:
    command = ["cargo", "clippy", "--workspace", "--all-targets", "--keep-going", "--message-format=json", "--"]
    for lint in lints:
        command += lint_flag(lint)
    result = subprocess.run(command, cwd=ROOT, capture_output=True, text=True)
    messages = []
    for line in result.stdout.splitlines():
        try:
            record = json.loads(line)
        except json.JSONDecodeError:
            continue
        if record.get("reason") == "compiler-message":
            messages.append(record["message"])
    if result.returncode != 0 and not any(m["level"] == "error" for m in messages):
        sys.stderr.write(result.stderr)
        raise SystemExit(f"clippy-budget: cargo clippy exited {result.returncode}")
    return messages


def site(message: dict) -> tuple[str, int, int, str] | None:
    for span in message["spans"]:
        if span["is_primary"]:
            text = span["text"][0]["text"].strip() if span.get("text") else ""
            return span["file_name"], span["line_start"], span["column_start"], text
    return None


def new_sites(found: set[tuple], passed: list[list[str]]) -> list[tuple]:
    # The text of a line names a site: an edit above it moves its number.
    known = collections.Counter(map(tuple, passed))
    new = []
    for place in sorted(found):
        known[place[0], place[3]] -= 1
        if known[place[0], place[3]] < 0:
            new.append(place)
    return new


def changed_files() -> set[str]:
    base = subprocess.run(
        ["git", "merge-base", "HEAD", "origin/main"], cwd=ROOT, capture_output=True, text=True
    ).stdout.strip()
    if not base:
        return set()
    diff = subprocess.run(
        ["git", "diff", "--name-only", base], cwd=ROOT, capture_output=True, text=True
    ).stdout
    return set(diff.split())


def main(argv: list[str]) -> int:
    mode, platform = parse_args(argv)
    base_budgets, linux_offsets = load_budgets()
    offsets = linux_offsets if platform == "linux" else {}
    unknown = sorted(set(offsets) - set(base_budgets))
    if unknown:
        print(f"clippy-budget: unknown lint(s) in [linux_offset]: {', '.join(unknown)}", file=sys.stderr)
        return 1
    budgets = {lint: base + offsets.get(lint, 0) for lint, base in base_budgets.items()}
    sites: dict[str, set[tuple[str, int, int, str]]] = {lint: set() for lint in budgets}
    unbudgeted: dict[tuple, str] = {}
    for message in run_clippy(list(budgets)):
        code = (message.get("code") or {}).get("code") or ""
        where = site(message)
        if message["level"] == "warning" and where is None:
            continue
        if code in sites and message["level"] == "warning":
            sites[code].add(where)
        elif message["level"] in ("warning", "error"):
            unbudgeted.setdefault((code, where, message["message"]), message["rendered"])

    counts = {lint: len(found) for lint, found in sites.items()}
    if mode == "--count":
        listing = ROOT / "target/clippy-budget-sites.json"
        listing.parent.mkdir(exist_ok=True)
        listing.write_text(json.dumps({lint: sorted(found) for lint, found in sites.items()}))
        for rendered in unbudgeted.values():
            sys.stdout.write(rendered)
        for lint, count in sorted(counts.items(), key=lambda item: -item[1]):
            offset = offsets.get(lint, 0)
            note = f" = {base_budgets[lint]} {offset:+d}" if offset else ""
            print(f"{count:6} {lint} (budget {budgets[lint]}{note})")
        print(f"{len(unbudgeted):6} other warnings or errors; sites in {listing.relative_to(ROOT)}")
        return 0

    failures = []
    for rendered in unbudgeted.values():
        sys.stdout.write(rendered)
    if unbudgeted:
        failures.append(f"{len(unbudgeted)} warning(s) or error(s) outside the budget")

    passed = json.loads(PASSED_SITES.read_text()) if PASSED_SITES.exists() else {}
    lowered = dict(base_budgets)
    for lint, count in sorted(counts.items()):
        budget = budgets[lint]
        if count > budget:
            if lint in passed:
                origin, new = "not in the last run within the budget", new_sites(sites[lint], passed[lint])
            else:
                changed = changed_files()
                origin, new = "in files this branch changed", sorted(s for s in sites[lint] if s[0] in changed)
            listing = "".join(f"\n    {file}:{line}:{column}  {text}" for file, line, column, text in new)
            failures.append(
                f"{lint}: {count} sites, over the {platform} budget of {budget}; fix the new ones"
                + (f" ({origin}:{listing})" if listing else "")
            )
            continue
        passed[lint] = sorted((file, text) for file, _, _, text in sites[lint])
        if count < budget:
            lowered[lint] = base_budgets[lint] - (budget - count)
            if mode != "--lower":
                hint = (
                    "`just clippy-budget-lower` (or update [linux_offset] for a Linux-only site)"
                    if platform == "linux"
                    else "`just clippy-budget-lower`"
                )
                print(f"clippy-budget: {lint}: {count} sites, under the {platform} budget of {budget}; {hint} writes it")
    if mode == "--lower" and not unbudgeted and lowered != base_budgets:
        write_budgets(lowered)
        print(f"clippy-budget: lowered budgets in {BUDGET_FILE.relative_to(ROOT)}")

    for failure in failures:
        print(f"clippy-budget: {failure}", file=sys.stderr)
    if not unbudgeted:
        PASSED_SITES.parent.mkdir(parents=True, exist_ok=True)
        PASSED_SITES.write_text(json.dumps(passed))
    if not failures:
        total = sum(counts.values())
        print(f"clippy-budget: {len(counts)} budgeted lints, {total} sites, all within budget")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
