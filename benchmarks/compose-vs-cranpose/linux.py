#!/usr/bin/env python3
"""Measures the gauntlet's desktop apps on Linux, with MangoHud counting every
present of each app from outside it.

Each app runs alone in its 1280 x 820 window (`perf-data`'s `DESKTOP_WINDOW`)
on the X display in `DISPLAY`, with the screen, tier, fonts and chat pictures
`desktop.py` gives it, and starts through `mangohud APP`, the way MangoHud's
README starts any app: MangoHud's Vulkan layer attaches to a Vulkan app and
its OpenGL hooks to a GL one, and every leg records which one attached
(`mangohud_attach`, from the libraries mapped in the app's processes).
MangoHud's own settings, in `MANGOHUD_CONFIG` and no file: its HUD hidden
(`no_display`), a log row for each frame (`log_interval=0`) in the leg's
folder (`output_folder`), and one present setting for every app on a screen,
written in the run's protocol. Each screen runs with each of `--presents`,
`vsync` by default (at the display's refresh: `vsync=3`, Vulkan FIFO, and
`gl_vsync=1`, GL swap interval 1), with optional no-wait legs (`uncapped`:
`vsync=1`, Vulkan IMMEDIATE, and `gl_vsync=0`, swap interval 0), a screen of
the run named `NAME-uncapped`. The requested setting stays in the protocol;
each leg's `present_mode` is derived only from observed evidence (the app's
logged swapchain mode or MangoHud's present cadence, else `unverified`), and
the protocol names the display's mode by xrandr.

MangoHud 0.8.4 starts no log by itself while its HUD is hidden: its
`autostart_log` waits for a HUD update that `no_display` skips. The harness
starts the log through MangoHud's control socket (`control=mangohud-%p`,
`:logging=1;`) as soon as the app's process opens it, and MangoHud writes its
rows from its first sampling after that (`mangohud_from_s`, from the launch).
A row's time is its `elapsed` past the moment MangoHud created the log file,
which the harness sees through inotify.

A leg's first frame is the first present the X server completed on a window
of the app's processes that shows more than one color, read from the server
itself, as MangoHud's log starts too late for it: `presentwatch` (beside this
file, built once a run) starts before the app, selects the presents and the
changes of every window made after it, and after each of a window that
showed one color so far, reads the window's picture. A window shows its
background or a cleared image until the app's first frame reaches it. An app
whose windows had no present, as a picture put on the CPU reaches a window
without one, counts its first change (Damage extension) that shows more than
one color; a change of an app that presents can be the server's own, a mapped
window showing what its memory held before. A page counts from the first
present at or after its first picture of the app, as `desktop.py` counts it.

Beside the presents, each app writes a line for each frame it moves on to,
`PERF update K` (`perf_data::updates`, with `PERF_UPDATES` set), which the
harness stamps as it reads it: the content updates. A page (Chrome, Electron,
Tauri) gives its frames to `window.__perfUpdate`, and the script the harness's
server adds to it sends them once a second, each at the page's clock
(`BrowserServer.page_updates`); a leg of a page waits for the report that holds
its last frame. `fps` and
`fps_by_second` count the updates from the launch, warm-up included, as
`desktop.py` counts the pictures that changed; `mangohud_fps` and
`mangohud_fps_by_second` count MangoHud's presents over the same span. Over
the span both cover, a leg whose presents outnumber its updates is marked
`presents_exceed_updates`: it presented pictures that held no new frame; one
whose updates outnumber its presents is marked `updates_exceed_presents`:
it moved on to frames it never showed. On a leg whose presents show them held
to the display's refresh, drawn on the GPU or the CPU, so is one whose
updates before MangoHud's first row outnumber the refreshes in that span. A leg whose
window the window manager
left at another size than 1280 x 820, or whose size nothing could read, is
marked `window_mismatch`. A start of
an app whose legs MangoHud logged no present of names what MangoHud did in
its processes (`no_presents`), and an app that did not build stays a subject
of the run with its reason as the failure of each of its starts. Each leg
records the time the GPU's render engine worked for the app's processes
(`gpu_render_ms`, from their DRM fdinfo); a leg with none, or whose MangoHud
log names a software renderer as its GPU, is marked `drawn_on_cpu`, and a
start whose legs all are names it (`cpu_drawn`).

Every launch is measured from its start for `--run` seconds, the same span for
every app, in rounds of two starts as `desktop.py` measures: the first after
what the app keeps between launches is removed (`APP_STATE`, and Mesa's
shader cache and Chrome's profile, which sit in a folder of the app's own),
the second after it. A slow app runs the whole span too. An app that still
runs at the end of its span with no first frame logged and shown in it, or
fewer than two frames from its first, is a slow start: its leg keeps the span
and the frames of each second, zero where it moved on to none, is marked
`slow_start` and has no first frame. An app that ends or panics in its span,
or a page that logs an uncaught error, fails the leg.
The harness marks a leg `disturbed` when other processes use more than
`--max-others` cores above idle or tasks wait for I/O for more than
`--max-io-percent` of the launch. It keeps every attempt and tries a start
up to three times. A start with only disturbed attempts gets one more round
after the last app. The report leaves I/O time null on kernels without
pressure counters.

A display whose GPU drives no connected output scans nothing out: every leg
is then marked `no_scanout`, and `scripts/perf/publish.py` publishes no such
run. The X server still takes each present, with no vertical blank to pace
it.

  python3 linux.py --output results/linux --scenario gauntlet:16 --scenario wall:20 --scenario patchwork:17
  python3 linux.py --output results/linux --apps cranpose,gpui --presents vsync
"""

import argparse
import bisect
import ctypes
import gzip
import json
import math
import os
import pwd
import re
import select
import shutil
import signal
import socket
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from datetime import datetime, timezone
from pathlib import Path
from typing import NamedTuple

from app_size import artifact_files
from browser import FIRST_FRAME_READER_VERSION, PAGE_FILES
import cpu_counters
import desktop
import pictures
import run_cleanup
import versions
from timelines import STARTS, per_second

HERE = Path(__file__).resolve().parent
CHROME = shutil.which('google-chrome-stable') or shutil.which('google-chrome') or 'google-chrome'

# Each app's Linux build and its command; `{scenario}`, `{tier}`, `{freeze}`,
# `{page}` and `{profile}` are filled in for the run. `build_apps.sh linux`
# builds them.
APPS = {
    'cranpose': [HERE / 'cranpose-app/target/release/perf-compare',
                 '--scenario={scenario}', '--tier={tier}', '--freeze={freeze}'],
    'cranpose-release': [HERE / 'cranpose-app/target-release/release/perf-compare',
                         '--scenario={scenario}', '--tier={tier}', '--freeze={freeze}'],
    **{name: [HERE / f'{name}-app/target/release/perf-compare-{name}']
       for name in ('egui', 'slint', 'iced', 'gpui', 'dioxus', 'xilem', 'rune', 'bui', 'ferro', 'zgui', 'floem',
                    'freya', 'vizia', 'makepad')},
    'tauri': [HERE / 'tauri-app/target/release/perf-compare-tauri', '--page={page}'],
    'avalonia': [HERE / 'avalonia-app/bin/Release/net10.0/linux-x64/publish/PerfAvalonia'],
    'flutter': [HERE / 'flutter-app/build/linux/x64/release/bundle/perf_flutter'],
    'compose': [HERE / 'compose-desktop-app/build/compose/binaries/main/app/PerfCompose/bin/PerfCompose'],
    'electron': [HERE / 'electron-app/build/PerfElectron-linux-x64/PerfElectron', '--user-data-dir={profile}',
                 '--force-device-scale-factor=1', '--enable-logging=stderr',
                 '--page={page}?tier={tier}&freeze={freeze}&scenario={scenario}&title={title}'],
    'fyne': [HERE / 'fyne-app/build/perf-compare-fyne'],
    'skjar': [HERE / 'skjar-app/build/perf-compare-skjar'],
    # Without the basic password store Chrome waits for a desktop keyring and
    # never loads the page.
    'web': [CHROME, '--user-data-dir={profile}', '--no-first-run', '--no-default-browser-check',
            '--password-store=basic', '--force-device-scale-factor=1', '--enable-logging=stderr',
            '--window-size=1280,820',
            '--app={page}?tier={tier}&freeze={freeze}&scenario={scenario}&title={title}'],
}
# Each toolkit's own switch for a scale of 1, so every window is 1280 x 820
# pixels whatever DPI the X server's resources name (`Xft.dpi`): winit's,
# GPUI's, Avalonia's and FerroUI's (the first screen's factor), BUI's, Fyne's
# and GTK's. Skjár reads `Xft.dpi` alone, so `skjar-app` puts its window back
# to a scale of 1 when `SKJAR_SCALE_ONE` is set. Chrome and Electron take
# `--force-device-scale-factor=1`; Makepad takes the scale of the X server's
# DPI from `MAKEPAD_X11_SCALE` and undoes it.
# WebKitGTK scales a page by the font DPI, which `scale_one` sets to 96.
# Cranpose scales its text by GNOME's `text-scaling-factor`, as GTK scales it
# by the font DPI: `CRANPOSE_FONT_SCALE` sets it to 1.
SCALE_ONE = {'WINIT_X11_SCALE_FACTOR': '1', 'GPUI_X11_SCALE_FACTOR': '1', 'AVALONIA_SCREEN_SCALE_FACTORS': '1',
             'FERROUI_SCREEN_SCALE_FACTORS': '1', 'BUI_UI_SCALE': '1', 'FYNE_SCALE': '1', 'GDK_SCALE': '1',
             'CRANPOSE_FONT_SCALE': '1', 'SKJAR_SCALE_ONE': '1'}
# The windows that hold more than the screen: Makepad draws its caption in its
# own, 28 px, and AWT counts Xfce's title bar and borders in Compose's.
WINDOW = {'makepad': (1280, 848), 'compose': (1284, 854)}
# The apps that show the web page and read it from the harness's server.
PAGE_APPS = {'web', 'tauri', 'electron'}
# Apps whose executable loads sibling libraries or assets from its own folder.
BUNDLE_DIR_APPS = {'avalonia', 'flutter', 'electron'}
# Compose places its executable at `PerfCompose/bin/PerfCompose`.
GRANDPARENT_BUNDLE_APPS = {'compose'}
# Makepad opens its resources by paths relative to where it runs:
# `build_apps.sh linux` puts them beside its program.
WORKING_DIRECTORY = {'makepad': HERE / 'makepad-app/target/release'}


def install_source(name):
    """The file or bundle directory launched for `name` on Linux."""
    executable = Path(APPS[name][0])
    if name in BUNDLE_DIR_APPS:
        return executable.parent
    if name in GRANDPARENT_BUNDLE_APPS:
        return executable.parent.parent
    return executable


