"""desktop.py --replay through its command line on the readings of a real
run, kept in `recorded-desktop-run`: egui and fyne, two rounds of both
starts on the gauntlet at tier 16, 4-second legs, measured on macm3 (Apple
M3 Pro) on 2026-12-08. Every tool that reads the machine is a stand-in on
the path that notes its call and fails."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

BENCHMARK = Path(__file__).resolve().parents[1]
RUN = Path(__file__).resolve().parent / 'recorded-desktop-run'
# The processes, the memory, the clocks, the user's folders, FrameCount and
# the apps.
MACHINE = ('ps', 'footprint', 'macmon', 'getconf', 'open', 'pgrep', 'sysctl', 'xcrun', 'codesign')
IDLE_SERVER_LEG = 'egui-1-first-1-readings.json'


class DesktopReplayTest(unittest.TestCase):
    def replay(self, run):
        """The screens `desktop.py --replay` reports of `run`, after it ended
        well and started no tool that reads the machine."""
        with tempfile.TemporaryDirectory() as folder:
            scratch = Path(folder)
            tools, called = scratch / 'tools', scratch / 'called'
            tools.mkdir()
            for tool in MACHINE:
                (tools / tool).write_text(f'#!/bin/sh\necho {tool} >> "{called}"\nexit 1\n')
                (tools / tool).chmod(0o755)
            env = dict(os.environ, PATH=f'{tools}{os.pathsep}{os.environ["PATH"]}')
            done = subprocess.run([sys.executable, str(BENCHMARK / 'desktop.py'), '--replay', str(run),
                                   '--output', str(scratch / 'replay')], env=env, capture_output=True, text=True)
            self.assertEqual(done.returncode, 0, done.stderr)
            self.assertFalse(called.exists(), called.read_text() if called.exists() else '')
            return json.loads((scratch / 'replay' / 'report.json').read_text())['scenarios']

    def test_a_replay_of_a_real_runs_readings_reports_what_the_run_reported_and_reads_no_machine(self):
        reported = json.loads((RUN / 'report.json').read_text())['scenarios']
        replayed = self.replay(RUN)
        self.assertEqual([screen['scenario'] for screen in replayed], [screen['scenario'] for screen in reported])
        for run, again in zip(reported, replayed):
            self.assertEqual(len(run['legs']), 8)
            for key in ('legs', 'failures', 'starts'):
                self.assertEqual(again[key], run[key], f'{run["scenario"]} {key}')

    def test_a_window_server_that_spent_nothing_in_a_leg_adds_nothing_to_it(self):
        # The readings keep only the processes that spent CPU in the leg: a
        # window server that spent none has its pid and no counters.
        with tempfile.TemporaryDirectory() as folder:
            run = Path(folder) / 'run'
            shutil.copytree(RUN, run)
            leg = run / 'gauntlet' / IDLE_SERVER_LEG
            readings = json.loads(leg.read_text())
            for pid in readings['window_server']:
                readings['cpu_before'].pop(str(pid), None)
                readings['cpu_after'].pop(str(pid), None)
            leg.write_text(json.dumps(readings))
            replayed = self.replay(run)[0]['legs']
        reported = json.loads((RUN / 'report.json').read_text())['scenarios'][0]['legs']
        self.assertEqual(replayed[1:], reported[1:])
        self.assertEqual(replayed[0]['server_cores'], 0.0)
        # The app's own cores are what is left of the leg's.
        self.assertAlmostEqual(replayed[0]['cpu_cores'], reported[0]['cpu_cores'] - reported[0]['server_cores'],
                               delta=0.011)
        self.assertEqual(replayed[0]['other_cores'], reported[0]['other_cores'])


if __name__ == '__main__':
    unittest.main()
