#!/usr/bin/env python3
"""Measures the Cranpose and Jetpack Compose benchmark apps on one Android device.

Both apps are driven the same way (an intent extra picks the scenario, the app
animates itself from its frame clock) and measured the same way, from outside
either framework: SurfaceFlinger per-layer present timestamps (`--latency`) for frames,
/proc for process and thread CPU time, devfreq for GPU/DDR/CPU clocks, the
thermal service for temperatures, dumpsys meminfo for memory.

Runs alternate A B A B, then B A B A, with no cooling pauses: heat builds on
both apps, and temperature is recorded as a result in its own right.

Each launch is measured from its start command for `--run` seconds, with
nothing left out: the launch, the first frame and the first seconds count as
the rest of the run does, and the frames of every second are kept.
"""

import argparse
import bisect
import contextlib
import json
import math
import os
import re
import shlex
import statistics
import subprocess
import sys
import time
import urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
# Its sibling modules and the shared scripts, also for a test that loads this
# file by its path.
sys.path[:0] = [str(HERE), str(HERE.parent.parent / 'scripts')]
from android_robot_device import device_lock  # noqa: E402  (the shared per-device lock)
from kept_build import kept_build  # noqa: E402
from timelines import STARTS, per_second  # noqa: E402,F401  (STARTS: the harnesses' starts)
import versions  # noqa: E402
APPS = {
    'cranpose': {
        'package': 'dev.perfcompare.cranpose',
        'activity': 'dev.perfcompare.cranpose/dev.cranpose.android.CranposeActivity',
        'apk': HERE / 'cranpose-app/android/app/build/outputs/apk/release/app-release.apk',
    },
    'compose': {
        'package': 'dev.perfcompare.compose',
        'activity': 'dev.perfcompare.compose/.MainActivity',
        'apk': HERE / 'compose-app/app/build/outputs/apk/release/app-release.apk',
    },
    # Android Views: the gauntlet only.
    'views': {
        'package': 'dev.perfcompare.views',
        'activity': 'dev.perfcompare.views/.MainActivity',
        'apk': HERE / 'views-app/app/build/outputs/apk/release/app-release.apk',
    },
    # Flutter: the gauntlet only. Its frames reach the screen through the
    # SurfaceView above the window, `SurfaceView - package/activity#N`.
    'flutter': {
        'package': 'dev.perfcompare.flutter',
        'activity': 'dev.perfcompare.flutter/.MainActivity',
        'apk': HERE / 'flutter-app/build/app/outputs/flutter-apk/app-release.apk',
        'layer': 'SurfaceView - ',
    },
    # React Native: the gauntlet only. Its `PERF` lines come from JavaScript,
    # under React Native's own log tag.
    'rn': {
        'package': 'dev.perfcompare.rn',
        'activity': 'dev.perfcompare.rn/.MainActivity',
        'apk': HERE / 'rn-app/android/app/build/outputs/apk/release/app-release.apk',
        'log_tags': ['ReactNativeJS:I'],
    },
    # .NET MAUI: the gauntlet only, published fully AOT-compiled.
    'maui': {
        'package': 'dev.perfcompare.maui',
        'activity': 'dev.perfcompare.maui/.MainActivity',
        'apk': HERE / 'maui-app/bin/Release/net10.0-android/android-arm64/publish/dev.perfcompare.maui-Signed.apk',
    },
    # Avalonia 12 on Skia, fully AOT-compiled: the gauntlet only. Its frames
    # reach the screen through a SurfaceView, as Flutter's do.
    'avalonia': {
        'package': 'dev.perfcompare.avalonia',
        'activity': 'dev.perfcompare.avalonia/.MainActivity',
        'apk': HERE / 'avalonia-app/bin/Release/net10.0-android/android-arm64/publish/dev.perfcompare.avalonia-Signed.apk',
        'layer': 'SurfaceView - ',
    },
    # NativeScript 9: TypeScript on V8 driving native Android views, the gauntlet only.
    'nativescript': {
        'package': 'dev.perfcompare.nativescript',
        'activity': 'dev.perfcompare.nativescript/com.tns.NativeScriptActivity',
        'apk': HERE / 'nativescript-app/platforms/android/app/build/outputs/apk/release/app-release.apk',
    },
    # Lynx 4: ReactLynx on PrimJS driving Lynx's native elements, the gauntlet only.
    'lynx': {
        'package': 'dev.perfcompare.lynx',
        'activity': 'dev.perfcompare.lynx/.MainActivity',
        'apk': HERE / 'lynx-app/app/build/outputs/apk/release/app-release.apk',
    },
    # The web platform (Chromium's Android WebView) in Capacitor: the gauntlet only.
    'web': {
        'package': 'dev.perfcompare.web',
        'activity': 'dev.perfcompare.web/.MainActivity',
        'apk': HERE / 'web-app/android/app/build/outputs/apk/release/app-release.apk',
    },
    # Rust frameworks, packaged by `rust-android`: the gauntlet only. egui runs
    # in a GameActivity, which draws into a SurfaceView, as Flutter does.
    'egui': {
        'package': 'dev.perfcompare.egui',
        'activity': 'dev.perfcompare.egui/dev.perfcompare.launch.LaunchActivity',
        'apk': HERE / 'egui-app/build/outputs/apk/release/egui-release.apk',
        'layer': 'SurfaceView - ',
    },
    'slint': {
        'package': 'dev.perfcompare.slint',
        'activity': 'dev.perfcompare.slint/dev.perfcompare.launch.LaunchActivity',
        'apk': HERE / 'slint-app/build/outputs/apk/release/slint-release.apk',
    },
    # The Cranpose app built from the latest release, beside main's
    # (`-PperfCompareSuffix=.release`).
    'cranpose-release': {
        'package': 'dev.perfcompare.cranpose.release',
        'activity': 'dev.perfcompare.cranpose.release/dev.cranpose.android.CranposeActivity',
        'apk': HERE / 'cranpose-app/android/app/build/outputs/apk/release/app-release.apk',
    },
}
SCENARIOS = ['feed', 'ticker', 'particles', 'layers', 'grid', 'grid_layer', 'deep', 'deep_layer',
             'workspace', 'gauntlet']
REMOTE_WINDOW = '/data/local/tmp/perf_window.sh'
# How a run puts SurfaceFlinger's presents on the clock of the start command,
# in its protocol. 2 = by the phone's two clocks read at one moment. Before it
# by the least gap between a poll and its newest present. A slow `dumpsys`
# lists presents later than the poll's start, so every frame came early, by
# up to 0.13 s on the Mi TV Stick.
PRESENT_CLOCK_VERSION = 2
# The reader of the Mali GPU's active cycles that `perf_window.sh` runs
# beside every leg (`mali_cycles/`), and the folder of its builds, one an ABI.
REMOTE_MALI_CYCLES = '/data/local/tmp/mali_cycles'
MALI_CYCLES_BUILD = Path(os.environ.get('PERF_MALI_CYCLES') or Path.home() / '.cache/cranpose/mali_cycles')
# Loads that keep Jetpack Compose itself below 60 fps on the Huawei Mate 20 X:
# a test both frameworks pass at 60 fps cannot tell them apart.
HEAVY = {
    'feed': '--ef speed 12000 --ei fcols 4 --ef ui 0.3',
    'ticker': '--ei quotes 72',
    'particles': '--ei particles 20000',
    'layers': '--ei tcols 12 --ei trows 22',
    'grid': '--ei rows 30 --ei cols 12',
    'grid_layer': '--ei rows 30 --ei cols 12',
    'deep': '--ei depth 40 --ei chips 6',
    'deep_layer': '--ei depth 40 --ei chips 6',
    # The default scenarios leave it out, as the Cranpose and Compose apps
    # alone hold it; `--scenarios charts` runs it.
    'charts': '--ei charts 28 --ei points 200',
    # As `charts`; `--extra '--es mode staggered'` or `pager` picks another list.
    'flings': '--es mode grid --ei fcols 4 --ef speed 6000',
    # gpui-fast's trading workspace, 16 quotes every 16 ms.
    'workspace': '--es mode quotes',
    # Every stage at once; the tier is calibrated per device (README).
    'gauntlet': '--ei tier 12',
}