def app_files(name):
    """The files of `name`'s Linux build and the loose resources supplied to it."""
    if name != 'web':
        executable = Path(APPS[name][0])
        if not executable.exists() and not shutil.which(str(executable)):
            raise FileNotFoundError(executable)
    if name == 'makepad':
        executable = Path(APPS[name][0])
        resources = executable.parent / 'makepad'
        return artifact_files(executable) + (artifact_files(resources) if resources.is_dir() else [])
    files = [*desktop.FONTS.glob('*.ttf'), *(desktop.CHAT_ASSETS / file for file in ('spin.gif', 'progress.svg'))]
    if name in PAGE_APPS:
        files += artifact_files(HERE / 'web-app/www')
    if name != 'web':
        files += artifact_files(install_source(name))
    return files


def app_bytes(name):
    """Logical bytes in `app_files`, measured before any leg runs."""
    return sum(file.stat().st_size for file in app_files(name))


def read_app_files(name):
    """Reads `app_files` into the page cache, where an install leaves the
    files it writes. Without it an app that had not run for a while read its
    program from the disk within its first start, and the repeat of a start
    that the disk disturbed did not."""
    try:
        files = app_files(name)
    except FileNotFoundError:
        # The app's leg tells why it is not built.
        return
    for file in files:
        with file.open('rb', buffering=0) as content:
            while content.read(MB):
                pass


def measured_sizes(apps):
    """Logical bytes of each app in `apps` whose artifact exists on disk;
    omits unbuilt apps so they reach the per-app failure path."""
    sizes = {}
    for name in apps:
        try:
            sizes[name] = app_bytes(name)
        except FileNotFoundError:
            continue
    return sizes
# Why an app that `build_apps.sh linux` did not build is missing, one
# `NAME: REASON` a line.
UNBUILT = HERE / 'linux-unbuilt.txt'
BUILT_VERSIONS = HERE / 'linux-versions.json'

# The requested present setting every app gets, by MangoHud's options. Recorded
# in the run's protocol only; each leg's `present_mode` comes from evidence.
PRESENT = {
    'vsync': {'options': ('vsync=3', 'gl_vsync=1'),
              'label': "requests the display's refresh: Vulkan FIFO, GL swap interval 1 (MangoHud vsync=3, "
                       'gl_vsync=1)'},
    'uncapped': {'options': ('vsync=1', 'gl_vsync=0'),
                 'label': 'requests no wait for the display: Vulkan IMMEDIATE, GL swap interval 0 (MangoHud '
                          "vsync=1, gl_vsync=0), each framework on its own frame clock"},
}

# How often the harness looks for MangoHud's control socket of a new app, and
# how long it looks.
CONTROL_POLL_S = 0.01

# What the apps keep between launches in the user's folders, as `desktop.py`'s
# `app_state` names it on a Mac: the apps' own caches, data and settings.
# Mesa's shader cache and Chrome's profile sit in each app's state folder.
# Removed before every first start; a fresh cache folder of the user's own
# crashes Avalonia 12.2 on Linux, so the folders themselves stay.
XDG_CACHE = Path(os.environ.get('XDG_CACHE_HOME') or Path.home() / '.cache')
XDG_CONFIG = Path(os.environ.get('XDG_CONFIG_HOME') or Path.home() / '.config')
XDG_DATA = Path(os.environ.get('XDG_DATA_HOME') or Path.home() / '.local/share')
APP_STATE = [(folder, pattern) for folder in (XDG_CACHE, XDG_CONFIG, XDG_DATA)
             for pattern in ('perf-compare*', 'dev.perfcompare.*', 'PerfElectron', 'PerfCompose', 'perf_flutter')] + \
    [(XDG_CACHE / 'fyne', 'dev.perfcompare.*'), (XDG_CONFIG / 'fyne', 'dev.perfcompare.*')]


def clear_app_state():
    """Removes what the apps keep between launches in the user's folders."""
    for root, pattern in APP_STATE:
        for path in root.glob(pattern):
            if path.is_dir() and not path.is_symlink():
                shutil.rmtree(path, ignore_errors=True)
            else:
                path.unlink(missing_ok=True)
CONTROL_WAIT_S = 30.0
# A leg's presents outnumber its updates when they exceed them by more than
# the frames the two counts' edges can split differently.
EDGE_FRAMES = 2
EDGE_SHARE = 0.01
TICKS = os.sysconf('SC_CLK_TCK')
MB = 1024 * 1024
IN_CREATE = 0x100
LIBC = ctypes.CDLL(None, use_errno=True)


def outputs(drm=Path('/sys/class/drm')):
    """Every output of every GPU with its state: `connected`, `enabled` and
    its power `On` for one that scans a picture out."""
    found = {}
    for path in sorted(drm.glob('card*-*')):
        if (path / 'status').exists():
            found[path.name] = {name: (path / name).read_text().strip() for name in ('status', 'enabled', 'dpms')
                                if (path / name).exists()}
    return found


def scans_out(found):
    """Whether any of `outputs` scans a picture out: a monitor that power
    management turned off scans nothing out, and the X server then paces a
    window's presents at one a second."""
    return any(state['status'] == 'connected' and state['enabled'] == 'enabled' and state.get('dpms', 'On') == 'On'
               for state in found.values())


def scale_one(resources):
    """`SCALE_ONE` and what brings the DPI the X server's `resources` (`xrdb
    -query`) name back to 96: GTK's font DPI multiplier, and for Makepad that
    DPI's scale."""
    dpi = re.search(r'^Xft\.dpi:\s*([\d.]+)', resources, re.M)
    if not dpi:
        return dict(SCALE_ONE)
    scale = float(dpi.group(1)) / 96
    return {**SCALE_ONE, 'GDK_DPI_SCALE': f'{1 / scale:.4f}', 'MAKEPAD_X11_SCALE': f'{scale:.6f}'}


def x_resources(display, xauthority):
    """The X server's resources, as `xrdb -query` prints them; none without
    xrdb."""
    if not shutil.which('xrdb'):
        return ''
    return subprocess.run(['xrdb', '-query'], capture_output=True, text=True,
                          env={**os.environ, 'DISPLAY': display, 'XAUTHORITY': xauthority}).stdout


# How long a display needs after `xset dpms force on` for DisplayPort link
# training and DRM/X11 vblank pacing to settle; launching a leg earlier can
# stall its acquire/present by ~100 ms mid-start.
DPMS_WAKE_SETTLE_S = 2.0


def sleeping_output(found):
    """Whether any connected, enabled output in `found` is powered down by DPMS."""
    return any(state['status'] == 'connected' and state['enabled'] == 'enabled' and state.get('dpms', 'On') != 'On'
               for state in found.values())


def wake_display(display, xauthority):
    """Turns the monitor on and starts the X server's idle time again, as a
    key press would, so power management keeps it on through the next leg.
    When an output was powered down by DPMS, waits for it to settle."""
    if not shutil.which('xset'):
        return
    waking = sleeping_output(outputs())
    environment = {**os.environ, 'DISPLAY': display, 'XAUTHORITY': xauthority}
    for command in (['xset', 'dpms', 'force', 'on'], ['xset', 's', 'reset']):
        subprocess.run(command, env=environment, capture_output=True, check=False)
    if waking:
        time.sleep(DPMS_WAKE_SETTLE_S)


def xrandr_query(display, xauthority):
    """The raw text of `xrandr --query`, or '' where xrandr is missing."""
    if not shutil.which('xrandr'):
        return ''
    return subprocess.run(['xrandr', '--query'], capture_output=True, text=True,
                          env={**os.environ, 'DISPLAY': display, 'XAUTHORITY': xauthority}).stdout


def display_mode(display, xauthority):
    """Each output the X screen shows a picture on, as `NAME WIDTH x HEIGHT at
    RATE Hz` by xrandr's current mode; None where xrandr is missing or no
    output is on."""
    return current_modes(xrandr_query(display, xauthority))


def current_modes(text):
    """The current mode of each connected output in `xrandr --query`'s text."""
    modes = [f'{output} {width} x {height} at {rate:g} Hz' for output, width, height, rate, _ in parsed_modes(text)]
    return ', '.join(modes) or None


def _rects_intersect(a, b):
    ax, ay, aw, ah = a
    bx, by, bw, bh = b
    return ax < bx + bw and ax + aw > bx and ay < by + bh and ay + ah > by


def current_refresh_hz(text, window_rect=None):
    """The refresh rate in Hz of the active output displaying `window_rect` in
    `xrandr --query`'s text. Returns the rate directly when there is one active
    output or all active outputs share one rate; with multiple mismatched
    outputs, requires `window_rect` to intersect outputs of a single rate, or
    returns None."""
    found = parsed_modes(text)
    if not found:
        return None
    rates = {rate for *_, rate, _ in found}
    if len(rates) == 1:
        return found[0][3]
    if window_rect is None:
        return None
    hit_rates = {rate for *_, rate, rect in found if rect is not None and _rects_intersect(rect, window_rect)}
    return next(iter(hit_rates)) if len(hit_rates) == 1 else None


def parsed_modes(text):
    """`(output, width, height, rate_hz, geometry)` for each connected output
    active in `xrandr --query`'s text, where `geometry` is `(x, y, w, h)` or
    None."""
    modes, output, geometry = [], None, None
    for line in text.splitlines():
        if found := re.match(r'(\S+) connected(?:\s+primary)?(?:\s+(\d+)x(\d+)([+-]\d+)([+-]\d+))?', line):
            output = found.group(1)
            geometry = (int(found.group(4)), int(found.group(5)), int(found.group(2)), int(found.group(3))) \
                if found.group(2) else None
        elif output and (size := re.match(r'\s+(\d+)x(\d+)', line)) and \
                (rate := re.search(r'(?<![\d.])([\d.]+)\*', line)):
            modes.append((output, size.group(1), size.group(2), float(rate.group(1)), geometry))
            output, geometry = None, None
        elif not line.startswith(' '):
            output, geometry = None, None
    return modes


def display_refresh_hz(display, xauthority, window_rect=None):
    """The active output's refresh rate in Hz by xrandr; None where missing or
    ambiguous across monitors."""
    return current_refresh_hz(xrandr_query(display, xauthority), window_rect)


def report_refresh_hz(legs, xrandr_text):
    """Single display refresh rate for the run's protocol: the common rate
    measured across legs, or None when any leg's output rate was unknown or
    legs ran on outputs with different rates."""
    if not legs:
        return current_refresh_hz(xrandr_text)
    rates = {leg.get('display_hz') for leg in legs}
    if None in rates or len(rates) != 1:
        return None
    return next(iter(rates))


def screen_key(name, present):
    """A screen's name in the run: vsync is the headline screen (`NAME`); an
    explicit uncapped screen is `NAME-uncapped`, so one run can hold both."""
    return name if present == 'vsync' else f'{name}-{present}'


