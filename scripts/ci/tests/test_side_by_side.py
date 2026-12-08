"""scripts/ci/side_by_side.sh through its command line."""
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / 'side_by_side.sh'


def side_by_side(*args, cwd):
    return subprocess.run(['bash', str(SCRIPT), *args], cwd=cwd, capture_output=True, text=True, timeout=30)


class SideBySideTest(unittest.TestCase):
    def test_the_commands_run_at_once(self):
        with tempfile.TemporaryDirectory() as folder:
            # Each command waits for the other's file: only commands that run
            # at once both end.
            ran = side_by_side('--', 'bash', '-c', 'touch a; until [ -e b ]; do sleep 0.05; done; echo first done',
                               '--', 'bash', '-c', 'touch b; until [ -e a ]; do sleep 0.05; done; echo last done',
                               cwd=folder)
            self.assertEqual(ran.returncode, 0, ran.stderr)
            self.assertIn('last done', ran.stdout)
            self.assertIn('first done', ran.stdout, "a command's output follows the last one's")

    def test_a_failed_command_fails_the_run_and_names_itself_after_the_others_end(self):
        with tempfile.TemporaryDirectory() as folder:
            ran = side_by_side('bash', '-c', 'echo lint broke; exit 3',
                               '--', 'bash', '-c', 'sleep 0.3; touch built',
                               cwd=folder)
            self.assertEqual(ran.returncode, 1)
            self.assertTrue((Path(folder) / 'built').exists(), 'the other command still runs to its end')
            self.assertIn('lint broke', ran.stdout)
            self.assertIn("exited 3", ran.stderr)
            self.assertNotIn('touch built', ran.stderr, 'only the failed command is named')

    def test_the_last_command_failing_fails_the_run(self):
        with tempfile.TemporaryDirectory() as folder:
            ran = side_by_side('true', '--', 'bash', '-c', 'exit 2', cwd=folder)
            self.assertEqual(ran.returncode, 1)
            self.assertIn('exited 2', ran.stderr)

    def test_an_argument_keeps_its_spaces(self):
        with tempfile.TemporaryDirectory() as folder:
            ran = side_by_side('touch', 'a file', '--', 'true', cwd=folder)
            self.assertEqual(ran.returncode, 0, ran.stderr)
            self.assertTrue((Path(folder) / 'a file').exists())


if __name__ == '__main__':
    unittest.main()
