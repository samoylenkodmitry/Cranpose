#!/usr/bin/env python3
"""Measures the gauntlet's desktop apps on a Mac, from outside every app.

Each app runs alone in a 1280 x 820 window (`perf-data`'s `DESKTOP_WINDOW`),
with the screen in `PERF_SCENARIO` (the gauntlet, the still wall or the
patchwork), the tier in `PERF_TIER`, the frame to freeze on in `PERF_FREEZE`,
the font files in `PERF_FONTS` and the pictures of the patchwork's chat in
`PERF_CHAT`; Cranpose takes them as `--scenario=NAME --tier=N` arguments
and the web page in its address. Each `--scenario NAME[:TIER]` is measured in
turn, at its own tier or else at `--tier`, into one report: the gauntlet
alone when none is given. `FrameCount.app` counts the frames the app's
window presents, the way SurfaceFlinger counts a phone app's, `ps` counts
the CPU time of the app and every process it started, `footprint` the memory
they hold and `macmon` the clocks the chip ran at. The apps are measured in
turn, round after round, as `frameworks.py` measures phones, and the run is a
`frameworks` run `scripts/perf/publish.py` publishes. In a round each app
starts twice: first after what the apps keep between launches is removed, as
an install leaves them (`app_state`; in the browser, a new Chrome profile),
from an install of its program that macOS never ran (`fresh_install`), then
a second time. In the browser, Chrome opens once on no app's page before the
first round (`warm_chrome`), so no app's leg is Chrome's first launch of the
run. A leg that fails, or in
which other processes spent more than `--max-others` cores, is measured again,
up to three times; an app no attempt measured leaves its leg out. A leg
whose frame rate is more than 1.5 times off the app's earlier legs is measured
once more, with a picture of its window kept beside the results. Every leg
is one launch measured from its start for `--run` seconds, the same span for
every app, with nothing left out: the launch, the first frame and the first
seconds count as the rest of the run does, and the frames of every second
are kept. A slow app runs the whole span too. An app that still runs at the
end of its span with no window on the screen, no first frame logged or fewer
than two frames presented from its first is a slow start: its leg keeps the
span and the frames of each second, zero where it showed none, is marked
`slow_start` and has no first frame. An app that ends or panics in its span
fails the leg. A disturbed leg stays in the run, marked, out of the medians.
A page's leg keeps what the page said of itself as `page`
(`BrowserServer.page_record`); a page that loses its GPU device after its
first frame is measured as it drew, and one that logs an uncaught error
fails the leg.

Before the first leg and after the last, `FrameCount.app` reports the state of
the main display and how often the window server composites it for a window
that never changes. The run does not measure, and exits with an error once it
has run so that nothing is published, when the display is asleep, locked, not
60 Hz or not 2x, when something moves on it (a video, a permission prompt), or
when its display link does not tick at its rate. `fps` counts the frames that
changed the window's picture; `composited_fps` counts every composite.

  python3 desktop.py --output results/desktop --tier 12
  python3 desktop.py --output results/desktop --scenario gauntlet:16 --scenario wall:20
  python3 desktop.py --output results/desktop-parity --parity --tier 5
  python3 desktop.py --output results/browser --browser DIST --tier 6
  python3 desktop.py --output results/replay --replay results/desktop

`--browser DIST` runs the apps `build_apps.sh browser DIST` built for the
browser, each in a Chrome window of a profile of its own for the round, at the
browser's own tier.

Each leg keeps what the machine read of it beside its frames, in
`LABEL-readings.json`: the CPU of every process that spent any in the leg,
before and after the launch, the app's processes, the window server's, the
app's usage and the chip's clocks through the run and its memory at the end,
or why the leg failed. `--replay RUN` accounts for the legs of the run whose
`--output` was RUN again from those readings alone, as the run accounted for
them, and reports each screen's legs, failures and medians: it reads nothing
of the machine and runs anywhere.

`--parity` freezes every app on frame 120, takes a picture of each window
with `FrameCount.app` and compares each with Compose's picture, as
`parity.py` compares phone captures.

Everything an app reads or writes, the fonts and Chrome's profile, sits in a
temporary folder: macOS asks the user before an app it started reads files on
a removable volume, and the checkout may be on one.
"""

import argparse
import bisect
import contextlib
import ctypes
import hashlib
import importlib.util
import json
import os
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from datetime import datetime, timezone
from pathlib import Path

import run_cleanup
import versions
from app_size import artifact_bytes
from browser import FIRST_FRAME_READER_VERSION, PAGE_FILES, BrowserServer
from timelines import STARTS, per_second


HERE = Path(__file__).resolve().parent
FONTS = HERE / 'fonts'
# The animated picture and the spinner of the patchwork's chat.
CHAT_ASSETS = HERE / 'chat-assets'
# `PERF_FRAMECOUNT` names another copy of it, for trying a change to
# `framecount/` without replacing the installed one.
FRAMECOUNT = Path(os.environ.get('PERF_FRAMECOUNT') or Path.home() / 'Applications/FrameCount.app')
FRAMECOUNT_SOURCE = HERE / 'framecount/FrameCount.swift'
MACMON = shutil.which('macmon')
CLOCK_INTERVAL_MS = 250
CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
# `perf-data`'s `DESKTOP_WINDOW`, in points.
DESKTOP_WINDOW = (1280, 820)
# The window's title bar at the display's 2x scale, which pictures leave out.
TITLE_BAR_PIXELS = 64

def app_state():
    """What the apps keep between launches, each a folder and a pattern of
    the names in it, found by listing the files each wrote in a launch on
    macm3: compiled Metal shaders, in the cache unbundled apps share and in
    each bundle's own; the WebKit caches of the web view apps; Chrome's
    compiled Metal shaders (its profile, with its GPU and HTTP caches, is the
    round's own); and the Cranpose app's pipeline cache. Removed before every
    first start."""
    cache = Path(subprocess.run(['getconf', 'DARWIN_USER_CACHE_DIR'], capture_output=True,
                                text=True).stdout.strip() or tempfile.gettempdir())
    library = Path.home() / 'Library'
    return [
        (cache, 'com.apple.metal'),
        (cache, 'dev.perfcompare.*'),
        (cache, 'com.apple.WebKit.*+perf_compare_*'),
        (cache, 'com.google.Chrome*'),
        (library / 'Caches', 'perf-compare*'),
        (library / 'Application Support', 'perf-compare*'),
        (library / 'WebKit', 'perf-compare*'),
    ]


def clear_app_state(profile):
    """Removes what the apps keep between launches, and Chrome's `profile`,
    so the next launch is an app's first after its install."""
    for root, pattern in app_state():
        for path in root.glob(pattern):
            if path.is_dir() and not path.is_symlink():
                shutil.rmtree(path, ignore_errors=True)
            else:
                path.unlink(missing_ok=True)
    shutil.rmtree(profile, ignore_errors=True)


# A leg whose frame rate is this many times off the median of the app's
# earlier legs was disturbed or drew something else: the app is measured once
# more, so the median of the three decides, and the window's picture is kept.
DISAGREEMENT = 1.5

# The screens every app draws.
SCREENS = ('gauntlet', 'wall', 'patchwork')
# The screens only the desktop apps draw: the patchwork's chat takes its
# tokens from a thread, which a page in a browser has not.
DESKTOP_SCREENS = ('patchwork',)

# The screens the release's app knows, one name a line, which `build_apps.sh
# release` writes beside it.
RELEASE_SCREENS = HERE / 'cranpose-app/target-release/screens.txt'

# What each app's legs are summarized by.
SUMMARY = ('fps', 'first_frame_s', 'cpu_ms_per_frame', 'cpu_cores', 'server_cores', 'other_cores', 'ram_mb', 'gpu_ram_mb', 'cpu_mhz',
           'gpu_mhz')

# Chrome, the engine Electron apps ship, in an app window of its own profile.
# Its title bar is part of the window size it is given.
CHROME_APP = [CHROME, '--user-data-dir={profile}', '--no-first-run', '--no-default-browser-check',
              '--enable-logging=stderr', '--window-size=1280,852',
              '--app={page}?tier={tier}&freeze={freeze}&scenario={scenario}&title={title}']