# Swapchain present mode reported in an app's own log (e.g. Cranpose's
# `desktop present mode: pacing=Vsync chose Fifo; surface offers [...]`).
LOGGED_PRESENT_MODE = re.compile(r'desktop present mode:.*?\bchose\s+([A-Za-z0-9_]+)')
LOGGED_VULKAN_MODES = {
    'Fifo': 'Vulkan FIFO',
    'FifoRelaxed': 'Vulkan FIFO_RELAXED',
    'Immediate': 'Vulkan IMMEDIATE',
    'Mailbox': 'Vulkan MAILBOX',
}
LOGGED_GL_MODES = {
    'Fifo': 'GL swap interval 1',
    'FifoRelaxed': 'GL swap interval 1',
    'Immediate': 'GL swap interval 0',
    'Mailbox': 'GL swap interval 0',
}
# Fraction of `display_hz` a leg's peak present second must reach, and maximum
# relative deviation of median present interval from `1000 / display_hz`, to
# verify vsync from MangoHud presents alone.
VSYNC_PEAK_SHARE = 0.95
VSYNC_PERIOD_TOLERANCE = 0.05
# The observed present modes that hold presents to the display's refresh.
PACED_MODES = {'vsync', 'Vulkan FIFO', 'Vulkan FIFO_RELAXED', 'GL swap interval 1'}


def graphics_api(hooks, system):
    """`'vulkan'` or `'gl'` from MangoHud's attached hooks and logged GPU
    renderer string, or None when unidentified."""
    if 'vulkan' in hooks and 'gl' not in hooks:
        return 'vulkan'
    if 'gl' in hooks and 'vulkan' not in hooks:
        return 'gl'
    if 'vulkan' in hooks and 'gl' in hooks:
        # wgpu apps probe EGL/GLX before picking Vulkan; Mesa's GL renderer
        # string begins with `Mesa `, whereas Vulkan logs the VkPhysicalDevice
        # name (`Intel(R) UHD Graphics 730 (ADL-S GT1)`).
        return 'gl' if (system.get('gpu') or '').startswith('Mesa ') else 'vulkan'
    return None


def logged_present_mode(lines, hooks, system):
    """The swapchain present mode reported in the app's own log, or None."""
    chosen = None
    for line in lines or ():
        if match := LOGGED_PRESENT_MODE.search(line):
            chosen = match.group(1)
    if not chosen:
        return None
    if graphics_api(hooks, system) == 'gl':
        return LOGGED_GL_MODES.get(chosen)
    return LOGGED_VULKAN_MODES.get(chosen)


def pacing(lines, hooks, system, presents_by_second, interval_p50_ms, display_hz):
    """How the leg's presents were paced, by evidence alone, whatever drew
    them:
    1. Any second of MangoHud presents above `display_hz` proves `'no vsync'`.
    2. Otherwise, the swapchain mode printed by the app's own log.
    3. Otherwise, presents held at `display_hz` with median present interval at
       `1000 / display_hz` prove `'vsync'`.
    4. Anything else is `'unverified'`."""
    if display_hz and display_hz > 0 and presents_by_second:
        peak = max(presents_by_second)
        period_ms = 1000.0 / display_hz
        ceil_hz = math.ceil(display_hz)
        if peak > ceil_hz + 1 or (
            peak > ceil_hz and (interval_p50_ms is None or interval_p50_ms < period_ms * 0.99)
        ):
            return 'no vsync'
    if reported := logged_present_mode(lines, hooks, system):
        return reported
    if display_hz and display_hz > 0 and presents_by_second and interval_p50_ms is not None:
        peak = max(presents_by_second)
        period_ms = 1000.0 / display_hz
        if (
            peak >= display_hz * VSYNC_PEAK_SHARE
            and abs(interval_p50_ms - period_ms) <= period_ms * VSYNC_PERIOD_TOLERANCE
        ):
            return 'vsync'
    return 'unverified'


def present_sentence(presents, names):
    """What every subject presented with on each screen of the run."""
    def listed(items):
        return ' and '.join(items) if len(items) < 3 else f"{', '.join(items[:-1])} and {items[-1]}"
    return 'every subject ' + '; '.join(f"{PRESENT[present]['label']}, on "
                                        f"{listed([screen_key(name, present) for name in names])}"
                                        for present in presents)


def mangohud_version():
    result = subprocess.run(['mangohud', '--version'], capture_output=True, text=True)
    return result.stdout.strip() or result.stderr.strip() or 'unknown'


def mangohud_config(folder, present):
    """MangoHud's settings for one leg: no HUD, a row a frame in `folder`, a
    control socket the harness starts the log on, and the run's present
    setting."""
    return ','.join(('no_display', 'control=mangohud-%p', f'output_folder={folder}', 'log_interval=0',
                     *PRESENT[present]['options']))


class LogRow(NamedTuple):
    """One per-frame row from MangoHud's CSV log."""
    frametime: float
    elapsed: int
    cpu_mhz: float | None = None
    gpu_mhz: float | None = None


def _positive_float(cells, index):
    if index is None:
        return None
    try:
        value = float(cells[index])
    except ValueError:
        return None
    return value if value > 0 else None


def read_log(text):
    """MangoHud's log: the system line above the column names, and each row's
    `frametime` in milliseconds, `elapsed` in nanoseconds since MangoHud
    started the log, and positive `cpu_mhz` / `gpu_core_clock` readings."""
    lines = text.splitlines()
    header = next((at for at, line in enumerate(lines) if line.startswith('fps,frametime')), None)
    if header is None:
        return {}, []
    system = dict(zip(lines[header - 2].split(','), lines[header - 1].split(','))) if header >= 2 else {}
    names = lines[header].split(',')
    frametime, elapsed = names.index('frametime'), names.index('elapsed')
    cpu_col = names.index('cpu_mhz') if 'cpu_mhz' in names else None
    gpu_col = names.index('gpu_core_clock') if 'gpu_core_clock' in names else None
    rows = []
    for line in lines[header + 1:]:
        cells = line.split(',')
        if len(cells) == len(names):
            rows.append(LogRow(
                float(cells[frametime]),
                int(cells[elapsed]),
                _positive_float(cells, cpu_col),
                _positive_float(cells, gpu_col),
            ))
    return system, rows


def present_times(rows, created):
    """The monotonic time of each row's present: MangoHud created the file as
    it wrote the first row, `elapsed` of that row past its log's start."""
    if not rows:
        return []
    start = created - rows[0][1] / 1e9
    return [start + row[1] / 1e9 for row in rows]


def _add_weighted_clock(total, buckets, lo, hi, value):
    """Accumulates `value` weighted by duration across integer second buckets
    for the clipped interval `[lo, hi)`."""
    sec = int(lo)
    while lo < hi and sec < len(buckets):
        seg_end = min(hi, float(sec + 1))
        weight = seg_end - lo
        total[0] += value * weight
        total[1] += weight
        buckets[sec][0] += value * weight
        buckets[sec][1] += weight
        lo = seg_end
        sec += 1


def clock_readings(rows, created, launched, run_s, cpu_drawn=False):
    """Time-weighted leg mean and per-second `cpu_mhz` and active `gpu_mhz`
    parsed from MangoHud's per-frame CSV without adding any sampler during the
    run. Each row is weighted by the interval it covers (splitting rows that
    cross a second boundary across both seconds). Returns `None` for any metric
    without positive readings (never 0)."""
    if not rows or created is None or run_s <= 0:
        return {'cpu_mhz': None, 'gpu_mhz': None}
    stamps = present_times(rows, created)
    buckets = math.ceil(run_s)
    cpu_total, gpu_total = [0.0, 0.0], [0.0, 0.0]
    cpu_sec = [[0.0, 0.0] for _ in range(buckets)]
    gpu_sec = [[0.0, 0.0] for _ in range(buckets)]
    for index, (stamp, row) in enumerate(zip(stamps, rows)):
        end = stamp - launched
        prev = stamps[index - 1] - launched if index > 0 else end - (row.frametime / 1000.0 if row.frametime > 0 else 0.0)
        if prev >= end and row.frametime > 0:
            prev = end - row.frametime / 1000.0
        lo = max(0.0, prev)
        hi = min(run_s, end)
        if hi <= lo:
            continue
        if row.cpu_mhz is not None and row.cpu_mhz > 0:
            _add_weighted_clock(cpu_total, cpu_sec, lo, hi, row.cpu_mhz)
        if not cpu_drawn and row.gpu_mhz is not None and row.gpu_mhz > 0:
            _add_weighted_clock(gpu_total, gpu_sec, lo, hi, row.gpu_mhz)
    out = {
        'cpu_mhz': round(cpu_total[0] / cpu_total[1]) if cpu_total[1] > 0 else None,
        'gpu_mhz': round(gpu_total[0] / gpu_total[1]) if gpu_total[1] > 0 else None,
    }
    if cpu_total[1] > 0 or gpu_total[1] > 0:
        samples = {'t_ms': [round(min((second + 1) * 1000.0, run_s * 1000.0), 1) for second in range(buckets)]}
        if cpu_total[1] > 0:
            samples['cpu_mhz'] = [round(s[0] / s[1]) if s[1] > 0 else None for s in cpu_sec]
        if gpu_total[1] > 0:
            samples['gpu_mhz'] = [round(s[0] / s[1]) if s[1] > 0 else None for s in gpu_sec]
        out['samples'] = samples
    return out


def exceeds(presents, updates):
    """Whether `presents` outnumber `updates` past what the edges of one span
    can split differently."""
    return presents > updates + max(EDGE_FRAMES, EDGE_SHARE * updates)


class Created:
    """The monotonic time a file first appears in a folder, through inotify:
    a thread waits on it without polling."""

    def __init__(self, folder):
        self.at = None
        self.name = None
        self.fd = LIBC.inotify_init1(os.O_CLOEXEC)
        if self.fd < 0 or LIBC.inotify_add_watch(self.fd, str(folder).encode(), IN_CREATE) < 0:
            raise OSError(ctypes.get_errno(), 'inotify')
        self.closed = threading.Event()
        self.thread = threading.Thread(target=self.wait, daemon=True)
        self.thread.start()

    def wait(self):
        while not self.closed.is_set():
            ready, _, _ = select.select([self.fd], [], [], 0.5)
            if not ready:
                continue
            stamp = time.monotonic()
            events = os.read(self.fd, 4096)
            offset = 0
            # Each `struct inotify_event`: wd, mask, cookie, len, then the name.
            while offset + 16 <= len(events):
                _, _, _, length = struct.unpack_from('iIII', events, offset)
                name = events[offset + 16:offset + 16 + length].rstrip(b'\0').decode(errors='replace')
                offset += 16 + length
                if name.endswith('.csv') and not name.endswith('_summary.csv'):
                    self.at, self.name = stamp, name
                    return

    def close(self):
        self.closed.set()
        self.thread.join(timeout=2)
        os.close(self.fd)


# `presentwatch.c` reads, from the X server, the client process of each
# window made after it starts and the presents and changes of each window,
# with the first of each kind that showed more than one color: the harness
# builds it once a run.
PRESENTWATCH_SOURCE = HERE / 'presentwatch/presentwatch.c'


def build_presentwatch(folder):
    """`presentwatch` built into `folder` with the system's C compiler."""
    program = folder / 'presentwatch'
    flags = subprocess.run(['pkg-config', '--cflags', '--libs', 'xcb', 'xcb-damage', 'xcb-present', 'xcb-res'],
                           capture_output=True, text=True, check=True).stdout.split()
    subprocess.run(['cc', '-O2', '-o', str(program), str(PRESENTWATCH_SOURCE), *flags], check=True)
    return program