# How long an install may take: seconds for the largest APK, unless adb hangs.
INSTALL_TIMEOUT_S = 180
# How long the phone gets to come back after the adb server restarts.
RECONNECT_TIMEOUT_S = 60


class Device:
    def __init__(self, serial):
        self.serial = serial
        # The host ports the phone reaches at its own localhost (`reverse`).
        self.reversed = []

    def run(self, args, timeout):
        """Runs `adb -s SERIAL args`. A command that hangs past `timeout` runs
        once more after the adb server restarts: on 2026-10-07 a stuck server
        hung two nightly installs for their whole timeout."""
        for attempt in range(2):
            try:
                return subprocess.run(['adb', '-s', self.serial, *args], capture_output=True, text=True,
                                      timeout=timeout)
            except subprocess.TimeoutExpired:
                if attempt == 1:
                    raise RuntimeError(f'adb {" ".join(args)} hung for {timeout} s twice') from None
                print(f'adb {" ".join(args[:2])} hung for {timeout} s; reconnecting', flush=True)
                self.restart_adb()

    def restart_adb(self):
        """Restarts the adb server, ending it by force when it does not answer,
        waits for the phone and opens its reversed ports again: the server
        that ended took them with it, and on 2026-10-27 every page Chrome
        opened after a restart found no server."""
        if os.environ.get('ADB_SERVER_SOCKET') and ':' in self.serial:
            # The SSH relay shares its ADB server with other devices.
            subprocess.run(['adb', 'disconnect', self.serial], capture_output=True, timeout=30)
            subprocess.run(['adb', 'connect', self.serial], check=True, capture_output=True, timeout=30)
        else:
            try:
                subprocess.run(['adb', 'kill-server'], capture_output=True, timeout=30)
            except subprocess.TimeoutExpired:
                subprocess.run(['pkill', '-KILL', '-f', 'adb .*fork-server'], capture_output=True)
            subprocess.run(['adb', 'start-server'], capture_output=True, timeout=30)
        subprocess.run(['adb', '-s', self.serial, 'wait-for-device'], capture_output=True,
                       timeout=RECONNECT_TIMEOUT_S)
        for port in self.reversed:
            result = subprocess.run(['adb', '-s', self.serial, 'reverse', f'tcp:{port}', f'tcp:{port}'],
                                    capture_output=True, text=True, timeout=30)
            if result.returncode != 0:
                raise RuntimeError(f'adb reverse tcp:{port} failed after the restart: {result.stderr.strip()}')

    @contextlib.contextmanager
    def reverse(self, port):
        """Lets the phone reach the host's `port` at its own localhost within
        the `with` block: a link left behind stays for as long as the phone is
        connected. A phone that does not answer at the end loses no run."""
        self.adb('reverse', f'tcp:{port}', f'tcp:{port}')
        self.reversed.append(port)
        try:
            yield
        finally:
            self.reversed.remove(port)
            try:
                self.adb('reverse', '--remove', f'tcp:{port}')
            except RuntimeError as error:
                print(f'adb kept the link of port {port}: {error}', flush=True)

    def install(self, app, apk):
        """Installs `apk` as `app`, in place of an install signed by another
        key, and compiles its Java ahead of time."""
        package = APPS[app]['package']
        for attempt in range(2):
            result = self.run(['install', '-r', '-d', str(apk)], INSTALL_TIMEOUT_S)
            if result.returncode == 0:
                break
            if attempt == 0 and 'INSTALL_FAILED_UPDATE_INCOMPATIBLE' in result.stdout + result.stderr:
                self.adb('uninstall', package)
                continue
            raise RuntimeError(f'{apk.name} did not install: {result.stdout.strip()} {result.stderr.strip()}')
        self.compile_ahead(app)

    def compile_ahead(self, app):
        """Compiles `app`'s Java ahead of time: `speed`, the Compose app's best
        case, for every app alike."""
        self.shell('cmd', 'package', 'compile', '-m', 'speed', '-f', APPS[app]['package'])

    def adb(self, *args, timeout=120, check=True):
        result = self.run(args, timeout)
        if check and result.returncode != 0:
            raise RuntimeError(f'adb {" ".join(args)} failed (exit {result.returncode}): '
                               f'{result.stderr.strip()} | stdout tail: {result.stdout[-400:]!r}')
        return result.stdout

    def shell(self, *args, timeout=120, check=True):
        # `adb shell` joins its arguments into one command line for the
        # device's shell: quote each, so a layer name with spaces stays one.
        return self.adb('shell', *(shlex.quote(arg) for arg in args), timeout=timeout, check=check)

    def shell_command(self, *args):
        """The command on this machine that runs `args` on the device, for a
        caller that reads its output as it comes."""
        return ['adb', '-s', self.serial, 'shell', *(shlex.quote(arg) for arg in args)]

    def apk_bytes(self, app):
        package = APPS[app]['package']
        paths = self.shell('pm', 'path', package, check=False).splitlines()
        apks = [line.removeprefix('package:') for line in paths if line.startswith('package:')]
        if not apks:
            return None
        return sum(int(size) for size in self.shell('stat', '-c', '%s', *apks).splitlines())

    def pid(self, package):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            out = self.shell('pidof', package, check=False).strip()
            if out:
                return int(out.split()[0])
            time.sleep(0.1)
        raise RuntimeError(f'{package} did not start')

    def temperatures(self):
        return thermal_reading(self.shell('dumpsys', 'thermalservice'))

    def accessibility_bound(self):
        return accessibility_bound(self.shell('dumpsys', 'accessibility'))

    def screen(self):
        """The views on the screen, as `uiautomator dump` writes them."""
        self.shell('uiautomator', 'dump', '/sdcard/window.xml', timeout=30, check=False)
        return self.shell('cat', '/sdcard/window.xml', check=False)

    def clear(self, package):
        """Clears `package`'s data and caches, as a fresh install leaves them."""
        result = self.shell('pm', 'clear', package, check=False)
        if 'Success' not in result:
            raise RuntimeError(f'pm clear {package} failed: {result.strip()}')

    def write_back(self):
        """Has the device write to its flash what it still holds in memory, as
        the last step before a start. An app's start creates files, and the
        file system holds that up while it writes many others: 3 of 12 first
        starts on a Mi TV Stick waited for 0.5 to 1 s, none of 8 after this."""
        self.shell('sync')


# Hardware clock ceilings of the Kirin 980 domains the window samples, in the
# units sysfs reports: GPU in Hz, CPU clusters in kHz.
HARDWARE_MAX = {'gpu': 720_000_000, 'cpu_little': 1_805_000, 'cpu_mid': 1_920_000, 'cpu_big': 2_600_000}


def thermal_reading(text):
    """Live HAL temperatures (°C) and cooling-device levels from `dumpsys thermalservice`.

    The service's "Cached temperatures" section can be minutes old on this
    Huawei, so only the "Current ... from HAL" sections are read.
    """
    current = text.split('Current temperatures from HAL', 1)[-1]
    temperatures, _, cooling = current.partition('Current cooling devices from HAL')
    reading = {name: float(value) for value, name in
               re.findall(r'mValue=([\d.]+), mType=\d+, mName=(\w+)', temperatures)}
    reading.update({'cooling_' + name: int(value) for value, name in
                    re.findall(r'mValue=(\d+), mType=\d+, mName=(\w+)', cooling)})
    return reading


