import importlib.util
import sys
from pathlib import Path
import unittest


BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
SPEC = importlib.util.spec_from_file_location('ab', BENCHMARK / 'ab.py')
ab = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ab)

FPS = ab.DECIDING['fps']


def decide(a, b, last=False):
    return ab.verdict(a, b, *FPS, last)


class AbDecisionTest(unittest.TestCase):
    def test_one_leg_a_side_decides_nothing(self):
        self.assertIsNone(decide([30.0], [60.0]))

    def test_close_tight_builds_are_the_same_after_one_round(self):
        self.assertEqual(decide([60.0, 59.9], [60.1, 60.0]), 'same')

    def test_a_large_separated_gap_settles_after_one_round(self):
        self.assertEqual(decide([26.3, 26.2], [52.6, 53.0]), 'better')
        self.assertEqual(decide([52.0, 52.5], [46.0, 46.4]), 'worse')

    def test_a_small_separated_gap_needs_more_legs(self):
        # The A/A run that a 2% rule judged different: same build, two packages.
        release, main = [51.1, 50.7, 52.1], [53.2, 52.8, 52.8]
        self.assertIsNone(decide(release[:2], main[:2]))
        self.assertIsNone(decide(release, main))

    def test_overlapping_noisy_builds_close_as_the_same_at_the_last_pair(self):
        a, b = [52.6, 53.0, 52.4, 52.6], [52.8, 51.5, 52.1, 52.2]
        self.assertEqual(decide(a, b, last=True), 'same')

    def test_lower_is_better_for_cpu_per_frame(self):
        rule = ab.DECIDING['cpu_ms_per_frame']
        self.assertEqual(ab.verdict([65.4, 66.6], [32.2, 32.2], *rule, False), 'better')


def leg(subject, fps, cpu_ms, mcycles):
    return {'subject': subject, 'start': 'second', 'fps': fps, 'cpu_ms_per_frame': cpu_ms,
            'cpu_mcycles_per_frame': mcycles, 'desired_to_present_p50_ms': 20.0}


def judge(a, b):
    """The verdicts of two legs a side, each `(fps, ms, million cycles)`."""
    legs = [leg(subject, *numbers) for subject, legs in (('a', a), ('b', b)) for numbers in legs]
    return ab.verdicts(legs, ['a', 'b'], 'second', False)


class CpuDecisionTest(unittest.TestCase):
    # A phone at 2,000 MHz, then at a lower clock with less work.
    RELEASE = [(60.0, 32.0, 64.0), (59.9, 32.5, 65.0)]
    LESS_WORK = [(60.0, 37.0, 55.0), (59.8, 38.0, 55.5)]

    def test_less_work_on_a_slower_clock_is_better(self):
        self.assertEqual(judge(self.RELEASE, self.LESS_WORK),
                         {'fps': 'same', 'cpu_mcycles_per_frame': 'better', 'desired_to_present_p50_ms': 'same'})

    def test_more_work_on_a_faster_clock_is_worse(self):
        verdicts = judge(self.LESS_WORK, self.RELEASE)
        self.assertEqual(verdicts['cpu_mcycles_per_frame'], 'worse')
        self.assertNotIn('cpu_ms_per_frame', verdicts)

    def test_longer_frames_that_missed_refreshes_are_a_loss_at_any_clock(self):
        late = [(fps - 2.0, cpu_ms, mcycles) for fps, cpu_ms, mcycles in self.LESS_WORK]
        verdicts = judge(self.RELEASE, late)
        self.assertEqual((verdicts['cpu_mcycles_per_frame'], verdicts['cpu_ms_per_frame']), ('better', 'worse'))

    def test_a_leg_without_cycles_leaves_the_cpu_to_its_milliseconds(self):
        for a, b in [(self.RELEASE, [self.LESS_WORK[0], (59.8, 38.0, None)]),
                     ([(fps, cpu_ms, None) for fps, cpu_ms, _ in self.RELEASE], self.LESS_WORK)]:
            verdicts = judge(a, b)
            self.assertEqual(verdicts['cpu_ms_per_frame'], 'worse')
            self.assertNotIn('cpu_mcycles_per_frame', verdicts)


if __name__ == '__main__':
    unittest.main()
