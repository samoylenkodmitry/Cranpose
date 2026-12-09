#!/usr/bin/env python3
"""Checks that sdk_locked.py lets one command at a time use ESP-IDF's tools
and that a process the command leaves behind, as a build's sccache server
stays, holds no lock: the next command runs at once."""

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

LOCKED = Path(__file__).resolve().with_name('sdk_locked.py')


def locked(home, *command):
    return subprocess.Popen([sys.executable, str(LOCKED), *command],
                            env={**os.environ, 'HOME': str(home)})


class SdkLockedTest(unittest.TestCase):
    def test_two_commands_run_one_after_the_other(self):
        with tempfile.TemporaryDirectory() as folder:
            home, log = Path(folder), Path(folder) / 'log'
            step = f'echo start >> {log}; sleep 0.3; echo end >> {log}'
            first, second = locked(home, 'sh', '-c', step), locked(home, 'sh', '-c', step)
            self.assertEqual((first.wait(), second.wait()), (0, 0))
            self.assertEqual(log.read_text().split(), ['start', 'end', 'start', 'end'])

    def test_a_process_left_behind_holds_no_lock(self):
        with tempfile.TemporaryDirectory() as folder:
            home = Path(folder)
            left = home / 'left.pid'
            leaving = locked(home, 'sh', '-c', f'sleep 30 > /dev/null 2>&1 & echo $! > {left}')
            self.assertEqual(leaving.wait(), 0)
            try:
                started = time.monotonic()
                self.assertEqual(locked(home, 'true').wait(timeout=10), 0)
                self.assertLess(time.monotonic() - started, 5)
            finally:
                os.kill(int(left.read_text()), 15)

    def test_a_command_under_the_lock_takes_it_again_at_once(self):
        # A recipe that runs a build function under the lock asks for it twice.
        with tempfile.TemporaryDirectory() as folder:
            inner = f'{sys.executable} {LOCKED} true'
            self.assertEqual(locked(Path(folder), 'sh', '-c', inner).wait(timeout=10), 0)

    def test_the_commands_status_is_the_wrappers(self):
        with tempfile.TemporaryDirectory() as folder:
            self.assertEqual(locked(Path(folder), 'sh', '-c', 'exit 3').wait(), 3)


if __name__ == '__main__':
    unittest.main()
