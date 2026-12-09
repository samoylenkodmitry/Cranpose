import random
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from PIL import Image, ImageDraw

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
from parity import compare, compare_pair  # noqa: E402
import subject_parity  # noqa: E402

WIDTH, HEIGHT, HEADER = 540, 1000, 120
SCROLL = 300
# The percent of changed tiles `parity.py` passes by default.
GATE = 2.0


def scene(row_height, blocks=lambda row, block: True, color=lambda rgb: rgb, panel=None):
    """A still header above a list scrolled `SCROLL` pixels: row after row of
    white cards, each holding blocks placed by the row's own seed. A list of
    shorter rows shows the same cards drifting up the screen. With `panel`,
    a still translucent panel lies over the list, holding the cells `panel`
    keeps of its grid."""
    rows = (SCROLL + HEIGHT) // row_height + 2
    content = Image.new('RGB', (WIDTH, rows * row_height), (238, 240, 245))
    draw = ImageDraw.Draw(content)
    for row in range(rows):
        top = row * row_height
        draw.rounded_rectangle((8, top + 4, WIDTH - 8, top + 88), 10, fill=(255, 255, 255))
        rng = random.Random(row)
        for block in range(5):
            left, width = rng.randrange(16, WIDTH - 140), rng.randrange(40, 120)
            down = 10 + 15 * block
            rgb = (rng.randrange(256), rng.randrange(256), rng.randrange(256))
            if blocks(row, block):
                draw.rectangle((left, top + down, left + width, top + down + 10), fill=color(rgb))
    picture = Image.new('RGB', (WIDTH, HEIGHT), (30, 42, 74))
    header = ImageDraw.Draw(picture)
    for tile in range(8):
        header.rectangle((12 + 64 * tile, 70, 60 + 64 * tile, 100), fill=(226, 232, 240))
    picture.paste(content.crop((0, SCROLL, WIDTH, SCROLL + HEIGHT - HEADER)), (0, HEADER))
    if panel:
        overlay = Image.new('RGBA', picture.size, (0, 0, 0, 0))
        draw = ImageDraw.Draw(overlay)
        draw.rounded_rectangle((40, 260, 400, 820), 24, fill=(30, 41, 59, 192))
        for cell in range(48):
            if panel(cell):
                left, top = 64 + 52 * (cell % 6), 290 + 64 * (cell // 6)
                rgb = random.Random(cell).choice([(239, 68, 68), (34, 197, 94), (59, 130, 246)])
                draw.rounded_rectangle((left, top, left + 44, top + 44), 8, fill=rgb + (255,))
        picture = Image.alpha_composite(picture.convert('RGBA'), overlay).convert('RGB')
    return picture


def changed(first, second, drift=160):
    """The percent of changed tiles in the worse way, as the gate decides."""
    return max(result[1] for result in compare_pair(first, second, 0, 8, 48, 12.0, drift))


def changed_one_way(first, second):
    return compare(first, second, 0, 8, 48, 12.0, 160)[1]



class ParityCompareTest(unittest.TestCase):
    def test_a_list_drifting_down_the_screen_looks_the_same(self):
        self.assertGreater(changed(scene(100), scene(97), drift=0), GATE)
        self.assertLessEqual(changed(scene(100), scene(97)), GATE)

    def test_rows_scrolled_past_the_other_screen_are_left_out(self):
        self.assertLessEqual(changed_one_way(scene(97), scene(100)), GATE)
        self.assertLessEqual(changed_one_way(scene(100), scene(97)), GATE)

    def test_a_missing_element_is_changed(self):
        missing = scene(97, blocks=lambda row, block: (row, block) != (6, 2))
        self.assertGreater(changed(scene(100), missing), changed(scene(100), scene(97)))
        self.assertGreater(changed(missing, scene(100)), changed(scene(97), scene(100)))
        self.assertGreater(changed_one_way(scene(100), missing), changed_one_way(scene(100), scene(97)))

    def test_still_panels_over_a_drifting_list_look_the_same(self):
        every = lambda cell: True
        self.assertLessEqual(changed(scene(100, panel=every), scene(97, panel=every)), GATE)

    def test_a_missing_cell_on_a_still_panel_is_changed(self):
        every, gap = (lambda cell: True), (lambda cell: cell != 20)
        self.assertGreater(changed(scene(100, panel=every), scene(97, panel=gap)),
                           changed(scene(100, panel=every), scene(97, panel=every)))

    def test_other_colors_are_changed(self):
        swapped = scene(97, color=lambda rgb: (rgb[2], rgb[1], rgb[0]))
        self.assertGreater(changed(scene(100), swapped), GATE)


def screens(output):
    """The patchwork and the gauntlet, their results in `output`."""
    return [SimpleNamespace(scenario='patchwork', tier=17, output=output),
            SimpleNamespace(scenario='gauntlet', tier=16, output=output)]


class SubjectParityTest(unittest.TestCase):
    """`ParityCheck`, the step the harnesses run once a run for each
    subject before its legs, on pictures a stand-in takes."""

    def check(self, pictures, subjects):
        """The failures of each subject in `subjects` and the pictures taken,
        `pictures(name, scenario)` drawing each."""
        taken = []

        def capture(name, args):
            taken.append((name, args.scenario))
            return pictures(name, args.scenario)

        with tempfile.TemporaryDirectory() as folder, \
                patch.object(subject_parity, 'PARITY_SUBJECTS', set(subjects)):
            check = subject_parity.ParityCheck(capture)
            failures = {name: check.failures(name, screens(Path(folder))) for name in subjects}
            saved = sorted(path.name for path in Path(folder).iterdir())
        return failures, taken, saved

    def test_a_subject_drawing_the_same_scenes_passes(self):
        failures, _, saved = self.check(lambda name, scenario: scene(100), ['xilem'])
        self.assertEqual((failures, saved), ({'xilem': {}}, []))

    def test_a_subject_missing_an_element_fails_that_screen_with_the_pictures_beside_the_result(self):
        missing = scene(100, blocks=lambda row, block: row % 2 or block > 1)

        def pictures(name, scenario):
            return missing if (name, scenario) == ('xilem', 'patchwork') else scene(100)

        failures, _, saved = self.check(pictures, ['xilem'])
        self.assertEqual(list(failures['xilem']), [('patchwork', 17)])
        self.assertIn('parity-patchwork-t17-xilem.png', failures['xilem'][('patchwork', 17)])
        self.assertEqual(saved, ['parity-patchwork-t17-xilem.png'])

    def test_cranpose_draws_each_screen_once_for_every_subject(self):
        _, taken, _ = self.check(lambda name, scenario: scene(100), ['xilem', 'egui'])
        self.assertEqual([shot for shot in taken if shot[0] == 'cranpose'],
                         [('cranpose', 'patchwork'), ('cranpose', 'gauntlet')])

    def test_a_subject_outside_the_check_draws_nothing(self):
        taken = []
        check = subject_parity.ParityCheck(lambda name, args: taken.append(name))
        self.assertEqual(check.failures('fyne', screens(Path('unused'))), {})
        self.assertEqual(taken, [])

    def test_a_subject_that_cannot_draw_its_picture_fails_its_screens(self):
        def pictures(name, scenario):
            if name == 'xilem':
                raise RuntimeError('xilem showed no frozen frame 120')
            return scene(100)

        failures, _, _ = self.check(pictures, ['xilem'])
        self.assertEqual(sorted(failures['xilem']), [('gauntlet', 16), ('patchwork', 17)])
        self.assertIn('no frozen frame', failures['xilem'][('patchwork', 17)])

    def test_captures_of_one_color_fail_rather_than_match(self):
        failures, _, _ = self.check(lambda name, scenario: Image.new('RGB', (WIDTH, HEIGHT)), ['xilem'])
        self.assertIn('one color', failures['xilem'][('patchwork', 17)])


if __name__ == '__main__':
    unittest.main()
