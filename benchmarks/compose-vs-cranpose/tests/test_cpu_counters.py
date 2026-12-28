#!/usr/bin/env python3
"""What the CPU counts of an app and of all it starts, where the kernel lets
a user count."""

import subprocess
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import cpu_counters  # noqa: E402

WORK = 'sum(range(3_000_000))'


def python(script):
    return lambda: subprocess.Popen([sys.executable, '-c', script])


class CpuCountersTest(unittest.TestCase):
    def instructions_of(self, script, beside=None):
        """What `script` executed, with `beside` run by this process after its
        start."""
        child, counters = cpu_counters.launch(python(script))
        self.addCleanup(counters.close)
        if beside is not None:
            beside().wait()
        self.assertEqual(child.wait(), 0)
        counted = counters.read()
        if counted is None:
            self.skipTest('this host counts nothing for a user')
        cycles, instructions = counted
        self.assertGreater(cycles, 0)
        return instructions

    def test_counts_repeat_and_follow_the_work(self):
        once, again = self.instructions_of(WORK), self.instructions_of(WORK)
        self.assertLess(abs(once - again), once * 0.05)
        self.assertGreater(self.instructions_of(f'{WORK}; {WORK}; {WORK}'), once * 1.8)

    def test_a_process_that_the_app_starts_counts(self):
        inner = self.instructions_of(WORK)
        outer = self.instructions_of(f'import subprocess, sys; subprocess.run([sys.executable, "-c", {WORK!r}])')
        self.assertGreater(outer, inner)

    def test_what_the_harness_starts_later_does_not_count(self):
        alone = self.instructions_of('import time; time.sleep(0.5)')
        beside = self.instructions_of('import time; time.sleep(0.5)', beside=python(WORK))
        self.assertLess(beside, alone * 1.2)

    def test_a_failed_start_raises_its_own_error(self):
        with self.assertRaises(FileNotFoundError):
            cpu_counters.launch(lambda: subprocess.Popen(['/no/such/program']))


if __name__ == '__main__':
    unittest.main()
