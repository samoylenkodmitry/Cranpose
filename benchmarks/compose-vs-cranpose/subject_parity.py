"""The picture check of a framework subject, once a run before its measured
legs: the subject and Cranpose each draw a screen frozen on frame
`PARITY_FREEZE`, and `parity.compare_pair` holds the subject's picture to
Cranpose's. On that frame the patchwork's chat shows its code panel and its
table. A subject that draws another scene, such as a chat whose code panel
lost its width, fails its legs of that screen; the two pictures and their
changed tiles side by side lie beside the results, named in the failure.
`linux.py` and `desktop.py` take the pictures, each the way its platform
does, and share the comparison. A subject joins the check with one line of
`PARITY_SUBJECTS`."""

import subprocess
import time

# The subjects held to Cranpose's picture, on every screen they draw.
PARITY_SUBJECTS = {'xilem'}
# The subject whose picture the others are held to.
REFERENCE = 'cranpose'
# The frame the pictures freeze on: 480 tokens of the chat, past its code
# panel and its table.
PARITY_FREEZE = 120
# `parity.py`'s defaults: the pixels a tile may shift and a band drift, the
# side of a tile, the mean difference that changes a tile, and the percent
# of either picture's tiles that may change.
SHIFT, DRIFT, TILE, TILE_DELTA, MAX_CHANGED = 8, 160, 48, 12.0, 2.0


class ParityCheck:
    """The pictures of one run: `capture(name, args)` takes the window of
    `name` frozen on `PARITY_FREEZE` of the screen `args` names, as a Pillow
    image, and Cranpose's picture of each screen is taken once. `top` is the
    pixels of window chrome a picture leaves out; the side-by-side pictures
    go into `output`."""

    def __init__(self, capture, output, top=0):
        self.capture = capture
        self.output = output
        self.top = top
        self.references = {}

    def failures(self, name, screens):
        """Per screen, `(scenario, tier)`, whose picture of `name` differs
        from Cranpose's, or that `name` could not draw, why; empty for a
        subject outside the check. Prints how long the check took."""
        if name not in PARITY_SUBJECTS:
            return {}
        started = time.monotonic()
        found = {}
        for args in screens:
            # A screen measured with two present settings is one picture.
            if screen(args) in found:
                continue
            try:
                found[screen(args)] = self.compare(name, args)
            except (RuntimeError, OSError, subprocess.SubprocessError, ImportError) as failure:
                found[screen(args)] = f'its picture check failed: {failure}'
        print(f'{name}: picture check against {REFERENCE} in {time.monotonic() - started:.1f} s', flush=True)
        return {key: reason for key, reason in found.items() if reason}

    def compare(self, name, args):
        """Why the picture of `name` on the screen `args` names differs from
        Cranpose's, or None when it matches."""
        # Pillow, which comparing pictures needs and measuring does not.
        from parity import compare_pair, save_side_by_side
        if screen(args) not in self.references:
            self.references[screen(args)] = self.capture(REFERENCE, args)
        picture = self.capture(name, args)
        for who, image in ((REFERENCE, self.references[screen(args)]), (name, picture)):
            # Two captures that missed their windows look the same.
            if all(low == high for low, high in image.getextrema()):
                raise RuntimeError(f"{who}'s picture is one color: the capture missed its window")
        pair = compare_pair(picture, self.references[screen(args)], self.top, SHIFT, TILE, TILE_DELTA, DRIFT)
        changed = max(result[1] for result in pair)
        if changed <= MAX_CHANGED:
            return None
        self.output.mkdir(parents=True, exist_ok=True)
        side = self.output / f'parity-{args.scenario}-t{args.tier}-{name}.png'
        save_side_by_side(pair, side)
        return (f'its frame {PARITY_FREEZE} differs from {REFERENCE}\'s in {changed:.1f}% of its tiles, '
                f'past {MAX_CHANGED}%: {side.name}')


def screen(args):
    """The screen `args` names: its scenario and its tier."""
    return args.scenario, args.tier