# Each app's command: `{scenario}`, `{tier}`, `{freeze}`, `{page}` and
# `{profile}` are filled in for the run.
APPS = {
    'cranpose': [HERE / 'cranpose-app/target/release/perf-compare',
                 '--scenario={scenario}', '--tier={tier}', '--freeze={freeze}'],
    # The latest release's, which `build_apps.sh release TAG` links in.
    'cranpose-release': [HERE / 'cranpose-app/target-release/release/perf-compare',
                         '--scenario={scenario}', '--tier={tier}', '--freeze={freeze}'],
    'egui': [HERE / 'egui-app/target/release/perf-compare-egui'],
    'slint': [HERE / 'slint-app/target/release/perf-compare-slint'],
    'iced': [HERE / 'iced-app/target/release/perf-compare-iced'],
    'gpui': [HERE / 'gpui-app/target/release/perf-compare-gpui'],
    'avalonia': [HERE / 'avalonia-app/bin/Release/net10.0/osx-arm64/publish/PerfAvalonia'],
    'swiftui': [HERE / 'swiftui-app/build/PerfSwiftUI.app/Contents/MacOS/PerfSwiftUI'],
    'appkit': [HERE / 'appkit-app/build/PerfAppKit.app/Contents/MacOS/PerfAppKit'],
    'flutter': [HERE / 'flutter-app/build/macos/Build/Products/Release/perf_flutter.app/Contents/MacOS/perf_flutter'],
    'compose': [HERE / 'compose-desktop-app/build/compose/binaries/main/app/PerfCompose.app/Contents/MacOS/PerfCompose'],
    'web': CHROME_APP,
    # The same page in Tauri, on the system's WKWebView.
    'tauri': [HERE / 'tauri-app/target/release/perf-compare-tauri', '--page={page}'],
    'dioxus': [HERE / 'dioxus-app/target/release/perf-compare-dioxus'],
    'xilem': [HERE / 'xilem-app/target/release/perf-compare-xilem'],
    # Rune and BUI start from a bundle `build_apps.sh` puts around each: their
    # programs open no window when a process outside the login session, as
    # the nightly's runner is, starts them directly.
    'rune': [HERE / 'rune-app/build/perf-compare-rune.app/Contents/MacOS/perf-compare-rune'],
    'bui': [HERE / 'bui-app/build/perf-compare-bui.app/Contents/MacOS/perf-compare-bui'],
    'ferro': [HERE / 'ferro-app/target/release/perf-compare-ferro'],
    'zgui': [HERE / 'zgui-app/target/release/perf-compare-zgui'],
    'freya': [HERE / 'freya-app/target/release/perf-compare-freya'],
    'vizia': [HERE / 'vizia-app/target/release/perf-compare-vizia'],
    'makepad': [HERE / 'makepad-app/build/perf-compare-makepad.app/Contents/MacOS/perf-compare-makepad'],
    'floem': [HERE / 'floem-app/target/release/perf-compare-floem'],
    'electron': [HERE / 'electron-app/build/PerfElectron-darwin-arm64/PerfElectron.app/Contents/MacOS/PerfElectron',
                 '--user-data-dir={profile}', '--enable-logging=stderr',
                 '--page={page}?tier={tier}&freeze={freeze}&scenario={scenario}&title={title}'],
    'fyne': [HERE / 'fyne-app/build/perf-compare-fyne'],
}


# The apps whose program loads libraries from its own directory, which an
# install puts there with it: a .NET publish.
INSTALLED_WITH_DIRECTORY = {'avalonia'}


def install_source(name):
    executable = Path(APPS[name][0])
    for parent in executable.parents:
        if parent.suffix == '.app':
            return parent
    return executable.parent if name in INSTALLED_WITH_DIRECTORY else executable


def app_bytes(name, browser):
    if browser:
        return artifact_bytes(browser / name)
    if name == 'makepad':
        return artifact_bytes(install_source(name))
    # The native harness supplies these loose resources beside the installed app.
    size = sum(file.stat().st_size for file in FONTS.glob('*.ttf'))
    size += sum((CHAT_ASSETS / file).stat().st_size for file in ('spin.gif', 'progress.svg'))
    if name in ('web', 'tauri', 'electron'):
        size += artifact_bytes(HERE / 'web-app/www')
    if name != 'web':
        size += artifact_bytes(install_source(name))
    return size


def fresh_install(name, stage, label):
    """`name`'s program installed as an install of a new build leaves it, and
    the path to launch. macOS checks a program the first time it runs: on
    macm3 a 12 MB program reached its `main` 270 to 280 ms after its launch
    when macOS never ran it, 97 to 100 ms after when it ran a copy of it
    before, 2 to 9 ms after when it ran that file before (24 MB: 380, 140 and
    9 ms; 3 MB: 214, 80 and 8 ms). It checks a library the same way: a
    program loading a never-run 12 MB library reached its `main` 312 to 337
    ms after its launch, 206 to 224 ms with a library it ran before. The
    install copies the app's bundle, or its directory where its libraries lie
    beside it, and signs its program and every library in it again with code
    hashes macOS never ran. Without the new signatures only the apps rebuilt
    since an earlier run paid the check of new code, Cranpose's every night,
    and no app paid it for libraries it did not rebuild."""
    executable = Path(APPS[name][0])
    installed = install_source(name)
    bundle = installed.suffix == '.app'
    target = stage / 'installs' / label / installed.name
    target.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(['ditto', str(installed), str(target)], check=True)
    program = target / executable.relative_to(installed) if installed != executable else target
    for code in code_files(target):
        if code != program:
            sign_anew(code)
    # A bundle's signature covers its program and its resources.
    sign_anew(target if bundle else program)
    return str(program)


# Mach-O file types a signature covers: a program, a library and a bundle.
CODE_FILE_TYPES = {2, 6, 8}


def code_files(root):
    """The programs and libraries at or under `root`, the deepest first: a
    bundle's signature records the code inside it, so that code is signed
    before it."""
    paths = [root] if root.is_file() else [path for path in root.rglob('*') if path.is_file()]
    return sorted((path for path in paths if not path.is_symlink() and is_code(path)),
                  key=lambda path: len(path.parts), reverse=True)


def is_code(path):
    """Whether `path` is a 64-bit Mach-O program, library or bundle, or a
    universal file of them."""
    with path.open('rb') as file:
        head = file.read(16)
    if head[:4] == b'\xcf\xfa\xed\xfe':
        return int.from_bytes(head[12:16], 'little') in CODE_FILE_TYPES
    # A universal file lists a few architectures; a Java class file, which
    # starts the same, has its version there.
    return head[:4] == b'\xca\xfe\xba\xbe' and 0 < int.from_bytes(head[4:8], 'big') < 16


# macOS checks each new program in one queue, behind every program written
# on the machine. On macm3 the programs of a build held a new 12 MB program
# 0.7 to 3.1 s before its `main`, against 0.16 to 0.26 s on a quiet machine.
# A new tiny program that starts within `CHECKED_IN_S` finds the queue empty.
CHECKED_IN_S = 0.4
CHECK_QUEUE_WAIT_S = 120.0


def wait_for_program_checks(stage):
    """Starts new tiny programs until macOS checks one at once, for up to
    `CHECK_QUEUE_WAIT_S`, and the seconds it waited. A first start waits in
    the queue otherwise, and the round's first app waits behind the build
    the run began with: in 5 of 12 nightly runs Cranpose's first frame came
    0.88 to 1.07 s after its launch instead of 0.62 to 0.74 s."""
    folder = stage / 'probes'
    stub = folder / 'probe'
    if not stub.exists():
        folder.mkdir(parents=True, exist_ok=True)
        subprocess.run(['cc', '-x', 'c', '-o', str(stub), '-'], input='int main(void) { return 0; }\n', text=True,
                       check=True)
    began = time.monotonic()
    while True:
        probe = Path(tempfile.mkdtemp(dir=folder)) / 'probe'
        subprocess.run(['ditto', str(stub), str(probe)], check=True)
        sign_anew(probe)
        launched = time.monotonic()
        subprocess.run([str(probe)], check=True)
        if time.monotonic() - launched < CHECKED_IN_S or launched - began > CHECK_QUEUE_WAIT_S:
            return round(time.monotonic() - began, 1)
        time.sleep(1)


def sign_anew(path):
    """Signs the program or bundle at `path` again, ad hoc, with a code hash
    no signature had before, as a new build of the app has. It keeps its name,
    its entitlements and its runtime flags: its designated requirement, which
    its name satisfies, also names a random code hash."""
    details = subprocess.run(['codesign', '-dv', str(path)], capture_output=True, text=True, check=True).stderr
    name = next(line.split('=', 1)[1] for line in details.splitlines() if line.startswith('Identifier='))
    requirement = f'designated => identifier "{name}" or cdhash H"{os.urandom(20).hex()}"'
    subprocess.run(['codesign', '--force', '--sign', '-', '--identifier', name, f'-r={requirement}',
                    '--preserve-metadata=entitlements,flags,runtime', str(path)], check=True, capture_output=True)


def serve_page():
    """Serves the web page, and the font files under `fonts/` and the chat's
    pictures under `chat-assets/` beside it, on a free local port for the
    whole run."""
    return BrowserServer(HERE / 'web-app/www', isolate=False,
                         aliases={'/fonts/': FONTS, '/chat-assets/': CHAT_ASSETS})


# The services a WKWebView runs its page in. launchd starts them, outside the
# app's process tree, for the app that asked.
WEBKIT_SERVICE = 'com.apple.WebKit.'
# The window server composites every window, and renders the layer trees
# SwiftUI, AppKit and WebKit hand it; a Metal app hands it one surface.
WINDOW_SERVER = '/WindowServer'


def seconds(clock):
    """`ps` time, `[[days-]hours:]minutes:seconds`, in seconds."""
    days, _, rest = clock.rpartition('-')
    total = 0.0
    for part in rest.split(':'):
        total = total * 60 + float(part)
    return total + (int(days) * 86_400 if days else 0)


def processes():
    """Every process: its parent, its CPU seconds, how long ago it started and
    its command."""
    table = subprocess.run(['ps', '-A', '-o', 'pid=,ppid=,time=,etime=,comm='], capture_output=True,
                           text=True, check=True).stdout
    found = {}
    for line in table.splitlines():
        pid, ppid, clock, elapsed, command = line.split(None, 4)
        found[int(pid)] = (int(ppid), seconds(clock), seconds(elapsed), command)
    return found


def tree(root, table, age):
    """`root`, every process below it, and the WebKit services started in the
    `age` seconds since the app started, which do a WKWebView's work."""
    children = {}
    for pid, (ppid, *_) in table.items():
        children.setdefault(ppid, []).append(pid)
    services = [pid for pid, (_, _, elapsed, command) in table.items()
                if WEBKIT_SERVICE in command and elapsed <= age]
    found, pending = set(), [root, *services]
    while pending:
        pid = pending.pop()
        if pid not in found:
            found.add(pid)
            pending.extend(children.get(pid, []))
    return found


MB = 1024 * 1024


