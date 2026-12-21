"""`measure.measure_run` with the real `perf_window.sh`, run by `sh` on this
host as the phone runs it, for an app that presents 4 frames a second: the
leg lasts its whole span, slow or not. Stand-ins answer for the phone:
`am` starts nothing and notes the start, `pidof` and `ps` name a sleeping
process of this host as the app's, and `dumpsys` lists the app's layer and
its presents since the start. The script's folder on the phone is a scratch
folder of this host. Linux alone keeps `/proc/uptime` and `/proc/PID/stat`,
which the script reads."""

import importlib.util
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
SPEC = importlib.util.spec_from_file_location('measure', BENCHMARK / 'measure.py')
measure = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(measure)

APP = 'cranpose'
PACKAGE = measure.APPS[APP]['package']
LAYER = f'{measure.APPS[APP]["activity"]}#0'
FPS = 4
RUN_S = 7.0

AM = '''#!PYTHON
import os, time
with open(os.path.join(os.environ['FIXTURE_STATE'], 'started'), 'w') as started:
    started.write(repr(time.monotonic()))
print('Status: ok')
print('LaunchState: COLD')
print('TotalTime: 300')
print('WaitTime: 305')
print('Complete')
'''

# The app's first frame 0.3 s after the start, then one every 1/FPS s, on
# SurfaceFlinger's clock; a poll lists the last 128 of them.
DUMPSYS = '''#!PYTHON
import os, sys, time
command = sys.argv[1:]
if command[:2] == ['SurfaceFlinger', '--list']:
    print(os.environ['FIXTURE_LAYER'])
elif command[:2] == ['SurfaceFlinger', '--latency']:
    print(16666666)
    started_file = os.path.join(os.environ['FIXTURE_STATE'], 'started')
    if os.path.exists(started_file):
        first = float(open(started_file).read()) + 0.3
        rate, now = float(os.environ['FIXTURE_FPS']), time.monotonic()
        shown = [first + n / rate for n in range(max(0, int((now - first) * rate) + 1))]
        for at in [at for at in shown if at <= now][-128:]:
            actual = int(at * 1e9)
            print(actual - 1000000, actual, actual - 2000000)
'''

PIDOF = '#!/bin/sh\necho "$FIXTURE_PID"\n'
PS = '#!/bin/sh\necho "PID NAME"\necho "$FIXTURE_PID $FIXTURE_PACKAGE"\n'


class Phone(measure.Device):
    """The phone: `perf_window.sh`, as `measure` pushes it, runs on this
    host with the stand-ins in `tools`, its phone folder in `folder`; the app
    is the process `pid`, focused."""

    def __init__(self, folder, tools, pid, package=PACKAGE, layer=LAYER):
        super().__init__('serial')
        self.folder, self.tools, self.pid = folder, tools, pid
        self.package, self.layer = package, layer

    def shell(self, *args, timeout=120, check=True):
        if args[:2] == ('sh', measure.REMOTE_WINDOW):
            script = self.folder / 'perf_window.sh'
            script.write_text((BENCHMARK / 'perf_window.sh').read_text().replace('/data/local/tmp', str(self.folder)))
            env = dict(os.environ, PATH=f'{self.tools}{os.pathsep}{os.environ["PATH"]}', FIXTURE_PID=str(self.pid),
                       FIXTURE_PACKAGE=self.package, FIXTURE_LAYER=self.layer, FIXTURE_FPS=str(FPS),
                       FIXTURE_STATE=str(self.folder))
            return subprocess.run(['sh', str(script), *args[2:]], capture_output=True, text=True, env=env,
                                  timeout=timeout).stdout
        if args == ('cat', '/proc/uptime'):
            return Path('/proc/uptime').read_text()
        if args[:1] == ('pidof',):
            return str(self.pid)
        if args == ('dumpsys', 'window'):
            return f'mCurrentFocus=Window{{1a2b u0 {self.package}/dev.cranpose.android.CranposeActivity}}'
        return ''

    def adb(self, *args, **kwargs):
        return ''


