#!/usr/bin/env python3
"""The arithmetic of steady_ledger.sh: the rows of a run from its logs, the
verdict against the budget file, the budget lines of repeated runs, and the
difference of two runs.

A rows file holds one value a line, `ROW METRIC VALUE`; the budget file one
budget a line, `ROW METRIC BUDGET SPREAD`.

  valgrind --trace-malloc=yes ... 2>&1 | steady_ledger.py trace > LOG
  steady_ledger.py rows RUN_DIR FRAMES START_ROWS GROUPS TREE > ROWS
  steady_ledger.py instructions RUN_DIR FRAMES START_ROWS > ROWS
  steady_ledger.py compare ROWS BUDGET GROUPS PHASED
  steady_ledger.py spread ROWS...
  steady_ledger.py lower BUDGET PHASED ROWS...
  steady_ledger.py diff BUDGET GROUPS BASE_ROWS HEAD_ROWS
  steady_ledger.py functions BASE_RUN HEAD_RUN FRAMES START_ROWS
"""

import json
import math
import os
import re
import sys
from collections import Counter, deque, namedtuple

# The values of a row, in the order of the printed tables.
METRICS = ("malloc", "realloc", "live", "copied", "realloc_bytes")
LABELS = ("malloc", "realloc", "live", "copied B", "realloc B")
GROUP = "group:"
# The bytes of the start's blocks that the program still holds at its end, a
# node: all of them, and by the group of the call that made each block.
HELD = "held"
HELD_GROUP = HELD + ":"
BYTES = ("copied", "realloc_bytes")
# The most `malloc` calls one counted frame made, a value of the steady rows
# alone: a burst every few frames passes it and hides in the mean.
PEAK = "peak_malloc"
COLUMNS = METRICS + (PEAK,)
COLUMN_LABELS = LABELS + ("peak",)


def in_bytes(metric):
    return metric in BYTES or metric == HELD or metric.startswith(HELD_GROUP)


def tolerance(metric):
    # The budget file rounds calls to 0.01 and bytes to 1; callgrind counts
    # the same code alike from run to run.
    if metric == INSTRUCTIONS:
        return 0
    return 0.5 if in_bytes(metric) else 0.005


# The share of a budget that copied bytes may move by beyond their spread:
# inlining that an unrelated change shifts moves them a little.
BYTES_SHARE = 0.02
# What the calls of a row that presents may move by beyond their spread. On a
# loaded host the GPU gives the buffers of a frame back late, and the next
# frame makes new ones. A call that the code adds to every frame is twice
# what the mean may move by.
PRESENTS = "-present"
PRESENT_CALLS = {"malloc": 0.5, "realloc": 0.5, PEAK: 2}


def slack(row, metric, budget):
    """How far a value of ROW may pass its budget plus its spread."""
    if metric in BYTES:
        return max(tolerance(metric), BYTES_SHARE * abs(budget))
    if row.endswith(PRESENTS):
        return PRESENT_CALLS.get(metric, tolerance(metric))
    return tolerance(metric)

# valgrind's `--trace-malloc=yes` prints a call, then ` = ADDRESS` once it
# returns; the program's own lines can come between the two, on the same
# line or on the next.
TRACE_TOKEN = re.compile(
    r"\b(malloc|calloc|realloc|free|posix_memalign|memalign|aligned_alloc)\(([^()]*)\)"
    r"|= (0x[0-9A-Fa-f]+)")
# The bytes the reallocs of a bench's phase kept, in its counts line.
KEPT = "realloc_kept"


def bench_counts(path):
    """The key=value pairs of the bench's `steady_frames` line."""
    with open(path) as handle:
        for line in handle:
            if line.startswith("steady_frames "):
                return {key: int(value) for key, value in
                        (pair.split("=", 1) for pair in line.split()[1:])}
    raise SystemExit(f"steady_ledger: no counts in {path}")


# The standard library's `realloc` of a block aligned past what the C
# library's `realloc` keeps: a new block and a memcpy.
STD_REALLOC = re.compile(r"\brealloc_fallback\b|\b__rust_realloc\b")