def memory(pids, stage):
    """What the app's processes hold in memory, as macOS counts a process's
    footprint, and the part of it that is the GPU's: Metal's buffers and
    textures (`IOAccelerator`) and the surfaces the window server composites
    (`IOSurface`). `memory_parts` names each category of a megabyte and more
    with its regions: a window image more or less is a region of `IOSurface`."""
    out = stage / 'footprint.json'
    targets = [part for pid in sorted(pids) for part in ('-p', str(pid))]
    subprocess.run(['footprint', '-f', 'bytes', '-j', str(out), *targets], capture_output=True,
                   check=True, timeout=60)
    report = json.loads(out.read_text())
    held = {category: values['dirty'] + values['swapped'] for category, values in report['summary'].items()}
    graphics = sum(size for category, size in held.items()
                   if category.startswith(('IOAccelerator', 'IOSurface')) or '(graphics)' in category)
    parts = {category: {'mb': round(size / MB, 1), 'regions': report['summary'][category]['regions']}
             for category, size in sorted(held.items(), key=lambda part: -part[1]) if size >= MB}
    return {'ram_mb': round(report['total footprint'] / MB, 1), 'gpu_ram_mb': round(graphics / MB, 1),
            'memory_parts': parts}


class Clocks:
    """The performance cores' and the GPU's clocks over a window, as `macmon`
    reads them from the chip's own counters without root. Without `macmon`
    the run has no clocks."""

    def __init__(self):
        self.started = time.monotonic()
        self._stopped = False
        self._cleanup = None
        self.process = subprocess.Popen(
            [MACMON, 'pipe', '-i', str(CLOCK_INTERVAL_MS)], stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, text=True, start_new_session=True) if MACMON else None
        if self.process is not None:
            self._cleanup = run_cleanup.register(self._kill)

    def _kill(self):
        if self._stopped:
            return
        self._stopped = True
        run_cleanup.unregister(self._cleanup)
        self._cleanup = None
        if self.process is not None:
            run_cleanup.kill_process_group(self.process, timeout_s=5.0)
            if self.process.stdout is not None:
                self.process.stdout.close()

    def stop(self):
        """The mean clocks, and each sample's clocks by the monotonic time it
        ended at: one every `CLOCK_INTERVAL_MS` from the start."""
        if not self.process or getattr(self, '_stopped', False):
            return {}, []
        self._stopped = True
        run_cleanup.unregister(getattr(self, '_cleanup', None))
        self._cleanup = None
        pid = getattr(self.process, 'pid', None)
        if isinstance(pid, int):
            try:
                os.killpg(pid, signal.SIGTERM)
            except OSError:
                self.process.terminate()
        else:
            self.process.terminate()
        try:
            output, _ = self.process.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            run_cleanup.kill_process_group(self.process, timeout_s=2.0)
            output = ''
        # Stopped, `macmon` may leave its last line unfinished: only the lines
        # it ended are samples.
        samples = [json.loads(line) for line in output.split('\n')[:-1] if line.startswith('{')]
        if not samples:
            return {}, []
        timed = [(self.started + (index + 1) * CLOCK_INTERVAL_MS / 1000, sample['pcpu_freq_mhz'],
                  sample['gpu_freq_mhz']) for index, sample in enumerate(samples)]
        return {'cpu_mhz': round(statistics.mean(sample['pcpu_freq_mhz'] for sample in samples)),
                'gpu_mhz': round(statistics.mean(sample['gpu_freq_mhz'] for sample in samples))}, timed


# macOS only: the harness measures there, and its tests also run on Linux.
LIBPROC = ctypes.CDLL('/usr/lib/libproc.dylib') if sys.platform == 'darwin' else None
# `proc_pid_rusage`'s first flavour: CPU times in Mach ticks and the footprint.
RUSAGE_INFO_V0 = 0


class RusageInfoV0(ctypes.Structure):
    _fields_ = [('uuid', ctypes.c_uint8 * 16), ('user_time', ctypes.c_uint64), ('system_time', ctypes.c_uint64),
                ('pkg_idle_wkups', ctypes.c_uint64), ('interrupt_wkups', ctypes.c_uint64),
                ('pageins', ctypes.c_uint64), ('wired_size', ctypes.c_uint64), ('resident_size', ctypes.c_uint64),
                ('phys_footprint', ctypes.c_uint64), ('proc_start_abstime', ctypes.c_uint64),
                ('proc_exit_abstime', ctypes.c_uint64)]


class MachTimebase(ctypes.Structure):
    _fields_ = [('numerator', ctypes.c_uint32), ('denominator', ctypes.c_uint32)]


TIMEBASE = MachTimebase()
if sys.platform == 'darwin':
    ctypes.CDLL(None).mach_timebase_info(ctypes.byref(TIMEBASE))
# Seconds a Mach tick lasts; nothing reads it off macOS.
TICK_S = TIMEBASE.numerator / max(TIMEBASE.denominator, 1) / 1e9
# How often `Usage` reads the app's processes.
USAGE_INTERVAL_S = 0.5


def child_pids(pid):
    """The processes `pid` started, through libproc: no process is started."""
    buffer = (ctypes.c_int * 1024)()
    count = LIBPROC.proc_listchildpids(pid, buffer, ctypes.sizeof(buffer))
    return list(buffer[:max(count, 0)])


def webkit_services():
    """Every WebKit service process, by its name, through libproc."""
    buffer = (ctypes.c_int * 8192)()
    name = ctypes.create_string_buffer(256)
    found = set()
    for pid in buffer[:max(LIBPROC.proc_listallpids(buffer, ctypes.sizeof(buffer)), 0)]:
        if LIBPROC.proc_name(pid, name, ctypes.sizeof(name)) > 0 and \
                name.value.decode(errors='replace').startswith(WEBKIT_SERVICE):
            found.add(pid)
    return found


def own_usage(pid):
    """The CPU seconds a process of this user spent and the footprint it holds,
    or None for one that ended."""
    info = RusageInfoV0()
    if LIBPROC.proc_pid_rusage(pid, RUSAGE_INFO_V0, ctypes.byref(info)) != 0:
        return None
    return (info.user_time + info.system_time) * TICK_S, info.phys_footprint


class Usage:
    """The app's processes every `USAGE_INTERVAL_S` of its run: the CPU they
    and the window server spent, and the footprint they hold. The app's are
    read through libproc; the window server's, which runs as another user,
    through one `ps` of it. A sample costs about 5 ms of one core on a Mac
    with 2,200 processes, which counts toward the other processes, never the
    app's: `ps -A` there takes 110 ms."""

    def __init__(self, root, server, launched):
        self.root = root
        self.server = server
        # The WebKit services that ran before the launch are not the app's.
        self.earlier_services = webkit_services()
        # At the launch the app's processes had spent nothing.
        self.taken = [(launched, self.server_cpu(), 0)]
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def pids(self):
        found, pending = set(), [self.root, *(webkit_services() - self.earlier_services)]
        while pending:
            pid = pending.pop()
            if pid not in found:
                found.add(pid)
                pending.extend(child_pids(pid))
        return found

    def server_cpu(self):
        if not self.server:
            return 0.0
        spent = subprocess.run(['ps', '-o', 'time=', '-p', str(self.server)], capture_output=True,
                               text=True).stdout.strip()
        return seconds(spent) if spent else 0.0

    def run(self):
        while not self.stopped.wait(USAGE_INTERVAL_S):
            usage = [found for pid in self.pids() if (found := own_usage(pid))]
            self.taken.append((time.monotonic(), sum(cpu for cpu, _ in usage) + self.server_cpu(),
                               sum(footprint for _, footprint in usage)))

    def stop(self):
        self.stopped.set()
        self.thread.join(timeout=5)
        return self.taken


def run_samples(taken, clocks, launched, times):
    """The run at each of `Usage`'s samples since the launch: the cores the app
    and the window server kept busy, their CPU per frame presented in the
    interval, the app's footprint, and the clocks `macmon` read last. The
    first interval starts at the launch, before the app spent anything."""
    samples = {'t_ms': [], 'cores': [], 'cpu_ms_per_frame': [], 'ram_mb': [], 'cpu_mhz': [], 'gpu_mhz': []}
    for (earlier, spent_before, _), (later, spent, footprint) in zip(taken, taken[1:]):
        span = later - earlier
        if span <= 0:
            continue
        # A process that ended takes its CPU with it.
        cpu = max(0.0, spent - spent_before)
        shown = sum(1 for time in times if earlier < time <= later)
        clock = next((sample for sample in reversed(clocks) if sample[0] <= later), None)
        samples['t_ms'].append(round((later - launched) * 1000))
        samples['cores'].append(round(cpu / span, 3))
        samples['cpu_ms_per_frame'].append(round(cpu * 1000 / shown, 2) if shown else None)
        samples['ram_mb'].append(round(footprint / MB, 1))
        samples['cpu_mhz'].append(round(clock[1]) if clock else None)
        samples['gpu_mhz'].append(round(clock[2]) if clock else None)
    return samples