class PresentWatch:
    """The X server's presents and changes of each window over one launch:
    started before the app, so it selects each window of the app from its
    creation."""

    def __init__(self, program, display, xauthority):
        environment = {**os.environ, 'DISPLAY': display, 'XAUTHORITY': xauthority}
        self._stopped = False
        self._cleanup = None
        self.process = subprocess.Popen([str(program)], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                        env=environment, start_new_session=True)
        self._cleanup = run_cleanup.register(self.stop)
        if not self.process.stdout.readline().startswith('ready'):
            error = self.process.stderr.read().strip()
            self.stop()
            raise RuntimeError(f'presentwatch did not start: {error}')
        self.owners = {}
        self.seen = {'present': [], 'change': []}
        self.content = {}
        self.thread = threading.Thread(target=self.read, daemon=True)
        self.thread.start()

    def read(self):
        # Times are microseconds of the monotonic clock `time.monotonic` reads.
        for line in self.process.stdout:
            match line.split():
                case ['window', window, _, pid]:
                    self.owners[int(window)] = int(pid)
                case [('present' | 'change') as kind, window, time]:
                    self.seen[kind].append((int(time) / 1e6, int(window)))
                case ['content', kind, window, time]:
                    self.content[kind, int(window)] = int(time) / 1e6

    def stop(self):
        if self._stopped:
            return
        self._stopped = True
        run_cleanup.unregister(self._cleanup)
        self._cleanup = None
        run_cleanup.kill_process_group(self.process, timeout_s=5.0)
        if hasattr(self, 'thread'):
            self.thread.join(timeout=2)
        if self.process.stdout is not None:
            self.process.stdout.close()
        if self.process.stderr is not None:
            self.process.stderr.close()

    def windows_of(self, pids):
        """The windows whose client is one of `pids`, in the order they came."""
        return [window for window, pid in self.owners.items() if pid in pids]

    def first_frame(self, pids, since):
        """The first present at or after `since` on a window whose client is
        one of `pids`, from the window's first present that showed more than
        one color on, or None. The changes of the windows stand in for their
        presents when they had none: a picture put on the CPU reaches a window
        without a present."""
        windows = set(self.windows_of(pids))
        kind = 'present' if any(window in windows for _, window in self.seen['present']) else 'change'
        return min((stamp for stamp, window in self.seen[kind]
                    if window in windows and (kind, window) in self.content
                    and stamp >= max(since, self.content[kind, window])), default=None)


def proc_stat(pid):
    """A process's CPU ticks and its reaped children's, or None once it
    ended."""
    try:
        text = Path(f'/proc/{pid}/stat').read_text()
    except OSError:
        return None
    fields = text[text.rindex(')') + 2:].split()
    return int(fields[11]) + int(fields[12]), int(fields[13]) + int(fields[14])


def children(pid):
    """The processes every thread of `pid` started, from the kernel's own
    lists: no scan of every process."""
    found = []
    for task in Path(f'/proc/{pid}/task').glob('*/children'):
        try:
            found += [int(child) for child in task.read_text().split()]
        except OSError:
            continue
    return found


def tree(root):
    """`root` and every process below it."""
    found, pending = set(), [root]
    while pending:
        pid = pending.pop()
        if pid not in found:
            found.add(pid)
            pending.extend(children(pid))
    return found


def tree_ticks(pids, root):
    """The CPU ticks `pids` spent, with the children `root` reaped."""
    total = 0
    for pid in pids:
        if stat := proc_stat(pid):
            total += stat[0] + (stat[1] if pid == root else 0)
    return total


def machine_ticks():
    """Every core's busy and total ticks since boot."""
    cells = [int(cell) for cell in Path('/proc/stat').read_text().split('\n', 1)[0].split()[1:]]
    idle = cells[3] + cells[4]
    return sum(cells) - idle, sum(cells)


IO_PRESSURE = Path('/proc/pressure/io')


def io_stall_us():
    """Microseconds since boot with at least one task waiting for I/O."""
    try:
        for line in IO_PRESSURE.read_text().splitlines():
            if not line.startswith('some '):
                continue
            for field in line.split():
                if field.startswith('total='):
                    total = int(field.removeprefix('total='))
                    return total if total >= 0 else None
    except (OSError, ValueError):
        pass  # The kernel can omit pressure accounting.
    return None


# How often `/proc` is sampled during a leg to identify busy processes outside
# the measured app, and the cutoffs for the recorded disturber list.
DISTURBER_SAMPLE_S = 0.5
DISTURBER_MIN_CORES = 0.05
DISTURBER_LIMIT = 5


def snapshot_processes(proc_root=Path('/proc')):
    """Per-PID `(starttime, command, user, cpu_ticks)` across `proc_root`."""
    found = {}
    users = {}
    try:
        entries = list(proc_root.iterdir())
    except OSError:
        return found
    for entry in entries:
        if not entry.name.isdigit():
            continue
        try:
            text = (entry / 'stat').read_text()
            uid = os.stat(entry).st_uid
        except OSError:
            continue
        left = text.find('(')
        right = text.rfind(')')
        if left < 0 or right <= left:
            continue
        fields = text[right + 2:].split()
        if len(fields) <= 19:
            continue
        if uid not in users:
            try:
                users[uid] = pwd.getpwuid(uid).pw_name
            except KeyError:
                users[uid] = str(uid)
        found[int(entry.name)] = (
            int(fields[19]),
            text[left + 1:right],
            users[uid],
            int(fields[11]) + int(fields[12]),
        )
    return found


def top_disturbers(snapshots, excluded_pids, wall, limit=DISTURBER_LIMIT, min_cores=DISTURBER_MIN_CORES):
    """Top processes outside `excluded_pids` by CPU cores spent over `wall`,
    grouped by `(command, user)` across consecutive `/proc` snapshots."""
    if len(snapshots) < 2 or wall <= 0:
        return []
    ticks = {}
    for before, after in zip(snapshots, snapshots[1:]):
        for pid, (starttime, command, user, cpu) in after.items():
            if pid in excluded_pids:
                continue
            earlier = before.get(pid)
            delta = cpu - earlier[3] if earlier and earlier[0] == starttime else cpu
            if delta > 0:
                key = (command, user)
                ticks[key] = ticks.get(key, 0) + delta
    ranked = [
        {'command': command, 'user': user, 'cores': round(spent / TICKS / wall, 2)}
        for (command, user), spent in ticks.items()
    ]
    ranked = [row for row in ranked if row['cores'] >= min_cores]
    ranked.sort(key=lambda row: (-row['cores'], row['command'], row['user']))
    return ranked[:limit]


# How long the machine's own load is read for before each subject: the
# kernel counts every core's ticks a hundred times a second, so 2 s reads the
# load to 0.005 cores, and the reading holds the host lock 3 s less than
# `desktop.py`'s 5 s for each of the 60 subjects and screens of a night.
IDLE_SPAN_S = 2.0


def idle_cores(span_s=IDLE_SPAN_S):
    """The cores the machine keeps busy while no app runs, over `span_s`: its
    own background load. The kernel's tick counts, where `ps`'s whole seconds
    read a light load as none."""
    before = machine_ticks()[0]
    time.sleep(span_s)
    return (machine_ticks()[0] - before) / TICKS / span_s


def quiet_idle(max_idle, max_wait_s):
    """The idle load, read again while it stays above `max_idle`, for up to
    `max_wait_s`."""
    idle, started = idle_cores(), time.monotonic()
    while idle > max_idle and time.monotonic() - started < max_wait_s:
        idle = idle_cores()
    return idle


def display_server(display):
    """The X server of `display`, whose work on each present counts toward the
    app, as the window server's does on a Mac."""
    number = display.split(':')[-1].split('.')[0]
    for entry in Path('/proc').iterdir():
        if not entry.name.isdigit():
            continue
        try:
            command = (entry / 'cmdline').read_bytes().split(b'\0')
        except OSError:
            continue
        name = Path(command[0].decode(errors='replace')).name
        if name in ('Xorg', 'X', 'Xwayland', 'Xvfb') and f':{number}'.encode() in command:
            return int(entry.name)
    return None


def resident_mb(pids):
    total = 0
    for pid in pids:
        try:
            status = Path(f'/proc/{pid}/status').read_text()
        except OSError:
            continue
        if found := re.search(r'^VmRSS:\s+(\d+) kB', status, re.M):
            total += int(found.group(1)) * 1024
    return round(total / MB, 1)


def attachments(pids):
    """How MangoHud attached in the app's processes, and the graphics APIs its
    Mesa drivers serve: Vulkan where its layer or a Vulkan driver is mapped,
    GL where its OpenGL hooks or a GL driver are."""
    hooks, apis = set(), set()
    for pid in pids:
        try:
            maps = Path(f'/proc/{pid}/maps').read_text()
        except OSError:
            continue
        names = {Path(line.split()[-1]).name for line in maps.splitlines() if '/' in line}
        if 'libMangoHud.so' in names:
            hooks.add('vulkan')
        if 'libMangoHud_opengl.so' in names:
            hooks.add('gl')
        if any(name.startswith('libvulkan_') for name in names):
            apis.add('vulkan')
        if any(name.startswith(('libgallium', 'iris_dri', 'libGLX_mesa', 'libEGL_mesa')) for name in names):
            apis.add('gl')
    return sorted(hooks), sorted(apis)


DRM_SIZE_UNITS = {'b': 1, 'kib': 1024, 'mib': 1024 ** 2, 'gib': 1024 ** 3}


def parse_drm_bytes(value):
    """Bytes named by a Linux DRM fdinfo memory value (`2316 KiB`, `0`, ...)."""
    parts = value.split()
    if not parts:
        return 0
    try:
        amount = int(parts[0])
    except ValueError:
        return 0
    unit = parts[1].lower() if len(parts) > 1 else 'b'
    return amount * DRM_SIZE_UNITS.get(unit, 1)


def parse_drm_fdinfo(text):
    """`(client_key, driver, render_ns, resident_bytes)` from one DRM fdinfo
    entry, or None when it carries no `drm-client-id`."""
    info = {key.strip(): value.strip() for key, _, value in
            (line.partition(':') for line in text.splitlines())}
    if 'drm-client-id' not in info:
        return None
    render_ns = int(info.get('drm-engine-render', '0').split()[0])
    resident_bytes = sum(parse_drm_bytes(val) for key, val in info.items() if key.startswith('drm-resident-'))
    return (info.get('drm-pdev'), info['drm-client-id']), info.get('drm-driver'), render_ns, resident_bytes


def gpu_work(pids):
    """The milliseconds the GPU's render engine worked for the app's
    processes, the kernel drivers of those GPUs, and the resident GPU memory
    in MB of their DRM clients (`drm-resident-*`, or None when 0/absent),
    deduplicated by `(drm-pdev, drm-client-id)`."""
    clients = {}
    for pid in pids:
        try:
            files = list(Path(f'/proc/{pid}/fd').iterdir())
        except OSError:
            continue
        for file in files:
            try:
                if not os.readlink(file).startswith('/dev/dri/'):
                    continue
                text = (Path(f'/proc/{pid}/fdinfo') / file.name).read_text()
            except OSError:
                continue
            parsed = parse_drm_fdinfo(text)
            if parsed is not None:
                client_key, driver, render_ns, resident_bytes = parsed
                clients[client_key] = (driver, render_ns, resident_bytes)
    drivers = sorted({driver for driver, _, _ in clients.values() if driver})
    render_ms = round(sum(ns for _, ns, _ in clients.values()) / 1e6, 1)
    resident_total = sum(mem for _, _, mem in clients.values())
    gpu_ram_mb = round(resident_total / MB, 1) if resident_total > 0 else None
    return render_ms, drivers, gpu_ram_mb