# The example's functions whose stacks make up its phases.
START = "steady_frames::start"
STEADY = (
    "steady_frames::steady_frames",
    "movable_content::steady_frames",
    "subcompose_chain::steady_frames",
    "scene_lower::steady_frames",
    "stand_ins::steady_frames",
)
# The outermost frame of a whole stack: a thread's entry. valgrind keeps
# the innermost 500 frames, so a deep layout's stack can end before it.
ENTRY = re.compile(r"^0x[0-9A-Fa-f]+: (main|start_thread|clone3?|\(below main\)) \(")


def points(path, window):
    """The program points of the DHAT profile at PATH as lists of frames,
    with their counts and whether their stack is whole; with WINDOW, the
    whole stacks that hold that function and every cut stack."""
    data = json.load(open(path))
    table = data["ftbl"]
    wanted = (window,) if isinstance(window, str) else tuple(window or ())
    marks = {index for index, entry in enumerate(table)
             if (frame := FRAME.match(entry)) and frame.group(1) in wanted}
    for point in data["pps"]:
        indices = point["fs"]
        whole = bool(ENTRY.match(table[indices[-1]]))
        if window is None or not whole or marks.intersection(indices):
            yield [table[index] for index in indices], point, whole


# Bytes that DHAT counted: outside `realloc` and in the standard library's
# `realloc`, in whole stacks of a window and in cut stacks.
Copies = namedtuple("Copies", "outside inside cut_outside cut_inside")


def copies(path, window=None):
    """The bytes that valgrind's DHAT in copy mode counted in the run of the
    profile at PATH, in WINDOW."""
    sums = Counter()
    for frames, point, whole in points(path, window):
        kind = "inside" if any(STD_REALLOC.search(frame) for frame in frames) else "outside"
        sums[kind if whole else f"cut_{kind}"] += point["tb"]
    return Copies(*(sums[field] for field in Copies._fields))


def window_copies(full, empty, window):
    """The bytes copied in WINDOW, outside `realloc` and in it: whole stacks
    of the run at FULL place theirs exactly; for cut stacks, those of FULL
    minus those of EMPTY, the same run with an empty window."""
    run, base = copies(full, window), copies(empty, window)
    return (run.outside + run.cut_outside - base.cut_outside,
            run.inside + run.cut_inside - base.cut_inside)


TRACED = ("fresh", "realloc", "free", "realloc_bytes")


def trace_filter(source, sink):
    """Passes valgrind's log through and sums the allocator calls that
    `--trace-malloc=yes` prints: fresh blocks, `realloc` calls, frees, and
    the bytes each `realloc` keeps (the smaller of the old and the new size),
    which it copies when it moves the block. Appends one `steady_ledger
    trace` line, so that the log stays small. One thread's calls only: the
    trace names no thread, so it pairs an address with the oldest call that
    waits for one."""
    sizes = {}
    counts = Counter()
    # The sizes of the calls that wait for their address, oldest first.
    pending = deque()
    for line in source:
        if not line.startswith("--"):
            sink.write(line)
            continue
        tokens = list(TRACE_TOKEN.finditer(line))
        if not tokens:
            sink.write(line)
            continue
        for token in tokens:
            name, args, address = token.groups()
            if address:
                if pending:
                    sizes[address] = pending.popleft()
            elif name == "free":
                if args != "0x0":
                    counts["free"] += 1
                    sizes.pop(args, None)
            elif name == "realloc":
                old, new = args.split(",")
                counts["realloc"] += 1
                counts["realloc_bytes"] += min(sizes.pop(old, 0), int(new))
                pending.append(int(new))
            else:
                counts["fresh"] += 1
                if name == "malloc":
                    pending.append(int(args))
                elif name == "calloc":
                    count, size = args.split(",")
                    pending.append(int(count) * int(size))
                else:
                    pending.append(int(args.rsplit(" ", 1)[1]))
    sink.write("steady_ledger trace " + " ".join(f"{key}={counts[key]}" for key in TRACED) + "\n")
    return 0


