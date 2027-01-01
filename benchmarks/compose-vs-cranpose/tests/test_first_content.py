"""The first present with content, from starts that ScreenWatch watched on a
Huawei Mate 20 X (`mate-`) and a Mi TV Stick (`stick-`)."""

import contextlib
import json
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import ab  # noqa: E402
import first_content  # noqa: E402
from first_content import Content, Watched  # noqa: E402
from test_starts import leg  # noqa: E402

RECORDED = Path(__file__).resolve().parent / 'recorded-watched-starts'


def watch(lines):
    watched = Watched()
    for line in lines:
        watched.read(line)
    return watched.content()


def recorded(name):
    return (RECORDED / f'{name}.txt').read_text().splitlines()


class RecordedStartsTest(unittest.TestCase):
    def test_empty_presents_before_the_content_are_counted(self):
        for name, content in {
            # A cleared image, seen while Android's starting window faded.
            'mate-cranpose-first': Content(1, 99.8),
            'mate-cranpose-second': Content(1, 49.9),
            'stick-cranpose-first': Content(1, 183.5),
            # Its present came 64 ms after the picture was composed.
            'stick-cranpose-second-late-present': Content(1, 150.2),
            # Two presents of an empty root view as white as the starting
            # window, and the app 2.2 s later.
            'mate-rn-first': Content(2, 2246.7),
            # The page's title bar and its content come together, or apart.
            'mate-web-page-at-once': Content(4, 749.1),
            'mate-web-title-bar-first': Content(2, 83.2),
        }.items():
            with self.subTest(name):
                self.assertEqual(watch(recorded(name)), content)

    def test_an_app_that_first_presents_content_starts_there(self):
        for name in ('mate-compose-first', 'stick-egui-first-late-present'):
            with self.subTest(name):
                content = watch(recorded(name))
                self.assertEqual((content.empty_presents, content.after_ms), (0, 0.0))

    def test_frames_that_the_starting_window_hid_do_not_count(self):
        # Flutter's third present was on the screen when the window faded.
        self.assertEqual(watch(recorded('mate-flutter-first')), Content(2, 249.5, seen=False))

    def test_a_start_shows_no_content_before_its_picture(self):
        for name in ('mate-cranpose-first', 'mate-rn-first', 'mate-web-page-at-once'):
            lines = recorded(name)
            told = [index for index in range(len(lines)) if watch(lines[:index])]
            with self.subTest(name):
                self.assertEqual(told, [], 'the watch ends with the poll that tells the content')


class PlaceTest(unittest.TestCase):
    def test_the_present_of_the_same_number_counts(self):
        self.assertEqual(Content(1, 100.0).place([248.0, 331.0, 348.0, 365.0]), 1)
        self.assertEqual(Content(0, 0.0).place([418.0, 452.0]), 0)

    def test_another_count_of_empty_presents_leaves_the_content_in_its_place(self):
        # The WebView page of 24 December on the Mate, and a third empty view of React Native.
        self.assertEqual(Content(4, 731.8).place([385.0, 401.0, 468.0, 485.0, 502.0, 1167.0, 1200.0]), 5)
        self.assertEqual(Content(2, 2246.7).place([318.0, 335.0, 351.0, 2613.0, 3694.0]), 3)

    def test_a_start_that_ended_before_the_content_has_none(self):
        self.assertIsNone(Content(2, 2246.7).place([318.0, 351.0]))
        self.assertIsNone(Content(0, 0.0).place([]))


class Phone:
    """A phone with one build of each app, on which every watched start prints
    a recorded one."""

    def __init__(self, starts):
        self.starts = iter(starts)
        self.build = 'build-1'
        self.watched = 0

    def shell(self, *args, check=True):
        return {'pm': 'package:/data/app/base.apk\n', 'sha256sum': f'{self.build}  /data/app/base.apk\n',
                'getprop': 'huawei/EVR:10\n'}[args[0]]

    def shell_command(self, *args):
        self.watched += 1
        return ['cat', str(RECORDED / f'{next(self.starts)}.txt')]