# The renderers that draw on the CPU, as MangoHud's log names its GPU.
CPU_RENDERERS = ('llvmpipe', 'lavapipe', 'softpipe', 'swiftshader')


def drawn_on_cpu(render_ms, mangohud_gpu):
    """Whether an app drew on the CPU: its processes gave the GPU's render
    engine no work, or MangoHud's log names a software renderer as its GPU."""
    return not render_ms or any(name in (mangohud_gpu or '').lower() for name in CPU_RENDERERS)


def _visible_window(pid, display=None, xauthority=None, owned=()):
    """`(window_id, xwininfo_text, env)` for the first visible window of `pid`
    wider than 100 px on the X screen, or `(None, None, None)`. An app that
    names no `_NET_WM_PID`, as Makepad's, has the largest of the windows
    `owned` that the X server says are its."""
    if not shutil.which('xdotool') or not shutil.which('xwininfo'):
        return None, None, None
    env = dict(os.environ)
    if display is not None:
        env['DISPLAY'] = display
    if xauthority is not None:
        env['XAUTHORITY'] = xauthority
    windows = subprocess.run(['xdotool', 'search', '--onlyvisible', '--pid', str(pid)], capture_output=True,
                             text=True, env=env).stdout.split()
    if not windows and (largest := pictures.largest_window(owned, env)):
        windows = [str(largest)]
    for window in windows:
        info = subprocess.run(['xwininfo', '-id', window], capture_output=True, text=True, env=env).stdout
        width, height = re.search(r'Width: (\d+)', info), re.search(r'Height: (\d+)', info)
        if width and height and int(width.group(1)) > 100:
            return window, info, env
    return None, None, None


def window_info(pid, display=None, xauthority=None, owned=()):
    """`(size_str, geometry)` of the visible window of `pid` on the X screen,
    by its `_NET_WM_PID`, where `xdotool` and `xwininfo` are installed.
    `geometry` is `(x, y, width, height)` only when `xwininfo` reports both
    absolute coordinates; otherwise `geometry` is None so a multi-monitor setup
    never guesses `(0, 0)`."""
    _, info, _ = _visible_window(pid, display, xauthority, owned)
    if info is None:
        return None, None
    width, height = re.search(r'Width: (\d+)', info), re.search(r'Height: (\d+)', info)
    w, h = int(width.group(1)), int(height.group(1))
    size = f'{w} x {h}'
    x = re.search(r'Absolute upper-left X:\s*(-?\d+)', info)
    y = re.search(r'Absolute upper-left Y:\s*(-?\d+)', info)
    geom = (int(x.group(1)), int(y.group(1)), w, h) if (x and y) else None
    return size, geom


def window_title(pid, display=None, xauthority=None):
    """The title of the visible window of `pid` on the X screen, by its
    `_NET_WM_PID`, where `xdotool` and `xwininfo` are installed; None
    elsewhere."""
    window, info, env = _visible_window(pid, display, xauthority)
    if window is None:
        return None
    name = subprocess.run(['xdotool', 'getwindowname', window], capture_output=True,
                          text=True, env=env).stdout.strip()
    if name:
        return name
    if match := re.search(r'Window id: \S+ "([^"]+)"', info):
        return match.group(1)
    return None


def window_geometry(pid, display=None, xauthority=None):
    """`(x, y, width, height)` of the visible window of `pid` on the X screen,
    or None when coordinates or tools are missing."""
    return window_info(pid, display, xauthority)[1]


def window_size(pid, display=None, xauthority=None):
    """The size of the window of `pid`, by its `_NET_WM_PID`, where `xdotool`
    and `xwininfo` are installed; None elsewhere."""
    return window_info(pid, display, xauthority)[0]


UPDATE_PREFIX = 'PERF update '
# A complete `PERF update FRAME` record where FRAME ends at end-of-line,
# whitespace, or a log prefix (`[` from MangoHud, `(` from GTK) — never
# mid-token such as a timestamp `2026-11-29`.
UPDATE_LINE = re.compile(r'PERF update (\d+)(?=$|[\s\[(])')
# The second half of an `eprintln!("PERF update {frame}")` split across lines
# when another thread wrote a newline-terminated message between `"PERF update "`
# and `"{frame}\n"`: bare digits, digits before a log prefix, or digits before
# non-numeric text (excluding dates/times/floats/paths/hex).
SPLIT_FRAME = re.compile(r'^(\d+)(?:\s*$|([\[(].*)|([^\d\s.:/xX-].*))')


def split_frame(line, expected):
    """The frame number and trailing text from the continuation line of a split
    `PERF update ` record, or None when `line` is unrelated stderr. Raises
    `ValueError` when a candidate continuation does not match `expected`."""
    match = SPLIT_FRAME.match(line)
    if not match:
        return None
    frame = int(match.group(1))
    if frame != expected:
        raise ValueError(f'ambiguous PERF update continuation {frame}, expected {expected}: {line!r}')
    return frame, (match.group(2) or match.group(3) or '').strip()


class App:
    """One app started through `mangohud`, its output read by a thread that
    stamps each `PERF update` line as it arrives."""

    def __init__(self, name, args, server, stage, label, home, folder, freeze=0):
        self.name = name
        self.log = stage / f'{label}.log'
        profile = home / 'profile'
        page = f'{server.base}/index.html' if server else ''
        title = versions.window_title(name, args.scenario, args.tier)
        values = {'scenario': args.scenario, 'tier': args.tier, 'freeze': freeze, 'page': page,
                  'profile': profile, 'title': urllib.parse.quote(title)}
        command = ['mangohud', *(str(part).format(**values) for part in APPS[name])]
        environment = {**os.environ, **args.scale, 'MESA_SHADER_CACHE_DIR': str(home / 'mesa-shader-cache'),
                       'XAUTHORITY': args.xauthority, 'DISPLAY': args.display,
                       'PERF_SCENARIO': args.scenario, 'PERF_TIER': str(args.tier), 'PERF_FREEZE': str(freeze),
                       'PERF_TITLE': title,
                       'PERF_FONTS': str(stage / 'fonts'), 'PERF_CHAT': str(stage / 'chat-assets'),
                       'PERF_UPDATES': '1', 'MANGOHUD_CONFIG': mangohud_config(folder, args.present)}
        self.profile = f'--user-data-dir={profile}' if name in ('web', 'electron') else None
        self.updates = []
        self.first_frame = None
        self.lines = []
        self.pending_update = None
        self.read_error = None
        self._ended = False
        self._cleanup = None
        self.process, self.counters = cpu_counters.launch(lambda: subprocess.Popen(
            command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=environment,
            cwd=WORKING_DIRECTORY.get(name, home), start_new_session=True))
        self.pid = self.process.pid
        self._cleanup = run_cleanup.register(self.end)
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        try:
            with self.log.open('w') as log:
                for raw in self.process.stdout:
                    stamp = time.monotonic()
                    line = raw.decode(errors='replace').rstrip('\r\n')
                    if self.pending_update is not None:
                        expected = (self.updates[-1][1] + 1) if self.updates else 1
                        if continued := split_frame(line, expected):
                            frame, line = continued
                            self.updates.append((self.pending_update[0], frame))
                            self.pending_update = None
                            if not line:
                                continue
                        elif 'PERF update' in line:
                            raise ValueError(
                                f'incomplete PERF update before next update: {self.pending_update[1]!r}')
                    had_update = False
                    if matches := list(UPDATE_LINE.finditer(line)):
                        had_update = True
                        for match in matches:
                            self.updates.append((stamp, int(match.group(1))))
                        line = UPDATE_LINE.sub('', line)
                    if 'PERF update' in line:
                        remainder = line.replace(UPDATE_PREFIX, '', 1)
                        if UPDATE_PREFIX in line and 'PERF update' not in remainder:
                            had_update = True
                            self.pending_update = (stamp, line)
                            line = remainder
                        else:
                            raise ValueError(f'damaged PERF update record: {line!r}')
                    line = line.strip()
                    if had_update and not line:
                        continue
                    if self.first_frame is None and 'PERF first_frame' in line:
                        self.first_frame = stamp
                    log.write(line + '\n')
                    self.lines.append(line)
        except Exception as error:
            self.read_error = error

    def state(self):
        running = 'the app was still running' if self.process.poll() is None else 'the app had ended'
        drew = 'drew a first frame' if self.first_frame or self.updates else 'drew no frame yet'
        return f'{running}, {drew}{desktop.last_words([line.strip() for line in self.lines if line.strip()])}'

    def healthy(self):
        """Whether the app still runs and has not panicked: a leg counts only
        such an app, and one with no first frame by the end of its span is
        then still starting."""
        return self.process.poll() is None and not any('panicked at' in line for line in self.lines)

    def end(self):
        if self._ended:
            return
        self._ended = True
        run_cleanup.unregister(self._cleanup)
        self._cleanup = None
        patterns = (self.profile,) if self.profile else ()
        run_cleanup.kill_process_group(self.process, match_patterns=patterns, timeout_s=5.0)
        self.counters.close()
        if hasattr(self, 'reader'):
            self.reader.join(timeout=5)
        if self.process.stdout is not None:
            self.process.stdout.close()

    def stop(self, work):
        self.end()
        if self.log.exists():
            shutil.copy(self.log, work / self.log.name)


class Control:
    """MangoHud's control socket in the app's processes: a thread finds it
    and starts the log through it at once."""

    def __init__(self, app):
        self.app = app
        self.socket = None
        self.started = None
        self.stopped = threading.Event()
        self.thread = threading.Thread(target=self.start, daemon=True)
        self.thread.start()

    def start(self):
        deadline = time.monotonic() + CONTROL_WAIT_S
        while not self.stopped.is_set() and time.monotonic() < deadline:
            # `control=mangohud-%p` names the socket after the process MangoHud
            # runs in: the app's, or a browser's GPU process below it.
            for pid in sorted(tree(self.app.pid)):
                connection = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    connection.connect(f'\0mangohud-{pid}')
                    connection.sendall(b':logging=1;')
                except OSError:
                    connection.close()
                    continue
                self.socket, self.started = connection, time.monotonic()
                return
            time.sleep(CONTROL_POLL_S)

    def finish(self):
        """Ends the log, which writes MangoHud's summary beside it."""
        self.stopped.set()
        self.thread.join(timeout=2)
        if self.socket:
            try:
                self.socket.sendall(b':logging=0;')
            except OSError:
                pass  # The app ended.
            time.sleep(0.2)
            self.socket.close()
            self.socket = None

    def close(self):
        self.stopped.set()
        if self.thread.is_alive():
            self.thread.join(timeout=2)
        if self.socket is not None:
            try:
                self.socket.close()
            except OSError:
                pass
            self.socket = None


