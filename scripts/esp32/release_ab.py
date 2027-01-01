#!/usr/bin/env python3
"""Compares main with the last release on a board, screen by screen.

`build` links both commits' images with board_ab.py's placements into OUTPUT,
on any machine that has the Xtensa toolchain. `measure` flashes them in turn
on the board and writes OUTPUT/run.json, from which scripts/perf/report.py
reports the screens where main loses.

The two sides order their code by lists of their own, so their placements are
no pairs. Main loses a screen when each of its readings lies above every
reading of the release and the means lie further apart than the readings of
either side: where the linker puts the code moves a frame's time as well. A
screen that only one side shows is not compared.

Usage: release_ab.py build|measure --board BOARD --output OUTPUT
"""

import argparse
import json
import shutil
import sys
from datetime import datetime, timezone
from pathlib import Path

import board_ab
import board_run

sys.path.insert(0, str(board_run.ROOT / 'scripts/perf'))
import release_tag  # noqa: E402

PLACEMENTS = 3
SIDES = ('release', 'main')


def build(board, output):
    """Links the images of both sides, or says why there is nothing to compare."""
    main = board_ab.git('rev-parse', 'HEAD')
    release = release_tag.baseline_release(main)
    night = {'kind': 'esp32-release', 'main': main}
    if release is None:
        night['skipped'] = f'main {main[:9]} is the last release'
    else:
        night.update(release=release, release_commit=board_ab.git('rev-list', '-n', '1', release))
        tree = board_ab.worktree(board)
        for side, commit in (('release', night['release_commit']), ('main', main)):
            images, _, kept = board_ab.build(tree, board, commit, PLACEMENTS, True, output)
            images.rename(output / side)
            if side == 'main':
                # The next night measures another main; the release's images stay.
                shutil.rmtree(kept)
    (output / 'night.json').write_text(json.dumps(night, indent=1) + '\n')


def loses(mine, base):
    """Whether the frame times `mine` lie above `base`'s by more than the
    placements of either side explain."""
    apart = round(sum(mine) / len(mine) - sum(base) / len(base), 3)
    spread = max(max(side) - min(side) for side in (mine, base))
    return min(mine) > max(base) and apart > max(spread, board_ab.TIMER_STEP_MS)


def compared(readings):
    """Each screen that every run of both sides measured, with its readings."""
    runs = [run for side in SIDES for run in readings[side]]
    screens = [screen for screen in runs[0] if all(run.get(screen, (0, None))[1] is not None for run in runs)]
    return [{'screen': screen,
             **{side: {'frame_ms': [run[screen][0] for run in readings[side]],
                       'instructions_k': [run[screen][1] for run in readings[side]]} for side in SIDES}}
            for screen in screens]


def measure(board, port, output):
    night = json.loads((output / 'night.json').read_text())
    if 'skipped' in night:
        return night
    port = port or board_run.serial_port(board)
    started = datetime.now(timezone.utc).isoformat(timespec='seconds')
    readings = {side: [] for side in SIDES}
    with board_run.board_lock(port):
        for placement in range(PLACEMENTS):
            for side in SIDES:
                images = output / side
                log = board_ab.run(board, port, images, images / f'p{placement}.elf', images / f'p{placement}.log',
                                   board_ab.run_seconds(board))
                readings[side].append(board_ab.figures(log))
    screens = compared(readings)
    if not screens:
        sys.exit(f'no screen of {board} ran on both sides')
    return {**night, 'started_at': started, 'device': {'ro.product.model': board.upper()}, 'screens': screens,
            'confirmed_regressions': [entry['screen'] for entry in screens
                                      if loses(entry['main']['frame_ms'], entry['release']['frame_ms'])]}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('phase', choices=('build', 'measure'))
    parser.add_argument('--board', choices=board_run.BOARDS, required=True)
    parser.add_argument('--port')
    parser.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    if args.phase == 'build':
        build(args.board, output)
        return
    run = measure(args.board, args.port, output)
    (output / 'run.json').write_text(json.dumps(run, indent=1) + '\n')
    for entry in run.get('screens', []):
        times = '  '.join(f"{side} {' '.join(f'{ms:.2f}' for ms in entry[side]['frame_ms'])} ms" for side in SIDES)
        print(f"{entry['screen']:9} {times}")
    print(run.get('skipped') or f"slower than {run['release']}: {', '.join(run['confirmed_regressions']) or 'no screen'}")


if __name__ == '__main__':
    main()
