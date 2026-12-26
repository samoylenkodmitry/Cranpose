"""A leg's frames count from the start command on the clock that the phone
tells, not from the time `dumpsys` took to list them. `recorded-slow-dumpsys/`
holds what `perf_window.sh` printed of two first starts on 2026-12-23, with
their first two latency polls: on the Mi TV Stick, which never slept, `dumpsys`
listed frames up to 88 ms after the poll's stamp, and the Mate 20 X had slept
35.971 s since its boot."""

import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
import measure  # noqa: E402

RECORDED = Path(__file__).with_name('recorded-slow-dumpsys')


class RecordedPhone(measure.Device):
    """A phone whose window prints `output`."""

    def __init__(self, output):
        super().__init__('serial')
        self.output = output

    def shell(self, *args, timeout=120, check=True):
        if args[:2] == ('sh', measure.REMOTE_WINDOW):
            return self.output
        package = self.output.split('cmp=', 1)[1].split('/', 1)[0]
        if args[:1] == ('pidof',):
            return self.output.split('PIDS ', 1)[1].split()[0]
        return f'mCurrentFocus=Window{{1a2b u0 {package}/x}}' if args[:2] == ('dumpsys', 'window') else ''

    def adb(self, *args, **kwargs):
        return ''


def replayed(app, output):
    args = SimpleNamespace(run=4.0, interval=0.5, load='default', extra='', started=0.0, clock_ticks=100,
                           screenshots=False)
    with tempfile.TemporaryDirectory() as folder, patch.object(measure.time, 'sleep'):
        return measure.measure_run(RecordedPhone(output), app, 'gauntlet', args, Path(folder))


class PresentClockTest(unittest.TestCase):
    def test_a_slow_dumpsys_moves_no_frame(self):
        for app, recording, offset, first_frame in (('cranpose-release', 'mi-tv-stick.txt', 0.0, 0.444),
                                                    ('cranpose', 'mate-20-x.txt', 35.971, 0.215)):
            with self.subTest(recording):
                run = replayed(app, (RECORDED / recording).read_text())
                self.assertEqual(run['clock_offset_s'], offset)
                self.assertLessEqual(run['clock_offset_spread_s'], 0.001)
                self.assertAlmostEqual(run['first_frame_s'], first_frame, delta=0.001)

    def test_a_phone_that_does_not_tell_its_clocks_fails_the_leg(self):
        output = (RECORDED / 'mi-tv-stick.txt').read_text().replace('CLOCKS Uptime', 'CLOCKS ')
        with self.assertRaisesRegex(RuntimeError, 'the phone told its clocks 0 times'):
            replayed('cranpose-release', output)

    def test_an_app_that_ran_before_the_start_fails_the_leg(self):
        output = (RECORDED / 'mi-tv-stick.txt').read_text().replace('LaunchState: COLD', 'LaunchState: UNKNOWN (0)')
        with self.assertRaisesRegex(RuntimeError, r'not a cold start: .* launch state UNKNOWN \(0\)'):
            replayed('cranpose-release', output)


if __name__ == '__main__':
    unittest.main()