# How long past its run a page's report may come: a page reports once a
# second, each report holding the frames before it.
PAGE_REPORT_WAIT_S = 2.0


def page_updates_until(server, since, deadline):
    """A page's updates once its reports hold every frame before `deadline`,
    or those they hold `PAGE_REPORT_WAIT_S` after it."""
    while True:
        updates, covered = server.page_updates(since)
        if (covered is not None and covered >= deadline) or time.monotonic() >= deadline + PAGE_REPORT_WAIT_S:
            return updates
        time.sleep(0.05)


def measure(name, args, server, stage, label, home):
    """One launch measured from its start for `--run` seconds: its updates,
    MangoHud's presents, the CPU the app, its children and the X server spent,
    and the memory it held at the end."""
    work = args.output
    wake_display(args.display, args.xauthority)
    folder = stage / f'{label}-mangohud'
    folder.mkdir(parents=True)
    created = Created(folder)
    xserver = display_server(args.display)
    server_before = tree_ticks([xserver], None) if xserver else 0
    machine_before = machine_ticks()
    snapshots = [snapshot_processes()]
    mine_seen = set()
    # A page says its first frame to the server, not on its program's output.
    since = server.mark() if server else 0
    watch = None
    app = None
    control = None
    # A page tells its frames to the server, a program on its output.
    paged = server is not None and name in PAGE_APPS
    try:
        watch = PresentWatch(args.presentwatch, args.display, args.xauthority)
        io_before = io_stall_us()
        launched = time.monotonic()
        app = App(name, args, server, stage, label, home, folder)
        control = Control(app)
        deadline, sampled = launched + args.run, launched
        while (now := time.monotonic()) < deadline:
            if app.read_error is not None:
                raise RuntimeError(f'{name} output reader failed: {app.read_error}')
            if app.process.poll() is not None:
                raise RuntimeError(f'{name} ended {now - launched:.1f} s after its launch; {app.state()}')
            if now - sampled >= DISTURBER_SAMPLE_S:
                sampled = now
                mine_seen.update(tree(app.pid))
                snapshots.append(snapshot_processes())
            time.sleep(0.05)
        if server and name in PAGE_APPS:
            server.hear_renderer_end(app.lines)
        ended = time.monotonic()
        io_after = io_stall_us()
        run_s = args.run
        if app.read_error is not None:
            raise RuntimeError(f'{name} output reader failed: {app.read_error}')
        drew = server.first_frame_at(since) if paged else \
            app.first_frame or (app.updates[0][0] if app.updates else None)
        mine = tree(app.pid)
        mine_seen.update(mine)
        cpu = tree_ticks(mine, app.pid) / TICKS
        counted_work = app.counters.read()
        server_cpu = (tree_ticks([xserver], None) - server_before) / TICKS if xserver else 0.0
        machine_after = machine_ticks()
        snapshots.append(snapshot_processes())
        ram = resident_mb(mine)
        hooks, apis = attachments(mine)
        render_ms, gpu_drivers, gpu_ram_mb = gpu_work(mine)
        window, geom = window_info(app.pid, args.display, args.xauthority, watch.windows_of(mine))
        control.finish()
        counted = page_updates_until(server, since, deadline) if paged else app.updates
        # The app's state is read before the harness stops it: an app that
        # ended or panicked in its span failed, with its last words.
        if not app.healthy():
            raise RuntimeError(f'{name} ended or panicked in its {run_s:.0f} s run; {app.state()}')
    finally:
        if control is not None:
            if hasattr(control, 'close'):
                control.close()
            else:
                control.stopped.set()
        if app is not None:
            app.stop(work)
        if watch is not None:
            watch.stop()
        created.close()
    # The first frame is the X server's first present on a window of the
    # app's processes that showed more than one color. A web view shows the
    # page's own parts before the page draws: a page counts from its first
    # picture of the app on, as on a Mac.
    first = watch.first_frame(mine_seen, drew if paged else launched) if drew is not None else None
    if app.read_error is not None:
        raise RuntimeError(f'{name} output reader failed: {app.read_error}')
    if app.pending_update is not None:
        raise RuntimeError(f'{name} output reader saw an incomplete PERF update: {app.pending_update[1]!r}')
    logs = sorted(path for path in folder.glob('*.csv') if not path.name.endswith('_summary.csv'))
    system, rows = read_log(logs[0].read_text()) if logs else ({}, [])
    if logs:
        kept = work / 'mangohud' / f'{label}.csv.gz'
        kept.parent.mkdir(parents=True, exist_ok=True)
        kept.write_bytes(gzip.compress(logs[0].read_bytes(), mtime=0))
    presents = [stamp for stamp in present_times(rows, created.at) if launched <= stamp < launched + run_s] \
        if created.at else []
    updates = [(stamp, frame) for stamp, frame in counted if launched <= stamp < launched + run_s]
    # An app with no first frame logged and shown in its span, or fewer than two
    # frames from its first, is a slow start, as on a Mac.
    slow_start = first is None or sum(1 for stamp, _ in updates if stamp >= first) < 2
    wall = ended - launched
    stall_ms = None
    if io_before is not None and io_after is not None and io_after >= io_before:
        stall_ms = (io_after - io_before) / 1000
    busy = (machine_after[0] - machine_before[0]) / TICKS / wall
    cores = cpu / wall + server_cpu / wall
    excluded = mine_seen | ({xserver} if xserver else set())
    disturbers = top_disturbers(snapshots, excluded, wall)
    is_cpu_drawn = drawn_on_cpu(render_ms, system.get('gpu'))
    leg = {
        'run_s': round(run_s, 3), 'first_frame_s': None if slow_start else round(first - launched, 3),
        'cpu_cores': round(cores, 2), 'server_cores': round(server_cpu / wall, 2),
        'io_stall_ms': stall_ms,
        'other_cores': round(max(0.0, busy - cores), 2), 'ram_mb': ram,
        'gpu_ram_mb': None if is_cpu_drawn else gpu_ram_mb,
        'mangohud_attach': hooks, 'graphics_api': apis, 'window': window,
        'gpu_render_ms': render_ms, 'gpu_drivers': gpu_drivers,
        'drawn_on_cpu': is_cpu_drawn,
        # The window manager left the window at another size than every
        # app asks for: a screen smaller than the window clamps it.
        # A window nobody could read may have any size.
        'window_mismatch': window != '{} x {}'.format(*WINDOW.get(name, desktop.DESKTOP_WINDOW)),
        'no_scanout': not scans_out(outputs()),
        'mangohud_log': f'mangohud/{label}.csv.gz' if logs else None,
        'mangohud_rows': len(rows),
        'mangohud_system': {key: system[key] for key in ('cpu', 'gpu', 'kernel', 'driver') if key in system},
    }
    if disturbers:
        leg['disturbers'] = disturbers
    if server and name in PAGE_APPS:
        # What the page said of itself, its frame requests among it.
        leg['page'] = server.page_record(since, launched, ended)
        desktop.check_page(name, leg['page'], run_s)
    xrandr = getattr(args, 'xrandr', None)
    leg_refresh_hz = current_refresh_hz(xrandr, geom) if xrandr is not None else getattr(args, 'refresh_hz', None)
    leg.update(update_counts(updates, launched, run_s))
    if slow_start:
        # A slow start keeps the frames of each second, zero where it moved
        # on to none.
        leg['slow_start'] = True
    leg.update(present_counts(presents, launched, run_s, updates))
    leg.update(clock_readings(rows, created.at, launched, run_s, cpu_drawn=is_cpu_drawn))
    leg['display_hz'] = leg_refresh_hz
    paced = pacing(app.lines, hooks, system, leg['mangohud_fps_by_second'], leg['interval_p50_ms'], leg_refresh_hz)
    leg['present_mode'] = 'CPU' if is_cpu_drawn else paced
    # A display held to its refresh shows at most one frame a refresh, drawn
    # on the GPU or the CPU.
    if paced in PACED_MODES and unshown_before_mangohud(leg):
        leg['updates_exceed_presents'] = True
    leg['shown_fps'] = shown_fps_for(updates, launched, None if slow_start else first, run_s, leg_refresh_hz)
    rate = leg['fps'] or leg['mangohud_fps']
    leg['cpu_ms_per_frame'] = round(cores * 1000 / rate, 2) if rate else None
    cycles, instructions = counted_work or (None, None)
    leg['cpu_mcycles_per_frame'] = millions_per_frame(cycles, wall, rate)
    leg['cpu_minstructions_per_frame'] = millions_per_frame(instructions, wall, rate)
    leg['gpu_ms_per_frame'] = round((render_ms / wall) / rate, 2) if (rate and not leg['drawn_on_cpu']) else None
    return leg


def millions_per_frame(count, wall, rate):
    """`count` over `wall` seconds at `rate` frames a second, in millions a
    frame, or None where nothing was counted or drawn."""
    return round(count / 1e6 / wall / rate, 3) if count is not None and rate else None


def shown_fps_for(updates, launched, first, run_s, refresh_hz):
    """The frames per second the display can show: each second's frames (the
    final partial second included) capped at `refresh_hz` over the part of
    that second from `first` on, divided by `run_s`."""
    if not updates or not refresh_hz or run_s <= 0:
        return None
    buckets = math.ceil(run_s)
    counts = [0] * buckets
    for stamp, _ in updates:
        offset = stamp - launched
        if 0.0 <= offset < run_s:
            counts[min(int(offset), buckets - 1)] += 1
    start = min(first, updates[0][0]) if first is not None else updates[0][0]
    first_s = max(0.0, start - launched)
    shown = 0.0
    for second, count in enumerate(counts):
        active = max(0.0, min(second + 1.0, run_s) - max(float(second), first_s))
        shown += min(count, refresh_hz * active)
    return round(shown / run_s, 1)


def update_counts(updates, launched, run_s):
    """What the app's own updates say of the leg: the harness's frame rate,
    over every second of the span."""
    times = [stamp for stamp, _ in updates]
    frames = [frame for _, frame in updates]
    return {
        'fps': round(len(times) / run_s, 1), 'frames': len(times),
        'frame_ms': [round((stamp - launched) * 1000, 1) for stamp in times],
        'fps_by_second': per_second(times, launched, run_s),
        # Frame numbers an update moved past without writing a line.
        'updates_skipped': sum(later - earlier - 1 for earlier, later in zip(frames, frames[1:]) if later > earlier + 1),
    }


