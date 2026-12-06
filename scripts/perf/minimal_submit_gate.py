#!/usr/bin/env python3
"""Parse Callgrind profiles for the minimal single-node submit bench and gate
per-frame BIN and cranpose_render_wgpu instruction counts against a budget."""

import os
import re
import sys

MODES = ("uncached", "cached-layer", "retained-chunk")
METRICS = ("bin", "crw")


def parse_callgrind_out(path: str, bin_basename: str | None) -> tuple[int, int, int]:
    """Return (total_ir, bin_ir, crw_ir) from a Callgrind .out file."""
    fns: dict[int, str] = {}
    obs: dict[int, str] = {}
    cur_fn: str | None = None
    cur_obj = "unknown"
    skip_next_cost = False
    total = 0
    bin_ir = 0
    crw_ir = 0

    with open(path, encoding="utf-8", errors="replace") as handle:
        for line in handle:
            if line.startswith("summary:"):
                parts = line.split()
                if len(parts) >= 2:
                    total = int(parts[1])
                continue
            if line.startswith(("ob=", "cob=")):
                is_callee = line.startswith("c")
                rest = line.split("=", 1)[1].strip()
                if rest.startswith("("):
                    match = re.match(r"\((\d+)\)\s*(.*)", rest)
                    if match:
                        oid = int(match.group(1))
                        name = match.group(2)
                        if name:
                            obs[oid] = name
                        if not is_callee:
                            cur_obj = obs.get(oid, f"ob_{oid}")
                elif not is_callee:
                    cur_obj = rest
                if not is_callee:
                    skip_next_cost = False
                continue
            if line.startswith(("fn=", "cfn=")):
                is_callee = line.startswith("c")
                rest = line.split("=", 1)[1].strip()
                if rest.startswith("("):
                    match = re.match(r"\((\d+)\)\s*(.*)", rest)
                    if match:
                        fid = int(match.group(1))
                        name = match.group(2)
                        if name:
                            fns[fid] = name
                        if not is_callee:
                            cur_fn = fns.get(fid, f"fn_{fid}")
                elif not is_callee:
                    cur_fn = rest
                if not is_callee:
                    skip_next_cost = False
                continue
            if line.startswith("calls="):
                skip_next_cost = True
                continue
            if line.startswith(("fl=", "fi=", "fe=")):
                skip_next_cost = False
                continue
            if line.startswith(("cfl=", "cfi=", "jcnd=", "jump=")):
                continue
            if not line or (not line[0].isdigit() and line[0] not in "+-*"):
                continue
            if skip_next_cost:
                skip_next_cost = False
                continue
            if cur_fn is None:
                continue
            parts = line.split()
            if len(parts) < 2:
                continue
            try:
                ir = int(parts[-1])
            except ValueError:
                continue
            base = os.path.basename(cur_obj)
            if (bin_basename and base == bin_basename) or base.startswith("wall_full_repaint"):
                bin_ir += ir
            if "cranpose_render_wgpu" in cur_fn:
                crw_ir += ir

    return total, bin_ir, crw_ir


def cmd_parse_out(args: list[str]) -> int:
    if len(args) not in (3, 4):
        print("usage: parse-out MODE FRAMES PATH [BIN_BASENAME]", file=sys.stderr)
        return 2
    mode = args[0]
    frames = int(args[1])
    path = args[2]
    bin_basename = args[3] if len(args) == 4 and args[3] else None
    if frames <= 0:
        print("minimal_submit_gate: frames must be positive", file=sys.stderr)
        return 2
    _total, bin_ir, crw_ir = parse_callgrind_out(path, bin_basename)
    if bin_ir <= 0 or crw_ir <= 0:
        print(
            f"minimal_submit_gate: {mode} collected zero instructions "
            f"(bin={bin_ir}, crw={crw_ir}) in {path}",
            file=sys.stderr,
        )
        return 2
    print(f"{mode} bin {bin_ir / frames:.1f}")
    print(f"{mode} crw {crw_ir / frames:.1f}")
    return 0


def read_run_dir(run_dir: str, frames: int, bin_basename: str | None) -> dict[tuple[str, str], float]:
    values: dict[tuple[str, str], float] = {}
    for mode in MODES:
        path = os.path.join(run_dir, f"{mode}.out")
        if not os.path.isfile(path):
            raise RuntimeError(f"missing Callgrind output {path}")
        _total, bin_ir, crw_ir = parse_callgrind_out(path, bin_basename)
        if bin_ir <= 0 or crw_ir <= 0:
            raise RuntimeError(
                f"{mode} collected zero instructions (bin={bin_ir}, crw={crw_ir}) in {path}"
            )
        values[(mode, "bin")] = bin_ir / frames
        values[(mode, "crw")] = crw_ir / frames
    return values


