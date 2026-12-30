"""What a run says of its app's memory, from readings that differ."""
import importlib.util
from pathlib import Path
import unittest


BENCHMARK = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location('measure', BENCHMARK / 'measure.py')
measure = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(measure)

IDLE = """
           Native Heap    20480
             GL mtrack    33792
             TOTAL PSS:   102400
"""
DRAWING = """
           Native Heap    20480
             GL mtrack    43008
            EGL mtrack     1024
             TOTAL PSS:   112640
"""


class Phone:
    """Answers each `dumpsys meminfo` with the next of its texts."""

    def __init__(self, texts):
        self.texts = iter(texts)

    def shell(self, *_command):
        return next(self.texts)


class MemoryReadings(unittest.TestCase):
    def test_a_run_reports_the_mean_of_its_readings(self):
        phone = Phone([IDLE, DRAWING, IDLE, DRAWING])
        held = measure.mean_memory([measure.meminfo(phone, 'app') for _ in range(4)])
        self.assertEqual(measure.memory_mb(held), {'ram_mb': 105.0, 'gpu_ram_mb': 38.0})


if __name__ == '__main__':
    unittest.main()