def present_counts(presents, launched, run_s, updates):
    """What MangoHud's presents say of the leg over the same span from the
    launch as the updates, and how the two compare over the span both cover:
    from MangoHud's first row to the end."""
    if not presents:
        return {'mangohud_fps': None, 'mangohud_fps_by_second': [], 'mangohud_from_s': None, 'present_ms': [],
                'presents': 0, 'updates_in_presents_span': None, 'updates_before_mangohud': None,
                'presents_exceed_updates': None, 'updates_exceed_presents': None, 'interval_p50_ms': None,
                'interval_p99_ms': None}
    start = presents[0]
    # An app moves on to a frame before it presents it: the last update
    # before MangoHud's first present is the frame that present showed.
    first = max(bisect.bisect_left([stamp for stamp, _ in updates], start) - 1, 0)
    covered = len(updates) - first if updates else None
    intervals = sorted((later - earlier) * 1000 for earlier, later in zip(presents, presents[1:]))
    return {
        'mangohud_fps': round(len(presents) / run_s, 1),
        'mangohud_fps_by_second': per_second(presents, launched, run_s),
        'mangohud_from_s': round(start - launched, 3),
        'present_ms': [round((stamp - launched) * 1000, 1) for stamp in presents],
        'presents': len(presents), 'updates_in_presents_span': covered,
        # The updates before MangoHud's first row, which its log cannot show.
        'updates_before_mangohud': None if covered is None else len(updates) - covered,
        'presents_exceed_updates': None if covered is None else exceeds(len(presents), covered),
        # Frames the app moved on to and never presented: content that should
        # have moved on the screen and did not.
        'updates_exceed_presents': None if covered is None else exceeds(covered, len(presents)),
        'interval_p50_ms': round(desktop.percentile(intervals, 0.50), 2),
        'interval_p99_ms': round(desktop.percentile(intervals, 0.99), 2),
    }


def unshown_before_mangohud(leg):
    """Whether the leg's updates before MangoHud's first row outnumber the
    display's refreshes from its first update to that row. MangoHud's log
    holds no present before that row, but a display paced at its refresh
    shows at most one frame a refresh: the rest moved on to frames it never
    showed."""
    before = leg['updates_before_mangohud']
    if not before or not leg['display_hz']:
        return False
    return exceeds(before, leg['display_hz'] * (leg['mangohud_from_s'] - leg['frame_ms'][0] / 1000))


def format_disturbers(disturbers):
    """Readable summary of the top processes that disturbed a leg."""
    return ', '.join(f'{row["command"]} ({row["user"]}, {row["cores"]:g} cores)' for row in disturbers)


def undisturbed_leg(name, args, server, stage, label, start, home, idle, failures, round_index=0):
    """A leg of `start`, measured again up to three times while it fails or
    other processes disturb it; every leg measured is kept."""
    legs = []
    current_idle = idle
    for attempt in range(3):
        if attempt > 0 and legs and legs[-1]['disturbed'] and not legs[-1]['no_scanout']:
            current_idle = quiet_idle(args.max_idle, args.max_idle_wait)
        if start == STARTS[0]:
            clear_app_state()
            shutil.rmtree(home, ignore_errors=True)
            home.mkdir(parents=True)
            read_app_files(name)
        try:
            leg = measure(name, args, server, stage, f'{label}-{attempt + 1}', home)
        except (RuntimeError, OSError, subprocess.SubprocessError) as failure:
            print(f'{label:20} failed: {failure}', flush=True)
            failures.append({'subject': name, 'round': round_index, 'start': start,
                             'attempt': attempt + 1, 'label': f'{label}-{attempt + 1}',
                             'error': str(failure)[:600]})
            continue
        leg['round'] = round_index
        leg['attempt'] = attempt + 1
        leg['idle_other_cores'] = round(current_idle, 2)
        # A leg whose monitor went dark in a run that started on a lit one
        # is measured again, as one other processes disturbed.
        stall_ms = leg['io_stall_ms']
        leg['disturbed'] = (
            leg['other_cores'] > desktop.disturbed_limit(current_idle, args.max_others, args.max_idle)
            or (stall_ms is not None and stall_ms > args.run * 1000 * args.max_io_percent / 100)
            or (leg['no_scanout'] and args.scanout)
        )
        if not leg['disturbed']:
            leg.pop('disturbers', None)
        else:
            leg.setdefault('disturbers', [])
        legs.append(leg)
        extra = f', disturbers [{format_disturbers(leg["disturbers"])}]' if leg.get('disturbers') else ''
        if stall_ms is not None:
            extra += f', I/O wait {stall_ms:g} ms'
        print(f'{label:20} fps {leg["fps"]} mangohud {leg["mangohud_fps"]} from {leg["mangohud_from_s"]} s, '
              f'presents {leg["presents"]} updates {leg["updates_in_presents_span"]}, attach {leg["mangohud_attach"]}, '
              f'others {leg["other_cores"]}{extra}', flush=True)
        if not leg['disturbed']:
            break
    return legs


SUMMARY = ('fps', 'shown_fps', 'mangohud_fps', 'first_frame_s', 'cpu_ms_per_frame', 'cpu_mcycles_per_frame',
           'cpu_minstructions_per_frame', 'gpu_ms_per_frame', 'cpu_cores', 'server_cores', 'other_cores', 'ram_mb',
           'gpu_ram_mb', 'cpu_mhz', 'gpu_mhz')


def kept_legs(legs, name, start):
    """The undisturbed legs of `name` and `start`: what a start's summary reads."""
    return [leg for leg in legs if leg['subject'] == name and leg['start'] == start and not leg['disturbed']]


def summarize(legs, apps, start):
    """Per app, the medians over its undisturbed legs of `start`, and how many
    of them presented more pictures than the frames they moved on to."""
    summary = {}
    for name in apps:
        kept = kept_legs(legs, name, start)
        medians = {key: round(statistics.median(values), 2) for key in SUMMARY
                   if (values := [leg[key] for leg in kept if leg.get(key) is not None])}
        if kept:
            for mark in ('presents_exceed_updates', 'updates_exceed_presents'):
                medians[f'{mark}_legs'] = sum(1 for leg in kept if leg.get(mark))
        summary[name] = medians
    return summary


def no_presents(legs, apps, start):
    """Per app whose undisturbed legs of `start` all ran with no present in
    MangoHud's log, what MangoHud did in its processes."""
    reasons = {}
    for name in apps:
        kept = kept_legs(legs, name, start)
        if kept and not any(leg['presents'] for leg in kept):
            hooks = sorted({hook for leg in kept for hook in leg['mangohud_attach']})
            reasons[name] = f"MangoHud's {' and '.join(hooks)} hook loaded and logged no present" if hooks else \
                'MangoHud loaded into none of its processes'
    return reasons


def cpu_drawn(legs, apps, start):
    """Per app whose undisturbed legs of `start` all drew on the CPU, what
    showed it: the software renderer MangoHud's log names, or no work of the
    GPU's render engine for its processes."""
    reasons = {}
    for name in apps:
        kept = kept_legs(legs, name, start)
        if kept and all(leg['drawn_on_cpu'] for leg in kept):
            named = next((leg['mangohud_system']['gpu'] for leg in kept
                          if any(cpu in leg['mangohud_system'].get('gpu', '').lower() for cpu in CPU_RENDERERS)), None)
            reasons[name] = f'drawn on the CPU by {named}' if named else \
                "drawn on the CPU: the GPU's render engine did no work for its processes"
    return reasons


def present_modes(legs, apps, start):
    """Per app with undisturbed legs of `start`, its recorded present mode."""
    found = {}
    for name in apps:
        kept = kept_legs(legs, name, start)
        modes = sorted({leg['present_mode'] for leg in kept if leg.get('present_mode')})
        if modes:
            found[name] = ' / '.join(modes)
    return found


def measure_starts(name, args, server, stage, round_index, idle, home, screen):
    """Both starts of `name` on the screen `args` names, into `screen`'s legs
    and failures; a start after one that failed fails for its reason."""
    for start in STARTS:
        label = f'{args.key}-{name}-{round_index + 1}-{start}'
        measured = undisturbed_leg(name, args, server, stage, label, start, home, idle, screen['failures'],
                                   round_index=round_index)
        if not measured:
            reason = next(failure['error'] for failure in reversed(screen['failures']) if failure['subject'] == name)
            screen['failures'] += [{'subject': name, 'round': round_index, 'start': later,
                                    'error': f'its {start} start failed: {reason}'}
                                   for later in STARTS[STARTS.index(start) + 1:]]
            return
        screen['legs'] += [{'subject': name, 'round': round_index, 'start': start, **leg} for leg in measured]


def take_picture(name, args, server, stage, home):
    """`name`'s window on `args`' screen, stopped on frame `pictures.FREEZE`,
    into the screen's folder of pictures; why there is none, where there is
    none."""
    folder = stage / f'{args.key}-{name}-picture'
    folder.mkdir()
    wake_display(args.display, args.xauthority)
    since = server.mark() if server else 0
    paged = server is not None and name in PAGE_APPS
    watch = app = None
    try:
        watch = PresentWatch(args.presentwatch, args.display, args.xauthority)
        app = App(name, args, server, stage, folder.name, home, folder, freeze=pictures.FREEZE)
        allowed = REFERENCE_TIMEOUT_S if name == pictures.REFERENCE else PICTURE_TIMEOUT_S
        deadline = time.monotonic() + allowed
        while not any('PERF frozen' in line for line in app.lines) and \
                not (paged and server.heard_at('PERF frozen', since)):
            if not app.healthy():
                return f'it ended before frame {pictures.FREEZE}'
            if time.monotonic() > deadline:
                return f'it did not reach frame {pictures.FREEZE} in {allowed} s'
            time.sleep(0.1)
        # The frozen frame reaches the screen.
        time.sleep(0.5)
        shot = pictures.capture(watch.windows_of(tree(app.pid)), args.display, args.xauthority)
        kept = pictures.kept_in(args.output, args.key)
        kept.mkdir(parents=True, exist_ok=True)
        shot.save(kept / f'{name}.png')
        return None
    except (RuntimeError, subprocess.CalledProcessError) as error:
        return str(error)
    finally:
        if app is not None:
            app.stop(args.output)
        if watch is not None:
            watch.stop()


def round_home(stage, name, round_index):
    """The home folder of `name`'s starts in a round."""
    return stage / f'home-{name}-{round_index + 1}'


def measure_screens(screens, apps, server, stage, sizes=None):
    """Every app's rounds on every screen, `screens` holding each screen's
    arguments: one app at a time, on all its screens, in turns of the host lock
    (`desktop.in_host_turns`). The pictures and their comparison run beside CI
    jobs after the last app. Each screen's report, and how long each app took
    at most."""
    first = screens[0]
    found = {args.key: {'legs': [], 'failures': [], 'no_picture': {}} for args in screens}
    held = {}
    turns = desktop.measured_turns(first.rounds, apps, [(args, found[args.key]) for args in screens], first.host_lock)
    for round_index, name, shown in turns:
        taken = time.monotonic()
        idle = quiet_idle(first.max_idle, first.max_idle_wait)
        print(f'round {round_index + 1} {name}: the machine idles at {idle:.2f} cores', flush=True)
        home = round_home(stage, name, round_index)
        for args, screen in shown:
            measure_starts(name, args, server, stage, round_index, idle, home, screen)
        held[name] = max(held.get(name, 0.0), round(time.monotonic() - taken, 1))
    with desktop.builds_lock(first.host_lock and getattr(first, 'pictures', False)):
        for name in apps:
            for args in screens:
                if getattr(args, 'pictures', False) and args.present == first.present \
                        and desktop.shows(name, args.scenario):
                    launched = any(leg['subject'] == name for leg in found[args.key]['legs'])
                    if reason := take_picture(name, args, server, stage, round_home(stage, name, 0)) if launched \
                            else 'no launch of it was measured':
                        found[args.key]['no_picture'][name] = reason
        return [screen_report(args, apps, found[args.key], sizes=sizes) for args in screens], held