def accessibility_bound(text):
    """Whether `dumpsys accessibility` names a bound service, None where it has
    no such line. An app builds its accessibility tree for a bound service,
    which costs memory and CPU, and a service that is switched on is not bound
    while its process is dead."""
    services = re.findall(r'\bBound services:\{(.?)', text)
    return any(first != '}' for first in services) if services else None


def thermal_series(output):
    return [thermal_reading(block.split('THERMAL_END')[0])
            for block in output.split('THERMAL_BEGIN ')[1:]]


def thermal_summary(series):
    """Start, end and peak of every sensor across the window's samples."""
    summary = {}
    for name in series[0]:
        values = [sample[name] for sample in series if name in sample]
        summary[name] = {'start': values[0], 'end': values[-1], 'max': max(values)}
    return summary


def parse_stat(line):
    # "pid (comm) state ..." -- comm may contain spaces and parentheses.
    head, _, rest = line.rpartition(')')
    fields = rest.split()
    return head.split('(', 1)[1], int(fields[11]) + int(fields[12])


def parse_snap(lines):
    """Reads the STAT/TASK block at the start of `lines`, stopping at its end:
    the CPU ticks of every process in it, and of each thread."""
    process = 0
    threads = {}
    for line in lines:
        if not line.startswith(('STAT ', 'TASK ', 'SPEED ')):
            break
        if line.startswith('STAT ') and len(line) > 5:
            process += parse_stat(line[5:])[1]
        elif line.startswith('TASK ') and len(line) > 5:
            tid = line[5:].split()[0]
            name, ticks = parse_stat(line[5:])
            threads[tid] = (name, ticks)
    return process, threads


# The least share of a run's CPU time whose clock the kernel told that gives
# the run cycles: below it, the mean clock of the threads still living stands for
# too much of the time. Milliseconds then judge the run.
LEAST_CLOCK_TOLD = 0.8


def cpu_cycles(lines, ticks_per_s):
    """The cycles the processes of the block at the start of `lines` (as
    `parse_snap` reads it) spent since they started, by the cores that share a
    clock, and the share of their CPU time whose clock the kernel told. None for
    the cycles where that share is below `LEAST_CLOCK_TOLD`, and for both where it
    told no clock.

    A process's own ticks are the time that `parse_snap` counts, so the cycles
    are of the same time as the milliseconds. Its threads tell the clocks. The
    kernel drops a thread's clocks with the thread and keeps its ticks in the
    process. That time counts at the mean clock of the process's living
    threads, on the same cores in the same shares. A process with no thread
    that ran long enough to tell a clock counts as all the others together."""
    processes = []
    for line in lines:
        if not line.startswith(('STAT ', 'TASK ', 'SPEED ')):
            break
        if line.startswith('STAT ') and len(line) > 5:
            processes.append((parse_stat(line[5:])[1], {}))
        elif line.startswith('SPEED ') and processes:
            fields = line.split()[2:]
            processes[-1][1].update({cores: (int(ticks), int(at_khz)) for cores, ticks, at_khz
                                     in zip(fields[::3], fields[1::3], fields[2::3])})
    everywhere = {}
    for _, clocks in processes:
        for cores, (ticks, at_khz) in clocks.items():
            seen = everywhere.get(cores, (0, 0))
            everywhere[cores] = (seen[0] + ticks, seen[1] + at_khz)
    if not sum(ticks for ticks, _ in everywhere.values()):
        return None, None
    cycles = dict.fromkeys(sorted(everywhere), 0.0)
    told = 0
    for spent, clocks in processes:
        living = sum(ticks for ticks, _ in clocks.values())
        told += min(living, spent)
        if not living:
            clocks, living = everywhere, sum(ticks for ticks, _ in everywhere.values())
        for cores, (_, at_khz) in clocks.items():
            cycles[cores] += spent / ticks_per_s * at_khz * 1e3 / living
    spent = sum(ticks for ticks, _ in processes)
    share = told / spent if spent else 1.0
    return cycles if share >= LEAST_CLOCK_TOLD else None, share


PENDING = 9223372036854775807
LAYER_STATE = 'RequestedLayerState{'


def app_log(device, app):
    """The app's log lines: its own tag and any the app's framework logs under."""
    return device.adb('logcat', '-d', '-s', 'PerfCompare:I', *APPS[app].get('log_tags', []))


def focused_window(device):
    """The package of the window with the input focus, or the window's own
    name when no package owns it; None when no window has the focus.
    The whole `dumpsys window` starts with the focus as the last ANR found
    it, so this asks for the displays alone."""
    windows = device.shell('dumpsys', 'window', 'displays')
    match = re.search(r'mCurrentFocus=Window\{\S+ u\d+ ([^/}]+)', windows)
    return match.group(1) if match else None


def layer_names(device):
    """SurfaceFlinger's layers by name. Newer Android lists each layer as
    `RequestedLayerState{name ...}`."""
    for line in device.shell('dumpsys', 'SurfaceFlinger', '--list').splitlines():
        name = line.strip()
        if name.startswith(LAYER_STATE):
            name = name[len(LAYER_STATE):].split(' parentId=')[0]
        yield name


def literal(text):
    """A regular expression that matches `text` alone, read alike by the
    device shell's awk and by Python's `re`: no backslash, which awk would
    read as an escape in a `-v` value."""
    if any(c in text for c in '[]\\^'):
        raise ValueError(f'no layer pattern names {text!r}')
    return ''.join(f'[{c}]' if c in '.+*?()|{}$' else c for c in text)


def app_layer_pattern(app):
    """The pattern the whole name of the app's buffer layer matches: the
    window's `package/activity#N`, without a handle prefix, or the layer
    named with the app's `layer` prefix when it draws into a SurfaceView.
    Newer Android gives the window's buffers to its `VRI-package/activity#N`
    layer."""
    package = literal(APPS[app]['package'])
    prefix = APPS[app].get('layer')
    return f'{literal(prefix)}{package}/.*' if prefix else f'(VRI-)?{package}/[^ ]*'


def app_layer(device, app):
    """The app's buffer layer, the one layer whose name matches
    `app_layer_pattern`."""
    pattern = re.compile(app_layer_pattern(app))
    layers = [name for name in layer_names(device) if pattern.fullmatch(name)]
    if len(layers) != 1:
        raise ValueError(f'expected one buffer layer for {APPS[app]["package"]}: {layers}')
    return layers[0]


def presents(output):
    """Merges every latency poll into unique frames, the display's refresh
    period in milliseconds, which each poll starts with, and how many polls
    began after the previous one's newest frame plus a vsync, so frames
    between them may be missing."""
    frames = {}
    vsync_ms = 1000.0 / 60.0
    previous_newest = 0
    poll_gaps = 0
    for block in output.split('LAT_BEGIN ')[1:]:
        body = block.partition('\n')[2]
        newest = 0
        lines = body.split('LAT_END')[0].splitlines()
        if lines and lines[0].strip().isdigit() and int(lines[0]) > 0:
            vsync_ms = int(lines[0]) / 1e6
        oldest = 0
        for line in lines[1:]:
            fields = line.split()
            if len(fields) != 3:
                continue
            desired, actual, ready = map(int, fields)
            if not 0 < actual < PENDING:
                continue
            frames[actual] = (desired, ready)
            newest = max(newest, actual)
            oldest = min(oldest, actual) if oldest else actual
        if previous_newest and oldest > previous_newest + vsync_ms * 1.5e6:
            poll_gaps += 1
        if newest:
            previous_newest = newest
    return frames, vsync_ms, poll_gaps