def trace(path):
    """The sums that trace_filter appended to the log at PATH."""
    with open(path, errors="replace") as handle:
        for line in handle:
            if line.startswith("steady_ledger trace "):
                return Counter({key: int(value) for key, value in
                                (pair.split("=", 1) for pair in line.split()[2:])})
    raise SystemExit(f"steady_ledger: no allocator trace in {path}")


def load_groups(path):
    """The groups of the start's allocator calls: name, target and the
    regexes of their sites, in the file's order."""
    groups = {}
    with open(path) as handle:
        for line in handle:
            if not line.strip() or line.startswith("#"):
                continue
            name, target, pattern = line.split(None, 2)
            entry = groups.setdefault(name, [float(target), []])
            entry[1].append(re.compile(pattern.strip()))
    return groups


# A DHAT frame: `0xADDRESS: FUNCTION (FILE:LINE)`; the function's name can
# hold parentheses itself, its location none.
FRAME = re.compile(r"^0x[0-9A-Fa-f]+: (.*) \(([^()]*)\)$")


# The example itself and its window: its counting allocator lies on every
# stack.
HARNESS = ("benchmarks/compose-vs-cranpose/cranpose-app/examples/",
           "benchmarks/compose-vs-cranpose/cranpose-app/benches/")


def site(frames, tree):
    """`FUNCTION @ FILE:LINE` of the first frame whose source lies in the
    tree outside the bench, FILE relative to the tree; valgrind's
    `--fullpath-after=` gives full paths."""
    for frame in frames:
        match = FRAME.match(frame)
        if match and match.group(2).startswith(tree):
            location = match.group(2)[len(tree):]
            if not location.startswith(HARNESS):
                return f"{match.group(1)} @ {location}"
    return None


def group_sums(path, groups, tree):
    """The allocator calls of the start in the DHAT heap profile at PATH by
    group, and the bytes of their blocks that the program holds at its end;
    a call whose site no group names counts as `other`."""
    calls, held = Counter(), Counter()
    placed = 0
    for frames, point, whole in points(path, START):
        if not whole:
            raise SystemExit(f"steady_ledger: {path} holds cut stacks, which no group can place")
        where = site(frames, tree)
        placed += where is not None
        name = next((name for name, (_, patterns) in groups.items()
                     if any(pattern.search(where or "") for pattern in patterns)), "other")
        calls[name] += point["tbk"]
        held[name] += point["eb"]
    if not placed:
        raise SystemExit(f"steady_ledger: no allocation of {path} has a frame in {tree}: "
                         "the build's source paths differ from the tree's")
    return calls, held


# The instructions that an A/B counts under callgrind; the nightly does not.
INSTRUCTIONS = "instructions"


def profiles(run, frames, start_rows):
    """The callgrind profiles that a run made: each one's row, its path and
    the frames that it counts. The start counts nodes, which come from the
    count of the row."""
    for row in open(f"{run}/order").read().split():
        base = f"{run}/{row}"
        found = [(row, f"{base}.fb-instr.out"), (f"{row}-rgba", f"{base}.fb-instr-rgba.out"),
                 (row, f"{base}.instr.out")]
        yield from ((name, path, frames) for name, path in found if os.path.exists(path))
        start = f"{base}.instr-start.out"
        if row in start_rows.split() and os.path.exists(start):
            yield f"{row}-start", start, bench_counts(f"{base}.count")["nodes"]


def instruction_rows(run, frames, start_rows):
    """The instructions rows of a run that made only its callgrind profiles,
    and the start row's counts, which give its nodes."""
    return [(row, INSTRUCTIONS, sum(instructions(path).values()) / count)
            for row, path, count in profiles(run, frames, start_rows)]


# A name of a callgrind profile: `(ID) NAME` where it comes first, then `(ID)`.
NAMED = re.compile(r"\((\d+)\)(?: (.*))?")
# What a build and callgrind add to a function's name: the module that holds
# it, its crate's hash and the depth of its recursion.
ADDED = re.compile(r"\.llvm\.\d+|\[[0-9a-f]{16}\]|::h[0-9a-f]{16}\b|'\d+$")