def wait_for(log, text, timeout):
    """Waits until the app's output holds `text`."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if log.exists() and text in log.read_text(errors='replace'):
            return
        time.sleep(0.1)
    raise RuntimeError(f'{log.name}: no "{text}" within {timeout} s')


def current_framecount():
    """Builds `FrameCount.app` again when its source changed since the
    installed build: its signature keeps the Screen Recording grant."""
    built = FRAMECOUNT / 'Contents/Resources/source-sha256'
    source = hashlib.sha256(FRAMECOUNT_SOURCE.read_bytes()).hexdigest()
    if not built.exists() or built.read_text().strip() != source:
        subprocess.run(['sh', str(HERE / 'framecount/build.sh'), str(FRAMECOUNT.parent)], check=True)


# The display the harness is calibrated for: the window server drives it at
# 60 Hz, awake, with 2x windows. A display link ticks at the mode's rate while
# the window server drives the display; the harness asks for ticks at this
# share of it, with no gap longer than `LINK_MAX_GAP_MS`.
EXPECTED_REFRESH_HZ = 60.0
EXPECTED_SCALE = 2.0
LINK_MIN_SHARE = 0.97
LINK_MAX_GAP_MS = 60.0
# How long `display_state` counts display link ticks.
LINK_SECONDS = 2.0


def display_problems(state):
    """Why a display state from `FrameCount.app --display`, or from a leg's
    capture, is not the state a run is calibrated for, as sentences; none when
    it is. The main display is the one every app's window opens on."""
    main = next((display for display in state.get('displays', []) if display.get('main')), None)
    if main is None:
        return ['the window server has no main display']
    problems = []
    if not state.get('on_console', True):
        problems.append('the login session is not on the console')
    if state.get('screen_locked'):
        problems.append('the screen is locked')
    if not main.get('active') or main.get('asleep'):
        problems.append(f'the main display {main["id"]} is {"asleep" if main.get("asleep") else "not active"}')
    if abs(main.get('refresh_hz', 0) - EXPECTED_REFRESH_HZ) > 0.5:
        problems.append(f'the main display runs at {main.get("refresh_hz")} Hz, not {EXPECTED_REFRESH_HZ:.0f}')
    if main.get('scale') != EXPECTED_SCALE:
        problems.append(f'the main display draws windows at {main.get("scale")}x, not {EXPECTED_SCALE:.0f}x')
    link = state.get('link', {})
    nominal = link.get('nominal_hz', 0)
    if nominal and link.get('hz', 0) < LINK_MIN_SHARE * nominal:
        problems.append(f'its display link ticked {link.get("hz", 0):.1f} times a second, '
                        f'not the {nominal:.0f} its mode asks for')
    elif link.get('max_gap_ms', 0) > LINK_MAX_GAP_MS:
        problems.append(f'its display link stopped for {link["max_gap_ms"]:.0f} ms')
    if not nominal:
        problems.append('the main display has no display link')
    return problems


# How long the cover may take to show above the owner's windows.
COVER_TIMEOUT_S = 20.0


def _open_framecount(arguments):
    """Starts `FrameCount.app` behind the app in front: one opened to the
    front right after the app under test can take the front from it."""
    command = ['open', '-g', '-W', '-n', str(FRAMECOUNT), '--args', *arguments]
    return command, subprocess.Popen(command, start_new_session=True)


def _run_framecount(arguments, out, timeout):
    command, process = _open_framecount(arguments)
    token = run_cleanup.register(lambda: run_cleanup.kill_process_group(process, match_patterns=(str(out),)))
    try:
        status = process.wait(timeout=timeout)
        if status != 0:
            raise subprocess.CalledProcessError(status, command)
    except BaseException:
        run_cleanup.kill_process_group(process, match_patterns=(str(out),))
        raise
    finally:
        run_cleanup.unregister(token)


@contextlib.contextmanager
def covered_display(stage):
    """Keeps one still window of `FrameCount.app` over every window open on
    the main display, so that nothing drawn by the owner's apps moves there.
    An app started inside opens above it. It ends with this process too."""
    out = stage / 'cover.json'
    out.unlink(missing_ok=True)
    _, process = _open_framecount(['--cover', str(os.getpid()), '--out', str(out)])
    token = run_cleanup.register(lambda: run_cleanup.kill_process_group(process, match_patterns=(str(out),)))
    try:
        deadline = time.monotonic() + COVER_TIMEOUT_S
        while not out.exists():
            if process.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError('FrameCount did not cover the display')
            time.sleep(0.05)
        if error := json.loads(out.read_text()).get('error'):
            raise RuntimeError(f'FrameCount: {error}')
        yield
    finally:
        run_cleanup.kill_process_group(process, match_patterns=(str(out),))
        run_cleanup.unregister(token)


def display_state(stage, label):
    """The window server's displays and the ticks of the main display's link,
    asked of `FrameCount.app` through `open`, the way a capture is."""
    out = stage / f'display-{label}.json'
    out.unlink(missing_ok=True)
    _run_framecount(['--display', str(out), '--link-seconds', str(LINK_SECONDS)], out, timeout=60)
    if not out.exists():
        raise RuntimeError('FrameCount wrote no display state')
    state = json.loads(out.read_text())
    if 'error' in state:
        raise RuntimeError(f'FrameCount: {state["error"]}')
    return state


# Frames a second the window server may composite the display for while nothing
# but a window that never changes is on it. The display's own clock and the
# cursor leave it near 2 on macm3's television; a video, an animated wallpaper
# or another app's window moving on the display raises it to the rate of that
# movement.
AMBIENT_MAX_FPS = 5.0
AMBIENT_SECONDS = 3.0
# How many times the ambient rate is read before the display counts as moving.
# A notification that slides in or the Dock's animation moves the display for
# a second or two; a video or an animated wallpaper moves it in every read.
AMBIENT_READS = 3


def ambient_fps(stage, label):
    """How often the window server composited the main display, in
    `AMBIENT_SECONDS`, for a window that never changes: the rate at which
    something other than an app moves on it. Every frame an app is counted
    from is a composite of the display, so the count is only the app's where
    this is near zero (and the window server's share of an app's CPU is too)."""
    out = stage / f'ambient-{label}.json'
    out.unlink(missing_ok=True)
    _run_framecount(['--ambient', str(out), '--seconds', str(AMBIENT_SECONDS)], out, timeout=60)
    if not out.exists():
        raise RuntimeError('FrameCount wrote no ambient rate')
    result = json.loads(out.read_text())
    if 'error' in result:
        raise RuntimeError(f'FrameCount: {result["error"]}')
    return round(result['fps'], 1)


def quiet_problem(fps):
    """Why `fps` composites a second of a window that never changes is not
    the quiet a run is calibrated for; None when it is."""
    if fps > AMBIENT_MAX_FPS:
        return (f'something moves on the display: the window server composited it {fps} times a second for '
                f'a window that never changes, not {AMBIENT_MAX_FPS:.0f} or fewer, and would for every app\'s '
                f'window')
    return None


def ambient_reads(stage, label):
    """The ambient rate, read again while it is above `AMBIENT_MAX_FPS`, up
    to `AMBIENT_READS` times."""
    reads = []
    while len(reads) < AMBIENT_READS:
        reads.append(ambient_fps(stage, f'{label}-{len(reads) + 1}'))
        if quiet_problem(reads[-1]) is None:
            break
    return reads


def observe_display(stage, label):
    """The display state with the rates at which the window server composited
    the display for a window that never changes, and every reason that is not
    the state a run is calibrated for."""
    state = display_state(stage, label)
    problems = display_problems(state)
    with covered_display(stage):
        state['ambient_fps'] = ambient_reads(stage, label)
    if problem := quiet_problem(min(state['ambient_fps'])):
        problems.append(problem)
    return state, problems


def refusal(problems):
    """What a run says when it will not measure, or will not publish."""
    return 'the display is not in the state the gauntlet is calibrated for: ' + '; '.join(problems)


class NoWindow(RuntimeError):
    """FrameCount saw no window of the process by the time it was given."""


def framecount(pid, out, *arguments):
    """Runs `FrameCount.app` on the process's window, through `open` so its
    Screen Recording permission applies."""
    _run_framecount(['--pid', str(pid), *arguments], out, timeout=120)
    if out.suffix == '.json':
        result = json.loads(out.read_text())
        if 'error' in result:
            failure = NoWindow if result['error'].endswith(' shows no window') else RuntimeError
            raise failure(f'FrameCount: {result["error"]}')
        if hiding := result.get('hidden_by'):
            raise RuntimeError(f'the window of process {pid} lay hidden under {", ".join(hiding)}')
        return result
    if not out.exists():
        raise RuntimeError(f'FrameCount wrote no {out.name}')
    return out


def check_page(name, page, run_s):
    """Fails the leg of `name` whose page logged an uncaught error in its
    `run_s` second run, however many frames it drew."""
    if failure := page_failure(page):
        raise RuntimeError(f'{name} failed in its {run_s:.0f} s run; its page failed: {failure}')


def page_failure(page):
    """The first uncaught error a page's `record` holds, a Rust panic's among
    them, however many console errors came before it; None for no page or
    none."""
    fatal = (page or {}).get('fatal')
    return fatal[1] if fatal else None


def last_words(lines):
    """What an app's log says of its end: a panic with its message, which
    the hint about backtraces follows and would hide, or else its last line."""
    if not lines:
        return ', logged nothing'
    panic = next((at for at, line in enumerate(lines) if 'panicked at' in line), None)
    if panic is None:
        return f', last log line: {lines[-1][:160]}'
    message = [line for line in lines[panic + 1:] if not line.startswith('note: run with')]
    return f', panic: {" ".join(message)[:300]}'