def slept_s(text):
    """How many seconds of the time since the boot the phone slept, to a
    millisecond, in each header `dumpsys gfxinfo` printed in `text`: one
    process reads the time awake, SurfaceFlinger's clock, and the time since
    the boot, /proc/uptime's, at one moment."""
    return [(int(booted) - int(awake)) / 1000
            for awake, booted in re.findall(r'Uptime: (\d+) Realtime: (\d+)', text)]


def clock_offset(output):
    """How many seconds /proc/uptime is ahead of the clock on which
    SurfaceFlinger dates presents, and how far apart the window's two reads of
    it lie. An interrupted read or a sleep in the run makes a read larger."""
    reads = slept_s('\n'.join(line for line in output.splitlines() if line.startswith('CLOCKS ')))
    if len(reads) != 2:
        raise RuntimeError(f'the phone told its clocks {len(reads)} times, not before the start and after the run')
    return min(reads), max(reads) - min(reads)


def percentile(values, fraction):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(fraction * len(ordered)))] if ordered else None


# The presents SurfaceFlinger keeps for a layer on Android 10.
LATENCY_HISTORY = 128


def first_poll_full(output):
    """Whether the window's first latency poll already held a full history:
    presents older than it, from the run's first seconds, may be lost. A
    frame whose present is still pending fills its place in the history as
    a presented one does."""
    block = output.split('LAT_BEGIN ', 1)[1] if 'LAT_BEGIN ' in output else ''
    lines = block.split('LAT_END', 1)[0].splitlines()[2:]
    held = sum(1 for fields in (line.split() for line in lines)
               if len(fields) == 3 and fields[1].isdigit() and int(fields[1]) > 0)
    return held >= LATENCY_HISTORY - 1


def frame_stats(frames, launched, run_s, vsync_ms, content_after=None):
    """The frames presented in the `run_s` seconds from `launched`, in
    seconds on SurfaceFlinger's clock. When `content_after` is given (for a
    browser page whose shell paints blank frames before the app draws),
    `first_frame_s` is the first present at or after `content_after`, none
    when the page had no picture by the run's end (infinity), while
    `first_present_s` keeps the raw first present and `fps_by_second` still
    counts every present from launch. A run of fewer than two frames, an app
    that took most of it to start, has no intervals to report."""
    times = sorted(time for time in frames if launched * 1e9 <= time <= (launched + run_s) * 1e9)
    intervals = [(later - earlier) / 1e6 for earlier, later in zip(times, times[1:])]
    desired_to_present = []
    desired_to_ready = []
    for actual in times:
        desired, ready = frames[actual]
        if 0 < desired < PENDING:
            desired_to_present.append((actual - desired) / 1e6)
            if 0 < ready < PENDING:
                desired_to_ready.append((ready - desired) / 1e6)
    by_second = per_second([time / 1e9 for time in times], launched, run_s)
    first_present_s = times[0] / 1e9 - launched if times else None
    if content_after is None:
        first_index = 0 if times else None
    else:
        index = bisect.bisect_left(times, content_after * 1e9)
        first_index = index if index < len(times) else None
    first_frame_s = times[first_index] / 1e9 - launched if first_index is not None else None
    first_second = int(first_frame_s) if first_frame_s is not None else None
    return {
        # When each frame was presented, in milliseconds since the launch:
        # every frame of the run, its start included.
        'frame_ms': [round(time / 1e6 - launched * 1e3, 1) for time in times],
        # Frames presented in each second from the launch.
        'fps_by_second': by_second,
        'first_frame_s': first_frame_s,
        # First compositor present of the layer, before content for browser
        # shells that paint blank frames ahead of the app's first draw.
        'first_present_s': first_present_s,
        # Whole seconds after the first frame without a single present: a
        # stall, or content that stopped changing.
        'stalled_seconds': sum(count == 0 for count in by_second[first_second:]) if first_second is not None else None,
        'frames': len(times),
        # Frames over the whole run, from the start command: the launch and
        # the first seconds count.
        'fps': len(times) / run_s,
        'interval_p50_ms': percentile(intervals, 0.50),
        'interval_p90_ms': percentile(intervals, 0.90),
        'interval_p99_ms': percentile(intervals, 0.99),
        'interval_max_ms': max(intervals, default=None),
        # A present more than 1.5 vsyncs after the previous one repeated a frame.
        'vsync_ms': vsync_ms,
        'janky_pct': 100.0 * sum(interval > 1.5 * vsync_ms for interval in intervals) / len(intervals)
        if intervals else None,
        'missed_vsyncs': sum(max(0, round(interval / vsync_ms) - 1) for interval in intervals) if intervals else None,
        'desired_to_present_p50_ms': percentile(desired_to_present, 0.50),
        'desired_to_ready_p50_ms': percentile(desired_to_ready, 0.50),
    }


def gfxinfo_summary(text):
    keys = ['Total frames rendered', 'Janky frames', '50th percentile', '90th percentile',
            '95th percentile', '99th percentile']
    summary = {}
    for key in keys:
        match = re.search(re.escape(key) + r': ([^\n]+)', text)
        if match:
            summary[key] = match[1].strip()
    return summary


def meminfo(device, package):
    text = device.shell('dumpsys', 'meminfo', package)
    result = {}
    total = re.search(r'TOTAL PSS:\s+(\d+)', text) or re.search(r'\n\s+TOTAL\s+(\d+)', text)
    if total:
        result['total_pss_kb'] = int(total[1])
    for row in ['Native Heap', 'Dalvik Heap', 'Graphics', 'GL mtrack', 'EGL mtrack', 'Code']:
        match = re.search(r'\n\s+' + re.escape(row) + r'\s+(\d+)', text)
        if match:
            result[row] = int(match[1])
    return result


# How many readings of a running app's memory a run takes. The kernel's Mali
# driver counts a screen image as the app's only while the GPU works on it, so
# one reading of one app says 33 or 42 MB by the instant at which it falls.
MEMORY_READINGS = 6


def mean_memory(readings):
    """The mean of each row over several `meminfo` readings; a row that a
    reading lacks held nothing then."""
    rows = {row for reading in readings for row in reading}
    return {row: sum(reading.get(row, 0) for reading in readings) / len(readings) for row in rows}


def memory_mb(memory):
    """What `meminfo` read, in MB: the app's PSS, and the part of it the GPU's
    buffers hold (GL and EGL mtrack)."""
    return {'ram_mb': memory.get('total_pss_kb', 0) / 1024,
            'gpu_ram_mb': (memory.get('GL mtrack', 0) + memory.get('EGL mtrack', 0)) / 1024}


def ready_to_launch(device):
    """Stops every app of the comparison, wakes the screen, empties the log
    and leaves nothing for the flash to write, as each launch starts."""
    device.shell('sh', '-c', '; '.join(f'am force-stop {spec["package"]}' for spec in APPS.values()))
    time.sleep(1.0)
    device.shell('input', 'keyevent', 'KEYCODE_WAKEUP')
    device.adb('logcat', '-c')
    device.write_back()


def app_start_args(app, scenario, extra):
    """What `am start -W` takes to start `app` on `scenario`."""
    return ['-n', APPS[app]['activity'], '--es', 'scenario', scenario, *extra]


def launch(device, app, scenario, extra=()):
    """Starts `app` on `scenario`: the times `am start -W` reported, with the
    device clock read in the same shell right before it, and the app's
    process id."""
    ready_to_launch(device)
    out = device.shell('sh', '-c', 'cat /proc/uptime; exec am start -W "$@"', 'sh',
                       *app_start_args(app, scenario, extra))
    clock, _, out = out.partition('\n')
    return start_times(out, float(clock.split()[0])), device.pid(APPS[app]['package'])


