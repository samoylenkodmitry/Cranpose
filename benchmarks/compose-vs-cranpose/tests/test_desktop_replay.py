"""desktop.py --replay through its command line on the readings of a real
run, kept in `recorded-desktop-run`: egui and fyne, two rounds of both
starts on the gauntlet at tier 16, 4-second legs, measured on macm3 (Apple
M3 Pro) on 2026-12-08. Every tool that reads the machine is a stand-in on
the path that notes its call and fails."""

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

BENCHMARK = Path(__file__).resolve().parents[1]
RUN = Path(__file__).resolve().parent / 'recorded-desktop-run'
# The processes, the memory, the clocks, FrameCount and the apps.
MACHINE = ('ps', 'footprint', 'macmon', 'open', 'pgrep', 'sysctl', 'xcrun', 'codesign')


class DesktopReplayTest(unittest.TestCase):
    def test_a_replay_of_a_real_runs_readings_reports_what_the_run_reported_and_reads_no_machine(self):
        with tempfile.TemporaryDirectory() as folder:
            scratch = Path(folder)
            tools, called = scratch / 'tools', scratch / 'called'
            tools.mkdir()
            for tool in MACHINE:
                (tools / tool).write_text(f'#!/bin/sh\necho {tool} >> "{called}"\nexit 1\n')
                (tools / tool).chmod(0o755)
            env = dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}')
            done = subprocess.run([sys.executable, str(BENCHMARK / 'desktop.py'), '--replay', str(RUN),
                                   '--output', str(scratch / 'replay')], env=env, capture_output=True, text=True)
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertFalse(called.exists(), called.read_text() if called.exists() else '')
            reported = json.loads((RUN / 'report.json').read_text())['scenarios']
            replayed = json.loads((scratch / 'replay' / 'report.json').read_text())['scenarios']
            self.assertEqual([screen['scenario'] for screen in replayed], [screen['scenario'] for screen in reported])
            for run, again in zip(reported, replayed):
                self.assertEqual(len(run['legs']), 8)
                for key in ('legs', 'failures', 'starts'):
                    self.assertEqual(again[key], run[key], f'{run["scenario"]} {key}')


if __name__ == '__main__':
    unittest.main()