class App:
    """One app running in its window until `stop`. An app in a bundle starts
    through `open`, as Launch Services starts apps: the JVM, for one, opens
    no window from outside the login session, and an app it starts comes to
    the front."""

    def __init__(self, name, args, freeze, work, server, stage, label=None, profile=None, program=None):
        tier = args.tier
        self.name = name
        self.work = work
        self.log = stage / f'{label or name}.log'
        profile = profile or stage / f'chrome-profile-{label or name}'
        # In the browser every app is the same Chrome, opened on its own page.
        template, page = (CHROME_APP, f'{server.base}/{name}/index.html') if args.browser else \
            (APPS[name], f'{server.base}/index.html')
        title = versions.window_title(name, args.scenario, tier)
        values = {'scenario': args.scenario, 'tier': tier, 'freeze': freeze, 'page': page,
                  'profile': profile, 'title': urllib.parse.quote(title)}
        command = [str(part).format(**values) for part in template]
        if program:
            command[0] = program
        variables = {'PERF_SCENARIO': args.scenario, 'PERF_TIER': str(tier), 'PERF_FREEZE': str(freeze),
                     'PERF_TITLE': title, 'PERF_FONTS': str(stage / 'fonts'), 'PERF_CHAT': str(stage / 'chat-assets')}
        executable, arguments = command[0], command[1:]
        self.log.write_text('')
        self.started = time.monotonic()
        self.profile = None
        self.pid = None
        self._match_patterns = []
        self._ended = False
        self._cleanup = None
        if '.app/Contents/MacOS/' not in executable:
            with self.log.open('w') as output:
                self.process = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT,
                                                env=dict(os.environ, **variables), start_new_session=True)
            self.pid = self.process.pid
            if any(part.startswith('--user-data-dir=') for part in arguments):
                self.profile = f'--user-data-dir={profile}'
                self._match_patterns.append(self.profile)
            self._cleanup = run_cleanup.register(self.end)
            return
        bundle = executable.split('.app/Contents/MacOS/')[0] + '.app'
        environment = [part for key, value in variables.items() for part in ('--env', f'{key}={value}')]
        chrome = executable == CHROME
        self.profile = f'--user-data-dir={profile}' if chrome else None
        pattern = self.profile or executable
        if self.profile:
            self._match_patterns.append(self.profile)
        elif str(stage) in executable:
            self._match_patterns.append(executable)
        self.process = subprocess.Popen(['open', '-n', '-W', *environment, '--stdout', str(self.log),
                                         '--stderr', str(self.log), bundle, '--args', *arguments],
                                        start_new_session=True)
        self._cleanup = run_cleanup.register(self.end)
        # Chrome's helpers share its path's start, and the user's own Chrome
        # its path: this launch's Chrome is the oldest process of its profile.
        # Every process of an earlier launch on the profile has ended: `end`
        # waits for them.
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline:
                found = subprocess.run(['pgrep', '-o' if chrome else '-n', '-f', '--', pattern], capture_output=True,
                                       text=True).stdout.split()
                if found:
                    self.pid = int(found[0])
                    return
                time.sleep(0.1)
            raise RuntimeError(f'{name}: no process for {pattern}')
        except BaseException:
            self.end()
            raise

    def state(self):
        """Whether the app still runs, whether it drew, and the last line it
        logged: what a leg that failed says beside its failure."""
        running = 'the app was still running' if self.running() else 'the app had ended'
        lines = self.lines()
        drew = 'drew a first frame' if any('PERF first_frame' in line for line in lines) else 'drew no frame yet'
        return f'{running}, {drew}{last_words(lines)}'

    def running(self):
        """Whether the app runs. A child that ended keeps its pid until it is
        reaped, so its exit status decides first; an app `open` started
        ends with the `open` that waits for it."""
        if self.process.poll() is not None:
            return False
        try:
            os.kill(self.pid, 0)
        except OSError:
            return False
        return True

    def lines(self):
        return [line.strip() for line in self.log.read_text(errors='replace').splitlines() if line.strip()]

    def healthy(self):
        """Whether the app still runs and has not panicked: a leg counts only
        such an app, and one that shows no window by the end of its span is
        then still starting."""
        return self.running() and not any('panicked at' in line for line in self.lines())

    def stop(self):
        """Ends the app and keeps its output beside the results."""
        self.end()
        if self.log.exists():
            shutil.copy(self.log, self.work / self.log.name)

    def end(self):
        """Ends the app: its process group, any bundle process `open` started,
        and every process of its profile, which the round's next launch must
        not find."""
        if self._ended:
            return
        self._ended = True
        run_cleanup.unregister(self._cleanup)
        self._cleanup = None
        extra_pids = (self.pid,) if self.pid is not None and self.pid != self.process.pid else ()
        run_cleanup.kill_process_group(
            self.process, extra_pids=extra_pids, match_patterns=self._match_patterns,
        )


CHROME_WARM_UP_S = 5.0


def warm_chrome(args, server, stage):
    """Opens Chrome for `CHROME_WARM_UP_S` on a throwaway profile and on no
    app's page. On macm3 a run's first Chrome launch spent up to a second of
    its GPU process on Chrome's own drawing before its page's first paint."""
    chrome = App('chrome-warm-up', args, 0, stage, server, stage)
    try:
        time.sleep(CHROME_WARM_UP_S)
    finally:
        chrome.end()


def disagrees(fps, earlier):
    """Whether `fps` is more than `DISAGREEMENT` times off the median of the
    app's earlier legs' rates."""
    if not earlier:
        return False
    reference = statistics.median(earlier)
    return max(fps, reference) > DISAGREEMENT * min(fps, reference)


def measure(name, args, work, server, stage, label, earlier, profile, program, context):
    """One launch, measured from its start for `--run` seconds: every frame
    its window presented in each second, the CPU the app and every process it
    started spent, the clocks the chip ran at and the memory the app held at
    the end. Nothing is left out: the launch, the first frame and the first
    seconds count as the rest of the run does. The frames, the app's output
    and, for a rate that disagrees with the app's `earlier` legs, the window's
    picture are kept under `label`. Chrome runs on `profile`. What the
    machine read of the launch, or why it could not, is kept with the round's
    `context` in `LABEL-readings.json`, from which `--replay` accounts for
    the leg again."""
    work.mkdir(parents=True, exist_ok=True)
    kept = work / f'{label}-readings.json'
    try:
        with covered_display(stage):
            readings = read_leg(name, args, work, server, stage, label, earlier, profile, program)
    except (RuntimeError, subprocess.SubprocessError) as failure:
        kept.write_text(json.dumps({'label': label, 'context': context, 'ended': time.monotonic(),
                                    'error': str(failure)}))
        raise
    readings.update(label=label, context=context)
    kept.write_text(json.dumps(readings))
    return account(readings, work)


def read_leg(name, args, work, server, stage, label, earlier, profile, program):
    """What the machine reads of one launch of `name`: the CPU of every
    process that spent any in it, before and after it, the app's usage and
    the chip's clocks through it, the app's memory at its end, what the page
    said and the frames FrameCount counted, kept in `work` as
    `LABEL-frames.json`."""
    # Every process's CPU before the launch: the app's processes start at
    # zero, so what they hold at the end is the run's.
    before = processes()
    since = server.mark()
    launched = time.monotonic()
    app = App(name, args, 0, work, server, stage, label, profile, program)
    clocks = None
    usage = None
    try:
        clocks = Clocks()
        server_pid = next((pid for pid, (_, _, _, command) in before.items() if command.endswith(WINDOW_SERVER)),
                          None)
        usage = Usage(app.pid, server_pid, launched)
        out = stage / f'{label}-frames.json'
        try:
            frames = framecount(app.pid, out, '--until', f'{launched + args.run:.3f}', '--out', str(out))
        except NoWindow as failure:
            # An app still starting at the end of its span is a slow start:
            # its leg counts no frame.
            if not app.healthy():
                raise RuntimeError(f'{failure}; {app.state()}') from failure
            frames = None
        # An app that ended or panicked in its span failed, with its last
        # words, whatever its window showed.
        if not app.healthy():
            raise RuntimeError(f'{name} ended or panicked in its {args.run:.0f} s run; {app.state()}')
        if server is not None:
            server.hear_renderer_end(app.lines())
        after, ended = processes(), time.monotonic()
        taken = usage.stop()
        clocked, clock_samples = clocks.stop()
        page, pictured = server.page_record(since, launched, ended), server.first_frame_at(since)
        # A page that logged its first frame and showed no picture has none.
        logged = 'PERF first_frame' in app.log.read_text(errors='replace') and (page is None or pictured is not None)
        mine = tree(app.pid, after, ended - app.started + 1)
        held = memory(mine, stage)
        if frames is not None:
            shutil.copy(out, work / out.name)
        shown = sum(1 for time in frames['times'] if launched <= time < launched + args.run) if frames else 0
        if logged and frames and disagrees(shown / args.run, earlier):
            screenshot = stage / f'{label}.png'
            framecount(app.pid, screenshot, '--screenshot', str(screenshot))
            shutil.copy(screenshot, work / screenshot.name)
    finally:
        if usage is not None:
            usage.stop()
        if clocks is not None:
            clocks.stop()
        app.stop()
    # A process that spent nothing in the run adds nothing to any share.
    moved = {pid: cpu for pid, (_, cpu, _, _) in after.items() if pid not in before or before[pid][1] != cpu}
    return {'name': name, 'run_s': args.run, 'launched': launched, 'ended': ended, 'first_frame_logged': logged,
            'first_frame_heard': pictured,
            'frames': out.name if frames is not None else None,
            'cpu_before': {pid: before[pid][1] for pid in moved if pid in before}, 'cpu_after': moved,
            'window_server': [pid for pid, (_, _, _, command) in after.items() if command.endswith(WINDOW_SERVER)],
            'mine': sorted(mine), 'usage': taken, 'clocks': clocked, 'clock_samples': clock_samples,
            'memory': held, 'page': page}