retried_attempts = desktop.retried_attempts


def disturbed_processes(legs, apps, start, limit=3):
    """Per app whose legs of `start` all stayed disturbed, the top processes
    recorded across those legs by peak CPU cores."""
    found = {}
    for name in apps:
        subject_legs = [leg for leg in legs if leg['subject'] == name and leg['start'] == start]
        if not subject_legs or not all(leg.get('disturbed') for leg in subject_legs):
            continue
        peaks = {}
        for leg in subject_legs:
            for proc in leg.get('disturbers') or []:
                key = (proc['command'], proc['user'])
                peaks[key] = max(peaks.get(key, 0.0), float(proc['cores']))
        if peaks:
            ranked = [{'command': command, 'user': user, 'cores': round(cores, 2)}
                      for (command, user), cores in peaks.items()]
            ranked.sort(key=lambda row: (-row['cores'], row['command'], row['user']))
            found[name] = ranked[:limit]
    return found


def screen_report(args, apps, screen, sizes=None):
    """One screen's legs, failures and each start's summary."""
    legs = screen['legs']
    width, height = desktop.DESKTOP_WINDOW
    scenario_name = getattr(args, 'scenario', None) or args.key
    shown = [name for name in apps if desktop.shows(name, scenario_name)]
    skipped = [name for name in apps if not desktop.shows(name, scenario_name)]
    return {'scenario': args.key, 'extras': f'tier {args.tier}, {width} x {height} window, '
                                            f'{PRESENT[args.present]["label"]}',
            'app_bytes': {name: size for name, size in (sizes or {}).items() if name in shown},
            'legs': legs, 'failures': screen['failures'], 'unimplemented': skipped,
            **({'pictures': judged} if getattr(args, 'pictures', False) and (judged := pictures.judge(
                args.output, args.key, screen['no_picture'])) else {}),
            'starts': {start: {'summary': summarize(legs, shown, start), 'verdicts': {},
                               'attempts': retried_attempts(legs, shown, start, screen['failures']),
                               'disturbers': disturbed_processes(legs, shown, start),
                               'no_presents': no_presents(legs, shown, start),
                               'cpu_drawn': cpu_drawn(legs, shown, start),
                               'present_mode': present_modes(legs, shown, start)} for start in STARTS}}


def unbuilt():
    """Why each app `build_apps.sh linux` did not build is missing."""
    if not UNBUILT.exists():
        return {}
    return dict(line.split(': ', 1) for line in UNBUILT.read_text().splitlines() if ': ' in line)


def device_name(legs):
    """The machine as MangoHud names its CPU and GPU, or as Linux does."""
    system = next((leg['mangohud_system'] for leg in legs if leg.get('mangohud_system')), {})
    cpu = system.get('cpu') or re.search(r'^model name\s*:\s*(.+)$', Path('/proc/cpuinfo').read_text(), re.M).group(1)
    return ' · '.join(part.strip() for part in (cpu, system.get('gpu', ''), 'Linux') if part.strip())


def driver_name(legs):
    """The graphics driver MangoHud logged, with the kernel DRM driver when
    recorded."""
    system = next((leg['mangohud_system'] for leg in legs if leg.get('mangohud_system', {}).get('driver')), {})
    driver = system.get('driver', '').strip()
    kernel = next((', '.join(leg['gpu_drivers']) for leg in legs if leg.get('gpu_drivers')), '')
    if driver and kernel:
        return f'{driver} ({kernel})'
    return driver or kernel or None


# How many seconds a subject may take to the frame its picture is taken on. The
# reference has longer: without its picture no subject has a comparison.
PICTURE_TIMEOUT_S = 30
REFERENCE_TIMEOUT_S = 90


# Version of this file's `PERF update` reader (2 = atomic emitter and validated
# split-line reader).
UPDATE_READER_VERSION = 2


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--apps', help='the apps to run; by default every app that is built')
    parser.add_argument('--release', help='the release tag `cranpose-release` was built at')
    parser.add_argument('--scenario', type=desktop.screen, action='append', metavar='NAME[:TIER]')
    parser.add_argument('--tier', type=int, default=16)
    parser.add_argument('--rounds', type=int, default=1)
    parser.add_argument('--run', type=float, default=10.0, help='seconds each launch is measured for, from its start')
    parser.add_argument('--presents', type=lambda text: text.split(','), default=['vsync'],
                        help='the present settings each screen runs with, of ' + ', '.join(PRESENT) +
                             '; vsync is the headline screen, uncapped is named NAME-uncapped')
    parser.add_argument('--display', default=os.environ.get('DISPLAY', ':0'))
    parser.add_argument('--xauthority', default=os.environ.get('XAUTHORITY', str(Path.home() / '.Xauthority')))
    parser.add_argument('--main', help='the commit the Cranpose app was built at, recorded with the run')
    parser.add_argument('--max-others', type=float, default=1.5)
    # Quiet 10 s gauntlet launches on samarch-1 spent 211 and 186 ms in I/O.
    parser.add_argument('--max-io-percent', type=float, default=4.0,
                        help='retry when I/O stalls exceed this percentage of the run')
    parser.add_argument('--max-idle-others', dest='max_idle', type=float, default=desktop.MAX_IDLE_OTHERS)
    parser.add_argument('--max-idle-wait', dest='max_idle_wait', type=float, default=desktop.MAX_IDLE_WAIT_S)
    parser.add_argument('--host-lock', action=argparse.BooleanOptionalAction, default=True)
    parser.add_argument('--pictures', action=argparse.BooleanOptionalAction, default=True,
                        help="hold each subject's picture of each screen to Compose's")
    args = parser.parse_args()
    if not 0 <= args.max_io_percent <= 100:
        parser.error('--max-io-percent must be between 0 and 100')
    args.release = args.release or None
    if not shutil.which('mangohud'):
        sys.exit('MangoHud is not installed: the distribution package `mangohud` provides it')
    if unknown := [present for present in args.presents if present not in PRESENT]:
        parser.error(f'unknown present setting {", ".join(unknown)}: one of {", ".join(PRESENT)}')
    screens = [(name, tier or args.tier) for name, tier in args.scenario or [('gauntlet', None)]]
    built = [name for name in APPS
             if (name != 'cranpose-release' or args.release)
             and (Path(APPS[name][0]).exists() or shutil.which(str(APPS[name][0])))]
    apps = args.apps.split(',') if args.apps else versions.in_turn(built)
    missing = {**{name: 'not built' for name in versions.PLATFORM_APPS['linux'] if name not in built}, **unbuilt()}
    print('not built:', ', '.join(missing) or 'none', flush=True)
    args.output.mkdir(parents=True, exist_ok=True)
    started, started_at = time.monotonic(), datetime.now(timezone.utc).isoformat(timespec='seconds')
    wake_display(args.display, args.xauthority)
    xrandr = xrandr_query(args.display, args.xauthority)
    found, mode = outputs(), current_modes(xrandr)
    args.xrandr = xrandr
    args.refresh_hz = current_refresh_hz(xrandr)
    args.scanout = scans_out(found)
    args.scale = scale_one(x_resources(args.display, args.xauthority))
    print('display:', mode, flush=True)
    if not scans_out(found):
        print('no output of the GPU is connected: every leg is marked no_scanout and the run is not published',
              flush=True)
    sizes = measured_sizes(apps)
    owned_executables = [str(command[0]) for name, command in APPS.items() if name != 'web']
    with run_cleanup.signal_guard():
        with run_cleanup.StageDir('gauntlet-linux-') as stage:
            killed, removed = run_cleanup.clean_previous_runs(
                ('gauntlet-linux-',), app_executables=owned_executables, active_stage=stage,
            )
            if killed or removed:
                print(f'cleaned {len(killed)} orphaned process(es) and {len(removed)} leftover gauntlet-linux-* dir(s)',
                      flush=True)
            server = desktop.serve_page() if any(name in PAGE_APPS for name in apps) else None
            try:
                args.presentwatch = build_presentwatch(stage)
                shutil.copytree(desktop.FONTS, stage / 'fonts')
                shutil.copytree(desktop.CHAT_ASSETS, stage / 'chat-assets')
                # A screen the run measures at more than one tier is named by its tier.
                repeated = {name for name, _ in screens if [screen for screen, _ in screens].count(name) > 1}
                screen_args = [argparse.Namespace(**{**vars(args), 'scenario': name, 'tier': tier, 'present': present,
                                                     'key': screen_key(f'{name}-tier-{tier}' if name in repeated else name,
                                                                       present)})
                               for present in args.presents for name, tier in screens]
                scenarios, held = measure_screens(screen_args, apps, server, stage, sizes=sizes)
            finally:
                if server is not None and hasattr(server, 'close'):
                    server.close()
    # An app that did not build stays a subject of the run, its reason the
    # failure of each of its starts.
    absent = {name: reason for name, reason in missing.items() if name not in apps}
    for scenario in scenarios:
        scenario['failures'] += [{'subject': name, 'start': start, 'error': reason}
                                 for name, reason in absent.items() for start in STARTS]
    built_versions = json.loads(BUILT_VERSIONS.read_text()) if BUILT_VERSIONS.exists() else {}
    legs = [leg for scenario in scenarios for leg in scenario['legs']]
    report = {
        'kind': 'frameworks', 'platform': 'linux', 'started_at': started_at, 'main': args.main,
        'release': args.release,
        'device': {'ro.product.model': device_name(legs)},
        'subjects': [versions.subject(name, 'linux', built_versions, args.release) for name in [*apps, *absent]],
        'protocol': {'run_s': args.run, 'starts': list(STARTS), 'rounds': args.rounds,
                     'max_other_cores': args.max_others, 'max_idle_other_cores': args.max_idle,
                     'max_io_percent': args.max_io_percent,
                     'present': present_sentence(args.presents, [name for name, _ in screens]),
                     'requested_presents': list(args.presents),
                     'display': mode, 'display_hz': report_refresh_hz(legs, xrandr), 'driver': driver_name(legs),
                     'update_reader': UPDATE_READER_VERSION, 'first_frame_reader': FIRST_FRAME_READER_VERSION,
                     'page_files': PAGE_FILES, 'app_order': versions.APP_ORDER_VERSION,
                     'scale': args.scale, 'mangohud': mangohud_version(),
                     'mangohud_config': {present: mangohud_config('LEG_FOLDER', present) for present in args.presents}},
        'display': {'name': args.display, 'mode': mode, 'outputs': found, 'scanout': scans_out(found)},
        'scenarios': scenarios,
        # The longest each app took under the host lock, on all its screens.
        'lock_held_s': held,
        'duration_s': round(time.monotonic() - started),
    }
    (args.output / 'report.json').write_text(json.dumps(report, indent=1))
    print(json.dumps([scenario['starts'] for scenario in scenarios]))


if __name__ == '__main__':
    main()