class DatedLegsTest(unittest.TestCase):
    def compare(self, phone, presents):
        """`ab.py`'s scenario on `phone`, every leg with these presents."""
        with tempfile.TemporaryDirectory() as output, \
                patch.object(ab, 'measure_run', lambda *_: {**leg(50.0), 'frame_ms': presents}), \
                patch.multiple(ab.AppTarget, reset=lambda *_: None, prepare=lambda *_: None, stop=lambda *_: None):
            args = SimpleNamespace(max_pairs=2, load='heavy', extra='', run=10.0, output=Path(output))
            return ab.compare_scenario(phone, 'gauntlet', ['cranpose-release', 'cranpose'], args, True)

    def setUp(self):
        self.stack = contextlib.ExitStack()
        self.addCleanup(self.stack.close)
        cache = Path(self.stack.enter_context(tempfile.TemporaryDirectory()))
        self.stack.enter_context(patch.object(first_content, 'CACHE', cache))

    def test_both_builds_start_at_their_content_and_say_how_long_they_were_empty(self):
        phone = Phone((['mate-cranpose-second'] * 2 + ['mate-cranpose-first'] * 2) * 2)
        scenario = self.compare(phone, [240.0, 300.0, 320.0])
        for measured in scenario['legs']:
            self.assertEqual((measured['first_frame_s'], measured['blank_s']), (0.3, 0.06))
        summary = scenario['starts']['first']['summary']
        self.assertEqual((summary['cranpose']['first_frame_s'], summary['cranpose-release']['blank_s']), (0.3, 0.06))
        self.assertEqual(scenario['first_content']['cranpose']['second']['empty_presents'], 1)

    def test_a_window_that_nobody_saw_empty_counts_as_never_empty(self):
        presents = [745.0, 762.0, 995.0, 1010.0]
        for measured in self.compare(Phone(['mate-flutter-first'] * 8), presents)['legs']:
            self.assertEqual((measured['first_frame_s'], measured['blank_s']), (0.995, 0.0))

    def test_a_build_is_watched_once_and_a_new_one_again(self):
        phone = Phone((['mate-cranpose-second'] * 2 + ['mate-cranpose-first'] * 2) * 4)
        self.compare(phone, [240.0, 300.0])
        self.compare(phone, [240.0, 300.0])
        self.assertEqual(phone.watched, 8)
        phone.build = 'build-2'
        self.compare(phone, [240.0, 300.0])
        self.assertEqual(phone.watched, 16)

    def test_a_third_start_decides_between_two_that_differ(self):
        both = ['mate-web-page-at-once', 'mate-web-title-bar-first']
        phone = Phone([*both, both[1], *both, both[0], *['mate-compose-first'] * 4])
        contents = self.compare(phone, [400.0, 460.0, 480.0])['first_content']['cranpose-release']
        self.assertEqual([contents[start]['empty_presents'] for start in ('second', 'first')], [2, 4])
        self.assertEqual(len(contents['first']['watched']), 3)
        self.assertEqual(contents['first']['spread_ms'], 665.9, 'the run says that the starts disagree')

    def test_a_watch_that_breaks_off_is_repeated_once(self):
        # The link to the phone broke in the first watch of each start.
        broken = self.stack.enter_context(tempfile.NamedTemporaryFile('w', suffix='.txt'))
        broken.write('ready\nstart 1000000000\npicture 1100000000 0 a\n')
        broken.flush()
        phone = Phone([broken.name.removesuffix('.txt'), 'mate-cranpose-second', 'mate-cranpose-second'] * 4)
        for measured in self.compare(phone, [240.0, 300.0])['legs']:
            self.assertEqual(measured['first_frame_s'], 0.3)

    def test_a_start_without_content_has_no_first_frame_and_is_not_kept(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(sys.modules[__name__], 'RECORDED', Path(folder)):
            (Path(folder) / 'blank.txt').write_text('ready\nstart 1000000000\npicture 1100000000 0 a\n'
                                                    'present 1300000000\npolled 1900000000 16666666\n')
            scenario = self.compare(Phone(['blank'] * 8), [240.0, 300.0])
        self.assertEqual({measured['first_frame_s'] for measured in scenario['legs']}, {None})
        self.assertNotIn('first_frame_s', scenario['starts']['first']['summary']['cranpose'])
        self.assertEqual(list(first_content.CACHE.glob('*.json')), [])


if __name__ == '__main__':
    unittest.main()