def account(readings, folder):
    """The leg `readings` of `read_leg` say, with the frames they name in
    `folder`: the frames and what they say of the launch, the cores the app,
    the window server and every other process kept busy, the samples through
    the run and the memory at its end. Reads nothing of the machine."""
    name, run_s, launched, ended = readings['name'], readings['run_s'], readings['launched'], readings['ended']
    frames = json.loads((folder / readings['frames']).read_text()) if readings['frames'] else None
    times, counted = frame_stats(frames, launched, run_s, readings['first_frame_heard'],
                                 readings['first_frame_logged'])
    page = readings['page']
    check_page(name, page, run_s)
    fps = len(times) / run_s
    # Readings read back from a file key their processes by text.
    before = {int(pid): cpu for pid, cpu in readings['cpu_before'].items()}
    after = {int(pid): cpu for pid, cpu in readings['cpu_after'].items()}
    mine, window_server = set(readings['mine']), set(readings['window_server'])
    # What every other process spent in the run, FrameCount's capture
    # included, tells a run that something else disturbed; a process that
    # ended within the run counts for neither.
    wall = ended - launched
    spent = {pid: cpu - before.get(pid, 0.0) for pid, cpu in after.items()}
    # A process the readings leave out spent nothing in the run, the window
    # server too.
    server_cores = sum(value for pid, value in spent.items() if pid in window_server) / wall
    # The window server's work counts toward the app in front: its layers
    # are what the window server renders.
    cores = sum(value for pid, value in spent.items() if pid in mine) / wall + server_cores
    others = sum(value for pid, value in spent.items() if pid not in mine and pid not in window_server) / wall
    return {**counted, 'cpu_cores': round(cores, 2), 'server_cores': round(server_cores, 2),
            'other_cores': round(others, 2), 'cpu_ms_per_frame': round(cores * 1000 / fps, 2) if fps else None,
            # The run at each interval of `Usage`.
            'samples': run_samples(readings['usage'], readings['clock_samples'], launched, times),
            **readings['memory'], **readings['clocks'], **({'page': page} if page else {})}


def frame_stats(frames, launched, run_s, drawn, logged):
    """The pictures FrameCount's `frames` counted in a run `run_s` seconds
    from `launched`, and what they say of it. Every picture of the run counts
    toward its rate and its seconds. The app's first frame is the first
    picture that shows more than the window's background (`first_content`). A
    web view's window also shows the page's own parts before the page draws:
    a page that had its first picture of the app at `drawn`
    (`BrowserServer.first_frame_at`) counts from there on as well. Frame
    intervals count from the first frame. A run whose app showed no window
    (`frames` is None), logged no first frame (`logged` is false) or presented
    fewer than two frames from its first is a slow start: it keeps its span and
    the frames of each second, and has no first frame."""
    times = [time for time in frames['times'] if launched <= time < launched + run_s] if frames else []
    content = frames.get('first_content') if frames else None
    first = len(times) if content is None else bisect.bisect_left(times, max(content, drawn or 0))
    started = logged and len(times) - first >= 2
    intervals = sorted((later - earlier) * 1000 for earlier, later in zip(times[first:], times[first + 1:]))
    return times, {
        'fps': round(len(times) / run_s, 1), 'frames': len(times), 'run_s': round(run_s, 3),
        **({} if started else {'slow_start': True}),
        'first_frame_s': round(times[first] - launched, 3) if started else None,
        **(window_stats(frames, launched, run_s) if frames else {'display_problems': []}),
        # When each frame was presented, in milliseconds since the launch.
        'frame_ms': [round((time - launched) * 1000, 1) for time in times],
        'fps_by_second': per_second(times, launched, run_s),
        'interval_p50_ms': round(percentile(intervals, 0.50), 2) if started else None,
        'interval_p99_ms': round(percentile(intervals, 0.99), 2) if started else None}


def window_stats(frames, launched, run_s):
    """What FrameCount's `frames` say of the window it counted in a run
    `run_s` seconds from `launched` and of the display it was on."""
    link = frames['link']
    captured = launched + run_s - frames['capture_start']
    return {
        # The times a second the window server composited the display
        # while the window was counted, which `fps` counts only the ones
        # that changed the window's picture of: more of them say something
        # else moved on the display.
        'composited_fps': round(frames['composited'] / max(captured, 1e-3), 1),
        # The display the window was on while it was counted: its display
        # link's ticks a second, the longest gap between two, and why
        # that is not the state a run is calibrated for.
        'display_id': frames['display']['id'], 'display_hz': round(link['hz'], 1),
        'display_gap_ms': round(link['max_gap_ms']),
        'display_problems': display_problems({'displays': [{**frames['display'], 'main': True}], 'link': link}),
        # Where FrameCount's capture began: it waits for the window, so a
        # second before this one saw no window to count.
        'capture_start_s': round(frames['capture_start'] - launched, 3)}


def percentile(ordered, share):
    return ordered[min(len(ordered) - 1, int(share * len(ordered)))] if ordered else 0.0


def picture(name, args, work, server, stage):
    """The window frozen on frame `args.freeze`."""
    app = App(name, args, args.freeze, work, server, stage)
    try:
        wait_for(app.log, 'PERF frozen', args.timeout)
        time.sleep(0.5)
        out = stage / f'{name}.png'
        framecount(app.pid, out, '--screenshot', str(out))
        shutil.copy(out, work / out.name)
        from PIL import Image  # pictures alone need Pillow
        return Image.open(out).convert('RGB')
    finally:
        app.stop()


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--apps', help='the apps to run; by default every app that is built')
    parser.add_argument('--browser', type=Path, metavar='DIST',
                        help='run the apps `build_apps.sh browser DIST` built, in Chrome')
    parser.add_argument('--release', help='the release tag `cranpose-release` was built at')
    parser.add_argument('--scenario', type=screen, action='append', metavar='NAME[:TIER]',
                        help='a screen every app shows, the gauntlet, the still wall or the patchwork '
                             '(desktop apps only), at TIER or else --tier; given again, the run measures '
                             'each in turn')
    parser.add_argument('--tier', type=int, default=12)
    parser.add_argument('--rounds', type=int, default=1,
                        help="rounds, in each of which every app starts after the apps' state is removed, "
                             'then once more')
    parser.add_argument('--run', type=float, default=10.0,
                        help='seconds each launch is measured for, from its start')
    parser.add_argument('--timeout', type=float, default=60.0)
    parser.add_argument('--main', help='the commit the Cranpose app was built at, recorded with the run')
    parser.add_argument('--max-others', type=float, default=1.5,
                        help='cores other processes may spend in a leg above what they spend while the machine '
                             'idles, before it is measured again')
    parser.add_argument('--max-idle-others', dest='max_idle', type=float, default=MAX_IDLE_OTHERS,
                        help='ceiling on host idle load before waiting for a quiet host; a reading above it '
                             'never raises the disturbance bar')
    parser.add_argument('--max-idle-wait', dest='max_idle_wait', type=float, default=MAX_IDLE_WAIT_S,
                        help='maximum seconds to wait for host idle load to drop to --max-idle-others')
    parser.add_argument('--host-lock', action=argparse.BooleanOptionalAction, default=True,
                        help='take the exclusive host capacity lock for a few subjects at a time, each on all its '
                             'screens, so builds and measurements do not overlap')
    parser.add_argument('--parity', action='store_true')
    parser.add_argument('--freeze', type=int, default=120)
    parser.add_argument('--shift', type=int, default=8)
    parser.add_argument('--drift', type=int, default=160)
    parser.add_argument('--tile', type=int, default=48)
    parser.add_argument('--tile-delta', type=float, default=12.0)
    parser.add_argument('--replay', type=Path, metavar='RUN',
                        help="account for the legs of the run whose --output was RUN again from the readings "
                             "they kept, without the machine's, and report them in --output")
    args = parser.parse_args()
    if args.replay:
        args.output.mkdir(parents=True, exist_ok=True)
        (args.output / 'report.json').write_text(json.dumps(replay(args.replay), indent=1))
        return
    args.release = args.release or None
    args.screens = [(name, tier or args.tier) for name, tier in args.scenario or [('gauntlet', None)]]
    if args.browser and any(name in DESKTOP_SCREENS for name, _ in args.screens):
        parser.error(f'only the desktop apps draw {", ".join(DESKTOP_SCREENS)}')
    # The parity pictures and Chrome's warm-up show the first screen.
    args.scenario, args.tier = args.screens[0]
    if args.browser:
        built = [name for name in versions.BROWSER_APPS if (args.browser / name / 'index.html').exists()]
        apps = args.apps.split(',') if args.apps else versions.in_turn(built)
        print('not built:', ', '.join(name for name in versions.BROWSER_APPS if name not in built) or 'none',
              flush=True)
    elif args.apps:
        apps = args.apps.split(',')
    else:
        apps = versions.in_turn(name for name in APPS
                                if (name != 'cranpose-release' or args.release)
                                and (name == 'web' or Path(APPS[name][0]).exists()))
        print('not built:', ', '.join(name for name in APPS if name not in apps) or 'none', flush=True)
    args.output.mkdir(parents=True, exist_ok=True)
    owned_executables = [str(command[0]) for name, command in APPS.items() if name != 'web']
    owned_executables.append(str(FRAMECOUNT / 'Contents/MacOS/FrameCount'))
    with run_cleanup.signal_guard():
        with run_cleanup.StageDir('gauntlet-') as stage:
            killed, removed = run_cleanup.clean_previous_runs(
                ('gauntlet-',), app_executables=owned_executables, active_stage=stage,
            )
            if killed or removed:
                print(f'cleaned {len(killed)} orphaned process(es) and {len(removed)} leftover gauntlet-* dir(s)',
                      flush=True)
            # A FrameCount build would load the host while another measurement runs.
            with host_lock(args.host_lock):
                current_framecount()
            started = time.monotonic()
            server = BrowserServer(args.browser) if args.browser else serve_page()
            try:
                shutil.copytree(FONTS, stage / 'fonts')
                shutil.copytree(CHAT_ASSETS, stage / 'chat-assets')
                # No measuring on a display that is not as the run is calibrated for.
                with host_lock(args.host_lock):
                    began, problems = observe_display(stage, 'start')
                if problems:
                    sys.exit(refusal(problems))
                report = run(args, apps, server, stage)
                with host_lock(args.host_lock):
                    ended, problems = observe_display(stage, 'end')
            finally:
                if hasattr(server, 'close'):
                    server.close()
    # The display the apps' windows opened on, as the run began and ended: the
    # rest of the run's numbers mean little without it.
    report['display'] = {'start': began, 'end': ended}
    report['duration_s'] = round(time.monotonic() - started)
    (args.output / 'report.json').write_text(json.dumps(report, indent=1))
    print(json.dumps([scenario['starts'] for scenario in report['scenarios']]
                     if 'scenarios' in report else report['changed_pct']))
    if problems:
        # The report is kept to look at; the failing exit keeps it from being published.
        sys.exit(refusal(problems) + ' by the end of the run')


