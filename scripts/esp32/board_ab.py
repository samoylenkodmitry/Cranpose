#!/usr/bin/env python3
"""Compares revisions of the ESP32 demo on a board, every screen from one
image, over several placements of the code.

A screen's frame time on these chips moves by up to 0.1 ms with where the
linker puts code the order file leaves out, which any change shifts, so one
build per side measures luck. Each revision builds once, with the demo's
`screens-in-turn` feature, and is linked again for each placement: the
order file as it is, and with empty gaps a seed picks between its patterns
(the same gaps for every revision). The runs go placement by placement,
revision by revision; the report gives each screen's mean frame time and
instructions a frame, and each revision's mean, smallest and largest
difference from the first, placement by placement.

Builds run in one worktree for each board, `<repository>-esp-ab-<board>`
beside the main checkout, made on the first run: two worktrees of one commit
build different code, as cargo hashes a path crate's metadata from its path.
A build and its links stay under that worktree's target/esp32-ab, kept by
commit, so the base of the next comparison does not build again. A revision's
checkout, build and links hold the lock on ESP-IDF's tools until its images
are copied into the run's own folder, from which the run flashes them while
another run builds into the cache; the runs of every leg hold the board's
lock.

`--no-hot-code` builds every revision with the IRAM lists off
(`sdkconfig.no_hot_code`), so all code runs from flash and neither side's
IRAM list decides what is fast: the comparison that judges a change of the
code a frame runs. The flash order still puts the sampled functions first,
where a change of cold code moves none of them, and the placements gap it
as with the lists on.

`--null REVISION` names the null leg among the revisions: the base with one
function no code calls, which moves code and changes no behaviour. With it
the last report gives each screen a tolerance, the larger of the timer's
step and the largest difference of the null leg from the base, and each
other revision a verdict: it loses when every placement reads above the base
and the mean lies above the tolerance, wins on the mirror of that, holds
when the mean lies inside the tolerance, and stays open otherwise.
`--unpaired` is for sides whose order files differ, so that their placements
are no pairs: a revision loses when all its readings lie above all of the
base's. A run that lacks a screen, an instruction count or a placement
decides nothing and exits with an error.

A revision is a commit, or `NAME=COMMIT` to give its leg a name; one commit
may run as two legs.

Run it in the Xtensa Rust environment (`. ~/export-esp-1.100.0.sh`).

Usage: board_ab.py --board e32r35t [--no-hot-code] [--null NAME] BASE REVISION [REVISION...]
"""

import argparse
import hashlib
import json
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2] / "benchmarks/esp32"))
import board_run  # noqa: E402
import summary  # noqa: E402

ROOT = board_run.ROOT
# Each screen shows for 6 s; the boot takes about 1.5 s more.
SCREEN_SECONDS = 6
BOOT_SECONDS = 2
# The classic ESP32 runs out of memory on the dashboard and on the changing
# paths, so it shows the demo's four screens only. The ES3C35P shows four
# more: the changing paths, the deep moves, the still wall and the dashboard.
LARGE_SCREENS = {"es3c35p": True, "e32r35t": False}
GAPS = 6
# Below this many bytes; a cache way is 4 KB on the ES3C35P. The E32R35T
# maps 3,342,304 bytes of flash code, of which the demo leaves about 15 KB,
# so its gaps stay within a third of that.
LARGEST_GAP = {"es3c35p": 4096, "e32r35t": 2048}
# The boards' frame timer reads in steps of 0.01 ms.
TIMER_STEP_MS = 0.01


def git(*args, cwd=ROOT):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def worktree(board):
    """The board's build worktree, made at the base on first use."""
    common = pathlib.Path(git("rev-parse", "--path-format=absolute", "--git-common-dir"))
    tree = common.parent.parent / f"{common.parent.name}-esp-ab-{board}"
    if not tree.exists():
        git("worktree", "add", "--detach", str(tree), "HEAD")
    return tree