def start_times(out, started):
    """The times `am start -W` reported in `out`, and the run's zero: the
    device clock read just before the start command. The command waits 10 s
    at most for the first frame; an app slower than that reports a timeout
    and runs on, its run measured as any other (MAUI's gauntlet on the Huawei
    Mate 20 X, 2026-10-11)."""
    if 'Status: ok' not in out and 'Status: timeout' not in out:
        raise RuntimeError('launch failed: ' + out)
    # A start the system never saw finish has no state.
    state = re.search(r'LaunchState: (.+)', out)
    if 'Status: ok' in out and state and state.group(1).strip() != 'COLD':
        raise RuntimeError(f'not a cold start: the app ran before it, launch state {state.group(1).strip()}')
    times = {key: int(value) for key, value in re.findall(r'(TotalTime|WaitTime): (\d+)', out)}
    times['uptime_s'] = started
    return times


def window_start(output, target):
    """What `perf_window.sh` found of its launch in `output`: the times `am
    start -W` reported with the device clock read just before it, the app's
    process ids and its buffer layer. Raises as the start failed or the app's
    processes or layer never showed."""
    first, _, rest = output.partition('\n')
    if not first.startswith('LAUNCH '):
        raise RuntimeError('the window did not start: ' + output[:300])
    times = start_times(rest.split('\nPIDS ', 1)[0], float(first.split()[1]))
    lines = rest.splitlines()
    if 'NO_PROCESS' in lines:
        raise RuntimeError(f'{target.package} did not start')
    layers = [line[len('LAYER '):] for line in lines if line.startswith('LAYER ')]
    splash_only = 'SPLASH_ONLY' in lines
    if (not layers and not splash_only) or (target.one_layer and len(layers) > 1):
        raise ValueError(f'expected one buffer layer for {target.package}: {layers}')
    pids = [int(pid) for pid in next(line for line in lines if line.startswith('PIDS ')).split()[1:]]
    return times, pids, next(iter(layers), None)


def figure(value, spec):
    """`value` in `spec` for a progress line, or '-' where the run has none:
    a run of fewer than two frames has no intervals."""
    return '-' if value is None else format(value, spec)


def heat_note(run):
    """GPU clock and temperatures for the progress line, where the device
    reports them."""
    note = f'gpu={run["gpu_mhz"]:.0f}MHz ' if 'gpu_mhz' in run else ''
    for label, zone in (('big', 'cluster1'), ('gpuT', 'gpu')):
        reading = run['thermal'].get(zone)
        if reading:
            note += f'{label}={reading["start"]:.0f}->{reading["end"]:.0f}C '
    return note


def mali_clock_summary(freqs, mali_khz):
    """The mean Mali GPU clock from the kernel's node, on a device whose
    clocks are not on the Kirin line."""
    if freqs or not mali_khz:
        return {}
    return {'gpu_mhz': statistics.mean(mali_khz) / 1e3}


CLOCKS = [('gpu_mhz', 1e6), ('ddr_mhz', 1e6), ('cpu_little_mhz', 1e3), ('cpu_mid_mhz', 1e3),
          ('cpu_big_mhz', 1e3)]


def clock_samples(lines):
    """The sampler's clock lines as lists of values, None where the shell could
    not read the node. The sampler reads the Kirin 980's clock files; on another
    SoC the line comes back short and the clocks go unreported."""
    samples = []
    for line in lines:
        if not line.startswith('F '):
            continue
        fields = line.split()[1:]
        if len(fields) == len(CLOCKS) + len(HARDWARE_MAX):
            samples.append([int(field) if field.isdigit() else None for field in fields])
    return samples


def clock_summary(freqs):
    """Mean clocks over the window, and the lowest cap seen as a share of each
    domain's hardware maximum: below 100 means thermal management throttled
    that domain. A clock or cap the shell could not read is left out rather
    than read as zero. Empty when the device has no clock samples."""
    if not freqs:
        return {'cap_pct': {}}
    summary = {}
    for index, (key, scale) in enumerate(CLOCKS):
        values = [sample[index] for sample in freqs if sample[index] is not None]
        if values:
            summary[key] = statistics.mean(values) / scale
    caps = {}
    for index, domain in enumerate(HARDWARE_MAX):
        values = [sample[len(CLOCKS) + index] for sample in freqs]
        if None not in values:
            caps[domain] = 100.0 * min(values) / HARDWARE_MAX[domain]
    summary['cap_pct'] = caps
    return summary


# The size of a page /proc/PID/statm counts in.
PAGE_BYTES = 4096
MB = 1024 * 1024


def current_mali_cycles(abi):
    """The Mali cycle reader for devices of `abi`, built again when its source
    changed since the kept build; None, with the reason printed, where it does
    not build."""
    folder = MALI_CYCLES_BUILD / abi
    failure = kept_build(HERE / 'mali_cycles', ['mali_cycles.cpp', 'CMakeLists.txt'], folder, abi)
    if failure:
        print(f'{failure}; the legs read no GPU cycles', flush=True)
        return None
    return folder / 'mali_cycles'


def stage_sampler(device):
    """Puts `perf_window.sh` on the phone, with the Mali cycle reader beside
    it where the reader builds; otherwise no older reader stays. A Mi TV Stick
    runs 32-bit programs alone."""
    device.adb('push', str(HERE / 'perf_window.sh'), REMOTE_WINDOW)
    reader = current_mali_cycles(device.shell('getprop', 'ro.product.cpu.abi').strip())
    if reader:
        device.adb('push', str(reader), REMOTE_MALI_CYCLES)
    else:
        device.shell('rm', '-f', REMOTE_MALI_CYCLES)


def end_leftover_samplers(device):
    """Ends the samplers a dropped run left on the phone, whose script is gone,
    so their parent is 1: on 2026-12-23 one had polled SurfaceFlinger twice a
    second beside every run on a Mi TV Stick for 24 days. Raises beside the
    samplers of a run that still goes on."""
    samplers = {}
    # `ARGS` leaves the folder out of a program's name.
    for fields in (line.split(None, 2) for line in device.shell('ps', '-A', '-o', 'PID,PPID,CMDLINE').splitlines()):
        if len(fields) == 3 and (REMOTE_WINDOW in fields[2] or REMOTE_MALI_CYCLES in fields[2]):
            samplers[fields[0]] = fields[1], fields[2]
    if not samplers:
        return
    for pid, (parent, command) in samplers.items():
        while parent in samplers:
            parent = samplers[parent][0]
        if parent != '1':
            raise RuntimeError(f'another run samples the phone: process {pid}, {command[:120]}')
    device.shell('kill', *samplers, check=False)
    for pid, (_, command) in samplers.items():
        print(f'ended a sampler that a dropped run left behind: process {pid}, {command[:120]}', flush=True)
    device.shell('sh', '-c', 'rm -f /data/local/tmp/perf_window_*.[0-9]*')


def mali_cycle_counts(lines):
    """The reader's M lines: their times on the uptime clock, and the cycles
    the GPU was active up to each, from the reader's start. Both are empty
    where the phone has no reader or the reader could not read the GPU."""
    times, totals = [], [0]
    for fields in (line.split() for line in lines if line.startswith('M ')):
        if len(fields) == 3 and fields[2].isdigit():
            times.append(float(fields[1]))
            totals.append(totals[-1] + int(fields[2]))
    return times, totals


def cycles_between(counts, start, end):
    """The cycles the GPU was active in (`start`, `end`] on the uptime clock,
    by the reader's lines in that span; None without them."""
    times, totals = counts
    if not times:
        return None
    return totals[bisect.bisect_right(times, end)] - totals[bisect.bisect_right(times, start)]


