import importlib.util
from pathlib import Path
import unittest


BENCHMARK = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('measure', BENCHMARK / 'measure.py')
measure = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(measure)


def stat(pid, ticks):
    """A /proc/PID/stat line whose user and system ticks add up to `ticks`."""
    return f'PS {pid} (app name) S 1 1 0 0 -1 0 0 0 0 0 {ticks} 0 0 0 20 0 1 0'


KIRIN = 'F 600000000 830000000 1805000 1920000 2600000 720000000 - - -'


class RunSamplesTest(unittest.TestCase):
    def test_each_interval_reads_the_cores_cpu_per_frame_memory_and_clocks_since_the_one_before(self):
        lines = [
            'PU 100.5', stat(10, 40), 'PM 10 50000 25600 900', KIRIN,
            'PU 101.0', stat(10, 90), 'PM 10 50000 51200 900', KIRIN,
        ]
        frames = [100.2, 100.4, 100.7, 100.8, 100.9, 101.0]
        samples = measure.run_samples(lines, 100.0, 100, frames)
        self.assertEqual(samples['t_ms'], [500, 1000])
        # 40 ticks of 100 a second in half a second: 0.8 cores, 200 ms over 2 frames.
        self.assertEqual(samples['cores'], [0.8, 1.0])
        self.assertEqual(samples['cpu_ms_per_frame'], [200.0, 125.0])
        self.assertEqual(samples['ram_mb'], [100.0, 200.0])
        self.assertEqual(samples['cpu_mhz'], [2600, 2600])
        self.assertEqual(samples['gpu_mhz'], [600, 600])

    def test_a_helper_process_that_ended_reads_as_no_cpu_rather_than_less_than_none(self):
        lines = [
            'PU 100.5', stat(10, 40), stat(11, 60), 'PM 10 1 10 1', KIRIN,
            # The helper ended: its ticks leave the sum.
            'PU 101.0', stat(10, 45), 'PM 10 1 10 1', KIRIN,
        ]
        samples = measure.run_samples(lines, 100.0, 100, [100.6])
        self.assertEqual(samples['cores'], [2.0, 0.0])

    def test_an_interval_without_frames_has_no_cpu_per_frame(self):
        lines = ['PU 100.5', stat(10, 10), 'PM 10 1 10 1', KIRIN]
        samples = measure.run_samples(lines, 100.0, 100, [])
        self.assertEqual(samples['cpu_ms_per_frame'], [None])

    def test_another_socs_gpu_clock_comes_from_the_mali_node(self):
        lines = ['PU 100.5', stat(10, 10), 'PM 10 1 10 1', 'F 1 2', 'G 848000']
        samples = measure.run_samples(lines, 100.0, 100, [])
        self.assertEqual(samples['gpu_mhz'], [848])
        self.assertEqual(samples['cpu_mhz'], [None])

    def test_the_mali_readers_cycles_fall_into_the_interval_they_were_read_in(self):
        lines = ['PU 100.5', stat(10, 10), 'PM 10 1 10 1', KIRIN,
                 'PU 101.0', stat(10, 20), 'PM 10 1 10 1', KIRIN,
                 # The reader's lines come after the run's, one each 100 ms.
                 'M 100.1 1000000', 'M 100.5 2000000', 'M 100.6 3000000', 'M 101.0 4000000', 'M 101.1 9000000']
        samples = measure.run_samples(lines, 100.0, 100, [])
        # 3 M cycles in the first half second, 7 M in the second.
        self.assertEqual(samples['gpu_mcycles_s'], [6.0, 14.0])

    def test_a_phone_without_the_mali_reader_has_no_gpu_cycles(self):
        lines = ['PU 100.5', stat(10, 10), 'PM 10 1 10 1', KIRIN, 'M_FAILED gpu: no Mali GPU']
        samples = measure.run_samples(lines, 100.0, 100, [])
        self.assertEqual(samples['gpu_mcycles_s'], [None])


class CyclesTest(unittest.TestCase):
    def cycles(self, living_on_small):
        """Of a run of 10 s whose threads still living ran `living_on_small`
        ticks at 1 GHz on the small cores and 5 s at 2 GHz on the big ones."""
        return measure.cpu_cycles([
            # 9 s in all: an ended thread ran the rest.
            f'STAT {stat(10, 900)[3:]}',
            f'SPEED 10 cpu0 {living_on_small} {living_on_small}000000 cpu6 500 1000000000', 'TASK 10 (main) S',
            # A process too young to tell a clock counts as the others do.
            f'STAT {stat(11, 100)[3:]}', 'SPEED 11', 'T1 9.0',
            f'STAT {stat(12, 900)[3:]}', 'SPEED 12 cpu0 900 900000000',
        ], 100)

    def test_the_time_of_a_process_counts_at_the_clocks_of_its_living_threads(self):
        self.assertEqual(self.cycles(living_on_small=300), ({'cpu0': 3.75e9, 'cpu6': 12.5e9}, 0.8))

    def test_a_run_whose_clocks_are_known_for_too_little_of_its_time_has_no_cycles(self):
        self.assertEqual(self.cycles(living_on_small=299), (None, 0.799))

    def test_a_kernel_that_keeps_no_clocks_has_no_cycles(self):
        self.assertEqual(measure.cpu_cycles([f'STAT {stat(10, 300)[3:]}', 'SPEED 10'], 100), (None, None))


if __name__ == '__main__':
    unittest.main()
