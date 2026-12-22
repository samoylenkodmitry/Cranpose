import struct
import sys
import tempfile
import unittest
from pathlib import Path

from PIL import Image, ImageDraw

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
import pictures  # noqa: E402


def screen(extra=False):
    """A window of cards, with one more panel when `extra`."""
    picture = Image.new('RGB', (480, 480), (238, 240, 245))
    draw = ImageDraw.Draw(picture)
    for card in range(6):
        draw.rectangle((20, 10 + 78 * card, 300, 70 + 78 * card), fill=(40 * card, 90, 200 - 30 * card))
    if extra:
        draw.rectangle((320, 60, 460, 420), fill=(220, 40, 40))
    return picture


class JudgeTest(unittest.TestCase):
    def judge(self, shots, failures=None):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        for name, shot in shots.items():
            shot.save(Path(folder.name) / f'{name}.png')
        return pictures.judge(folder.name, failures or {}, workers=1), Path(folder.name)

    def test_a_subject_with_another_picture_is_past_the_limit_and_leaves_its_side_by_side(self):
        found, folder = self.judge({'compose': screen(), 'cranpose': screen(), 'other': screen(extra=True)})
        self.assertEqual(found['reference'], 'Compose')
        self.assertEqual(found['changed_pct']['cranpose'], 0.0)
        self.assertGreater(found['changed_pct']['other'], found['limit_pct'])
        self.assertNotIn('compose', found['changed_pct'], 'the reference is held to nothing')
        self.assertEqual(sorted(path.name for path in folder.glob('*-differs.png')), ['other-differs.png'])

    def test_a_subject_without_a_picture_says_why(self):
        found, _ = self.judge({'compose': screen(), 'cranpose': screen()}, {'makepad': 'the app shows no window'})
        self.assertEqual(found['missing'], {'makepad': 'the app shows no window'})

    def test_without_the_reference_no_subject_passes_for_matching(self):
        found, _ = self.judge({'cranpose': screen()}, {'compose': 'it ended before frame 120'})
        self.assertEqual(found['changed_pct'], {})
        self.assertEqual(found['missing']['cranpose'], "Compose's picture is missing: it ended before frame 120")

    def test_a_screen_with_no_picture_at_all_has_no_comparison(self):
        self.assertIsNone(self.judge({})[0])


class ReadXwdTest(unittest.TestCase):
    def dump(self, byte_order, pixels, stride):
        words = [0] * pictures.XWD_WORDS
        words[0], words[4], words[5], words[7], words[11], words[12], words[19] = 104, 2, 1, byte_order, 32, stride, 1
        return struct.pack(f'>{pictures.XWD_WORDS}I', *words) + b'win\0' + b'\0' * 12 + pixels

    def test_a_dump_of_either_byte_order_reads_past_its_name_colors_and_padding(self):
        for byte_order, pixels in ((0, bytes([3, 2, 1, 0, 6, 5, 4, 0])), (1, bytes([0, 1, 2, 3, 0, 4, 5, 6]))):
            with self.subTest(byte_order=byte_order):
                shot = pictures.read_xwd(self.dump(byte_order, pixels + b'\0' * 4, 12))
                self.assertEqual((shot.size, shot.getpixel((0, 0)), shot.getpixel((1, 0))),
                                 ((2, 1), (1, 2, 3), (4, 5, 6)))


if __name__ == '__main__':
    unittest.main()