def run_samples(lines, launched, ticks_per_s, frame_times):
    """The run at each of the sampler's intervals, from the launch: the cores
    the app's processes kept busy, the CPU they spent per frame presented in
    the interval, the memory they kept resident (RSS: the PSS that `meminfo`
    reads at the end costs the app a garbage collection), the big cores'
    and the GPU's clocks, and the GPU's active cycles a second where the
    phone has the Mali reader. Each interval runs from the previous sample;
    the first from the launch, when every process of the app started anew.
    `frame_times` are the frames' presentation times on the uptime clock."""
    cycles = mali_cycle_counts(lines)
    taken = [{'t': launched, 'ticks': 0, 'pages': None, 'clocks': None, 'mali': None}]
    for line in lines:
        if line.startswith('PU '):
            taken.append({'t': float(line.split()[1]), 'ticks': 0, 'pages': 0, 'clocks': None, 'mali': None})
        elif len(taken) == 1:
            continue
        elif line.startswith('PS ') and len(line) > 3:
            taken[-1]['ticks'] += parse_stat(line[3:])[1]
        elif line.startswith('PM '):
            fields = line.split()
            if len(fields) > 3 and fields[3].isdigit():
                taken[-1]['pages'] += int(fields[3])
        elif line.startswith('F '):
            taken[-1]['clocks'] = next(iter(clock_samples([line])), None)
        elif line.startswith('G ') and line.split()[-1].isdigit():
            taken[-1]['mali'] = int(line.split()[-1])
    samples = {'t_ms': [], 'cores': [], 'cpu_ms_per_frame': [], 'ram_mb': [], 'cpu_mhz': [], 'gpu_mhz': [],
               'gpu_mcycles_s': []}
    for earlier, later in zip(taken, taken[1:]):
        span = later['t'] - earlier['t']
        if span <= 0:
            continue
        # A helper process that ended takes its ticks with it.
        cpu_s = max(0, later['ticks'] - earlier['ticks']) / ticks_per_s
        shown = sum(1 for time in frame_times if earlier['t'] < time <= later['t'])
        clocks = later['clocks'] or [None] * len(CLOCKS)
        big = clocks[CLOCKS.index(('cpu_big_mhz', 1e3))]
        gpu = clocks[CLOCKS.index(('gpu_mhz', 1e6))]
        samples['t_ms'].append(round((later['t'] - launched) * 1000))
        samples['cores'].append(round(cpu_s / span, 3))
        samples['cpu_ms_per_frame'].append(round(cpu_s * 1000 / shown, 2) if shown else None)
        samples['ram_mb'].append(round(later['pages'] * PAGE_BYTES / MB, 1))
        samples['cpu_mhz'].append(round(big / 1e3) if big is not None else None)
        samples['gpu_mhz'].append(round(gpu / 1e6) if gpu is not None
                                  else round(later['mali'] / 1e3) if later['mali'] is not None else None)
        active = cycles_between(cycles, earlier['t'], later['t'])
        samples['gpu_mcycles_s'].append(round(active / 1e6 / span, 1) if active is not None else None)
    return samples


def frame_rate(device, layer):
    """A layer's recent frame rate, from the presents SurfaceFlinger keeps for
    it; 0 when it has presented fewer than two frames."""
    presents = sorted(
        int(fields[1]) for fields in (line.split() for line in
                                      device.shell('dumpsys', 'SurfaceFlinger', '--latency', layer)
                                      .splitlines()[1:])
        if len(fields) == 3 and 0 < int(fields[1]) < PENDING)
    if len(presents) < 2:
        return 0.0
    return (len(presents) - 1) / ((presents[-1] - presents[0]) / 1e9)


class AppTarget:
    """An installed Android app, started by its activity. Its own process is
    measured, in its one buffer layer."""
    processes = 'main'
    one_layer = True

    def __init__(self, app):
        self.name = app
        self.package = APPS[app]['package']
        self.gfx = app == 'compose'
        self.layer_pattern = app_layer_pattern(app)

    def prepare(self, device):
        ready_to_launch(device)

    def start_args(self, scenario, extras):
        return app_start_args(self.name, scenario, extras)

    def memory(self, device, pids):
        return meminfo(device, self.package)

    def log(self, device):
        return app_log(device, self.name)

    def reset(self, device):
        """Leaves the app as its install did, for its first start."""
        device.clear(self.package)

    def stop(self, device):
        device.shell('am', 'force-stop', self.package)


CHROME = 'com.android.chrome'
# Chrome composites a page into a surface of its own; the window's layer only
# holds the toolbar. Older Android names it `#0`. Newer Android numbers each
# layer, as the Galaxy Tab S7+ names the page's `ChromeChildSurface#64743`.
CHROME_LAYER_PREFIX = 'com.android.chrome/ChromeChildSurface#'
# How long a page gets to download, compile and draw its first frame.
PAGE_TIMEOUT_S = 120
# The buttons Chrome's first run shows after its data is cleared, each tapped
# when it is on the screen: the sign-in screen's "Stay signed out", which
# accepts the terms, and the notification prompt's "No thanks". A tab's
# address bar shows that the run has ended.
CHROME_WELCOME = (
    'com.android.chrome:id/signin_fre_dismiss_button',
    'com.android.chrome:id/negative_button',
)
CHROME_READY = 'com.android.chrome:id/url_bar'
# The search engine chooser that Chrome shows after the sign-in screen in
# some regions, as on the Galaxy Tab S7+: its first engine is tapped, then
# its "Set as default" button.
CHROME_CHOOSER = 'com.android.chrome:id/chooser_title'
CHROME_CHOOSER_SET = 'com.android.chrome:id/button_primary'
WELCOME_TIMEOUT_S = 40


def bounds_center(screen, view):
    """The middle of the first view in a `Device.screen` dump whose
    attributes before its bounds match the pattern `view`."""
    found = re.search(view + r'[^>]*?bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"', screen)
    if not found:
        return None
    left, top, right, bottom = map(int, found.groups())
    return (left + right) // 2, (top + bottom) // 2


def view_center(screen, resource_id):
    """The middle of the view with `resource_id` in a `Device.screen` dump."""
    return bounds_center(screen, rf'resource-id="{re.escape(resource_id)}"')


def first_choice(screen):
    """The middle of the first engine Chrome's search engine chooser lists
    in a `Device.screen` dump: the first clickable view with text after its
    title."""
    after = screen.split(f'resource-id="{CHROME_CHOOSER}"', 1)[-1]
    return bounds_center(after, r'text="[^"]+"[^>]*?clickable="true"')


def reset_chrome(device):
    """Clears Chrome's data, its compiled GPU programs and its HTTP and code
    caches among them, and passes the screens of its first run, so a page's
    next launch is its first visit in Chrome as installed. Only clearing its
    data empties the GPU program cache: DevTools' cache clearing and
    `pm trim-caches` leave it."""
    device.shell('am', 'force-stop', CHROME)
    device.clear(CHROME)
    device.shell('input', 'keyevent', 'KEYCODE_WAKEUP')
    device.shell('am', 'start', '-a', 'android.intent.action.VIEW', '-d', 'about:blank',
                 '-n', f'{CHROME}/com.google.android.apps.chrome.Main')
    deadline = time.monotonic() + WELCOME_TIMEOUT_S
    while time.monotonic() < deadline:
        screen = device.screen()
        if f'resource-id="{CHROME_READY}"' in screen:
            device.shell('am', 'force-stop', CHROME)
            return
        if f'resource-id="{CHROME_CHOOSER}"' in screen:
            taps = [first_choice(screen), view_center(screen, CHROME_CHOOSER_SET)]
        else:
            taps = [next(filter(None, (view_center(screen, button) for button in CHROME_WELCOME)), None)]
        if all(taps):
            for center in taps:
                device.shell('input', 'tap', *map(str, center))
        time.sleep(1.0)
    shown = sorted(set(re.findall(r'resource-id="(com\.android\.chrome:id/[\w.]+)"', device.screen())))
    raise RuntimeError(f"Chrome's first run did not reach a tab; on the screen: {', '.join(shown)[:300]}")


