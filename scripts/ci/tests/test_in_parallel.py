import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PROGRAM = Path(__file__).resolve().parents[1] / "in_parallel.py"


def run(commands, *options):
    return subprocess.run([sys.executable, str(PROGRAM), *options], input=commands, capture_output=True, text=True,
                          timeout=60)


class InParallelTest(unittest.TestCase):
    def test_commands_run_at_once_up_to_the_count_of_jobs(self):
        # Each command waits for the other's file, so the pair passes only side
        # by side; alone, the first gives up.
        with tempfile.TemporaryDirectory() as folder:
            def pair(tries):
                return "".join(
                    f"touch {folder}/{mine}; for i in $(seq {tries}); do [ -e {folder}/{other} ] && exit 0; "
                    f"sleep 0.1; done; exit 1\n" for mine, other in (("a", "b"), ("b", "a")))

            self.assertEqual(run(pair(300), "--jobs", "2").returncode, 0)
            for name in ("a", "b"):
                (Path(folder) / name).unlink()
            alone = run(pair(5), "--jobs", "1")
            self.assertEqual(alone.stdout.count("FAIL"), 1, alone.stdout)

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