# The libraries whose work belongs to the function that calls them. All else
# that a present row runs is the software GPU driver: its library, the code
# that it compiles and the threads that run it.
RUNTIME = re.compile(r"(libc|libm|libgcc_s|ld-linux[^.]*)\.so\b")
COMMAND = re.compile(r"cmd: +(\S+)")
# The C library's caller of `main`, whose calls are the whole program.
# callgrind names it by itself where the C library has no symbols.
MAIN_CALLER = re.compile(r"\(below main\)|__libc_start_")


def instructions(path):
    """The instructions that each function of the measured program in the
    callgrind profile at PATH ran by itself, with what the compiler inlined
    into it, and those of each function of the C library that the program
    calls, with all that this one calls."""
    objects, functions = {}, {}
    # The program, the object and the name of the function whose lines come,
    # and those of its next callee.
    program = here = function = there = callee = target = None
    of_call = False
    own = Counter()

    def names(table, value, plain=lambda name: name):
        named = NAMED.fullmatch(value)
        if not named:
            return plain(value)
        if named[2] is not None:
            table[named[1]] = plain(named[2])
        return table[named[1]]

    def plain_in(library):
        return lambda name: os.path.basename(library or "") if name.startswith("0x") else ADDED.sub("", name)

    def works_for_caller():
        return RUNTIME.match(os.path.basename(target or "")) and not MAIN_CALLER.match(callee)

    with open(path, errors="replace") as handle:
        for line in handle:
            key, _, value = line.rstrip("\n").partition("=")
            if key == "ob":
                here = there = names(objects, value)
            elif key == "cob":
                there = names(objects, value)
            elif key == "fn":
                function = names(functions, value, plain_in(here))
            elif key == "cfn":
                callee = names(functions, value, plain_in(there))
            elif key == "calls":
                of_call, target, there = True, there, here
            elif line[0] in "0123456789+-*":
                if os.path.basename(here or "") == program and (not of_call or works_for_caller()):
                    own[callee if of_call else function] += sum(int(cost) for cost in line.split()[1:2])
                of_call = False
            elif command := COMMAND.match(line):
                program = os.path.basename(command[1])
    if not own:
        raise SystemExit(f"steady_ledger: no function of the program in {path}")
    return own


# The functions that a row names at most. One line sums the others.
FUNCTIONS_SHOWN = 12


def functions(base_run, head_run, frames, start_rows):
    """For each row whose instructions changed, the functions whose
    instructions changed most."""
    bases = {row: (path, count) for row, path, count in profiles(base_run, frames, start_rows)}
    print("the functions behind each change of the instructions: base, head, diff")
    for row, path, count in profiles(head_run, frames, start_rows):
        if row not in bases:
            continue
        base, head = (Counter({name: own / counted for name, own in instructions(profile).items()})
                      for profile, counted in (bases[row], (path, count)))
        if base == head:
            continue
        changes = {name: head[name] - base[name] for name in base.keys() | head.keys()}
        print(f"{row} {sum(changes.values()):+,.1f}")
        changed = sorted((name for name in changes if changes[name]), key=lambda name: (-abs(changes[name]), name))
        shown, others = changed[:FUNCTIONS_SHOWN], changed[FUNCTIONS_SHOWN:]
        lines = [(name[:140], base[name], head[name]) for name in shown]
        if others:
            lines.append((f"{len(others)} others", sum(base[name] for name in others), sum(head[name] for name in others)))
        for name, before, after in lines:
            print(f"  {before:>14,.1f} {after:>14,.1f} {after - before:>+12,.1f}  {name}")
    return 0