class PageTarget:
    """An app built for the browser, open in Chrome on the phone and served
    from the host over `adb reverse`. The browser, its renderer and its GPU
    process are the app."""
    package = CHROME
    gfx = False
    # Every one of Chrome's processes, the browser's own first; the zygote
    # that forks them does no work.
    processes = 'every'
    # The page's layer, once the launched tab shows it: the page presents no
    # frame before it does.
    layer_pattern = literal(CHROME_LAYER_PREFIX) + '.*'
    one_layer = False

    def __init__(self, server, app, tier):
        self.server = server
        self.name = app
        self.tier = tier

    def prepare(self, device):
        device.shell('am', 'force-stop', CHROME)
        time.sleep(1.0)
        device.shell('input', 'keyevent', 'KEYCODE_WAKEUP')
        device.write_back()
        self.mark = self.server.mark()

    def start_args(self, scenario, extras):
        # The page downloads, compiles and draws inside the run.
        base = scenario.split('-tier-', 1)[0]
        title = urllib.parse.quote(versions.window_title(self.name, base, self.tier))
        url = (f'http://localhost:{self.server.port}/{self.name}/index.html'
               f'?tier={self.tier}&freeze=0&scenario={base}&title={title}')
        return ['-a', 'android.intent.action.VIEW', '-d', url, '-n', f'{CHROME}/com.google.android.apps.chrome.Main']

    def check_page(self):
        """Raises when the page logged no first frame since its launch. A
        page that lost its GPU device after its first frame is measured as it
        drew; its leg's page record holds the loss."""
        self.server.wait_for('PERF first_frame', 0, self.mark)

    def page_record(self, started, ended):
        """What the page said of itself from its launch at `started` to the
        run's end at `ended` (`BrowserServer.page_record`)."""
        return self.server.page_record(self.mark, started, ended)

    def first_frame_at(self, device):
        """When Chrome presented the page's first picture, on SurfaceFlinger's
        clock; infinity when it had none."""
        shown = self.server.first_frame_presented(self.mark)
        return math.inf if shown is None else shown - wall_ahead_of_presents(device)

    def memory(self, device, pids):
        """What every one of Chrome's processes holds, summed."""
        total = {}
        for pid in pids:
            for key, value in meminfo(device, str(pid)).items():
                total[key] = total.get(key, 0) + value
        return total

    def log(self, device):
        """What the page said since its launch."""
        return '\n'.join(line for _, line in self.server.heard[self.mark:])

    def reset(self, device):
        """Leaves Chrome as its install did, for the page's first visit."""
        reset_chrome(device)

    def stop(self, device):
        device.shell('am', 'force-stop', CHROME)


def load_extras(scenario, args):
    preset = HEAVY.get(scenario, '') if args.load == 'heavy' else ''
    return f'{preset} {args.extra}'.strip()


class RunFailure(RuntimeError):
    """A run that ended without what it measures, with what its page said of
    itself (`page`, None for an app that is no page)."""

    def __init__(self, failure, page):
        super().__init__(str(failure))
        self.page = page


def wall_ahead_of_presents(device):
    """How many seconds the phone's wall clock is ahead of the monotonic one
    on which SurfaceFlinger dates presents, to a millisecond, which no round
    trip to the host gives: a page's picture and its present can be 10 ms
    apart. One service prints the wall clock and the time since the boot at
    one moment, another that time and the part of it the phone was awake."""
    clocks = device.shell('sh', '-c', 'dumpsys alarm | grep -m1 nowRTC; '
                                      'dumpsys gfxinfo com.android.systemui | grep -m1 Realtime')
    found = re.search(r'nowRTC=(\d+).* nowELAPSED=(\d+)', clocks)
    slept = slept_s(clocks)
    if not found or not slept:
        raise RuntimeError(f'the phone does not tell its clocks: {clocks[:300]!r}')
    wall, elapsed = map(int, found.groups())
    return (wall - elapsed) / 1000 + slept[0]


def measured_span_s(output):
    """The seconds from the start command to the run's end in the output of
    `perf_window.sh`, on the phone's clock; None for a run that never
    started."""
    marks = {fields[0]: float(fields[1]) for fields in map(str.split, output.splitlines())
             if len(fields) > 1 and fields[0] in ('LAUNCH', 'T1')}
    return marks['T1'] - marks['LAUNCH'] if len(marks) == 2 else None


def checked_start(device, target, output):
    """The launch, the processes and the layer of a run that ended as a run
    must: the app's first process still up, its window in front and, for a
    page, its first frame drawn. Raises otherwise."""
    launch, pids, layer = window_start(output, target)
    if str(pids[0]) not in device.shell('pidof', target.package, check=False).split():
        raise RuntimeError(f'{target.package} exited or restarted during the run')
    focused = focused_window(device)
    splash_only = layer is None and focused in (None, f'Splash Screen {target.package}')
    if focused != target.package and not splash_only:
        raise RuntimeError(f'{focused or "no window"} had the focus at the end of the run, not {target.package}')
    if isinstance(target, PageTarget):
        target.check_page()
    return launch, pids, layer


