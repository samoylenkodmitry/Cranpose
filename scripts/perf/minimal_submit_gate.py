#!/usr/bin/env python3
"""Parse Callgrind profiles for the minimal single-node submit bench and gate
the per-frame instructions and frees of the measured frames against a budget.

`rest` is every instruction counted while measure_minimal_frames runs, in
every object (the binary, libc, the driver), less the inclusive instructions
of the calls into the allocator. The allocator's own cost moves by hundreds
of instructions a frame between runs of one binary, as glibc's bins follow
the GPU's timing; the rest repeats within tens. `frees` is the number of
calls into free from outside the allocator: a new allocation in the frame
adds one. Callgrind miscounts the calls into malloc that Rust's allocator
shim makes by a jump, so the frees count the allocations. `total`, `alloc`,
`bin` (self instructions inside the bench binary) and `crw` (self
instructions of cranpose_render_wgpu functions) print beside them as
diagnostics."""

import os
import re
import sys

MODES = ("uncached", "cached-layer", "retained-chunk", "segment-mix")
GATED = ("rest", "frees")
DIAGNOSTICS = ("total", "alloc", "bin", "crw")
ALLOCATOR = frozenset(
    ("malloc", "free", "realloc", "calloc", "posix_memalign", "aligned_alloc", "memalign")
)
METRICS = GATED + DIAGNOSTICS


def parse_callgrind_out(path: str, bin_basename: str | None) -> dict[str, int]:
    """Return the total, allocator, rest, bin and crw instructions and the
    frees of a Callgrind .out file."""
    fns: dict[int, str] = {}
    obs: dict[int, str] = {}
    cur_fn: str | None = None
    callee: str | None = None
    cur_obj = "unknown"
    skip_next_cost = False
    allocator_call = False
    total = 0
    alloc_ir = 0
    frees = 0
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
                        if is_callee:
                            callee = fns.get(fid, f"fn_{fid}")
                        else:
                            cur_fn = fns.get(fid, f"fn_{fid}")
                elif is_callee:
                    callee = rest
                else:
                    cur_fn = rest
                if not is_callee:
                    skip_next_cost = False
                continue
            if line.startswith("calls="):
                skip_next_cost = True
                allocator_call = callee in ALLOCATOR and cur_fn not in ALLOCATOR
                if allocator_call and callee == "free":
                    frees += int(line.split("=", 1)[1].split()[0])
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
                if allocator_call:
                    allocator_call = False
                    parts = line.split()
                    if len(parts) >= 2:
                        alloc_ir += int(parts[-1])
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

    return {
        "rest": total - alloc_ir,
        "frees": frees,
        "total": total,
        "alloc": alloc_ir,
        "bin": bin_ir,
        "crw": crw_ir,
    }


def per_frame(mode: str, path: str, frames: int, bin_basename: str | None) -> dict[str, float]:
    counts = parse_callgrind_out(path, bin_basename)
    if counts["total"] <= 0:
        raise RuntimeError(f"{mode} collected zero instructions in {path}")
    return {metric: counts[metric] / frames for metric in METRICS}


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
    values = per_frame(mode, path, frames, bin_basename)
    for metric in METRICS:
        print(f"{mode} {metric} {values[metric]:.2f}")
    return 0


def read_run_dir(run_dir: str, frames: int, bin_basename: str | None) -> dict[tuple[str, str], float]:
    values: dict[tuple[str, str], float] = {}
    for mode in MODES:
        path = os.path.join(run_dir, f"{mode}.out")
        if not os.path.isfile(path):
            raise RuntimeError(f"missing Callgrind output {path}")
        for metric, value in per_frame(mode, path, frames, bin_basename).items():
            values[(mode, metric)] = value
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
            print(f"{mode} {metric} {values[(mode, metric)]:.2f}")
    return 0


def cmd_budget(args: list[str]) -> int:
    if len(args) < 3:
        print("usage: budget FRAMES BIN_BASENAME RUN_DIR...", file=sys.stderr)
        return 2
    frames = int(args[0])
    bin_basename = args[1] or None
    run_dirs = args[2:]
    series: dict[tuple[str, str], list[float]] = {
        (mode, metric): [] for mode in MODES for metric in GATED
    }
    for run_dir in run_dirs:
        values = read_run_dir(run_dir, frames, bin_basename)
        for key in series:
            series[key].append(values[key])
    for mode in MODES:
        for metric in GATED:
            nums = series[(mode, metric)]
            hi = max(nums)
            spread = hi - min(nums)
            print(f"{mode:<15} {metric:<6} {hi:10.2f} {spread:8.2f}")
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
            if parts[1] not in GATED:
                raise RuntimeError(f"budget of a metric that is not gated in {path}: {raw.rstrip()}")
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
            print(f"{mode:<15} {metric:<6} missing from the run")
            failed = True
            continue
        actual = rows[key]
        if key not in budgets:
            if metric in DIAGNOSTICS:
                print(f"{mode:<15} {metric:<6} {actual:10.2f}  diagnostic, not gated")
            else:
                print(f"{mode:<15} {metric:<6} {actual:10.2f}  ROSE {metric} (no budget)")
                failed = True
            continue
        budget, spread = budgets[key]
        limit = budget + spread + 1e-9
        low = budget - spread - 1e-9
        delta = actual - budget
        if actual > limit:
            verdict = f"ROSE {metric}"
            failed = True
        elif actual < low:
            verdict = f"fell {metric}"
        else:
            verdict = "ok"
        print(
            f"{mode:<15} {metric:<6} {actual:10.2f}  budget {budget:9.2f} (+{spread:.2f})  "
            f"delta {delta:+8.2f}  {verdict}"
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