def rows(run, frames, start_rows, groups_path, tree):
    """The rows of a run: every steady row, the start row and its groups, and
    the framebuffer rows. TREE is the source tree of the build."""
    tree = tree.rstrip("/") + "/"
    out = []
    order = open(f"{run}/order").read().split()
    for row in order:
        base = f"{run}/{row}"
        if os.path.exists(f"{base}.fb-{frames}"):
            zero, full = trace(f"{base}.fb-0"), trace(f"{base}.fb-{frames}")
            shown, still = copies(f"{base}.fb-{frames}.json"), copies(f"{base}.fb-0.json")
            outside = shown.outside + shown.cut_outside - still.outside - still.cut_outside
            inside = shown.inside + shown.cut_inside - still.inside - still.cut_inside
            values = {
                "malloc": full["fresh"] - zero["fresh"],
                "realloc": full["realloc"] - zero["realloc"],
                "live": full["fresh"] - full["free"] - zero["fresh"] + zero["free"],
                "copied": outside,
                "realloc_bytes": full["realloc_bytes"] - zero["realloc_bytes"] + inside,
            }
            out.extend((row, metric, values[metric] / frames) for metric in METRICS)
            continue
        counts = bench_counts(f"{base}.count")
        steady = counts["frames"]
        outside, _ = window_copies(f"{base}.copy.json", f"{base}.empty.json", STEADY)
        values = {
            "malloc": counts["malloc"],
            "realloc": counts["realloc"],
            "live": counts["malloc"] - counts["free"],
            "copied": outside,
        }
        # A base built before its bench counted the bytes realloc keeps has none.
        if KEPT in counts:
            values["realloc_bytes"] = counts[KEPT]
        out.extend((row, metric, values[metric] / steady) for metric in METRICS
                   if metric in values)
        # A base built before the bench counted its busiest frame has none.
        if PEAK in counts:
            out.append((row, PEAK, counts[PEAK]))
        if row in start_rows.split():
            nodes = counts["nodes"]
            started = copies(f"{base}.copy.json", START)
            if started.cut_outside or started.cut_inside:
                raise SystemExit(f"steady_ledger: {base}.copy.json holds cut stacks, "
                                 "which the start row cannot place")
            values = {
                "malloc": counts["start_malloc"],
                "realloc": counts["start_realloc"],
                "live": counts["start_malloc"] - counts["start_free"],
                "copied": started.outside,
            }
            if f"start_{KEPT}" in counts:
                values["realloc_bytes"] = counts[f"start_{KEPT}"]
            out.extend((f"{row}-start", metric, values[metric] / nodes) for metric in METRICS
                       if metric in values)
            groups = load_groups(groups_path)
            calls, held = group_sums(f"{base}.heap.json", groups, tree)
            for name in list(groups) + ["other"]:
                out.append((f"{row}-start", GROUP + name, calls[name] / nodes))
            out.append((f"{row}-start", HELD, held.total() / nodes))
            for name in list(groups) + ["other"]:
                out.append((f"{row}-start", HELD_GROUP + name, held[name] / nodes))
    return out + instruction_rows(run, frames, start_rows)


def read_rows(path):
    table = {}
    for line in open(path):
        row, metric, value = line.split()
        table.setdefault(row, {})[metric] = float(value)
    return table


def read_budget(path):
    budget = {}
    for line in open(path):
        if not line.strip() or line.startswith("#"):
            continue
        row, metric, value, spread = line.split()
        budget.setdefault(row, {})[metric] = (float(value), float(spread))
    return budget


def cell(metric, values):
    if metric not in values:
        return "-"
    value = values[metric]
    return f"{value:.0f}" if in_bytes(metric) or metric == PEAK else f"{value:.2f}"


def header():
    return f"{'row':<16}" + "".join(f" {label:>10}" for label in COLUMN_LABELS)


def group_line(row, values, groups, extra=lambda name: ""):
    parts = []
    for name in list(groups) + ["other"]:
        target = f" [{groups[name][0]:g}]" if name in groups else ""
        parts.append(f"{name} {values.get(GROUP + name, 0):.2f}{target}{extra(name)}")
    return f"{row} by group, calls a node [target]: " + "  ".join(parts)


def held_line(row, values, groups, extra=lambda metric: ""):
    parts = [f"{name} {values.get(HELD_GROUP + name, 0):.0f}{extra(HELD_GROUP + name)}"
             for name in list(groups) + ["other"]]
    return (f"{row} holds {values.get(HELD, 0):.0f}{extra(HELD)} bytes a node at its end: "
            + "  ".join(parts))


def verdicts(row, values, budget, phased):
    """The metrics of a row that rose past their budgets and those that fell
    below them. The live count of a row in PHASED stays out."""
    rose, fell = [], []
    for metric, value in values.items():
        if (metric == "live" and row in phased) or metric not in budget.get(row, {}):
            continue
        limit, spread = budget[row][metric]
        if value > limit + spread + slack(row, metric, limit):
            rose.append(metric)
        elif value < limit - spread - slack(row, metric, limit):
            fell.append(metric)
    return rose, fell