def measure_run(device, app, scenario, args, destination, run_s=None):
    """One cold launch, measured from the start command for `run_s` seconds
    (`args.run` unless given), slow or not: every frame the layer presented,
    the CPU every process of the app spent since it started, the clocks and
    the memory held at the end. Nothing of the run is left out: its first
    seconds, the launch and the first frames included, count as the rest do.
    `app` is an installed app's name, or the target of a page in the
    browser."""
    target = AppTarget(app) if isinstance(app, str) else app
    run_s = run_s or args.run
    run = {'app': target.name, 'scenario': scenario, 'temperature_before': device.temperatures(),
           'accessibility_before': device.accessibility_bound()}
    extras = load_extras(scenario, args)
    run['extras'] = extras
    launched_host = time.monotonic()
    end_leftover_samplers(device)
    target.prepare(device)
    sent = time.monotonic()
    output = device.shell('sh', REMOTE_WINDOW, target.package, target.processes, target.layer_pattern,
                          f'{run_s:.2f}', str(args.interval), '1' if target.gfx else '0',
                          *target.start_args(scenario, extras.split()),
                          timeout=run_s + 60)
    returned = time.monotonic()
    (destination / f'{target.name}-{scenario}-{int(time.time())}.txt').write_text(output)
    # The page's lines count up to the run's end, not to the shell's return
    # after it.
    span = measured_span_s(output)
    ended = sent + span if span is not None else returned
    run['page'] = target.page_record(sent, ended) if isinstance(target, PageTarget) else None
    try:
        run['launch'], pids, layer = checked_start(device, target, output)
    except RuntimeError as failure:
        raise RunFailure(failure, run['page']) from failure
    launched = run['launch']['uptime_s']
    run['started_s'] = round(launched_host - args.started, 1)
    lines = output.splitlines()
    t1 = float(next(line for line in lines if line.startswith('T1 ')).split()[1])
    whole_index = next(i for i, line in enumerate(lines) if line == 'WHOLE')
    whole_cpu, whole_threads = parse_snap(lines[whole_index + 1:])
    cycles, clock_told = cpu_cycles(lines[whole_index + 1:], args.clock_ticks)
    # The counters were read at `t1`, as close past the run's end as the
    # script reads them; the frames count up to the end itself, so every leg
    # spans `run_s` seconds from its start command.
    elapsed = t1 - launched
    frames, vsync_ms, poll_gaps = presents(output)
    offset, offset_spread = clock_offset(output)
    content_after = target.first_frame_at(device) if isinstance(target, PageTarget) else None
    stats = frame_stats(frames, launched - offset, run_s, vsync_ms,
                        content_after=content_after)
    frame_times = [actual / 1e9 + offset for actual in frames]
    freqs = clock_samples(lines)
    active = cycles_between(mali_cycle_counts(lines), launched, launched + run_s)
    mali_khz = [int(fields[1]) for fields in (line.split() for line in lines if line.startswith('G '))
                if len(fields) == 2 and fields[1].isdigit()]
    ticks_per_s = args.clock_ticks
    # Every process of the app started after the launch force-stopped the
    # last one, so the ticks each has spent since it started are the run's.
    cpu_s = whole_cpu / ticks_per_s
    threads = [{'name': name, 'cpu_s': ticks / ticks_per_s} for name, ticks in whole_threads.values()]
    threads.sort(key=lambda thread: -thread['cpu_s'])
    run.update(
        pid=pids[0],
        run_s=run_s,
        layer=layer,
        clock_offset_s=round(offset, 3),
        clock_offset_spread_s=round(offset_spread, 3),
        latency_poll_gaps=poll_gaps,
        # SurfaceFlinger keeps a layer's last 128 presents: when the first poll
        # already held that many, frames of the launch may be missing.
        first_poll_full=first_poll_full(output),
        **stats,
        cpu_pct=100.0 * cpu_s / elapsed,
        cpu_cores=cpu_s / elapsed,
        cpu_ms_per_frame=1000.0 * cpu_s / stats['frames'] if stats['frames'] else None,
        # The same CPU time in cycles, where the kernel tells each thread's
        # clocks: a phone runs the same work longer at a lower clock. A core of
        # another kind does another amount of work in a cycle, so the cycles of
        # each kind stand beside the sum.
        cpu_mcycles_per_frame=(sum(cycles.values()) / 1e6 / stats['frames']
                               if cycles is not None and stats['frames'] else None),
        cpu_mcycles_by_cores=({cores: round(spent / 1e6) for cores, spent in cycles.items()}
                              if cycles is not None else None),
        cpu_clock_told=clock_told,
        # The GPU's active cycles per frame presented, where the phone has the
        # Mali reader: work a frame that no clock changes.
        gpu_mcycles_per_frame=active / 1e6 / stats['frames'] if active is not None and stats['frames'] else None,
        samples=run_samples(lines, launched, ticks_per_s, frame_times),
        top_threads=threads[:6],
        **clock_summary(freqs),
        **mali_clock_summary(freqs, mali_khz),
        thermal=thermal_summary(thermal_series(output)),
        memory=mean_memory([target.memory(device, pids) for _ in range(MEMORY_READINGS)]),
    )
    run['throttled'] = (min(run['cap_pct'].values(), default=100.0) < 100.0
                        or any(value['max'] > 0 for name, value in run['thermal'].items()
                               if name.startswith('cooling_')))
    if target.gfx:
        run['gfxinfo'] = gfxinfo_summary(output.split('GFX_BEGIN', 1)[1].split('GFX_END', 1)[0])
    log = target.log(device)
    run['app_log'] = [line for line in log.splitlines() if 'PERF' in line]
    if args.screenshots:
        shot = destination / f'{target.name}-{scenario}.png'
        if not shot.exists():
            with open(shot, 'wb') as handle:
                subprocess.run(['adb', '-s', device.serial, 'exec-out', 'screencap', '-p'],
                               stdout=handle, check=True, timeout=30)
    run['temperature_after'] = device.temperatures()
    run['accessibility_after'] = device.accessibility_bound()
    target.stop(device)
    return run


def measure_startup(device, app, destination):
    times, _ = launch(device, app, 'feed')
    time.sleep(2.0)
    log = device.adb('logcat', '-d', '-v', 'epoch')
    start = re.search(r'^\s*(\d+\.\d+).*Start proc \d+:' + re.escape(APPS[app]['package']), log, re.M)
    first = re.search(r'^\s*(\d+\.\d+).*PERF first_frame', log, re.M)
    result = dict(times)
    if start and first:
        result['process_to_first_draw_ms'] = round((float(first[1]) - float(start[1])) * 1000)
    device.shell('am', 'force-stop', APPS[app]['package'])
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--reps', type=int, default=2,
                        help='blocks per scenario, alternating ABAB and BABA')
    parser.add_argument('--apps', default='cranpose,compose', help='A,B order of the first block')
    parser.add_argument('--scenarios', default=','.join(SCENARIOS))
    parser.add_argument('--run', type=float, default=10.0,
                        help='seconds each launch is measured for, from its start command')
    parser.add_argument('--interval', type=float, default=0.5)
    parser.add_argument('--startup-runs', type=int, default=5)
    parser.add_argument('--clock-ticks', type=int, default=100)
    parser.add_argument('--screenshots', action='store_true')
    parser.add_argument('--install', action='store_true')
    parser.add_argument('--extra', default='', help='more `am start` extras, e.g. "--ez opaque true"')
    parser.add_argument('--load', choices=['heavy', 'default'], default='heavy',
                        help='heavy: the per-scenario loads in HEAVY; default: the apps\' own sizes')
    args = parser.parse_args()
    with device_lock(args.serial):
        compare(args)


def compare(args):
    """Runs the whole comparison: the caller holds the device lock."""
    args.started = time.monotonic()
    args.output.mkdir(parents=True, exist_ok=True)
    device = Device(args.serial)
    report = {'device': {key: device.shell('getprop', key).strip() for key in
                         ['ro.product.model', 'ro.build.version.release', 'ro.hardware']},
              'runs': [], 'startup': {'cranpose': [], 'compose': []}, 'failures': []}
    for app in args.apps.split(','):
        spec = APPS[app]
        if args.install:
            device.install(app, spec['apk'])
        report[app + '_apk_bytes'] = device.apk_bytes(app)
    debuggable = device.shell('dumpsys', 'package', APPS['compose']['package'])
    if 'DEBUGGABLE' in debuggable.split('pkgFlags=')[-1].split('\n')[0]:
        raise RuntimeError('the Compose APK is debuggable; measure a release build')
    report['compose_dexopt'] = device.shell(
        'cmd', 'package', 'compile', '-m', 'speed', '-f', APPS['compose']['package']).strip()
    stage_sampler(device)
    scenarios = args.scenarios.split(',')
    apps = args.apps.split(',')
    for block in range(args.reps):
        for scenario in scenarios:
            # ABAB, then BABA: no cooling pauses, so heat builds up on both apps.
            order = apps if block % 2 == 0 else apps[::-1]
            for app in order * 2:
                try:
                    run = measure_run(device, app, scenario, args, args.output)
                    run['block'] = block
                    report['runs'].append(run)
                    print(f'{scenario:10} {app:8} fps={run["fps"]:5.1f} jank={figure(run["janky_pct"], "4.1f")}% '
                          f'stalled={run["stalled_seconds"]}s '
                          f'p99={figure(run["interval_p99_ms"], ".1f")}ms '
                          f'cpu={run["cpu_pct"]:5.1f}% {heat_note(run)}'
                          f'throttled={run["throttled"]}', flush=True)
                except Exception as error:  # retain the failure, keep measuring
                    report['failures'].append({'app': app, 'scenario': scenario, 'error': str(error)})
                    print(f'{scenario:9} {app:8} FAILED {error}', flush=True)
                (args.output / 'report.json').write_text(json.dumps(report, indent=1))
    for index in range(args.startup_runs):
        for app in ['cranpose', 'compose'] if index % 2 == 0 else ['compose', 'cranpose']:
            report['startup'][app].append(measure_startup(device, app, args.output))
    (args.output / 'report.json').write_text(json.dumps(report, indent=1))
    print(json.dumps(report['startup']))


if __name__ == '__main__':
    main()
