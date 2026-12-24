"""Drives adreno_start.py against an `adb` that answers from a script."""

import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parent / 'adreno_start.py'
SERIAL = 'R52TEST'
LAYER = 'dev.perfcompare.cranpose/dev.cranpose.android.CranposeActivity#12'

ADB = '''#!{python}
import os, sys
words = ' '.join(sys.argv[1:])
asked = os.path.join(os.path.dirname(__file__), 'asked')
pid = os.environ['PIDS_LATER' if os.path.exists(asked) else 'PID']
if 'pidof' in words:
    open(asked, 'w').close()
answers = [
    ('devices', 'List of devices attached\\n' + os.environ['DEVICES']),
    ('am start', '1000.0 1\\nStatus: ok\\nLaunchState: COLD\\nTotalTime: 300\\nWaitTime: 310'),
    ('pm clear', 'Success'),
    ('pidof', pid),
    ('--list', os.environ['LAYERS']),
    ('--latency', '16666666\\n' + os.environ['FRAMES']),
    ('logcat -d', os.environ['LOG']),
]
print(next((answer for part, answer in answers if part in words), ''))
'''

HEALTHY = {
    'DEVICES': f'{SERIAL}\tdevice',
    'PID': '4321',
    'PIDS_LATER': '4321',
    'LAYERS': LAYER,
    'FRAMES': '1 2 3\n4 5 6\n0 9223372036854775807 0',
    'LOG': '12-24 08:00:00.0  4321  4350 I PerfCompare: [gpu-device] created shared Android device (Vulkan)',
}


class AdrenoStartTest(unittest.TestCase):
    def start(self, **state):
        with tempfile.TemporaryDirectory() as folder:
            adb = Path(folder) / 'adb'
            adb.write_text(ADB.replace('{python}', sys.executable))
            adb.chmod(adb.stat().st_mode | stat.S_IEXEC)
            summary = Path(folder) / 'summary'
            env = os.environ | HEALTHY | state | {
                'PATH': f'{folder}:{os.environ["PATH"]}', 'TMPDIR': folder, 'GITHUB_STEP_SUMMARY': str(summary)}
            run = subprocess.run([sys.executable, SCRIPT, '--serial', SERIAL, '--apk', 'cranpose.apk', '--span', '0'],
                                 env=env, capture_output=True, text=True)
            self.assertTrue(summary.exists(), run.stderr)
            return run.returncode, summary.read_text(), run.stdout

    def test_a_start_that_shows_frames_is_good(self):
        code, summary, _ = self.start()
        self.assertEqual(code, 0, summary)
        self.assertIn('good, frames shown 2, devices lost 0', summary)

    def test_a_lost_device_fails_though_the_app_draws_again(self):
        line = '  4350 W PerfCompare: [gpu-device] opened a new device after the last one was lost'
        code, summary, _ = self.start(LOG=f'12-24 08:00:01.0  4321{line}\n12-24 08:00:01.0  9999{line}')
        self.assertEqual(code, 1)
        self.assertIn('devices lost 1', summary)

    def test_an_app_that_is_gone_fails(self):
        self.assertEqual(self.start(PIDS_LATER='')[0], 1)

    def test_a_start_without_a_frame_fails(self):
        self.assertEqual(self.start(FRAMES='')[0], 1)
        self.assertEqual(self.start(LAYERS='')[0], 1)

    def test_a_tablet_that_is_away_gives_a_warning(self):
        for devices in ['', f'{SERIAL}\toffline']:
            code, summary, output = self.start(DEVICES=devices)
            self.assertEqual(code, 0)
            self.assertIn('not connected', summary)
            self.assertIn('::warning', output)


if __name__ == '__main__':
    unittest.main()