def risen(rows_path, budget_path, phased, start_rows):
    """Prints the layouts of the rows that rose past their budgets."""
    budget, phased = read_budget(budget_path), set(phased.split())
    starts = {f"{row}-start": row for row in start_rows.split()}
    rose = [starts.get(row, row) for row, values in read_rows(rows_path).items()
            if verdicts(row, values, budget, phased)[0]]
    print(" ".join(dict.fromkeys(rose)))
    return 0


def quietest(rows_path, again_path):
    """Prints the rows of the first run, each value the lower one of both runs
    where the second has it too."""
    again = read_rows(again_path)
    for row, values in read_rows(rows_path).items():
        for metric, value in values.items():
            print(f"{row} {metric} {min(value, again.get(row, {}).get(metric, value)):.6f}")
    return 0


def compare(rows_path, budget_path, groups_path, phased):
    """Prints every row with its verdict; exits 1 when a value passes its
    budget plus its spread and its slack, or a row and its budget do not
    match up. The rows named in PHASED, whose scene changes in the window,
    print their live count and leave it out of the verdict."""
    table, budget, groups = read_rows(rows_path), read_budget(budget_path), load_groups(groups_path)
    phased = set(phased.split())
    failed = False
    print(header() + "   verdict")
    for row, values in table.items():
        rose, fell = verdicts(row, values, budget, phased)
        rose += [f"{metric} (no budget)" for metric in values
                 if metric not in budget.get(row, {}) and not (metric == "live" and row in phased)]
        failed |= bool(rose)
        verdict = ("ROSE " + " ".join(rose) if rose
                   else "fell " + " ".join(fell) if fell else "ok")
        print(f"{row:<16}" + "".join(f" {cell(m, values):>10}" for m in COLUMNS)
              + f"   {verdict}")
        if any(metric.startswith(GROUP) for metric in values):
            print("  " + group_line(row, values, groups))
        if HELD in values:
            print("  " + held_line(row, values, groups))
    for row, metrics in budget.items():
        # Only an A/B counts instructions; their budget gives an A/B a spread.
        missing = [metric for metric in metrics
                   if metric != INSTRUCTIONS and metric not in table.get(row, {})]
        if missing:
            print(f"{row:<16} missing from the run: {' '.join(missing)}")
            failed = True
    return 1 if failed else 0


def spread(paths):
    """Budget lines: the highest value of each row and metric over the runs,
    and the spread, the highest minus the lowest."""
    seen = {}
    for path in paths:
        for line in open(path):
            row, metric, value = line.split()
            seen.setdefault((row, metric), []).append(float(value))
    for (row, metric), values in seen.items():
        high, low = max(values), min(values)
        if in_bytes(metric):
            print(f"{row:<16} {metric:<20} {high:>12.0f} {high - low:>10.0f}")
        else:
            print(f"{row:<16} {metric:<20} {high:>12.2f} {high - low:>10.2f}")
    return 0


def lower(budget_path, phased, rows_paths):
    """Writes the budget file with each budget that all the runs stay below,
    as `compare` counts it, cut to their highest value. The spreads stay."""
    runs, phased = [read_rows(path) for path in rows_paths], set(phased.split())
    lines, lowered = [], 0
    for line in open(budget_path):
        fields = line.split()
        if len(fields) == 4 and not line.startswith("#"):
            row, metric, budget, spread = fields
            limit = float(budget)
            seen = [run[row][metric] for run in runs if metric in run.get(row, {})]
            if (len(seen) == len(runs) and not (metric == "live" and row in phased)
                    and max(seen) < limit - float(spread) - slack(row, metric, limit)):
                # Rounded up, as the budget is the highest value and no less.
                step = 1 if in_bytes(metric) else 100
                high = math.ceil(round(max(seen) * step, 4)) / step
                text = f"{high:.0f}" if in_bytes(metric) else f"{high:.2f}"
                line = f"{row:<16} {metric:<20} {text:>12} {spread:>10}\n"
                lowered += 1
        lines.append(line)
    with open(budget_path, "w") as out:
        out.writelines(lines)
    print(f"{lowered} budgets lowered in {budget_path}")
    return 0


