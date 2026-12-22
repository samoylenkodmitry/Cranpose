"""Checks that every subject of a desktop run draws the picture the screen
expects: Compose's.

Each app shows each screen stopped on frame `FREEZE`, and `parity.py`'s tile
comparison holds its window to Compose's, each way. A subject with more than
`LIMIT_PCT` percent of its tiles changed draws another picture, which the run
says beside its numbers. Each differing pair leaves a side-by-side image: the
subject, Compose, and the changed tiles of each.
"""

import os
import re
import struct
import subprocess
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

REFERENCE = 'compose'
# Late enough for every element to show, and before the lists scrolled far: rows
# a pixel taller or shorter would put other rows on the screen by frame 120.
FREEZE = 10
LIMIT_PCT = 2.0
# `parity.py`'s own defaults, with nothing left out at the top: a window has no
# status bar.
COMPARE = {'top': 0, 'shift': 8, 'tile': 48, 'tile_delta': 12.0, 'drift': 160}
# An X window dump's header is this many 32-bit big-endian numbers.
XWD_WORDS = 25


def read_xwd(dump):
    """The picture of an X window dump of 24-bit color in 32-bit pixels, as
    every window of the bench's display has."""
    from PIL import Image  # pictures alone need Pillow
    header = struct.unpack_from(f'>{XWD_WORDS}I', dump)
    size, _, _, _, width, height, _, byte_order, _, _, _, bits, stride = header[:13]
    colors = header[19]
    if bits != 32:
        raise RuntimeError(f'the window has {bits} bits a pixel, not 32')
    pixels = dump[size + colors * 12:]
    return Image.frombytes('RGB', (width, height), pixels, 'raw', 'XRGB' if byte_order else 'BGRX', stride)


def largest_window(windows, environment):
    """The largest of the X `windows` that the screen shows, the first of
    those as large: a toolkit's window, not the ones it draws into."""
    best, area = None, 0
    for window in windows:
        info = subprocess.run(['xwininfo', '-id', str(window)], capture_output=True, text=True, env=environment).stdout
        sides = [re.search(rf'{side}: (\d+)', info) for side in ('Width', 'Height')]
        if 'IsViewable' in info and all(sides):
            covered = int(sides[0][1]) * int(sides[1][1])
            if covered > area:
                best, area = window, covered
    return best


def capture(windows, display, xauthority):
    """The picture of the largest of `windows` on the screen."""
    environment = {**os.environ, 'DISPLAY': display, 'XAUTHORITY': xauthority}
    window = largest_window(windows, environment)
    if window is None:
        raise RuntimeError('the app shows no window')
    return read_xwd(subprocess.run(['xwd', '-silent', '-id', str(window)], capture_output=True, check=True,
                                   env=environment).stdout)


def _difference(pair):
    """The larger share of changed tiles of the two pictures, each held to the
    other; a pair past the limit leaves its side-by-side image."""
    from PIL import Image
    from parity import compare_pair
    subject, reference, side_by_side = pair
    pictures = [Image.open(path).convert('RGB') for path in (subject, reference)]
    (_, changed_a, first, second, heat_a), (_, changed_b, _, _, heat_b) = compare_pair(*pictures, *COMPARE.values())
    changed = round(max(changed_a, changed_b), 1)
    if changed > LIMIT_PCT:
        side = Image.new('RGB', (first.width * 4, first.height))
        for index, picture in enumerate((first, second, heat_a, heat_b)):
            side.paste(picture.convert('RGB'), (first.width * index, 0))
        side.save(side_by_side)
    return changed


def judge(folder, failures, label='Compose', workers=None):
    """What the pictures `folder` holds, one PNG a subject, say of each
    subject: the percent of its tiles that differ from the reference's, or why
    it has no comparison; None where no picture was taken."""
    taken = {path.stem: path for path in sorted(Path(folder).glob('*.png')) if not path.stem.endswith('-differs')}
    if not taken and not failures:
        return None
    found = {'reference': label, 'frame': FREEZE, 'limit_pct': LIMIT_PCT, 'changed_pct': {}, 'missing': dict(failures)}
    if REFERENCE not in taken:
        reason = f"{label}'s picture is missing: {failures.get(REFERENCE, 'it did not run')}"
        found['missing'].update({name: reason for name in taken})
        return found
    subjects = [name for name in taken if name != REFERENCE]
    pairs = [(taken[name], taken[REFERENCE], Path(folder) / f'{name}-differs.png') for name in subjects]
    with ProcessPoolExecutor(workers) as pool:
        found['changed_pct'] = dict(zip(subjects, pool.map(_difference, pairs)))
    return found
