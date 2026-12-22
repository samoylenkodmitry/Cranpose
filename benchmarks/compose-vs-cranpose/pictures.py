"""Checks that every subject of a desktop run draws the picture the screen
expects: Compose's.

Each app shows each screen stopped on frame `FREEZE`, and `parity.py`'s tile
comparison holds its window to Compose's, each way. A subject with more than
`LIMIT_PCT` percent of its tiles changed draws another picture, which the run
says beside its numbers. The report shows every subject's window with its
changed tiles marked, beside Compose's.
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
# How the report shows a window: at half its size, as WebP, with the changed
# tiles tinted and outlined.
SHOWN_SCALE = 0.5
SHOWN = {'format': 'WEBP', 'quality': 80, 'method': 6}
MARK = (255, 48, 48)
MARK_TINT, MARK_EDGE_PX = 0.25, 4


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


def kept_in(report, screen):
    """The folder of a run's pictures of `screen`, beside its report."""
    return Path(report) / 'pictures' / screen


def _marked(picture, tiles):
    """`picture` with the tiles tinted and outlined that its map `tiles`, as
    `parity.compare` draws it, shows changed."""
    from PIL import Image, ImageChops, ImageFilter
    changed = tiles.getchannel('R').point(lambda value: 255 * (value == 255))
    inside = changed.filter(ImageFilter.MinFilter(2 * MARK_EDGE_PX + 1))
    tint = changed.point(lambda value: round(value * MARK_TINT))
    return Image.composite(Image.new('RGB', picture.size, MARK), picture,
                           ImageChops.lighter(tint, ImageChops.subtract(changed, inside)))


def _save_shown(picture, path):
    from PIL import Image
    size = [round(side * SHOWN_SCALE) for side in picture.size]
    picture.resize(size, Image.Resampling.LANCZOS).save(path, **SHOWN)


def _difference(pair):
    """The larger share of changed tiles of the two pictures, each held to the
    other; leaves the subject's as the report shows it."""
    from PIL import Image
    from parity import compare_pair
    subject, reference = pair
    pictures = [Image.open(path).convert('RGB') for path in pair]
    (_, changed_a, first, _, tiles), (_, changed_b, _, _, _) = compare_pair(*pictures, *COMPARE.values())
    _save_shown(_marked(first, tiles), subject.with_suffix('.webp'))
    return round(max(changed_a, changed_b), 1)


def judge(report, screen, failures, label='Compose', workers=None):
    """What the pictures of `screen` beside `report` say of each subject: the
    percent of its tiles that differ from the reference's, or why it has no
    comparison; None where no picture was taken. The report shows the WebP
    pictures of the `folder` this names, one a compared subject and the
    reference's."""
    from PIL import Image
    folder = kept_in(report, screen)
    taken = {path.stem: path for path in sorted(folder.glob('*.png'))}
    if not taken and not failures:
        return None
    found = {'reference': label, 'frame': FREEZE, 'limit_pct': LIMIT_PCT, 'changed_pct': {}, 'missing': dict(failures)}
    reference = taken.pop(REFERENCE, None)
    if reference is None:
        reason = f"{label}'s picture is missing: {failures.get(REFERENCE, 'it did not run')}"
        found['missing'].update({name: reason for name in taken})
        return found
    with ProcessPoolExecutor(workers) as pool:
        found['changed_pct'] = dict(zip(taken, pool.map(_difference, [(path, reference) for path in taken.values()])))
    _save_shown(Image.open(reference).convert('RGB'), folder / 'reference.webp')
    found['folder'] = str(folder.relative_to(report))
    return found