def cmd_rows(args: list[str]) -> int:
    if len(args) not in (2, 3):
        print("usage: rows RUN_DIR FRAMES [BIN_BASENAME]", file=sys.stderr)
        return 2
    run_dir = args[0]
    frames = int(args[1])
    bin_basename = args[2] if len(args) == 3 and args[2] else None
    values = read_run_dir(run_dir, frames, bin_basename)
    for mode in MODES:
        for metric in METRICS:
            print(f"{mode} {metric} {values[(mode, metric)]:.1f}")
    return 0


def cmd_budget(args: list[str]) -> int:
    if len(args) < 3:
        print("usage: budget FRAMES BIN_BASENAME RUN_DIR...", file=sys.stderr)
        return 2
    frames = int(args[0])
    bin_basename = args[1] or None
    run_dirs = args[2:]
    series: dict[tuple[str, str], list[float]] = {
        (mode, metric): [] for mode in MODES for metric in METRICS
    }
    for run_dir in run_dirs:
        values = read_run_dir(run_dir, frames, bin_basename)
        for key, value in values.items():
            series[key].append(value)
    for mode in MODES:
        for metric in METRICS:
            nums = series[(mode, metric)]
            hi = max(nums)
            spread = hi - min(nums)
            print(f"{mode:<15} {metric:<5} {hi:10.1f} {spread:8.1f}")
    return 0


def load_rows(path: str) -> dict[tuple[str, str], float]:
    rows: dict[tuple[str, str], float] = {}
    with open(path, encoding="utf-8") as handle:
        for raw in handle:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if len(parts) != 3:
                raise RuntimeError(f"bad row line in {path}: {raw.rstrip()}")
            rows[(parts[0], parts[1])] = float(parts[2])
    return rows


def load_budget(path: str) -> dict[tuple[str, str], tuple[float, float]]:
    budgets: dict[tuple[str, str], tuple[float, float]] = {}
    with open(path, encoding="utf-8") as handle:
        for raw in handle:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if len(parts) != 4:
                raise RuntimeError(f"bad budget line in {path}: {raw.rstrip()}")
            budgets[(parts[0], parts[1])] = (float(parts[2]), float(parts[3]))
    return budgets


def cmd_compare(args: list[str]) -> int:
    if len(args) != 2:
        print("usage: compare ROWS_FILE BUDGET_FILE", file=sys.stderr)
        return 2
    rows = load_rows(args[0])
    budgets = load_budget(args[1])
    failed = False
    ordered_keys = list(budgets.keys()) + [k for k in rows.keys() if k not in budgets]

    for key in ordered_keys:
        mode, metric = key
        if key not in rows:
            print(f"{mode:<15} {metric:<5} missing from the run")
            failed = True
            continue
        actual = rows[key]
        if key not in budgets:
            print(f"{mode:<15} {metric:<5} {actual:10.1f}  ROSE {metric} (no budget)")
            failed = True
            continue
        budget, spread = budgets[key]
        limit = budget + spread + 1e-9
        low = budget - spread - 1e-9
        delta = actual - budget
        if actual > limit:
            print(
                f"{mode:<15} {metric:<5} {actual:10.1f}  budget {budget:9.1f} (+{spread:.1f})  "
                f"delta {delta:+8.1f}  ROSE {metric}"
            )
            failed = True
        elif actual < low:
            print(
                f"{mode:<15} {metric:<5} {actual:10.1f}  budget {budget:9.1f} (+{spread:.1f})  "
                f"delta {delta:+8.1f}  fell {metric}"
            )
        else:
            print(
                f"{mode:<15} {metric:<5} {actual:10.1f}  budget {budget:9.1f} (+{spread:.1f})  "
                f"delta {delta:+8.1f}  ok"
            )
    return 1 if failed else 0


def main(argv: list[str]) -> int:
    if not argv:
        print("usage: minimal_submit_gate.py parse-out|rows|budget|compare ...", file=sys.stderr)
        return 2
    cmd, rest = argv[0], argv[1:]
    try:
        if cmd == "parse-out":
            return cmd_parse_out(rest)
        if cmd == "rows":
            return cmd_rows(rest)
        if cmd == "budget":
            return cmd_budget(rest)
        if cmd == "compare":
            return cmd_compare(rest)
        print(f"unknown subcommand: {cmd}", file=sys.stderr)
        return 2
    except RuntimeError as error:
        print(f"minimal_submit_gate: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