# How long the machine's own background load is read for before measuring a subject.
IDLE_SPAN_S = 5.0
# Quiet nights on macm3 (2026-11-20 to 2026-11-26): 51 of 53 idle readings were
# 0.21 to 0.89 cores (median 0.44, p90 0.78); busy bursts started at 1.22.
MAX_IDLE_OTHERS = 0.9
# Bounded wait for the host to quiet down to MAX_IDLE_OTHERS before a leg runs.
MAX_IDLE_WAIT_S = 60.0
# Pause after a turn of the exclusive host lock so a waiting
# shared CI job polling in host_flock.py (50 ms) enters before the next take.
HOST_LOCK_YIELD_S = 0.2
# A turn of the exclusive host lock takes no further app after this long.
HOST_LOCK_TURN_S = 420.0
# The round after the last, for the starts other processes disturbed, takes no
# further app after this long: on a host busy all night it would double the run.
DISTURBED_ROUND_S = 1200.0


def _load_host_flock():
    path = HERE.parents[1] / 'scripts/ci/host_flock.py'
    spec = importlib.util.spec_from_file_location('cranpose_host_flock', path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


HOST_FLOCK = _load_host_flock()


@contextlib.contextmanager
def host_lock(enabled):
    """Takes the shared/exclusive host capacity lock exclusively, then leaves
    waiting CI jobs a moment to take it (#2417)."""
    if not enabled:
        yield
        return
    with HOST_FLOCK.exclusive_lock():
        yield
    if HOST_LOCK_YIELD_S > 0:
        time.sleep(HOST_LOCK_YIELD_S)


def in_host_turns(names, enabled):
    """Yields each of `names` under the exclusive host lock. Every take of the
    lock waits until the builds on the host end, so one turn measures apps
    until `HOST_LOCK_TURN_S` is over and then lets the waiting builds pass."""
    waiting = list(names)
    while waiting:
        with host_lock(enabled):
            started = time.monotonic()
            yield waiting.pop(0)
            while waiting and time.monotonic() - started < HOST_LOCK_TURN_S:
                yield waiting.pop(0)


def disturbed_throughout(legs, name):
    """Whether other processes disturbed every leg of one of `name`'s starts."""
    of_start = ([leg['disturbed'] for leg in legs if leg['subject'] == name and leg['start'] == start]
                for start in STARTS)
    return any(disturbed and all(disturbed) for disturbed in of_start)


def measured_turns(rounds, apps, screens, enabled):
    """The turns of a run under the host lock (`in_host_turns`): each one's
    round, app and those of the `screens`, pairs of a screen's arguments and
    findings, that the app draws in it. One more round follows the last for
    the screens on which a start of an app has disturbed legs alone: a build
    that takes no host lock outlasts three legs in a row, and seldom a run.
    That round starts no further app after `DISTURBED_ROUND_S`."""
    for round_index in range(rounds):
        for name in in_host_turns(apps, enabled):
            yield round_index, name, [(args, found) for args, found in screens if shows(name, args.scenario)]
    left = {name: [(args, found) for args, found in screens if disturbed_throughout(found['legs'], name)]
            for name in apps}
    started = None
    for name in in_host_turns([name for name in apps if left[name]], enabled):
        started = started or time.monotonic()
        if time.monotonic() - started > DISTURBED_ROUND_S:
            return
        yield rounds, name, left[name]


def builds_lock(enabled):
    """Takes the host capacity lock beside builds, for work that takes cores and
    measures nothing."""
    return HOST_FLOCK.shared_lock() if enabled else contextlib.nullcontext()


def idle_others(span_s=IDLE_SPAN_S):
    """The cores the machine's processes spend while no app runs, over
    `span_s`: its own background load."""
    before, started = processes(), time.monotonic()
    time.sleep(span_s)
    after, wall = processes(), time.monotonic() - started
    return sum(max(0.0, cpu - before[pid][1]) for pid, (_, cpu, _, _) in after.items() if pid in before) / wall


def quiet_idle(max_idle=MAX_IDLE_OTHERS, max_wait_s=MAX_IDLE_WAIT_S, span_s=IDLE_SPAN_S):
    """Reads host idle load; while it stays above `max_idle`, waits up to
    `max_wait_s` seconds and reads again. Returns `(idle, waited_s)`."""
    idle = idle_others(span_s)
    if idle <= max_idle or max_wait_s <= 0:
        return idle, 0.0
    print(f'host idles at {idle:.2f} cores (limit {max_idle:.2f}); waiting up to {max_wait_s:.0f} s', flush=True)
    started = time.monotonic()
    reads = 0
    max_reads = max(1, int(max_wait_s // max(span_s, 1e-6)))
    while idle > max_idle and reads < max_reads and time.monotonic() - started < max_wait_s:
        idle = idle_others(span_s)
        reads += 1
    waited = round(time.monotonic() - started, 2)
    print(f'host idles at {idle:.2f} cores after waiting {waited:.1f} s', flush=True)
    return idle, waited


def disturbed_limit(idle, max_others, max_idle):
    """Maximum other-process cores allowed before a leg is marked disturbed.
    An idle reading above `max_idle` never raises the bar."""
    baseline = idle if idle <= max_idle else 0.0
    return baseline + max_others


def undisturbed_leg(name, args, server, stage, label, earlier, failures, profile, start, idle, install,
                    idle_waited=0.0, round_index=0, attempt_offset=0):
    """A leg of `start`, measured again, up to three times, while other
    processes spend more than `--max-others` cores above a quiet `idle`
    baseline in it or it fails. Every
    attempt at a first start begins after the apps' state and Chrome's
    `profile` are removed, on a fresh install of the app's program it leaves
    in `install`; a second start runs that install and follows the earlier
    ones, its caches as full. Every leg measured is kept, a disturbed one
    marked `disturbed`, and every failed attempt is added to `failures`; none
    when every attempt failed, so one app cannot end the run."""
    legs = []
    max_idle = getattr(args, 'max_idle', MAX_IDLE_OTHERS)
    max_idle_wait = getattr(args, 'max_idle_wait', MAX_IDLE_WAIT_S)
    current_idle, current_waited = idle, idle_waited
    for attempt in range(3):
        attempt_number = attempt_offset + attempt + 1
        if attempt > 0 and legs and legs[-1]['disturbed'] and not legs[-1].get('display_problems'):
            current_idle, current_waited = quiet_idle(max_idle, max_idle_wait)
        checks_waited = None
        if start == STARTS[0]:
            clear_app_state(profile)
            # A page's install is its first visit on a cleared profile: a
            # fresh copy of Chrome itself would put macOS's first-launch
            # check of the browser into the page's start.
            if not args.browser and APPS[name][0] != CHROME:
                checks_waited = wait_for_program_checks(stage)
                install[:] = [fresh_install(name, stage, f'{label}-{attempt + 1}')]
        context = {'subject': name, 'round': round_index, 'start': start, 'attempt': attempt_number,
                   'idle_other_cores': current_idle, 'idle_waited_s': current_waited,
                   'program_checks_waited_s': checks_waited, 'max_other_cores': args.max_others,
                   'max_idle_other_cores': max_idle}
        try:
            leg = judged(measure(name, args, args.output, server, stage, f'{label}-{attempt + 1}', earlier,
                                 profile, install[0] if install else None, context), context)
        except (RuntimeError, subprocess.SubprocessError) as failure:
            print(f'{label:16} failed: {failure}', flush=True)
            failures.append(failed(context, f'{label}-{attempt + 1}', failure))
            continue
        legs.append(leg)
        print(f'{label:16} fps {leg["fps"]:6.1f} cpu/f {leg["cpu_ms_per_frame"]} first frame '
              f'{leg["first_frame_s"]} s p99 {leg["interval_p99_ms"]} others {leg["other_cores"]}', flush=True)
        if not leg['disturbed']:
            break
    return legs


def judged(leg, context):
    """`leg` in its run: the app, round, start and attempt its `context`
    names, the cores other processes spent while the machine idled before it,
    and `disturbed` when other processes spent more than `disturbed_limit`
    allows over that or the display was not as the run is calibrated for."""
    idle, waited = context['idle_other_cores'], context['program_checks_waited_s']
    limit = disturbed_limit(idle, context['max_other_cores'], context['max_idle_other_cores'])
    return {'subject': context['subject'], 'round': context['round'], 'start': context['start'], **leg,
            'attempt': context['attempt'], 'idle_other_cores': round(idle, 2),
            'idle_waited_s': round(context['idle_waited_s'], 2),
            **({'program_checks_waited_s': waited} if waited is not None else {}),
            'disturbed': leg['other_cores'] > limit or bool(leg.get('display_problems'))}


def failed(context, label, failure):
    """The run's record of the attempt `label` of `context` that `failure`
    ended."""
    return {'subject': context['subject'], 'round': context['round'], 'start': context['start'],
            'attempt': context['attempt'], 'label': label, 'error': str(failure)[:600]}


def retried_attempts(legs, apps, start, failures=()):
    """Per app with an undisturbed leg of `start`, the highest recorded launch
    attempt number needed in any round."""
    attempts = {}
    for name in apps:
        subject_legs = [leg for leg in legs if leg['subject'] == name and leg['start'] == start]
        if not any(not leg.get('disturbed') for leg in subject_legs):
            continue
        subject_failures = (f for f in failures if f.get('subject') == name and f.get('start') == start)
        needed = max(
            (entry['attempt'] for entry in (*subject_legs, *subject_failures) if 'attempt' in entry),
            default=0,
        )
        if needed > 1:
            attempts[name] = needed
    return attempts


def summarize(legs, apps, start):
    """Per app, the medians over its legs of `start` no other process
    disturbed; the disturbed ones stay in the run, marked."""
    return {name: {key: round(statistics.median(values), 2)
                   for key in SUMMARY
                   if (values := [leg[key] for leg in legs
                                  if leg['subject'] == name and leg['start'] == start and not leg['disturbed']
                                  and leg.get(key) is not None])}
            for name in apps}


def run(args, apps, server, stage):
    """The pictures and their comparison, or the measured rounds."""
    if args.parity:
        # Pillow, which comparing pictures needs and measuring does not.
        from PIL import Image
        from parity import compare_pair
        apps = [name for name in apps if shows(name, args.scenario)]
        pictures = {name: picture(name, args, args.output, server, stage) for name in apps}
        # Compose's picture is the one the others are held to.
        reference = next((name for name in ('compose', 'web') if name in apps), apps[0])
        results = {}
        for name in (name for name in apps if name != reference):
            (_, changed_a, first, second, heat_a), (_, changed_b, _, _, heat_b) = compare_pair(
                pictures[name], pictures[reference], TITLE_BAR_PIXELS, args.shift, args.tile,
                args.tile_delta, args.drift)
            side = Image.new('RGB', (first.width * 4, first.height))
            for index, image in enumerate((first, second, heat_a, heat_b)):
                side.paste(image.convert('RGB'), (first.width * index, 0))
            side.save(args.output / f'{name}-side-by-side.png')
            results[name] = round(max(changed_a, changed_b), 3)
            print(f'{name:10} {results[name]:6.2f}% of tiles changed against {reference}', flush=True)
        return {'kind': 'desktop-parity', 'tier': args.tier, 'freeze': args.freeze,
                'reference': reference, 'changed_pct': results}
    started_at = datetime.now(timezone.utc).isoformat(timespec='seconds')
    # The versions `build_apps.sh desktop` or `build_apps.sh browser` built
    # with, the Flutter SDK's among them.
    built_file = args.browser / 'versions.json' if args.browser else HERE / 'desktop-versions.json'
    built = json.loads(built_file.read_text()) if built_file.exists() else {}
    if args.browser:
        with host_lock(getattr(args, 'host_lock', False)):
            warm_chrome(args, server, stage)
    width, height = DESKTOP_WINDOW
    window = f'{width} x {height} {"browser " if args.browser else ""}window'
    scenarios = measure_screens([screen_args(args, screen) for screen in args.screens], apps, server, stage, window)
    sizes = {name: app_bytes(name, args.browser) for name in apps}
    for scenario in scenarios:
        scenario['app_bytes'] = {name: size for name, size in sizes.items() if shows(name, scenario['scenario'])}
    chip = subprocess.run(['sysctl', '-n', 'machdep.cpu.brand_string'], capture_output=True, text=True,
                          check=True).stdout.strip()
    platform = 'browser' if args.browser else 'desktop'
    if args.browser:
        chip = f'{chip} · Chrome {versions.chrome_version().split(".")[0]}'
    return {
        'kind': platform if args.browser else 'frameworks',
        'started_at': started_at,
        'main': args.main,
        'release': args.release,
        'device': {'ro.product.model': chip},
        'subjects': [versions.subject(name, platform, built, args.release) for name in apps],
        'protocol': {'run_s': args.run, 'starts': list(STARTS), 'rounds': args.rounds,
                     'max_other_cores': args.max_others,
                     'max_idle_other_cores': getattr(args, 'max_idle', MAX_IDLE_OTHERS),
                     'max_idle_wait_s': getattr(args, 'max_idle_wait', MAX_IDLE_WAIT_S),
                     'first_frame_reader': FIRST_FRAME_READER_VERSION, 'page_files': PAGE_FILES,
                     'app_order': versions.APP_ORDER_VERSION},
        'scenarios': scenarios,
    }


def screen_args(args, screen):
    """`args` for the apps of one screen: its scenario and tier, and a
    folder of its own in `--output` for its legs' files."""
    name, tier = screen
    return argparse.Namespace(**{**vars(args), 'scenario': name, 'tier': tier, 'output': args.output / name})


def screen(text):
    """`--scenario`'s `NAME` or `NAME:TIER`."""
    name, _, tier = text.partition(':')
    if name not in SCREENS:
        raise argparse.ArgumentTypeError(f'{name} is none of {", ".join(SCREENS)}')
    if tier and not tier.isdigit():
        raise argparse.ArgumentTypeError(f'{tier} is no tier')
    return name, int(tier) if tier else None


def shows(name, scenario):
    """Only schedule screens implemented by the installed version."""
    if name != 'cranpose-release':
        return True
    known = RELEASE_SCREENS.read_text().split() if RELEASE_SCREENS.exists() else ['gauntlet']
    return scenario in known


def measure_screens(screens, apps, server, stage, window):
    """Every app's rounds on every screen, `screens` holding each screen's
    arguments: one app at a time, on all the screens it draws, in turns of the
    host lock (`in_host_turns`). The run's entry for each screen."""
    first = screens[0]
    for args in screens:
        skipped = [name for name in apps if not shows(name, args.scenario)]
        if skipped:
            print(f'{args.scenario}: not drawn by {", ".join(skipped)}', flush=True)
    found = [(args, {'legs': [], 'failures': []}) for args in screens]
    max_idle = getattr(first, 'max_idle', MAX_IDLE_OTHERS)
    max_idle_wait = getattr(first, 'max_idle_wait', MAX_IDLE_WAIT_S)
    for round_index, name, shown in measured_turns(first.rounds, apps, found, getattr(first, 'host_lock', False)):
        idle, idle_waited = quiet_idle(max_idle, max_idle_wait)
        print(f'round {round_index + 1} {name}: the machine idles at {idle:.2f} cores', flush=True)
        for args, screen in shown:
            idle, idle_waited = measure_starts(name, args, server, stage, round_index, idle, idle_waited, screen)
    return [screen_entry(args, apps, screen, window) for args, screen in found]


def measure_starts(name, args, server, stage, round_index, idle, idle_waited, screen):
    """One round of the app `name` on the screen `args` names: its first
    start, then its second, into `screen`'s legs and failures. The host's
    idle load and wait the last leg read."""
    legs, failures = screen['legs'], screen['failures']
    # Chrome's profile of the round: made by the first start, kept for the
    # second.
    profile = stage / f'chrome-profile-{name}-{round_index + 1}'
    # The program the first start installs, which the second runs.
    install = []
    for start in STARTS:
        earlier = [leg['fps'] for leg in legs
                   if leg['subject'] == name and leg['start'] == start and not leg['disturbed']]
        label = f'{name}-{round_index + 1}-{start}'
        measured = undisturbed_leg(name, args, server, stage, label, earlier, failures, profile, start,
                                   idle, install, idle_waited, round_index=round_index)
        if not measured:
            # No second start without a first one.
            break
        legs += measured
        idle = measured[-1]['idle_other_cores']
        idle_waited = measured[-1]['idle_waited_s']
        kept = [leg for leg in measured if not leg['disturbed']]
        if kept and disagrees(kept[-1]['fps'], earlier):
            print(f'{name}: {kept[-1]["fps"]} fps disagrees with its earlier legs; measuring once more', flush=True)
            prior_attempts = max(
                (entry['attempt'] for entry in (
                    *measured,
                    *(f for f in failures
                      if f['subject'] == name and f['start'] == start and f.get('round') == round_index),
                )),
                default=0,
            )
            again = undisturbed_leg(name, args, server, stage, f'{label}-again', earlier, failures,
                                    profile, start, idle, install, idle_waited,
                                    round_index=round_index, attempt_offset=prior_attempts)
            legs += again
    return idle, idle_waited


def screen_entry(args, apps, screen, window):
    """The run's entry for the screen `args` names: the legs and failures of
    the apps that draw it, and each start's medians."""
    shown = [name for name in apps if shows(name, args.scenario)]
    legs, failures = screen['legs'], screen['failures']
    return {'scenario': args.scenario, 'extras': f'tier {args.tier}, {window}', 'legs': legs, 'failures': failures,
            'unimplemented': [name for name in apps if name not in shown],
            'starts': screen_starts(legs, failures, shown)}


def screen_starts(legs, failures, apps):
    """Each start's medians of the `apps` on a screen and the attempts their
    legs needed."""
    return {start: {'summary': summarize(legs, apps, start),
                    'attempts': retried_attempts(legs, apps, start, failures),
                    'verdicts': {}} for start in STARTS}


def replay(run):
    """The legs, failures and each start's medians of every screen of the
    run whose `--output` was `run`, accounted again from the readings its
    legs kept there: what `run` reports of them, read from the machine
    no more."""
    scenarios = []
    for folder in sorted(path for path in run.iterdir() if path.is_dir()):
        kept = sorted((json.loads(path.read_text()) for path in folder.glob('*-readings.json')),
                      key=lambda readings: readings['ended'])
        if not kept:
            continue
        legs, failures = [], []
        for readings in kept:
            context = readings['context']
            try:
                if 'error' in readings:
                    raise RuntimeError(readings['error'])
                legs.append(judged(account(readings, folder), context))
            except RuntimeError as failure:
                failures.append(failed(context, readings['label'], failure))
        apps = list(dict.fromkeys(readings['context']['subject'] for readings in kept))
        scenarios.append({'scenario': folder.name, 'legs': legs, 'failures': failures,
                          'starts': screen_starts(legs, failures, apps)})
    return {'kind': 'replay', 'scenarios': scenarios}


if __name__ == '__main__':
    main()
