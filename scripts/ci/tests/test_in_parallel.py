import subprocess
import sys
import time
import unittest
from pathlib import Path

PROGRAM = Path(__file__).resolve().parents[1] / "in_parallel.py"


def run(commands, *options):
    return subprocess.run([sys.executable, str(PROGRAM), *options], input=commands, capture_output=True, text=True,
                          timeout=60)


class InParallelTest(unittest.TestCase):
    def test_commands_run_at_once_up_to_the_count_of_jobs(self):
        started = time.monotonic()
        done = run("sleep 1\n" * 4, "--jobs", "4")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertLess(time.monotonic() - started, 3.0, "four sleeps of a second in turn take four")
        started = time.monotonic()
        self.assertEqual(run("sleep 0.5\n" * 4, "--jobs", "1").returncode, 0)
        self.assertGreater(time.monotonic() - started, 2.0, "one job at a time runs them in turn")

    def test_a_failure_shows_its_output_fails_the_run_and_stops_no_other_command(self):
        done = run("echo quiet\n\necho loud; exit 3\nsleep 0.5; echo late > /dev/null\n")
        self.assertEqual(done.returncode, 1)
        self.assertIn("loud", done.stdout)
        self.assertNotIn("\nquiet\n", done.stdout, "a command that passed keeps its output to itself")
        self.assertEqual(done.stdout.count("ok  "), 2, done.stdout)
        self.assertIn("1 of 3 failed:\n  echo loud; exit 3", done.stderr)

    def test_no_command_is_an_error(self):
        self.assertEqual(run("\n").returncode, 2)


if __name__ == "__main__":
    unittest.main()