def gapped(order, seed, out, largest):
    """`order` with an empty gap before its first pattern and `GAPS` more
    where `seed` picks, each a multiple of 4 bytes below `largest`."""
    lines = order.read_text().splitlines()
    patterns = [index for index, line in enumerate(lines) if line.lstrip().startswith("*(")]
    rng = random.Random(seed)
    places = sorted({patterns[0], *rng.sample(patterns[1:], GAPS)})
    sizes = {place: 4 * rng.randrange(largest // 4) for place in places}
    text = []
    for index, line in enumerate(lines):
        if index in sizes:
            text.append(f"  . = . + {sizes[index]};")
        text.append(line)
    out.write_text("\n".join(text) + "\n")


def relink(kept, order, elf):
    saved = json.loads((kept / "args.json").read_text())
    flag = "-Wl,--section-ordering-file,"
    arguments = [flag + str(order) if argument.startswith(flag) else argument for argument in saved["args"]]
    if flag + str(order) not in arguments:
        arguments.append(flag + str(order))
    arguments[arguments.index("-o") + 1] = str(elf)
    linked = subprocess.run(["ldproxy", *arguments], cwd=saved["cwd"], capture_output=True, text=True)
    if linked.returncode:
        sys.exit(f"relink of {elf} failed:\n{linked.stdout[-2000:]}{linked.stderr[-2000:]}")


def build(tree, board, commit, placements, hot_code, run):
    """The ELFs of `commit`, one a placement, built in `tree` unless kept:
    with the hot-code lists, or with all code in flash. Returns the copies of
    the images, the bootloader and the partition table in the run's folder
    `run`, and the folder of the cached build, which keeps the runs' logs."""
    name = f"{commit[:12]}-{board}{'' if hot_code else '-flash'}"
    out = tree / "target/esp32-ab" / name
    elves = [out / f"p{seed}.elf" for seed in range(placements)]
    copy = run / name
    copy.mkdir()
    with board_run.sdk_lock():
        if not all(path.exists() for path in [*elves, out / "p0.bootloader"]):
            make_images(tree, board, commit, hot_code, out, elves)
        distinct_images(commit, elves)
        for path in [*elves, out / "p0.bootloader", out / "partitions.csv"]:
            shutil.copyfile(path, copy / path.name)
    return copy, [copy / elf.name for elf in elves], out


def make_images(tree, board, commit, hot_code, out, elves):
    """Builds `commit` in `tree` and links it once a placement into `elves`,
    its bootloader kept beside the first."""
    git("checkout", "--force", "--detach", commit, cwd=tree)
    out.mkdir(parents=True, exist_ok=True)
    mcu = board_run.BOARDS[board]["mcu"]
    perfstats = tree / "benchmarks/esp32/perfstats"
    window = out / "sdkconfig.window"
    window.write_text("CONFIG_PERFSTATS_WINDOW_MS=1000\n")
    settings = [perfstats / "sdkconfig.defaults", window]
    if not hot_code:
        settings.append(pathlib.Path(__file__).with_name("sdkconfig.no_hot_code"))
    features = [board, "screens-in-turn", *(["dashboard"] if LARGE_SCREENS[board] else [])]
    triple = f"xtensa-{mcu}-espidf".upper().replace("-", "_")
    environment = {f"CARGO_TARGET_{triple}_LINKER": str(pathlib.Path(__file__).with_name("keep_link.py")),
                   "KEEP_LINK_DIR": str(out / "link")}
    saved = {name: os.environ.get(name) for name in environment}
    os.environ.update(environment)
    try:
        # One log path for every build of the board keeps the components
        # file, and so esp-idf-sys's inputs, the same.
        _, _, partitions = board_run.build_rust(
            tree / "apps/esp32-demo", "esp32-demo", board, [perfstats],
            settings, features,
            tree / "target/esp32-ab" / f"{board}.log", elves[0], demo=tree / "apps/esp32-demo")
    finally:
        for name, value in saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
    shutil.copy(partitions, out / "partitions.csv")
    order = tree / f"crates/cranpose-platform/esp-idf/components/cranpose_hot_code/{mcu}.order"
    for seed, target in enumerate(elves[1:], start=1):
        gaps = out / f"gaps{seed}.order"
        gapped(order, seed, gaps, LARGEST_GAP[board])
        relink(out / "link", gaps, target)


def same_images(elves):
    """Whether two of the images are one: a gap that moved no code."""
    hashes = [hashlib.sha256(elf.read_bytes()).hexdigest() for elf in elves]
    return len(set(hashes)) != len(hashes)


def distinct_images(commit, elves):
    """Stops the run when two placements of `commit` are one image, kept or
    new, and drops them so that the next run links them again."""
    if same_images(elves):
        for elf in elves[1:]:
            elf.unlink()
        sys.exit(f"two placements of {commit[:12]} are one image: the gaps moved no code")


def screen_count(board):
    return 4 + 4 * LARGE_SCREENS[board]


def run_seconds(board):
    """How long an image takes to show each of its screens."""
    return screen_count(board) * SCREEN_SECONDS + BOOT_SECONDS


def run(board, port, images, elf, log, seconds):
    board_run.flash(board, port, elf, images / "p0.bootloader", images / "partitions.csv", log)
    capture = board_run.capture_usb if board_run.BOARDS[board]["console"] == "usb" else board_run.capture_uart
    log.write_text(f"MCU {board_run.BOARDS[board]['mcu']}\n{capture(port, seconds)}")
    return log


def figures(log):
    """Frame time and instructions a frame by screen."""
    out = {}
    for line in summary.summarize(log):
        name, _, text = line.partition(": ")
        screen = name.rsplit(" ", 1)[-1]
        frame = re.search(r"frame ([\d.]+) ms", text)
        instructions = re.search(r"instructions (\d+)K", text)
        if frame:
            out[screen] = (float(frame.group(1)), int(instructions.group(1)) if instructions else None)
    return out


def report(results, names):
    lines = []
    screens = list(dict.fromkeys(screen for side in results.values() for run in side for screen in run))
    for screen in screens:
        base = [run.get(screen) for run in results[names[0]]]
        for name in names:
            got = [run.get(screen) for run in results[name]]
            frames = [value[0] for value in got if value]
            if not frames:
                continue
            instructions = sorted({value[1] for value in got if value and value[1] is not None})
            text = (f"{screen:9} {name:12} frame {sum(frames) / len(frames):6.3f} ms "
                    f"[{' '.join(f'{frame:.2f}' for frame in frames)}] "
                    f"instructions {'/'.join(map(str, instructions))}K")
            if name != names[0]:
                pairs = [mine[0] - theirs[0] for mine, theirs in zip(got, base) if mine and theirs]
                if pairs:
                    text += (f"  diff {sum(pairs) / len(pairs):+.3f} ms "
                             f"({min(pairs):+.2f}..{max(pairs):+.2f}, {len(pairs)} placements)")
            lines.append(text)
    return "\n".join(lines)


def incomplete(results, names, screens, placements):
    """What a run lacks: a placement of a leg, one of its `screens` screens,
    or a screen's instruction count. A run that lacks any decides nothing."""
    lacks = []
    seen = list(dict.fromkeys(screen for side in results.values() for run in side for screen in run))
    if len(seen) != screens:
        lacks.append(f"{len(seen)} screens reported, {screens} expected")
    for name in names:
        runs = results[name]
        if len(runs) != placements:
            lacks.append(f"{name}: {len(runs)} of {placements} placements")
        for seed, run in enumerate(runs):
            for screen in seen:
                if screen not in run:
                    lacks.append(f"{name}: placement {seed + 1} lacks {screen}")
                elif run[screen][1] is None:
                    lacks.append(f"{name}: placement {seed + 1} lacks the instructions of {screen}")
    return lacks


def verdict(mine, base, tolerance, paired):
    """`mine`'s frame times against `base`'s on one screen, by the boards
    rule."""
    if not paired:
        if min(mine) > max(base):
            return "loses"
        return "wins" if max(mine) < min(base) else "holds"
    differences = [a - b for a, b in zip(mine, base)]
    mean = sum(differences) / len(differences)
    if all(difference > 0 for difference in differences) and mean > tolerance:
        return "loses"
    if all(difference < 0 for difference in differences) and mean < -tolerance:
        return "wins"
    return "holds" if abs(mean) <= tolerance else "open"


def verdicts(results, names, null, paired):
    """Each screen's tolerance and each revision's verdict on it. The
    tolerance is the larger of the timer's step and the largest difference
    of the null leg from the base."""
    lines = []
    screens = list(dict.fromkeys(screen for run in results[names[0]] for screen in run))
    for screen in screens:
        times = {name: [run[screen][0] for run in results[name]] for name in names}
        base = times[names[0]]
        tolerance = max([TIMER_STEP_MS, *(abs(a - b) for a, b in zip(times[null], base))])
        calls = "  ".join(f"{name} {verdict(times[name], base, tolerance, paired)}"
                          for name in names[1:] if name != null)
        lines.append(f"{screen:9} tolerance {tolerance:.3f} ms  {calls}")
    return "\n".join(lines)


def leg(revision):
    """A leg's name and commit from `NAME=COMMIT` or a bare commit."""
    name, _, commit = revision.rpartition("=")
    return (name or commit), git("rev-parse", commit)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--board", choices=board_run.BOARDS, required=True)
    parser.add_argument("--port", help="the serial port; found by name when omitted")
    parser.add_argument("--placements", type=int, default=4)
    parser.add_argument("--no-hot-code", action="store_true",
                        help="build with the hot-code lists off: all code runs from flash")
    parser.add_argument("--null", help="the name of the null leg among the revisions")
    parser.add_argument("--unpaired", action="store_true",
                        help="the sides' order files differ: their placements are no pairs")
    parser.add_argument("revisions", nargs="+",
                        help="the base first, then the revisions to compare with it, each COMMIT or NAME=COMMIT")
    args = parser.parse_args()
    if len(args.revisions) < 2:
        sys.exit("give a base and at least one revision")
    port = args.port or board_run.serial_port(args.board)
    legs = [leg(revision) for revision in args.revisions]
    names = [name for name, _ in legs]
    commits = [commit for _, commit in legs]
    if len(set(names)) != len(names):
        sys.exit("two legs share a name: give one of them NAME=COMMIT")
    if args.null and args.null not in names[1:]:
        sys.exit(f"the null leg {args.null} is not among the revisions after the base")
    tree = worktree(args.board)
    runs = tree / "target/esp32-ab"
    runs.mkdir(parents=True, exist_ok=True)
    run_folder = tempfile.TemporaryDirectory(prefix="run-", dir=runs)
    run_dir = pathlib.Path(run_folder.name)
    builds = {commit: build(tree, args.board, commit, args.placements, not args.no_hot_code, run_dir)
              for commit in dict.fromkeys(commits)}
    results = {name: [] for name in names}
    with board_run.board_lock(port):
        for seed in range(args.placements):
            for name, commit in zip(names, commits):
                images, elves, out = builds[commit]
                log = out / f"p{seed}.log"
                results[name].append(figures(run(args.board, port, images, elves[seed], log,
                                                 run_seconds(args.board))))
            print(f"placement {seed + 1} of {args.placements}:\n{report(results, names)}\n", flush=True)
    lacks = incomplete(results, names, screen_count(args.board), args.placements)
    if lacks:
        sys.exit("the run decides nothing:\n" + "\n".join(lacks))
    if args.null:
        print(f"verdicts against {names[0]}:\n{verdicts(results, names, args.null, not args.unpaired)}", flush=True)


if __name__ == "__main__":
    main()
