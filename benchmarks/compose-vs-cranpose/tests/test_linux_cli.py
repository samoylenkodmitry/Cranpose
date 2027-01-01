"""linux.py through its command line, with stand-ins for what it starts and
asks: `mangohud` runs the program it is given, and the program, a script in
the place `build_apps.sh` puts an app, prints PERF lines, answers MangoHud's
control socket and writes MangoHud's log; `xrandr`, `xdotool` and `xwininfo`
describe a 60 Hz display with the app's window on it, `xwd` dumps that
window's picture, and `xset` and `xrdb` leave the host's X servers alone. The display's number is one no X server
of the host holds. The harness's files
are copied beside that program, in the repository's layout with its
`scripts` beside them, so the run finds it as a built app."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

BENCHMARK = Path(__file__).resolve().parents[1]

# A Rust app's program: with `FIXTURE_SILENT` it runs and draws nothing. With
# `FIXTURE_UPDATES` it logs its first frame, moves on to that many frames,
# panics too with `FIXTURE_PANIC`, and runs on drawing nothing more.
# Otherwise it moves on to `FIXTURE_BURST` frames at once before MangoHud's
# control socket is there, waits until the harness stamped them all, which a
# busy host delays, then moves on to a frame and a present
# `FIXTURE_RATE` times a second, each present a row of MangoHud's log from
# the moment the harness starts the log through the socket, one period of
# that rate after the one before.
PROGRAM = '''#!{python}
import fcntl, io, os, socket, struct, termios, threading, time
config = dict(item.split('=', 1) for item in os.environ['MANGOHUD_CONFIG'].split(',') if '=' in item)
rate, burst = float(os.environ['FIXTURE_RATE']), int(os.environ['FIXTURE_BURST'])
if os.environ.get('FIXTURE_SILENT'):
    time.sleep(3600)
now_us = round(time.monotonic() * 1e6)
with open(os.environ['FIXTURE_PRESENT_LOG'], 'a') as present_log:
    present_log.write(f'window 1 0 {{os.getpid()}}\\npresent 1 {{now_us}}\\ncontent present 1 {{now_us}}\\n')
if os.environ['PERF_FREEZE'] != '0':
    print(f"PERF frozen frame={{os.environ['PERF_FREEZE']}}", flush=True)
    time.sleep(3600)
if 'FIXTURE_UPDATES' in os.environ:
    print('PERF first_frame', flush=True)
    for frame in range(1, int(os.environ['FIXTURE_UPDATES']) + 1):
        print(f'PERF update {{frame}}', flush=True)
    if os.environ.get('FIXTURE_PANIC'):
        print("thread 'main' panicked at src/main.rs:3:5:", flush=True)
        print('a frame of 201326592 bytes', flush=True)
    time.sleep(3600)
frame = 0
print('PERF first_frame', flush=True)
for _ in range(burst):
    frame += 1
    print(f'PERF update {{frame}}', flush=True)
if burst:
    # The harness reads a buffer once it is through with the lines of the one
    # before: a line longer than a buffer is all it holds as the pipe runs dry.
    print('.' * 2 * io.DEFAULT_BUFFER_SIZE, flush=True)
    while struct.unpack('i', fcntl.ioctl(1, termios.FIONREAD, bytes(4)))[0]:
        time.sleep(0.01)
listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
listener.bind(f'\\0mangohud-{{os.getpid()}}')
listener.listen(1)
logging = threading.Event()

def control():
    connection, _ = listener.accept()
    while data := connection.recv(64):
        if b':logging=1;' in data:
            logging.set()

threading.Thread(target=control, daemon=True).start()
logging.wait()
log = None
row = 0
while True:
    frame += 1
    print(f'PERF update {{frame}}', flush=True)
    if log is None:
        # MangoHud makes its log as it writes the first row.
        log = open(os.path.join(config['output_folder'], 'perf-compare-fixture_2026-12-08_01-00-00.csv'), 'w',
                   buffering=1)
        log.write('os,cpu,gpu\\nLinux,Fixture CPU,Fixture GPU\\nfps,frametime,elapsed\\n')
        began = time.monotonic()
    log.write(f'{{rate}},{{1000 / rate}},{{round(row * 1e9 / rate)}}\\n')
    row += 1
    time.sleep(max(0.0, began + row / rate - time.monotonic()))
'''

PRESENTWATCH = '''#!{python}
import os, signal, sys, time
signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
path = os.environ['FIXTURE_PRESENT_LOG']
offset = os.path.getsize(path) if os.path.exists(path) else 0
print('ready', flush=True)
while True:
    if os.path.exists(path):
        with open(path) as handle:
            handle.seek(offset)
            chunk = handle.read()
            offset = handle.tell()
        if chunk:
            sys.stdout.write(chunk)
            sys.stdout.flush()
    time.sleep(0.01)
'''

# A gray window, all of it red from the dump `FIXTURE_RED_FROM` on.
XWD = '''#!{python}
import os, struct, sys
with open(os.environ['FIXTURE_PRESENT_LOG'] + '.dumps', 'a+') as dumps:
    dumps.write('dump\\n')
    dumps.seek(0)
    taken = len(dumps.readlines())
side = 480
words = [0] * 25
words[0], words[4], words[5], words[11], words[12] = 100, side, side, 32, side * 4
red = taken >= int(os.environ.get('FIXTURE_RED_FROM', '99'))
pixel = bytes([40, 40, 220, 0]) if red else bytes([200, 200, 200, 0])
sys.stdout.buffer.write(struct.pack('>25I', *words) + pixel * side * side)
'''

CC_TOOL = '''#!/bin/sh
out=""
src=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o) out="$2"; shift 2 ;;
        *.c) src="$1"; shift ;;
        *) shift ;;
    esac
done
test -n "$out" && test -f "$src" || exit 1
cp "$(dirname "$0")/presentwatch-stub" "$out"
chmod 755 "$out"
'''

TOOLS = {
    'cc': CC_TOOL,
    'pkg-config': '#!/bin/sh\nexit 0\n',
    'mangohud': '#!/bin/sh\nif [ "$1" = --version ]; then echo v0.8.4; exit 0; fi\nexec "$@"\n',
    'xrandr': ('#!/bin/sh\ncat <<EOF\nScreen 0: minimum 8 x 8, current 1920 x 1080, maximum 32767 x 32767\n'
               'DP-1 connected primary 1920x1080+0+0 597mm x 336mm\n   1920x1080     60.00*+\nEOF\n'),
    'xdotool': '#!/bin/sh\nif [ "$1" = search ]; then echo 0x1; else echo Fixture; fi\n',
    'xwininfo': ('#!/bin/sh\ncat <<EOF\nAbsolute upper-left X:  0\nAbsolute upper-left Y:  0\n'
                 'Width: 1280\nHeight: 820\nMap State: IsViewable\nEOF\n'),
    'xset': '#!/bin/sh\n',
    'xrdb': '#!/bin/sh\n',
}
DISPLAY = ':4271'


@unittest.skipUnless(sys.platform == 'linux', 'linux.py reads /proc and inotify')
class LinuxCommandLineTest(unittest.TestCase):
    def run_linux(self, rate, burst, run_s, silent=False, fixture=None, legs=2, pictures_of=()):
        """Runs `linux.py --apps rune` on the patchwork for `run_s` seconds a
        leg with vsync requested, the app drawing nothing when `silent` and
        with the program's `fixture` variables; returns the run's report and
        its `legs` Rune legs. The run takes pictures only of the apps
        `pictures_of`, which it runs instead."""
        scratch = Path(self.enterContext(tempfile.TemporaryDirectory()))
        here, tools = scratch / 'repo/benchmarks/compose-vs-cranpose', scratch / 'tools'
        here.mkdir(parents=True)
        tools.mkdir()
        (scratch / 'repo/scripts').symlink_to(BENCHMARK.parents[1] / 'scripts')
        for module in BENCHMARK.glob('*.py'):
            shutil.copy(module, here / module.name)
        for data in ('fonts', 'chat-assets', 'presentwatch'):
            (here / data).symlink_to(BENCHMARK / data)
        for path in ('rune-app/target/release/perf-compare-rune',
                     'compose-desktop-app/build/compose/binaries/main/app/PerfCompose/bin/PerfCompose'):
            program = here / path
            program.parent.mkdir(parents=True)
            program.write_text(PROGRAM.format(python=sys.executable))
            program.chmod(0o755)
        (tools / 'xwd').write_text(XWD.format(python=sys.executable))
        (tools / 'xwd').chmod(0o755)
        (tools / 'presentwatch-stub').write_text(PRESENTWATCH.format(python=sys.executable))
        (tools / 'presentwatch-stub').chmod(0o755)
        for name, text in TOOLS.items():
            (tools / name).write_text(text)
            (tools / name).chmod(0o755)
        environment = {**os.environ, 'PATH': f"{tools}:{os.environ['PATH']}", 'HOME': str(scratch),
                       'FIXTURE_PRESENT_LOG': str(scratch / 'present.log'),
                       'FIXTURE_RATE': str(rate), 'FIXTURE_BURST': str(burst),
                       **({'FIXTURE_SILENT': '1'} if silent else {}), **(fixture or {})}
        output = scratch / 'output'
        # These cases count first and second launches. Host CPU or I/O load
        # must not add retries to the fixture.
        run = subprocess.run(
            [sys.executable, str(here / 'linux.py'), '--output', str(output), '--apps', ','.join(pictures_of) or 'rune',
             '--pictures' if pictures_of else '--no-pictures',
             '--scenario', 'patchwork:11', '--run', str(run_s), '--presents', 'vsync', '--display', DISPLAY,
             '--xauthority', str(scratch / 'Xauthority'), '--no-host-lock', '--max-others', '1000',
             '--max-idle-others', '1000', '--max-io-percent', '100'],
            env=environment, capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, 0, run.stdout[-3000:] + run.stderr[-3000:])
        report = json.loads((output / 'report.json').read_text())
        found = [leg for scenario in report['scenarios'] for leg in scenario['legs'] if leg['subject'] == 'rune']
        self.assertEqual(len(found), legs, run.stdout[-3000:])
        return report, found

    def test_a_slow_app_runs_the_whole_span_as_every_app_does(self):
        # Four frames a second stay under any early stop's line for its
        # whole run; the run still measures it for every second of the span.
        report, legs = self.run_linux(rate=4, burst=0, run_s=7)
        for leg in legs:
            self.assertEqual(leg['run_s'], 7.0, leg['start'])
            self.assertGreater(leg['frame_ms'][-1], 6000.0, leg['start'])
            self.assertEqual(len(leg['fps_by_second']), 7, leg['start'])
            self.assertNotIn('stopped', leg)
        self.assertNotIn('stop_below_fps', report['protocol'])

    def test_a_subject_whose_window_is_not_composes_is_past_the_limit_and_one_that_is_is_not(self):
        for red_from, changed in (('99', 0.0), ('2', 100.0)):
            with self.subTest(red_from=red_from):
                report, _ = self.run_linux(rate=30, burst=0, run_s=2, fixture={'FIXTURE_RED_FROM': red_from},
                                           pictures_of=('compose', 'rune'))
                (found,) = [scenario['pictures'] for scenario in report['scenarios']]
                self.assertEqual((found['reference'], found['frame'], found['missing']), ('Compose', 10, {}))
                self.assertEqual(found['changed_pct'], {'rune': changed})

    def test_a_subject_with_no_measured_launch_has_no_picture(self):
        report, _ = self.run_linux(rate=30, burst=0, run_s=2, legs=0, pictures_of=('compose', 'rune'),
                                   fixture={'FIXTURE_UPDATES': '30', 'FIXTURE_PANIC': '1'})
        (found,) = [scenario['pictures'] for scenario in report['scenarios']]
        self.assertEqual(found['changed_pct'], {})
        self.assertEqual(found['missing'], {name: 'no launch of it was measured' for name in ('compose', 'rune')})

    def test_an_app_still_starting_at_the_end_of_its_span_is_a_slow_start(self):
        _, legs = self.run_linux(rate=4, burst=0, run_s=3, silent=True)
        for leg in legs:
            self.assertEqual((leg['slow_start'], leg['first_frame_s'], leg['fps'], leg['fps_by_second']),
                             (True, None, 0.0, [0, 0, 0]), leg['start'])

    def test_an_app_with_one_frame_from_its_first_is_a_slow_start_that_keeps_its_seconds(self):
        _, legs = self.run_linux(rate=4, burst=0, run_s=3, fixture={'FIXTURE_UPDATES': '1'})
        for leg in legs:
            self.assertEqual((leg['slow_start'], leg['first_frame_s'], leg['frames'], leg['fps_by_second']),
                             (True, None, 1, [1, 0, 0]), leg['start'])

    def test_an_app_with_a_first_frame_and_no_update_keeps_every_second_at_zero(self):
        _, legs = self.run_linux(rate=4, burst=0, run_s=3, fixture={'FIXTURE_UPDATES': '0'})
        for leg in legs:
            self.assertEqual((leg['slow_start'], leg['first_frame_s'], leg['fps'], leg['fps_by_second']),
                             (True, None, 0.0, [0, 0, 0]), leg['start'])

    def test_an_app_that_panicked_after_its_first_frame_fails_its_legs(self):
        report, _ = self.run_linux(rate=4, burst=0, run_s=2,
                                   fixture={'FIXTURE_UPDATES': '30', 'FIXTURE_PANIC': '1'}, legs=0)
        errors = [failure['error'] for scenario in report['scenarios'] for failure in scenario['failures']
                  if failure['subject'] == 'rune']
        self.assertTrue(errors)
        for error in errors:
            self.assertIn('panic: a frame of 201326592 bytes', error)

    def test_frames_before_mangohuds_log_mark_a_leg_whose_presents_hold_to_the_refresh(self):
        # A present every refresh of the 60 Hz display: the display held the
        # program, which draws on the CPU, to its refresh, so it showed at
        # most one frame a refresh of the 600 before MangoHud's first row.
        _, legs = self.run_linux(rate=60, burst=600, run_s=3)
        for leg in legs:
            self.assertEqual(leg['present_mode'], 'CPU', leg['start'])
            # The update just before the log's first row may count on either side of it,
            # as may the next few where a busy host stamps the log's creation late.
            self.assertIn(leg['updates_before_mangohud'], range(599, 611), leg['start'])
            self.assertTrue(leg['updates_exceed_presents'], leg['start'])

    def test_frames_before_mangohuds_log_mark_no_leg_whose_presents_show_no_pacing(self):
        # A present every other refresh says nothing of how the display paced
        # the program: frames before MangoHud's first row are no evidence of
        # frames the display dropped.
        _, legs = self.run_linux(rate=30, burst=600, run_s=3)
        for leg in legs:
            self.assertEqual(leg['present_mode'], 'CPU', leg['start'])
            self.assertIn(leg['updates_before_mangohud'], range(599, 611), leg['start'])
            self.assertFalse(leg['updates_exceed_presents'], leg['start'])


if __name__ == '__main__':
    unittest.main()