def measured(run_s, interval):
    """One leg of `run_s` seconds on the stand-in phone, which reads its
    counters each `interval` seconds; the run and the script's output."""
    with tempfile.TemporaryDirectory() as folder:
        scratch = Path(folder)
        tools = scratch / 'tools'
        tools.mkdir()
        for name, text in (('am', AM), ('dumpsys', DUMPSYS), ('pidof', PIDOF), ('ps', PS)):
            (tools / name).write_text(text.replace('PYTHON', sys.executable))
            (tools / name).chmod(0o755)
        app = subprocess.Popen(['sleep', '60'])
        try:
            args = SimpleNamespace(run=run_s, interval=interval, load='default', extra='', started=time.monotonic(),
                                   clock_ticks=100, screenshots=False)
            with patch.object(measure.time, 'sleep'):
                run = measure.measure_run(Phone(scratch, tools, app.pid), APP, 'gauntlet', args, scratch)
        finally:
            app.kill()
            app.wait()
        output = next(scratch.glob(f'{APP}-gauntlet-*.txt')).read_text()
    return run, output


@unittest.skipUnless(Path('/proc/uptime').exists(), 'perf_window.sh reads /proc')
class WholeSpanTest(unittest.TestCase):
    def test_an_app_that_presents_4_frames_a_second_is_measured_for_its_whole_span(self):
        run, _ = measured(RUN_S, 0.25)
        self.assertEqual(run['run_s'], RUN_S)
        # Every present of the span counts: the first 0.3 s after the start,
        # then one each 1/4 s up to its end.
        self.assertGreaterEqual(run['frames'], int((RUN_S - 0.3) * FPS))

    def test_a_leg_whose_counters_are_read_seldom_ends_at_its_span(self):
        # Reads 2 s apart would carry the script past a 3 s run's end; the
        # last read lands on the end instead, and the leg counts the frames
        # of its 3 s alone, as every other leg of the run does.
        run_s = 3.0
        run, output = measured(run_s, 2.0)
        marks = dict(line.split()[:2] for line in output.splitlines() if line.split()[:1] in (['LAUNCH'], ['T1']))
        self.assertLess(float(marks['T1']) - float(marks['LAUNCH']), run_s + 0.5)
        self.assertEqual(len(run['fps_by_second']), int(run_s))
        self.assertLess(max(run['frame_ms']), run_s * 1000)
        self.assertEqual(run['frames'], int((run_s - 0.3) * FPS) + 1)


    def test_a_browser_page_measures_first_frame_from_content_while_keeping_blank_presents(self):
        from browser import BrowserServer
        import threading

        with tempfile.TemporaryDirectory() as folder:
            scratch = Path(folder)
            tools = scratch / 'tools'
            tools.mkdir()
            for name, text in (('am', AM), ('dumpsys', DUMPSYS), ('pidof', PIDOF), ('ps', PS)):
                (tools / name).write_text(text.replace('PYTHON', sys.executable))
                (tools / name).chmod(0o755)
            server = BrowserServer(scratch)
            self.addCleanup(server.server.server_close)
            self.addCleanup(server.server.shutdown)
            target = measure.PageTarget(server, 'cranpose', 8)
            app = subprocess.Popen(['sleep', '60'])
            # Blank presents begin at ~0.3 s; emit PERF page first_frame at ~1.2 s after launch.
            def emit_first_frame():
                wait = threading.Event().wait
                wait(0.15)
                server.hear('PERF page visibility visible 150')
                wait(1.05)
                server.hear('PERF page first_frame 1200.0')
                server.hear('PERF first_frame')
            emitter = threading.Thread(target=emit_first_frame, daemon=True)
            try:
                args = SimpleNamespace(run=3.0, interval=0.5, load='default', extra='', started=time.monotonic(),
                                       clock_ticks=100, screenshots=False)
                phone = Phone(scratch, tools, app.pid, package=measure.CHROME,
                              layer=f'{measure.CHROME_LAYER_PREFIX}#0')
                emitter.start()
                with patch.object(measure.time, 'sleep'):
                    run = measure.measure_run(phone, target, 'gauntlet', args, scratch)
                emitter.join(timeout=5)
            finally:
                app.kill()
                app.wait()
        self.assertIsNotNone(run['first_present_s'])
        self.assertIsNotNone(run['first_frame_s'])
        self.assertLess(run['first_present_s'], 0.6, 'blank presents still recorded in first_present_s')
        self.assertGreaterEqual(run['first_frame_s'], 1.15, 'first_frame_s waits for PERF first_frame')
        self.assertGreater(run['first_frame_s'] - run['first_present_s'], 0.6)
        self.assertGreater(run['fps_by_second'][0], 0, 'fps_by_second keeps all presents from launch')


if __name__ == '__main__':
    unittest.main()