def diff(budget_path, groups_path, base_path, head_path):
    """The head's values and head minus base a row; `*` marks a change past
    the spread in the budget file."""
    budget, groups = read_budget(budget_path), load_groups(groups_path)
    base, head = read_rows(base_path), read_rows(head_path)

    def change(row, metric):
        delta = head[row].get(metric, 0) - base.get(row, {}).get(metric, 0)
        spread = budget.get(row, {}).get(metric, (0, 0))[1]
        return delta, abs(delta) > spread + tolerance(metric)

    print("head values, then head minus base; * marks a change past its spread")
    print(f"{'row':<16}" + "".join(f" {label:>10} {'diff':>8}" for label in COLUMN_LABELS))
    for row, values in head.items():
        # A row of instructions alone prints in the table below.
        if not any(metric in values for metric in METRICS):
            continue
        line, marked = f"{row:<16}", False
        for metric in COLUMNS:
            if metric not in values or metric not in base.get(row, {}):
                line += f" {cell(metric, values):>10} {'-':>8}"
                continue
            delta, past = change(row, metric)
            marked |= past
            sign = f"{delta:+.0f}" if metric in BYTES or metric == PEAK else f"{delta:+.2f}"
            line += f" {cell(metric, values):>10} {sign:>8}"
        print(line + (" *" if marked else ""))
        if any(metric.startswith(GROUP) for metric in values):
            def extra(name):
                delta, past = change(row, GROUP + name)
                return f" ({delta:+.2f}{'*' if past else ''})"
            print("  " + group_line(row, values, groups, extra))
        if HELD in values and HELD in base.get(row, {}):
            def held_extra(metric):
                delta, past = change(row, metric)
                return f" ({delta:+.0f}{'*' if past else ''})"
            print("  " + held_line(row, values, groups, held_extra))
    measured = [row for row, values in head.items() if INSTRUCTIONS in values]
    if measured:
        print("instructions (callgrind), a frame; the start a node; * marks any change,")
        print("or a change past the spread that the budget gives the row")
        print(f"{'row':<16} {'base':>14} {'head':>14} {'diff':>12} {'share':>9}")
        for row in measured:
            after = head[row][INSTRUCTIONS]
            before = base.get(row, {}).get(INSTRUCTIONS, 0)
            if not before:
                print(f"{row:<16} {before:>14,.0f} {after:>14,.0f} {'-':>12} {'new':>9}")
                continue
            delta, past = change(row, INSTRUCTIONS)
            mark = " *" if past else ""
            print(f"{row:<16} {before:>14,.0f} {after:>14,.0f} {delta:>+12,.6g}"
                  f" {100 * delta / before:>+8.2f}%{mark}")
    return 0


def main(argv):
    command = argv[1] if len(argv) > 1 else ""
    if command == "rows":
        for row, metric, value in rows(argv[2], int(argv[3]), argv[4], argv[5], argv[6]):
            print(f"{row} {metric} {value:.6f}")
        return 0
    if command == "instructions":
        for row, metric, value in instruction_rows(argv[2], int(argv[3]), argv[4]):
            print(f"{row} {metric} {value:.6f}")
        return 0
    if command == "trace":
        return trace_filter(sys.stdin, sys.stdout)
    if command == "compare":
        return compare(argv[2], argv[3], argv[4], argv[5])
    if command == "risen":
        return risen(argv[2], argv[3], argv[4], argv[5])
    if command == "quietest":
        return quietest(argv[2], argv[3])
    if command == "spread":
        return spread(argv[2:])
    if command == "lower":
        return lower(argv[2], argv[3], argv[4:])
    if command == "diff":
        return diff(argv[2], argv[3], argv[4], argv[5])
    if command == "functions":
        return functions(argv[2], argv[3], int(argv[4]), argv[5])
    raise SystemExit(__doc__)


if __name__ == "__main__":
    sys.exit(main(sys.argv))
