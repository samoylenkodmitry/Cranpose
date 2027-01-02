"""`linux.py` counts MangoHud's presents from the launch beside the app's own
updates, marks a leg whose presents outnumber its updates, and marks every
leg of a display whose GPU scans nothing out."""
import argparse
import contextlib
import importlib.util
import json
import os
import shutil
import stat
import sys
import tempfile
import time
import unittest
from pathlib import Path
from contextlib import ExitStack
import threading
from unittest.mock import patch

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
SPEC = importlib.util.spec_from_file_location('linux', BENCHMARK / 'linux.py')
linux = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(linux)

# A MangoHud 0.8.4 log as its logger writes one: the system line, the column
# names, then a row a frame, `elapsed` in nanoseconds since its log started.
LOG = """os,cpu,gpu,ram,kernel,driver,cpuscheduler
Arch Linux,12th Gen Intel Core i5-12400,Intel(R) UHD Graphics 730 (ADL-S GT1),15.4,7.3.5,Mesa 26.3.1,
fps,frametime,cpu_load,cpu_power,gpu_load,cpu_temp,gpu_temp,gpu_core_clock,gpu_mem_clock,gpu_vram_used,gpu_power,ram_used,swap_used,process_rss,cpu_mhz,elapsed
60,16.6,10,0,20,40,0,1450,0,0,0,4.1,0,0.2,4400,250000000
60,16.7,10,0,20,40,0,1450,0,0,0,4.1,0,0.2,4400,266700000
60,16.6,10,0,20,40,0,1450,0,0,0,4.1,0,0.2,4400,283300000
"""


def patch_writing_created(stack, filename, csv_text, first_row_s):
    """Stub ``linux.Created`` so its timestamp sits ``first_row_s`` after ``launched``."""
    real_monotonic = linux.time.monotonic
    created_ready = False
    launched_at = []

    def record_monotonic():
        now = real_monotonic()
        if created_ready and not launched_at:
            launched_at.append(now)
        return now

    class WritingCreated:
        def __init__(self, folder):
            nonlocal created_ready
            (folder / filename).write_text(csv_text)
            created_ready = True

        @property
        def at(self):
            return launched_at[0] + first_row_s

        def close(self):
            pass

    stack.enter_context(patch.object(linux, 'Created', WritingCreated))
    stack.enter_context(patch.object(linux.time, 'monotonic', record_monotonic))


class PresentAtLaunch:
    """`linux.PresentWatch` without an X server: the app showed its first
    frame at its launch."""

    def __init__(self, *_):
        pass

    def stop(self):
        pass

    def windows_of(self, pids):
        return []

    def first_frame(self, _pids, since):
        return since


class MangoHudLogTest(unittest.TestCase):
    def test_rows_count_from_the_moment_mangohud_created_its_log_with_the_first_row(self):
        system, rows = linux.read_log(LOG)
        self.assertEqual(system['gpu'], 'Intel(R) UHD Graphics 730 (ADL-S GT1)')
        # The file appeared 10.25 s on the harness's clock, as the first row,
        # 0.25 s into MangoHud's log, was written.
        times = linux.present_times(rows, created=10.25)
        self.assertEqual([round(time, 4) for time in times], [10.25, 10.2667, 10.2833])

    def test_a_log_without_rows_has_no_presents(self):
        self.assertEqual(linux.read_log(''), ({}, []))
        self.assertEqual(linux.present_times([], created=1.0), [])


class PresentsAgainstUpdatesTest(unittest.TestCase):
    def test_presents_that_each_held_a_new_frame_are_not_marked(self):
        launched, run_s = 100.0, 3.0
        updates = [(launched + 0.5 + index / 60, index + 1) for index in range(150)]
        presents = [stamp + 0.001 for stamp, _ in updates[3:]]
        counted = linux.present_counts(presents, launched, run_s, updates)
        self.assertEqual(counted['presents'], 147)
        self.assertEqual(counted['updates_in_presents_span'], 147)
        self.assertEqual(counted['updates_before_mangohud'], 3)
        self.assertFalse(counted['presents_exceed_updates'])
        self.assertEqual(counted['mangohud_fps'], 49.0)
        self.assertEqual(counted['mangohud_from_s'], 0.551)

    def test_a_leg_that_presents_each_frame_twice_is_marked(self):
        launched, run_s = 0.0, 2.0
        updates = [(index / 30, index + 1) for index in range(60)]
        presents = sorted([stamp for stamp, _ in updates] + [stamp + 1 / 60 for stamp, _ in updates])
        counted = linux.present_counts(presents, launched, run_s, updates)
        self.assertTrue(counted['presents_exceed_updates'])
        self.assertEqual(linux.update_counts(updates, launched, run_s)['fps'], 30.0)
        self.assertEqual(counted['mangohud_fps'], 60.0)

    def test_a_leg_that_moves_on_to_frames_it_never_presents_is_marked(self):
        updates = [(index / 60, index + 1) for index in range(120)]
        presents = [stamp + 0.001 for stamp, _ in updates[::2]]
        counted = linux.present_counts(presents, 0.0, 2.0, updates)
        self.assertFalse(counted['presents_exceed_updates'])
        self.assertTrue(counted['updates_exceed_presents'])

    def test_two_frames_the_edges_split_differently_are_no_excess(self):
        self.assertFalse(linux.exceeds(102, 100))
        self.assertTrue(linux.exceeds(104, 100))

    def test_an_app_that_skips_frame_numbers_says_how_many(self):
        updates = [(0.1, 1), (0.2, 2), (0.3, 5)]
        self.assertEqual(linux.update_counts(updates, 0.0, 1.0)['updates_skipped'], 2)


class ScanoutTest(unittest.TestCase):
    def connectors(self, states):
        folder = Path(tempfile.mkdtemp())
        for name, (status, enabled, *power) in states.items():
            (folder / name).mkdir()
            (folder / name / 'status').write_text(status + '\n')
            (folder / name / 'enabled').write_text(enabled + '\n')
            (folder / name / 'dpms').write_text((power or ['On'])[0] + '\n')
        return linux.outputs(folder)

    def test_a_monitor_that_power_management_turned_off_scans_nothing_out(self):
        found = self.connectors({'card0-DP-1': ('connected', 'enabled', 'Off')})
        self.assertFalse(linux.scans_out(found))

    def test_a_gpu_with_every_output_disconnected_scans_nothing_out(self):
        found = self.connectors({'card0-HDMI-A-1': ('disconnected', 'disabled'),
                                 'card0-DP-1': ('disconnected', 'disabled')})
        self.assertFalse(linux.scans_out(found))

    def test_a_connected_and_enabled_output_scans_out(self):
        found = self.connectors({'card0-HDMI-A-1': ('connected', 'enabled'),
                                 'card0-DP-1': ('disconnected', 'disabled')})
        self.assertTrue(linux.scans_out(found))

    def test_a_connected_output_the_x_server_left_off_scans_nothing_out(self):
        found = self.connectors({'card0-HDMI-A-1': ('connected', 'disabled')})
        self.assertFalse(linux.scans_out(found))

    def test_wake_display_settles_only_when_waking_a_sleeping_output(self):
        slept = []
        with patch.object(linux.shutil, 'which', return_value='/usr/bin/xset'), \
                patch.object(linux.subprocess, 'run') as run_cmd, \
                patch.object(linux.time, 'sleep', side_effect=slept.append):
            with patch.object(linux, 'outputs', return_value={
                    'card0-DP-1': {'status': 'connected', 'enabled': 'enabled', 'dpms': 'Off'}}):
                linux.wake_display(':0', '/tmp/xauth')
            self.assertEqual(slept, [linux.DPMS_WAKE_SETTLE_S])
            self.assertEqual(run_cmd.call_count, 2)

            slept.clear()
            with patch.object(linux, 'outputs', return_value={
                    'card0-DP-1': {'status': 'connected', 'enabled': 'enabled', 'dpms': 'On'}}):
                linux.wake_display(':0', '/tmp/xauth')
            self.assertEqual(slept, [])

            with patch.object(linux, 'outputs', return_value={
                    'card0-DP-1': {'status': 'disconnected', 'enabled': 'disabled', 'dpms': 'Off'}}):
                linux.wake_display(':0', '/tmp/xauth')
            self.assertEqual(slept, [])


class SummaryTest(unittest.TestCase):
    def test_a_start_counts_its_legs_whose_presents_outnumbered_their_updates(self):
        legs = [{'subject': 'egui', 'start': 'first', 'disturbed': False, 'fps': 20.0, 'mangohud_fps': 40.0,
                 'presents_exceed_updates': True},
                {'subject': 'egui', 'start': 'first', 'disturbed': True, 'fps': 5.0, 'mangohud_fps': 5.0,
                 'presents_exceed_updates': False},
                {'subject': 'cranpose', 'start': 'first', 'disturbed': False, 'fps': 50.0, 'mangohud_fps': 50.0,
                 'presents_exceed_updates': False}]
        summary = linux.summarize(legs, ['egui', 'cranpose'], 'first')
        self.assertEqual(summary['egui'], {'fps': 20.0, 'mangohud_fps': 40.0, 'presents_exceed_updates_legs': 1,
                                           'updates_exceed_presents_legs': 0})
        self.assertEqual(summary['cranpose']['presents_exceed_updates_legs'], 0)

    def test_a_start_with_no_present_in_mangohuds_log_says_what_mangohud_did(self):
        legs = [{'subject': 'tauri', 'start': 'first', 'disturbed': False, 'presents': 0, 'mangohud_attach': ['gl']},
                {'subject': 'bui', 'start': 'first', 'disturbed': False, 'presents': 0, 'mangohud_attach': []},
                {'subject': 'egui', 'start': 'first', 'disturbed': False, 'presents': 0, 'mangohud_attach': ['gl']},
                {'subject': 'egui', 'start': 'first', 'disturbed': False, 'presents': 400, 'mangohud_attach': ['gl']}]
        self.assertEqual(linux.no_presents(legs, ['tauri', 'bui', 'egui'], 'first'),
                         {'tauri': "MangoHud's gl hook loaded and logged no present",
                          'bui': 'MangoHud loaded into none of its processes'})


class DisplayTest(unittest.TestCase):
    # samarch-1's screen on 2026-11-28, a monitor on DisplayPort at 200 Hz.
    XRANDR = """Screen 0: minimum 320 x 200, current 1920 x 1080, maximum 16384 x 16384
DP-1 connected 1920x1080+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   1920x1080     60.00 + 200.00*  144.00   120.00   100.00   119.88    50.00    59.94
   1680x1050     59.95
HDMI-1 disconnected (normal left inverted right x axis y axis)
DP-2 disconnected (normal left inverted right x axis y axis)
"""

    DUAL_XRANDR = """Screen 0: minimum 320 x 200, current 4480 x 1440, maximum 16384 x 16384
DP-1 connected primary 1920x1080+0+0 (normal left inverted right x axis y axis) 597mm x 336mm
   1920x1080     60.00 + 200.00*  144.00
HDMI-1 connected 2560x1440+1920+0 (normal left inverted right x axis y axis) 597mm x 336mm
   2560x1440     60.00*+
"""

    SAME_RATE_DUAL_XRANDR = """Screen 0: minimum 320 x 200, current 3840 x 1080, maximum 16384 x 16384
DP-1 connected primary 1920x1080+0+0 (normal)
   1920x1080     60.00*+
HDMI-1 connected 1920x1080+1920+0 (normal)
   1920x1080     60.00*+
"""

    def test_the_run_names_the_mode_each_connected_output_shows(self):
        self.assertEqual(linux.current_modes(self.XRANDR), 'DP-1 1920 x 1080 at 200 Hz')
        self.assertEqual(linux.current_refresh_hz(self.XRANDR), 200.0)
        self.assertIsNone(linux.current_modes('Screen 0: minimum 320 x 200, current 1024 x 768\n'
                                              'DP-1 disconnected (normal left inverted right)\n'))
        self.assertIsNone(linux.current_refresh_hz('Screen 0: minimum 320 x 200, current 1024 x 768\n'
                                                   'DP-1 disconnected (normal left inverted right)\n'))

    def test_multi_monitor_refresh_hz_follows_the_windows_output_or_stays_unknown(self):
        # Mismatched dual monitors without window geometry stay unknown (None).
        self.assertIsNone(linux.current_refresh_hz(self.DUAL_XRANDR))
        # Window on DP-1 gets 200 Hz; window on HDMI-1 gets 60 Hz.
        self.assertEqual(linux.current_refresh_hz(self.DUAL_XRANDR, (100, 100, 1280, 820)), 200.0)
        self.assertEqual(linux.current_refresh_hz(self.DUAL_XRANDR, (2000, 100, 1280, 820)), 60.0)
        # Window straddling mismatched monitors stays unknown (None).
        self.assertIsNone(linux.current_refresh_hz(self.DUAL_XRANDR, (1400, 100, 1280, 820)))
        # Dual monitors with identical refresh rate resolve unambiguously even without window geometry.
        self.assertEqual(linux.current_refresh_hz(self.SAME_RATE_DUAL_XRANDR), 60.0)
        self.assertEqual(linux.report_refresh_hz([{'display_hz': 60.0}, {'display_hz': 60.0}], self.DUAL_XRANDR), 60.0)
        self.assertIsNone(linux.report_refresh_hz([{'display_hz': 200.0}, {'display_hz': 60.0}], self.DUAL_XRANDR))
        self.assertIsNone(linux.report_refresh_hz([{'display_hz': 200.0}, {'display_hz': None}], self.DUAL_XRANDR))

    def test_shown_fps_caps_each_second_at_the_displays_refresh_rate(self):
        launched = 10.0
        # Uncapped loop far above 200 Hz (e.g. Freya on wall): second 0 starts at
        # 0.35 s so at most 130 pictures fit in it, then 200 in seconds 1..4.
        uncapped = [(launched + 0.35 + i * 0.0005, i + 1) for i in range(9000)]
        self.assertEqual(linux.shown_fps_for(uncapped, launched, launched + 0.35, 5.0, 200.0), 186.0)
        # Paced at 200 Hz: every frame stays within the refresh rate.
        paced = (
            [(launched + 0.1 + i * 0.2, i + 1) for i in range(4)]
            + [(launched + 1.0 + i * 0.15, i + 5) for i in range(6)]
            + [(launched + 2.0 + i / 200.0, i + 11) for i in range(198)]
            + [(launched + 3.0 + i / 200.0, i + 209) for i in range(200)]
            + [(launched + 4.0 + i / 200.0, i + 409) for i in range(200)]
        )
        self.assertEqual(linux.shown_fps_for(paced, launched, launched + 0.1, 5.0, 200.0), 121.6)
        # A 2.5 s run at 100 fps keeps its final partial 0.5 s bucket and divides by 2.5 s.
        fractional = [(launched + i / 100.0, i + 1) for i in range(250)]
        self.assertEqual(linux.shown_fps_for(fractional, launched, launched, 2.5, 200.0), 100.0)
        # Uncapped 2.5 s run at 1000 fps on a 200 Hz display caps the final 0.5 s bucket to 100.
        fast_fractional = [(launched + i / 1000.0, i + 1) for i in range(2500)]
        self.assertEqual(linux.shown_fps_for(fast_fractional, launched, launched, 2.5, 200.0), 200.0)
        # Early-stopped 5.4 s slow leg keeps the frames in its final 0.4 s partial second.
        early = [(launched + 0.4 + i * 0.45, i + 1) for i in range(11)]
        self.assertEqual(linux.shown_fps_for(early, launched, launched + 0.4, 5.4, 200.0), 2.0)
        self.assertIsNone(linux.shown_fps_for(fractional, launched, launched, 2.5, None))

    def test_driver_name_combines_mangohud_and_kernel_drivers(self):
        legs = [{'mangohud_system': {'driver': 'Mesa 26.3.1'}, 'gpu_drivers': ['i915']}]
        self.assertEqual(linux.driver_name(legs), 'Mesa 26.3.1 (i915)')
        self.assertEqual(linux.driver_name([{'mangohud_system': {}, 'gpu_drivers': ['xe']}]), 'xe')
        self.assertIsNone(linux.driver_name([{'mangohud_system': {}, 'gpu_drivers': []}]))

    def test_every_toolkit_draws_at_a_scale_of_one_whatever_dpi_the_server_names(self):
        scale = linux.scale_one('Xft*dpi:\t96\nXft.dpi:\t130\n')
        self.assertEqual(scale['GDK_DPI_SCALE'], '0.7385')
        self.assertEqual(scale['MAKEPAD_X11_SCALE'], '1.354167', 'the scale the X server gives its window')
        self.assertEqual(scale['WINIT_X11_SCALE_FACTOR'], '1')
        self.assertEqual(scale['CRANPOSE_FONT_SCALE'], '1')
        self.assertNotIn('GDK_DPI_SCALE', linux.scale_one(''))

    def test_each_present_setting_names_the_screens_it_ran(self):
        self.assertEqual(linux.screen_key('wall', 'vsync'), 'wall')
        self.assertEqual(linux.screen_key('wall', 'uncapped'), 'wall-uncapped')
        sentence = linux.present_sentence(['vsync', 'uncapped'], ['gauntlet', 'wall', 'patchwork'])
        self.assertTrue(sentence.startswith("every subject requests the display's refresh"))
        self.assertIn('on gauntlet, wall and patchwork; ', sentence)
        self.assertTrue(sentence.endswith('on gauntlet-uncapped, wall-uncapped and patchwork-uncapped'))

    def test_present_mode_comes_only_from_log_or_present_evidence_through_publication(self):
        publish_spec = importlib.util.spec_from_file_location(
            'publish', BENCHMARK.parents[1] / 'scripts/perf/publish.py')
        publish = importlib.util.module_from_spec(publish_spec)
        publish_spec.loader.exec_module(publish)

        def csv_at_rate(hz, run_s, gpu_name):
            period_ms = 1000.0 / hz
            count = int(hz * run_s)
            header = (
                'os,cpu,gpu,ram,kernel,driver,cpuscheduler\n'
                f'Arch,i5,{gpu_name},32GB,7.3.5,Mesa 26.3.1,none\n'
                'fps,frametime,cpu_load,gpu_load,cpu_temp,cpu_power,gpu_temp,gpu_core_clock,gpu_mem_clock,'
                'gpu_vram_used,gpu_power,ram_used,swap_used,process_rss,cpu_mhz,elapsed\n'
            )
            body = ''.join(
                f'{hz:.1f},{period_ms:.3f},0,0,0,0,0,1200,0,0,0,0,0,0,3800,{int(i * period_ms * 1_000_000)}\n'
                for i in range(count)
            )
            return header + body

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir, stage, work = root / 'bin', root / 'stage', root / 'work'
            bin_dir.mkdir()
            stage.mkdir()
            work.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(0o755)

            def make_app(name, extra_line=''):
                exe = root / f'{name}-app'
                extra = f'print({extra_line!r}, flush=True)\n' if extra_line else ''
                exe.write_text(
                    f'#!{sys.executable}\n'
                    'import sys, time\n'
                    f'{extra}'
                    'print("PERF first_frame 10 ms", flush=True)\n'
                    'for frame in range(1, 2000):\n'
                    '    print(f"PERF update {frame}", flush=True)\n'
                    '    time.sleep(0.01)\n'
                )
                exe.chmod(0o755)
                return exe

            apps = {
                'freya': [make_app('freya')],
                'egui': [make_app('egui')],
                'vizia': [make_app('vizia')],
                'cranpose': [make_app(
                    'cranpose',
                    'desktop present mode: pacing=Vsync chose Fifo; surface offers [Fifo, Immediate]',
                )],
                'cranpose_overridden': [make_app(
                    'cranpose_overridden',
                    'desktop present mode: pacing=Vsync chose Fifo; surface offers [Fifo, Immediate]',
                )],
            }
            run_s = 1.2
            csvs = {
                'freya': csv_at_rate(260, run_s, 'Intel(R) UHD Graphics 730 (ADL-S GT1)'),
                'egui': csv_at_rate(25, run_s, 'Intel(R) UHD Graphics 730 (ADL-S GT1)'),
                'vizia': csv_at_rate(200, run_s, 'Mesa Intel UHD Graphics 730 '),
                'cranpose': csv_at_rate(25, run_s, 'Intel(R) UHD Graphics 730 (ADL-S GT1)'),
                'cranpose_overridden': csv_at_rate(260, run_s, 'Intel(R) UHD Graphics 730 (ADL-S GT1)'),
            }

            class StubControl:
                def __init__(self, _app):
                    self.stopped = threading.Event()

                def finish(self):
                    pass

            def run_leg(name, present_request):
                args = argparse.Namespace(
                    presentwatch=None, output=work, scenario='wall', key=linux.screen_key('wall', present_request), tier=20,
                    present=present_request, run=run_s, display=':0', xauthority='', scale={},
                    xrandr=DisplayTest.XRANDR, refresh_hz=200.0,
                )
                with ExitStack() as stack:
                    stack.enter_context(patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}))
                    stack.enter_context(patch.dict(linux.APPS, apps))
                    stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                    patch_writing_created(stack, 'app_2026-11-29_00-00-00.csv', csvs[name], 0.02)
                    stack.enter_context(patch.object(linux, 'Control', StubControl))
                    stack.enter_context(patch.object(linux, 'PresentWatch', PresentAtLaunch))
                    stack.enter_context(patch.object(linux, 'display_server', lambda *_: None))
                    stack.enter_context(patch.object(linux, 'machine_ticks', lambda: (0, 1)))
                    stack.enter_context(patch.object(linux, 'snapshot_processes', lambda: {}))
                    stack.enter_context(patch.object(linux, 'tree', lambda pid: {pid}))
                    stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                    stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 50.0))
                    stack.enter_context(patch.object(linux, 'attachments', lambda *_: (['vulkan'], ['vulkan'])))
                    stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: (5.0, ['i915'], 32.0)))
                    stack.enter_context(patch.object(linux, 'window_info', lambda *_: ('1280 x 820', (0, 0, 1280, 820))))
                    stack.enter_context(patch.object(linux, 'outputs', lambda: {'card0-DP-1': {'status': 'connected', 'enabled': 'enabled', 'dpms': 'On'}}))
                    home = stage / f'home-{name}-{present_request}'
                    home.mkdir()
                    return args, linux.measure(name, args, None, stage, f'{name}-{present_request}', home)

            names = list(apps)
            legs = []
            vsync_args = None
            for name in names:
                vsync_args, leg = run_leg(name, 'vsync')
                legs.append({'subject': name, 'start': 'first', 'disturbed': False, **leg})
            # Requesting uncapped on a slow leg with no log mode still yields unverified, never the request.
            _, uncapped_slow = run_leg('egui', 'uncapped')
            self.assertEqual(uncapped_slow['present_mode'], 'unverified')

            screen = linux.screen_report(vsync_args, names, {'legs': legs, 'failures': []})
            report = {
                'kind': 'frameworks', 'started_at': '2026-11-30T05:00:00+00:00',
                'device': {'ro.product.model': '12th Gen Intel Core i5-12400 · UHD 730 · Linux'},
                'protocol': {
                    'run_s': run_s, 'starts': ['first', 'second'], 'mangohud': 'v0.8.4',
                    'display_hz': 200.0, 'requested_presents': ['vsync'],
                },
                'subjects': [{'name': name, 'label': name} for name in names],
                'scenarios': [screen],
            }
            entry = publish.index_entry(report, 'runs/linux-evidence.json')
            self.assertEqual(entry['protocol']['requested_presents'], ['vsync'])
            published_modes = entry['scenarios']['wall']['starts']['first']['present_mode']
            self.assertEqual(published_modes, {
                'freya': 'no vsync',
                'egui': 'unverified',
                'vizia': 'vsync',
                'cranpose': 'Vulkan FIFO',
                'cranpose_overridden': 'no vsync',
            })


class CpuDrawingTest(unittest.TestCase):
    def test_an_app_with_no_render_engine_work_or_a_software_renderer_drew_on_the_cpu(self):
        self.assertFalse(linux.drawn_on_cpu(151.0, 'Intel(R) UHD Graphics 730 (ADL-S GT1)'))
        self.assertTrue(linux.drawn_on_cpu(0.0, None))
        self.assertTrue(linux.drawn_on_cpu(3.0, 'llvmpipe (LLVM 21.1.6, 256 bits)'))
        # This test's own process holds no DRM file.
        self.assertEqual(linux.gpu_work([os.getpid()]), (0.0, [], None))

    def test_a_start_whose_legs_all_drew_on_the_cpu_says_what_showed_it(self):
        def leg(name, cpu, gpu=''):
            return {'subject': name, 'start': 'first', 'disturbed': False, 'drawn_on_cpu': cpu,
                    'mangohud_system': {'gpu': gpu} if gpu else {}}
        legs = [leg('bui', True), leg('zgui', True, 'llvmpipe (LLVM 21.1.6, 256 bits)'),
                leg('egui', True), leg('egui', False, 'Intel(R) UHD Graphics 730 (ADL-S GT1)')]
        self.assertEqual(linux.cpu_drawn(legs, ['bui', 'zgui', 'egui'], 'first'), {
            'bui': "drawn on the CPU: the GPU's render engine did no work for its processes",
            'zgui': 'drawn on the CPU by llvmpipe (LLVM 21.1.6, 256 bits)'})


class FailedStartTest(unittest.TestCase):
    def test_an_app_whose_first_start_fails_has_the_reason_on_its_second_start_too(self):
        def fails(*_):
            raise RuntimeError('makepad ended 0.1 s after its launch')
        args = argparse.Namespace(rounds=1, host_lock=False, scenario='gauntlet', key='gauntlet', tier=16,
                                  present='uncapped', max_idle=0.9, max_idle_wait=1.0, max_others=1.5)
        with patch.object(linux, 'measure', fails), patch.object(linux, 'quiet_idle', lambda *_: 0.2), \
                patch.object(linux, 'clear_app_state', lambda: None), tempfile.TemporaryDirectory() as stage:
            (screen,), held = linux.measure_screens([args], ['makepad'], None, Path(stage))
        reasons = {failure['start']: failure['error'] for failure in screen['failures']}
        self.assertEqual(reasons, {'first': 'makepad ended 0.1 s after its launch',
                                   'second': 'its first start failed: makepad ended 0.1 s after its launch'})
        self.assertEqual(screen['legs'], [])
        self.assertEqual(list(held), ['makepad'])


class InstalledFilesTest(unittest.TestCase):
    @unittest.skipUnless(hasattr(os, 'RWF_NOWAIT'), 'the system tells no file in memory from one on the disk')
    def test_every_first_start_finds_its_files_in_memory_as_after_an_install(self):
        def in_memory(path):
            with path.open('rb') as file:
                try:
                    return os.preadv(file.fileno(), [bytearray(1)], 0, os.RWF_NOWAIT) == 1
                except BlockingIOError:
                    return False

        def drop_from_memory(path):
            with path.open('rb') as file:
                os.fsync(file.fileno())
                os.posix_fadvise(file.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)

        # A folder on the disk: a file of a `/tmp` in memory never leaves it.
        with tempfile.TemporaryDirectory(dir=BENCHMARK) as folder:
            root = Path(folder)
            program = root / 'perf-compare-egui'
            program.write_bytes(b'e' * 8192)
            drop_from_memory(program)
            if in_memory(program):
                self.skipTest('this file system keeps its files in memory')
            drop_from_memory(program)
            found = []

            def measure(*_):
                found.append(in_memory(program))
                drop_from_memory(program)
                return {'io_stall_ms': 900 if len(found) == 1 else 0, 'other_cores': 0, 'no_scanout': False,
                        'fps': 0, 'mangohud_fps': 0, 'mangohud_from_s': 0, 'presents': 0,
                        'updates_in_presents_span': 0, 'mangohud_attach': []}

            args = argparse.Namespace(max_idle=0.9, max_idle_wait=0.0, max_others=1.5, run=10.0, max_io_percent=4.0,
                                      scanout=False)
            with patch.object(linux, 'measure', measure), patch.object(linux, 'clear_app_state', lambda: None), \
                    patch.object(linux, 'quiet_idle', lambda *_: 0.1), patch.dict(linux.APPS, {'egui': [program]}):
                legs = linux.undisturbed_leg('egui', args, None, root, 'egui-1-first', 'first', root / 'home', 0.1, [])
        self.assertEqual([leg['disturbed'] for leg in legs], [True, False])
        self.assertEqual(found, [True, True])


class PageUpdatesTest(unittest.TestCase):
    def test_a_pages_frames_go_onto_the_hosts_clock_and_cover_until_its_last_report(self):
        server = linux.desktop.BrowserServer(BENCHMARK)
        server.hear('PERF page updates 1000 900.0:1 950.5:2')
        server.hear('PERF page beat 1000 950 2 950')
        # A second with no frame still says how far the reports reach.
        server.hear('PERF page updates 2000')
        updates, covered = server.page_updates(0)
        self.assertEqual([frame for _, frame in updates], [1, 2])
        self.assertAlmostEqual(updates[1][0] - updates[0][0], 0.0505, places=6)
        # Each report holds the frames before its own clock.
        self.assertAlmostEqual(covered - updates[0][0], 1.1, places=6)
        self.assertEqual(server.page_updates(server.mark()), ([], None))


class MeasureOutputIntegrationTest(unittest.TestCase):
    def run_measured(self, writer_code, run_s=0.35):
        class StubCreated:
            at = None

            def __init__(self, _folder):
                pass

            def close(self):
                pass

        class StubControl:
            def __init__(self, _app):
                self.stopped = threading.Event()

            def finish(self):
                pass

        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            bin_dir = root / 'bin'
            bin_dir.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(0o755)
            writer = root / 'writer.py'
            writer.write_text(writer_code)
            stage, work, home = root / 'stage', root / 'work', root / 'home'
            for folder in (stage, work, home):
                folder.mkdir()
            args = argparse.Namespace(
                presentwatch=None, output=work, display=':0', xauthority='', scenario='wall', tier=20,
                scale={}, present='uncapped', run=run_s,
            )
            with ExitStack() as stack:
                stack.enter_context(patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}))
                stack.enter_context(patch.dict(linux.APPS, {'stub': [sys.executable, str(writer)]}))
                stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                stack.enter_context(patch.object(linux, 'Created', StubCreated))
                stack.enter_context(patch.object(linux, 'Control', StubControl))
                stack.enter_context(patch.object(linux, 'PresentWatch', PresentAtLaunch))
                stack.enter_context(patch.object(linux, 'display_server', lambda *_: None))
                stack.enter_context(patch.object(linux, 'machine_ticks', lambda: (0, 1)))
                stack.enter_context(patch.object(linux, 'tree', lambda *_: set()))
                stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 0.0))
                stack.enter_context(patch.object(linux, 'attachments', lambda *_: ([], [])))
                stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: (0.0, [], None)))
                stack.enter_context(patch.object(linux, 'window_info', lambda *_: (None, None)))
                stack.enter_context(patch.object(linux, 'outputs', lambda: {}))
                leg = linux.measure('stub', args, None, stage, 'wall-stub-1-first-1', home)
                log_text = (work / 'wall-stub-1-first-1.log').read_text()
                return leg, log_text

    def test_measure_reassembles_eprintln_split_updates_and_counts_every_frame(self):
        # Reproduces `cranpose-release`'s `eprintln!` 3-write split with MangoHud
        # stderr interleaved between `"PERF update "` and `"{frame}\n"` through
        # `measure()` and a real child subprocess. Every frame 1..20 must be
        # counted with zero drops.
        writer = """import os, time
os.write(2, b'PERF first_frame\\n')
for frame in range(1, 9):
    os.write(2, f'PERF update {frame}\\n'.encode())
os.write(2, b'PERF update ')
os.write(2, b'[2026-11-29 02:18:27.974] [MANGOHUD] [error] [cpu.cpp:794] Failed to initialize CPU power data\\n')
os.write(2, b'9\\n')
os.write(2, b'PERF update 10\\n')
os.write(2, b'PERF update 11')
os.write(2, b'[2026-11-29 02:18:28.000] [MANGOHUD] [info] trailing\\n')
os.write(2, b'\\n')
os.write(2, b'[2026-11-29 02:18:28.005] prefix PERF update 12 PERF update 13\\n')
os.write(2, b'PERF update ')
os.write(2, b'[2026-11-29 02:18:28.010] [MANGOHUD] [error] line 1\\n')
os.write(2, b'[2026-11-29 02:18:28.011] [MANGOHUD] [error] line 2\\n')
os.write(2, b'14[2026-11-29 02:18:28.012] [MANGOHUD] [info] after\\n')
os.write(2, b'\\n')
for frame in range(15, 21):
    os.write(2, f'PERF update {frame}\\n'.encode())
time.sleep(10)
"""
        leg, log_text = self.run_measured(writer)
        self.assertEqual(leg['frames'], 20)
        self.assertEqual(leg['updates_skipped'], 0)
        self.assertEqual(len(leg['frame_ms']), 20)
        self.assertEqual(leg['fps'], round(20 / leg['run_s'], 1))
        self.assertIn('Failed to initialize CPU power data', log_text)
        self.assertIn('[MANGOHUD] [error] line 2', log_text)

    def test_measure_fails_when_a_split_update_loses_its_frame_number(self):
        writer = """import os, time
os.write(2, b'PERF first_frame\\n')
os.write(2, b'PERF update 1\\n')
os.write(2, b'PERF update [2026-11-29 02:18:27.974] [MANGOHUD] [error] dropped frame\\n')
os.write(2, b'PERF update 3\\n')
time.sleep(10)
"""
        with self.assertRaisesRegex(RuntimeError, 'output reader failed'):
            self.run_measured(writer)

    def test_measure_fails_when_an_incomplete_update_never_finishes(self):
        writer = """import os, time
os.write(2, b'PERF first_frame\\n')
os.write(2, b'PERF update 1\\n')
os.write(2, b'PERF update [2026-11-29 02:18:27.974] [MANGOHUD] [error] truncated\\n')
time.sleep(10)
"""
        with self.assertRaisesRegex(RuntimeError, 'incomplete PERF update'):
            self.run_measured(writer, run_s=0.25)

    def test_measure_fails_when_an_unfinished_update_has_no_newline_before_stop(self):
        # Without a newline, the reader only receives `PERF update ` after
        # `app.stop()` ends the child past the deadline; it must still fail.
        writer = """import os, time
os.write(2, b'PERF first_frame\\n')
os.write(2, b'PERF update 1\\n')
os.write(2, b'PERF update ')
time.sleep(10)
"""
        with self.assertRaisesRegex(RuntimeError, 'incomplete PERF update'):
            self.run_measured(writer, run_s=0.25)

    def test_measure_fails_when_noise_makes_a_split_update_ambiguous(self):
        for noise in ('999', '999error'):
            with self.subTest(noise=noise):
                writer = (
                    "import os, time\n"
                    "os.write(2, b'PERF first_frame\\n')\n"
                    "os.write(2, b'PERF update 1\\n')\n"
                    "os.write(2, b'PERF update [2026-11-29 02:18:27.974] [MANGOHUD] [error] split\\n')\n"
                    f"os.write(2, {f'{noise}\n'.encode()!r})\n"
                    "os.write(2, b'2\\n')\n"
                    "os.write(2, b'PERF update 3\\n')\n"
                    "time.sleep(10)\n"
                )
                with self.assertRaisesRegex(RuntimeError, 'ambiguous PERF update continuation'):
                    self.run_measured(writer)


class FirstFrameFromServerTest(unittest.TestCase):
    """A leg's first frame is the first present the X server completed on a
    window of the app's processes that showed more than one color, or its
    first such change when its windows had no present, whenever the app logs
    its first frame."""

    # presentwatch's lines as the app hands them over, without an X server.
    WATCH = """import os, time
print('ready 0', flush=True)
feed = os.environ['PRESENTWATCH_FEED']
while not os.path.exists(feed):
    time.sleep(0.002)
with open(feed) as lines:
    while True:
        line = lines.readline()
        if line:
            print(line, end='', flush=True)
        else:
            time.sleep(0.002)
"""

    # Logs its first frame at once and shows it 0.2 s later through `show`,
    # after a window of another client showed content.
    APP = """import os, time
def say(line):
    with open(os.environ['PRESENTWATCH_FEED'], 'a') as feed:
        feed.write(line + '\\n')
# As presentwatch does, `content` marks the window's first of `kind` with content.
def seen(kind, window, content):
    now = int(time.monotonic() * 1e6)
    say(f'{kind} {window} {now}')
    if content:
        say(f'content {kind} {window} {now}')
print('PERF first_frame', flush=True)
say('window 9 1 1')
seen('present', 9, True)
say(f'window 7 1 {os.getpid()}')
SHOW
for frame in range(1, 30):
    print(f'PERF update {frame}', flush=True)
    time.sleep(0.01)
time.sleep(10)
"""

    def first_frame(self, show, kind):
        """The leg's first frame, and the span it must lie in by the app's own
        clock: the first content of `kind` in its window, counted from the
        app's first line and from before its launch."""
        class StubCreated:
            at = None

            def __init__(self, _folder):
                pass

            def close(self):
                pass

        class StubControl:
            def __init__(self, _app):
                self.stopped = threading.Event()

            def finish(self):
                pass

        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            bin_dir, stage, work, home = root / 'bin', root / 'stage', root / 'work', root / 'home'
            for folder in (bin_dir, stage, work, home):
                folder.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(0o755)
            watch = root / 'presentwatch'
            watch.write_text(f'#!{sys.executable}\n{self.WATCH}')
            watch.chmod(0o755)
            app = root / 'app.py'
            app.write_text(self.APP.replace('SHOW', show))
            args = argparse.Namespace(
                presentwatch=watch, output=work, display=':0', xauthority='', scenario='wall', tier=20,
                scale={}, present='vsync', run=1.5,
            )
            with ExitStack() as stack:
                stack.enter_context(patch.dict(os.environ, {
                    'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}',
                    'PRESENTWATCH_FEED': str(root / 'feed'),
                }))
                stack.enter_context(patch.dict(linux.APPS, {'stub': [sys.executable, str(app)]}))
                stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                stack.enter_context(patch.object(linux, 'Created', StubCreated))
                stack.enter_context(patch.object(linux, 'Control', StubControl))
                stack.enter_context(patch.object(linux, 'display_server', lambda *_: None))
                stack.enter_context(patch.object(linux, 'machine_ticks', lambda: (0, 1)))
                stack.enter_context(patch.object(linux, 'tree', lambda pid: {pid}))
                stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 0.0))
                stack.enter_context(patch.object(linux, 'attachments', lambda *_: ([], [])))
                stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: (0.0, [], None)))
                stack.enter_context(patch.object(linux, 'window_info', lambda *_: (None, None)))
                stack.enter_context(patch.object(linux, 'outputs', lambda: {}))
                before = time.monotonic()
                first = linux.measure('stub', args, None, stage, 'wall-stub-1-first-1', home)['first_frame_s']
            lines = (root / 'feed').read_text().splitlines()

            def stamp(start):
                return int(next(line for line in lines if line.startswith(start)).split()[-1]) / 1e6

            shown = stamp(f'content {kind} 7 ')
            # The leg rounds its first frame to a millisecond.
            return first, shown - stamp('present 9 ') - 0.001, shown - before + 0.001

    def test_the_first_frame_is_the_apps_first_present_that_shows_content_not_its_log_line(self):
        # The server maps the window with what its memory held, then the app
        # presents a cleared image and its first frame.
        first, earliest, latest = self.first_frame("""seen('change', 7, True)
seen('present', 7, False)
time.sleep(0.2)
seen('change', 7, True)
seen('present', 7, True)
time.sleep(0.2)
seen('present', 7, False)""", 'present')
        self.assertGreaterEqual(first, earliest)
        self.assertLessEqual(first, latest)

    def test_an_app_whose_windows_had_no_present_counts_its_first_change_that_shows_content(self):
        first, earliest, latest = self.first_frame("""seen('change', 7, False)
time.sleep(0.2)
seen('change', 7, True)
time.sleep(0.2)
seen('change', 7, False)""", 'change')
        self.assertGreaterEqual(first, earliest)
        self.assertLessEqual(first, latest)


class MeasureShownFpsIntegrationTest(unittest.TestCase):
    """Run real subprocesses through `linux.measure()` to verify shown_fps on
    fractional durations, legs stopped early on the slow-second rule, and
    multi-monitor window placement."""

    def _run_measure(self, script, run_s, refresh_hz=200.0,
                     xrandr=None, window_geom=(100, 100, 1280, 820), xwininfo_output=None):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / 'out'
            stage = root / 'stage'
            home = root / 'home'
            bin_dir = root / 'bin'
            for directory in (out, stage, home, bin_dir):
                directory.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(shim.stat().st_mode | stat.S_IXUSR)
            args = argparse.Namespace(
                presentwatch=None, output=out, display=':7', xauthority=str(root / 'selected.Xauthority'),
                run=run_s, scenario='gauntlet', key='gauntlet', tier=16,
                present='uncapped', refresh_hz=refresh_hz, xrandr=xrandr, scale={}, scanout=True,
                max_others=1.5, max_idle=0.9, max_idle_wait=1.0,
            )
            if xwininfo_output is not None:
                env_check = (
                    f'[ "$DISPLAY" = "{args.display}" ] && '
                    f'[ "$XAUTHORITY" = "{args.xauthority}" ] || exit 1\n'
                )
                xdotool = bin_dir / 'xdotool'
                xdotool.write_text(f'#!/bin/sh\n{env_check}echo 0x123456\n')
                xdotool.chmod(xdotool.stat().st_mode | stat.S_IXUSR)
                xwininfo = bin_dir / 'xwininfo'
                xwininfo.write_text(f"#!/bin/sh\n{env_check}cat <<'EOF'\n{xwininfo_output}\nEOF\n")
                xwininfo.chmod(xwininfo.stat().st_mode | stat.S_IXUSR)
            helper = root / 'app.py'
            helper.write_text(script)

            class FakeCreated:
                def __init__(self, _folder):
                    self.at = None

                def close(self):
                    pass

            class FakeControl:
                def __init__(self, _app):
                    self.stopped = threading.Event()

                def finish(self):
                    pass

            with ExitStack() as stack:
                # Parent environment holds different DISPLAY/XAUTHORITY so probes must use
                # the selected args.display and args.xauthority explicitly.
                stack.enter_context(patch.dict(os.environ, {
                    'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}',
                    'DISPLAY': ':99',
                    'XAUTHORITY': str(root / 'wrong.Xauthority'),
                }))
                stack.enter_context(patch.dict(linux.APPS, {'testapp': [sys.executable, '-u', str(helper)]}))
                stack.enter_context(patch.object(linux, 'Created', FakeCreated))
                stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                stack.enter_context(patch.object(linux, 'display_server', lambda *_: None))
                stack.enter_context(patch.object(linux, 'machine_ticks', lambda: (0, 0)))
                stack.enter_context(patch.object(linux, 'tree', lambda pid: [pid]))
                stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 10.0))
                stack.enter_context(patch.object(linux, 'attachments', lambda *_: ([], [])))
                stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: (0.0, [], None)))
                if xwininfo_output is None:
                    size = f'{window_geom[2]} x {window_geom[3]}' if window_geom else None
                    stack.enter_context(patch.object(linux, 'window_info', lambda *_: (size, window_geom)))
                stack.enter_context(patch.object(linux, 'outputs', lambda *_: {}))
                stack.enter_context(patch.object(linux, 'scans_out', lambda *_: True))
                stack.enter_context(patch.object(linux, 'Control', FakeControl))
                stack.enter_context(patch.object(linux, 'PresentWatch', PresentAtLaunch))
                return linux.measure('testapp', args, None, stage, 'leg-1', home)

    def test_fractional_duration_keeps_its_partial_second_in_shown_fps(self):
        script = (
            'import sys, time\n'
            'print("PERF first_frame 10 ms", flush=True)\n'
            'for frame in range(1, 500):\n'
            '    print(f"PERF update {frame}", flush=True)\n'
            '    time.sleep(0.02)\n'
        )
        # 1.6 s run: one whole second plus a 0.6 s partial tail that MUST hold
        # frames, which the timeline keeps as its last, partial second.
        leg = self._run_measure(script, run_s=1.6, refresh_hz=200.0)
        self.assertEqual(len(leg['fps_by_second']), 2)
        tail_frames = [t for t in leg['frame_ms'] if t >= 1000.0]
        self.assertGreaterEqual(len(tail_frames), 5, f'expected tail frames in partial second: {leg["frame_ms"]}')
        self.assertGreaterEqual(leg['fps_by_second'][1], 5)
        dropped_tail_shown = round(leg['fps_by_second'][0] / leg['run_s'], 1)
        self.assertGreater(leg['shown_fps'], dropped_tail_shown)
        self.assertEqual(leg['shown_fps'], leg['fps'])

    # The writer must exceed 200 Hz until the harness stops it. A tight
    # loop can fill the reader's frame list faster than it can end the leg.
    FAST_APP = """
import itertools
import time
print("PERF first_frame 10 ms", flush=True)
for frame in itertools.count(1):
    print(f"PERF update {frame}", flush=True)
    time.sleep(0.001)
"""

    def test_fractional_uncapped_leg_caps_partial_second_to_refresh_hz(self):
        leg = self._run_measure(self.FAST_APP, run_s=0.6, refresh_hz=200.0)
        # The partial second is the timeline's only one, every frame in it.
        self.assertEqual(len(leg['fps_by_second']), 1)
        self.assertGreater(leg['fps'], 200.0)
        self.assertGreater(leg['shown_fps'], 0.0)
        self.assertLessEqual(leg['shown_fps'], 200.0)

    def test_dual_monitor_leg_uses_windows_output_or_omits_shown_fps_when_unknown(self):
        # Window on HDMI-1 (60 Hz) beside DP-1 (200 Hz) via real xdotool/xwininfo
        # output must cap at 60 Hz, not 200 Hz.
        on_hdmi = self._run_measure(
            self.FAST_APP, run_s=0.6, refresh_hz=None, xrandr=DisplayTest.DUAL_XRANDR,
            xwininfo_output=(
                '  Absolute upper-left X:  2000\n'
                '  Absolute upper-left Y:  100\n'
                '  Width: 1280\n'
                '  Height: 820\n'
            ),
        )
        self.assertEqual(on_hdmi['window'], '1280 x 820')
        self.assertEqual(on_hdmi['display_hz'], 60.0)
        self.assertGreater(on_hdmi['fps'], 200.0)
        self.assertGreater(on_hdmi['shown_fps'], 0.0)
        self.assertLessEqual(on_hdmi['shown_fps'], 60.0)

        # When xwininfo reports size without Absolute upper-left X/Y on mismatched
        # dual monitors, linux.py must NOT fall back to (0, 0) on DP-1 (200 Hz);
        # display_hz and shown_fps must both stay None while window size is kept.
        missing_coords = self._run_measure(
            self.FAST_APP, run_s=0.6, refresh_hz=None, xrandr=DisplayTest.DUAL_XRANDR,
            xwininfo_output='  Width: 1280\n  Height: 820\n',
        )
        self.assertEqual(missing_coords['window'], '1280 x 820')
        self.assertIsNone(missing_coords['display_hz'])
        self.assertIsNone(missing_coords['shown_fps'])

        # Without window geometry on mismatched dual monitors, refresh rate stays unknown
        # and shown_fps is omitted (None).
        unknown = self._run_measure(
            self.FAST_APP, run_s=0.6, refresh_hz=None, xrandr=DisplayTest.DUAL_XRANDR,
            window_geom=None,
        )
        self.assertIsNone(unknown['display_hz'])
        self.assertIsNone(unknown['shown_fps'])


class DisturbedRetryAndNamingTest(unittest.TestCase):
    def _write_proc_stat(self, proc_root, pid, comm, utime, stime=0, starttime=100):
        pid_dir = proc_root / str(pid)
        pid_dir.mkdir(exist_ok=True)
        # /proc/<pid>/stat: pid (comm) state ppid ... utime(14) stime(15) ... starttime(22)
        fields = ['S'] + ['0'] * 10 + [str(utime), str(stime), '0', '0', '20', '0', '1', '0', str(starttime), '0']
        (pid_dir / 'stat').write_text(f'{pid} ({comm}) ' + ' '.join(fields) + '\n')

    def _run_screens_with_load(self, load_per_attempt, *, rounds=1, fail_attempts=(), io_samples=None):
        class StubCreated:
            at = None

            def __init__(self, _folder):
                pass

            def close(self):
                pass

        class StubControl:
            def __init__(self, _app):
                self.stopped = threading.Event()

            def finish(self):
                pass

        writer_code = (
            'import sys, time\n'
            'print("PERF first_frame 10 ms", flush=True)\n'
            'for frame in range(1, 200):\n'
            '    print(f"PERF update {frame}", flush=True)\n'
            '    time.sleep(0.02)\n'
        )
        with tempfile.TemporaryDirectory() as root:
            root = Path(root)
            bin_dir = root / 'bin'
            bin_dir.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(0o755)
            writer = root / 'writer.py'
            writer.write_text(writer_code)
            stage, work, proc_root = root / 'stage', root / 'work', root / 'proc'
            for folder in (stage, work, proc_root):
                folder.mkdir()

            state = {'attempt': -1, 'ticks': 0, 'quiet_calls': 0}

            def fake_machine_ticks():
                idx = max(0, min(state['attempt'], len(load_per_attempt) - 1))
                extra_cores = load_per_attempt[idx]
                if state['ticks'] == 0:
                    state['ticks'] = 1000
                    return (1000, 10000)
                # Advance busy ticks to reflect `extra_cores` over the 0.25 s leg.
                delta = int(round(extra_cores * linux.TICKS * 0.25))
                state['ticks'] += delta
                return (state['ticks'], state['ticks'] + 10000)

            real_snapshot = linux.snapshot_processes

            def fake_snapshot():
                idx = max(0, min(state['attempt'], len(load_per_attempt) - 1))
                extra_cores = load_per_attempt[idx]
                # App tree (pid 9001) and X server (pid 9002) are always excluded.
                self._write_proc_stat(proc_root, 9001, 'perf-compare', 500 + state['ticks'])
                self._write_proc_stat(proc_root, 9002, 'Xorg', 200 + state['ticks'])
                if extra_cores > 0:
                    busy_ticks = int(round(extra_cores * linux.TICKS * 0.25)) if state['ticks'] > 1000 else 10
                    self._write_proc_stat(proc_root, 4242, 'rustc', busy_ticks)
                elif (proc_root / '4242').exists():
                    shutil.rmtree(proc_root / '4242')
                return real_snapshot(proc_root)

            real_measure = linux.measure

            def counting_measure(*m_args, **m_kwargs):
                state['attempt'] += 1
                state['ticks'] = 0
                if state['attempt'] in fail_attempts:
                    raise RuntimeError(f'simulated crash on launch {state["attempt"] + 1}')
                return real_measure(*m_args, **m_kwargs)

            def fake_quiet_idle(*_args):
                state['quiet_calls'] += 1
                return 0.1

            args = argparse.Namespace(
                presentwatch=None, output=work, display=':0', xauthority='', scenario='gauntlet', key='gauntlet',
                tier=16, scale={}, present='uncapped', run=0.25, rounds=rounds, host_lock=False,
                max_others=1.5, max_idle=0.9, max_idle_wait=0.0, max_io_percent=5.0, scanout=True, refresh_hz=200.0,
                xrandr=None,
            )
            with ExitStack() as stack:
                stack.enter_context(patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}))
                stack.enter_context(patch.dict(linux.APPS, {'stub': [sys.executable, str(writer)]}))
                stack.enter_context(patch.object(linux, 'STARTS', ('first',)))
                stack.enter_context(patch.object(linux, 'measure', counting_measure))
                stack.enter_context(patch.object(linux, 'quiet_idle', fake_quiet_idle))
                stack.enter_context(patch.object(linux, 'clear_app_state', lambda: None))
                stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                stack.enter_context(patch.object(linux, 'Created', StubCreated))
                stack.enter_context(patch.object(linux, 'Control', StubControl))
                stack.enter_context(patch.object(linux, 'PresentWatch', PresentAtLaunch))
                stack.enter_context(patch.object(linux, 'display_server', lambda *_: 9002))
                stack.enter_context(patch.object(linux, 'machine_ticks', fake_machine_ticks))
                pressure = stack.enter_context(patch.object(linux, 'IO_PRESSURE'))
                pressure.read_text.side_effect = io_samples or FileNotFoundError
                stack.enter_context(patch.object(linux, 'snapshot_processes', fake_snapshot))
                stack.enter_context(patch.object(linux, 'tree', lambda *_: {9001}))
                stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 0.0))
                stack.enter_context(patch.object(linux, 'attachments', lambda *_: ([], [])))
                stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: (10.0, ['i915'], 48.0)))
                stack.enter_context(patch.object(linux, 'window_info', lambda *_: ('1280 x 820', None)))
                stack.enter_context(patch.object(linux, 'outputs', lambda: {'card0-DP-1': {'status': 'connected', 'enabled': 'enabled', 'dpms': 'On'}}))
                (screen,), _held = linux.measure_screens([args], ['stub'], None, stage)
                return screen, state['quiet_calls']

    def test_io_stall_retries_a_quiet_launch_and_keeps_the_stalled_attempt(self):
        samples = [f'some avg10=0.00 avg60=0.01 avg300=0.05 total={total}\n'
                   'full avg10=0.00 avg60=0.00 avg300=0.00 total=700\n'
                   for total in (1_000_000, 1_190_000, 2_000_000, 2_012_500)]
        screen, _ = self._run_screens_with_load([0.1, 0.1], io_samples=samples)
        self.assertEqual([leg['disturbed'] for leg in screen['legs']], [True, False])
        # The retry spent exactly 5% of its 250 ms at I/O.
        self.assertEqual([leg['io_stall_ms'] for leg in screen['legs']], [190, 12.5])
        self.assertEqual(screen['starts']['first']['attempts'], {'stub': 2})

    def test_unavailable_io_pressure_keeps_the_cpu_verdict(self):
        for samples in ([PermissionError(), 'some total=1500000'], ['some total=100', 'some total=bad'],
                        ['full total=100', 'full total=180000'], ['some total=110', 'some total=100']):
            with self.subTest(samples=samples):
                screen, _ = self._run_screens_with_load([0.1], io_samples=samples)
                self.assertEqual([leg['disturbed'] for leg in screen['legs']], [False])
                self.assertIsNone(screen['legs'][0]['io_stall_ms'])

    def test_busy_process_causes_retry_and_keeps_both_attempts(self):
        screen, quiet_calls = self._run_screens_with_load([4.0, 0.0])
        # Initial quiet_idle before the subject plus one before the disturbed retry.
        self.assertEqual(quiet_calls, 2)
        self.assertEqual(len(screen['legs']), 2)
        first, second = screen['legs']
        self.assertTrue(first['disturbed'])
        self.assertEqual(first['attempt'], 1)
        self.assertTrue(first['disturbers'], f'expected disturbers on disturbed leg: {first}')
        self.assertEqual(first['disturbers'][0]['command'], 'rustc')
        self.assertGreater(first['disturbers'][0]['cores'], 1.5)
        self.assertFalse(second['disturbed'])
        self.assertEqual(second['attempt'], 2)
        self.assertNotIn('disturbers', second)
        start = screen['starts']['first']
        self.assertIn('fps', start['summary']['stub'])
        self.assertEqual(start['attempts'], {'stub': 2})
        self.assertEqual(start['disturbers'], {})

    def test_a_start_busy_throughout_its_round_is_measured_in_one_more(self):
        screen, _quiet_calls = self._run_screens_with_load([4.0, 4.0, 4.0, 0.0])
        self.assertEqual([(leg['round'], leg['attempt'], leg['disturbed']) for leg in screen['legs']],
                         [(0, 1, True), (0, 2, True), (0, 3, True), (1, 1, False)])
        start = screen['starts']['first']
        self.assertIn('fps', start['summary']['stub'])
        self.assertEqual(start['disturbers'], {})

    def test_persistent_busy_process_keeps_every_attempt_of_both_rounds_with_process_named(self):
        screen, quiet_calls = self._run_screens_with_load([4.0])
        self.assertEqual(quiet_calls, 6)
        self.assertEqual([(leg['round'], leg['attempt']) for leg in screen['legs']],
                         [(0, 1), (0, 2), (0, 3), (1, 1), (1, 2), (1, 3)])
        self.assertTrue(all(leg['disturbed'] for leg in screen['legs']))
        start = screen['starts']['first']
        self.assertEqual(start['summary']['stub'], {})
        self.assertEqual(start['attempts'], {})
        self.assertIn('stub', start['disturbers'])
        top = start['disturbers']['stub'][0]
        self.assertEqual(top['command'], 'rustc')
        self.assertTrue(top['user'])
        self.assertGreater(top['cores'], 1.5)
        # App process and Xorg must never be reported as disturbers.
        names = {proc['command'] for proc in start['disturbers']['stub']}
        self.assertNotIn('perf-compare', names)
        self.assertNotIn('Xorg', names)

    def test_failed_middle_attempt_records_round_and_attempt_and_reports_three_attempts(self):
        screen, _quiet_calls = self._run_screens_with_load([4.0, 0.0, 0.0], fail_attempts={1})
        self.assertEqual(len(screen['legs']), 2)
        self.assertEqual([(leg['round'], leg['attempt'], leg['disturbed']) for leg in screen['legs']],
                         [(0, 1, True), (0, 3, False)])
        self.assertEqual(len(screen['failures']), 1)
        failure = screen['failures'][0]
        self.assertEqual((failure['subject'], failure['round'], failure['start'], failure['attempt']),
                         ('stub', 0, 'first', 2))
        start = screen['starts']['first']
        self.assertIn('fps', start['summary']['stub'])
        self.assertEqual(start['attempts'], {'stub': 3})

    def test_two_rounds_with_one_retry_reports_two_attempts_not_three(self):
        screen, _quiet_calls = self._run_screens_with_load([0.0, 4.0, 0.0], rounds=2)
        self.assertEqual([(leg['round'], leg['attempt'], leg['disturbed']) for leg in screen['legs']],
                         [(0, 1, False), (1, 1, True), (1, 2, False)])
        start = screen['starts']['first']
        self.assertIn('fps', start['summary']['stub'])
        self.assertEqual(start['attempts'], {'stub': 2})


class AppSizeClocksAndDrmMemoryTest(unittest.TestCase):
    def test_app_bytes_counts_each_linux_packaging_layout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fonts = root / 'fonts'
            fonts.mkdir()
            (fonts / 'Roboto.ttf').write_bytes(b'f' * 100)
            chat = root / 'chat-assets'
            chat.mkdir()
            (chat / 'spin.gif').write_bytes(b'g' * 20)
            (chat / 'progress.svg').write_bytes(b's' * 30)
            www = root / 'web-app' / 'www'
            www.mkdir(parents=True)
            (www / 'index.html').write_bytes(b'w' * 400)

            single = root / 'egui-app' / 'target' / 'release' / 'perf-compare-egui'
            single.parent.mkdir(parents=True)
            single.write_bytes(b'e' * 1000)

            avalonia_dir = root / 'avalonia-app' / 'publish'
            avalonia_dir.mkdir(parents=True)
            avalonia_exe = avalonia_dir / 'PerfAvalonia'
            avalonia_exe.write_bytes(b'a' * 500)
            (avalonia_dir / 'libSkiaSharp.so').write_bytes(b's' * 700)

            compose_bin = root / 'PerfCompose' / 'bin' / 'PerfCompose'
            compose_bin.parent.mkdir(parents=True)
            compose_bin.write_bytes(b'c' * 200)
            compose_lib = root / 'PerfCompose' / 'lib' / 'runtime.jar'
            compose_lib.parent.mkdir(parents=True)
            compose_lib.write_bytes(b'j' * 3000)

            makepad_dir = root / 'makepad-app' / 'target' / 'release'
            makepad_dir.mkdir(parents=True)
            makepad_exe = makepad_dir / 'perf-compare-makepad'
            makepad_exe.write_bytes(b'm' * 600)
            (makepad_dir / 'makepad' / 'fonts').mkdir(parents=True)
            (makepad_dir / 'makepad' / 'fonts' / 'r.ttf').write_bytes(b'r' * 250)
            # Sibling Cargo build artifacts must not be counted in Makepad's size.
            (makepad_dir / 'deps').mkdir()
            (makepad_dir / 'deps' / 'unrelated.rlib').write_bytes(b'x' * 99999)

            tauri_exe = root / 'tauri-app' / 'perf-compare-tauri'
            tauri_exe.parent.mkdir(parents=True)
            tauri_exe.write_bytes(b't' * 800)

            electron_dir = root / 'PerfElectron-linux-x64'
            electron_dir.mkdir()
            electron_exe = electron_dir / 'PerfElectron'
            electron_exe.write_bytes(b'n' * 900)
            (electron_dir / 'libffmpeg.so').write_bytes(b'v' * 1100)

            apps = {
                'egui': [single],
                'avalonia': [avalonia_exe],
                'compose': [compose_bin],
                'makepad': [makepad_exe],
                'tauri': [tauri_exe],
                'electron': [electron_exe],
                'web': ['/usr/bin/google-chrome-stable'],
            }
            loose = 100 + 20 + 30
            with ExitStack() as stack:
                stack.enter_context(patch.object(linux, 'HERE', root))
                stack.enter_context(patch.object(linux, 'APPS', apps))
                stack.enter_context(patch.object(linux.desktop, 'FONTS', fonts))
                stack.enter_context(patch.object(linux.desktop, 'CHAT_ASSETS', chat))
                self.assertEqual(linux.app_bytes('egui'), loose + 1000)
                self.assertEqual(linux.app_bytes('avalonia'), loose + 500 + 700)
                self.assertEqual(linux.app_bytes('compose'), loose + 200 + 3000)
                self.assertEqual(linux.app_bytes('makepad'), 600 + 250)
                self.assertEqual(linux.app_bytes('web'), loose + 400)
                self.assertEqual(linux.app_bytes('tauri'), loose + 400 + 800)
                self.assertEqual(linux.app_bytes('electron'), loose + 400 + 900 + 1100)

    def test_clock_readings_extracts_leg_means_and_per_second_samples_and_omits_rc6_zero(self):
        csv_text = (
            'os,cpu,gpu,ram,kernel,driver,cpuscheduler\n'
            'Arch Linux,i5-12400,UHD 730,15.4,7.3.5,Mesa 26.3.1,\n'
            'fps,frametime,gpu_core_clock,cpu_mhz,elapsed\n'
            '2,500.0,0,3800,500000000\n'
            '2,500.0,900,4000,1000000000\n'
            '2,500.0,1300,4200,1500000000\n'
            '2,500.0,1400,4400,2000000000\n'
        )
        _, rows = linux.read_log(csv_text)
        # First row appeared at launched + 0.5 s (`elapsed` = 0.5 s -> log start == launched).
        readings = linux.clock_readings(rows, created=10.5, launched=10.0, run_s=2.0)
        self.assertEqual(readings['cpu_mhz'], 4100)
        self.assertEqual(readings['gpu_mhz'], 1200)
        self.assertEqual(readings['samples'], {
            't_ms': [1000.0, 2000.0],
            'cpu_mhz': [3900, 4300],
            'gpu_mhz': [900, 1350],
        })
        # CPU-drawn legs omit `gpu_mhz` while keeping `cpu_mhz`.
        cpu_only = linux.clock_readings(rows, created=10.5, launched=10.0, run_s=2.0, cpu_drawn=True)
        self.assertEqual(cpu_only['cpu_mhz'], 4100)
        self.assertIsNone(cpu_only['gpu_mhz'])
        self.assertNotIn('gpu_mhz', cpu_only['samples'])

        # All-zero RC6 GPU clocks must be omitted as None, never 0.
        rc6_csv = csv_text.replace(',900,', ',0,').replace(',1300,', ',0,').replace(',1400,', ',0,')
        _, rc6_rows = linux.read_log(rc6_csv)
        rc6 = linux.clock_readings(rc6_rows, created=10.5, launched=10.0, run_s=2.0)
        self.assertEqual(rc6['cpu_mhz'], 4100)
        self.assertIsNone(rc6['gpu_mhz'])
        self.assertNotIn('gpu_mhz', rc6['samples'])

    def test_parse_drm_fdinfo_parses_units_deduplicates_clients_and_omits_zero(self):
        self.assertEqual(linux.parse_drm_bytes('2316 KiB'), 2316 * 1024)
        self.assertEqual(linux.parse_drm_bytes('64 MiB'), 64 * 1024 ** 2)
        self.assertEqual(linux.parse_drm_bytes('1 GiB'), 1024 ** 3)
        self.assertEqual(linux.parse_drm_bytes('0'), 0)

        fdinfo_a = (
            'pos:\t0\n'
            'drm-driver:\ti915\n'
            'drm-client-id:\t42\n'
            'drm-pdev:\t0000:00:02.0\n'
            'drm-engine-render:\t12000000 ns\n'
            'drm-resident-system0:\t32768 KiB\n'
            'drm-resident-stolen-system0:\t16 MiB\n'
        )
        parsed = linux.parse_drm_fdinfo(fdinfo_a)
        self.assertEqual(parsed, (('0000:00:02.0', '42'), 'i915', 12_000_000, 48 * 1024 ** 2))

        fdinfo_zero = (
            'drm-driver:\ti915\n'
            'drm-client-id:\t99\n'
            'drm-pdev:\t0000:00:02.0\n'
            'drm-engine-render:\t5000000 ns\n'
            'drm-resident-system0:\t0\n'
        )
        self.assertEqual(linux.parse_drm_fdinfo(fdinfo_zero), (('0000:00:02.0', '99'), 'i915', 5_000_000, 0))

    def test_measure_and_publish_report_size_clocks_and_drm_memory_and_omit_when_absent(self):
        publish_spec = importlib.util.spec_from_file_location(
            'publish', BENCHMARK.parents[1] / 'scripts/perf/publish.py')
        publish = importlib.util.module_from_spec(publish_spec)
        publish_spec.loader.exec_module(publish)

        writer_code = (
            'import sys, time\n'
            'print("PERF first_frame 10 ms", flush=True)\n'
            'for frame in range(1, 200):\n'
            '    print(f"PERF update {frame}", flush=True)\n'
            '    time.sleep(0.02)\n'
        )
        csv_present = (
            'os,cpu,gpu,ram,kernel,driver,cpuscheduler\n'
            'Arch Linux,12th Gen Intel Core i5-12400,Intel(R) UHD Graphics 730 (ADL-S GT1),15.4,7.3.5,Mesa 26.3.1,\n'
            'fps,frametime,gpu_core_clock,gpu_vram_used,cpu_mhz,elapsed\n'
            '5,200.0,1200,0,4100,200000000\n'
            '5,200.0,1400,0,4300,400000000\n'
        )
        csv_absent = (
            'os,cpu,gpu,ram,kernel,driver,cpuscheduler\n'
            'Arch Linux,12th Gen Intel Core i5-12400,Intel(R) UHD Graphics 730 (ADL-S GT1),15.4,7.3.5,Mesa 26.3.1,\n'
            'fps,frametime,gpu_core_clock,gpu_vram_used,cpu_mhz,elapsed\n'
            '5,200.0,0,0,0,200000000\n'
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir, stage, work, home = root / 'bin', root / 'stage', root / 'work', root / 'home'
            for folder in (bin_dir, stage, work, home):
                folder.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(0o755)
            writer = root / 'writer.py'
            writer.write_text(writer_code)

            def run_case(csv_text, gpu_tuple, label, run_s=0.45, first_row_s=0.2):
                class StubControl:
                    def __init__(self, _app):
                        self.stopped = threading.Event()

                    def finish(self):
                        pass

                args = argparse.Namespace(
                    presentwatch=None, output=work, display=':0', xauthority='', scenario='gauntlet', key='gauntlet',
                    tier=11, scale={}, present='vsync', run=run_s, refresh_hz=200.0, xrandr=None,
                )
                with ExitStack() as stack:
                    stack.enter_context(patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}))
                    stack.enter_context(patch.dict(linux.APPS, {'stub': [sys.executable, '-u', str(writer)]}))
                    stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                    patch_writing_created(stack, 'app.csv', csv_text, first_row_s)
                    stack.enter_context(patch.object(linux, 'Control', StubControl))
                    stack.enter_context(patch.object(linux, 'PresentWatch', PresentAtLaunch))
                    stack.enter_context(patch.object(linux, 'display_server', lambda *_: None))
                    stack.enter_context(patch.object(linux, 'machine_ticks', lambda: (0, 1)))
                    stack.enter_context(patch.object(linux, 'snapshot_processes', lambda: {}))
                    stack.enter_context(patch.object(linux, 'tree', lambda pid: {pid}))
                    stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                    stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 120.0))
                    stack.enter_context(patch.object(linux, 'attachments', lambda *_: (['vulkan'], ['vulkan'])))
                    stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: gpu_tuple))
                    stack.enter_context(patch.object(linux, 'window_info', lambda *_: ('1280 x 820', None)))
                    stack.enter_context(patch.object(linux, 'outputs', lambda: {'card0-DP-1': {'status': 'connected', 'enabled': 'enabled', 'dpms': 'On'}}))
                    return linux.measure('stub', args, None, stage, label, home)

            present_leg = run_case(csv_present, (18.0, ['i915'], 64.5), 'present')
            absent_leg = run_case(csv_absent, (18.0, ['i915'], None), 'absent')

            self.assertEqual(present_leg['gpu_ram_mb'], 64.5)
            self.assertEqual(present_leg['cpu_mhz'], 4200)
            self.assertEqual(present_leg['gpu_mhz'], 1300)
            self.assertIn('samples', present_leg)
            self.assertEqual(present_leg['samples']['cpu_mhz'], [4200])
            self.assertEqual(present_leg['samples']['gpu_mhz'], [1300])

            self.assertIsNone(absent_leg['gpu_ram_mb'])
            self.assertIsNone(absent_leg['cpu_mhz'])
            self.assertIsNone(absent_leg['gpu_mhz'])
            self.assertNotIn('samples', absent_leg)

            args = argparse.Namespace(key='gauntlet', tier=11, present='vsync')
            screen = linux.screen_report(
                args, ['present', 'absent'],
                {'legs': [
                    {'subject': 'present', 'start': 'first', 'disturbed': False, **present_leg},
                    {'subject': 'absent', 'start': 'first', 'disturbed': False, **absent_leg},
                ], 'failures': []},
                sizes={'present': 12_582_912, 'absent': 8_388_608},
            )
            run = {
                'kind': 'frameworks', 'started_at': '2026-11-30T04:00:00+00:00',
                'device': {'ro.product.model': '12th Gen Intel Core i5-12400 · UHD 730 · Linux'},
                'protocol': {'run_s': 0.45, 'starts': ['first', 'second'], 'mangohud': 'v0.8.4'},
                'subjects': [{'name': 'present', 'label': 'Present'}, {'name': 'absent', 'label': 'Absent'}],
                'scenarios': [screen],
            }
            entry = publish.index_entry(run, 'runs/test.json')
            scenario = entry['scenarios']['gauntlet']
            self.assertEqual(scenario['app_bytes'], {'present': 12_582_912, 'absent': 8_388_608})
            first_summary = scenario['starts']['first']['summary']
            self.assertEqual(first_summary['present']['gpu_ram_mb'], 64.5)
            self.assertEqual(first_summary['present']['cpu_mhz'], 4200)
            self.assertEqual(first_summary['present']['gpu_mhz'], 1300)
            for key in ('gpu_ram_mb', 'cpu_mhz', 'gpu_mhz'):
                self.assertNotIn(key, first_summary['absent'])

            # Unequal frame intervals across seconds: 10 slow frames (100 ms each)
            # at 1000 MHz CPU / 600 MHz GPU in second 0, then 90 fast frames
            # (1/90 s each) at 3000 MHz CPU / 1200 MHz GPU in second 1.
            # Time-weighted means are 2000 MHz and 900 MHz (not frame means 2800 / 1140).
            unequal_rows = [
                'os,cpu,gpu,ram,kernel,driver,cpuscheduler',
                'Arch Linux,i5-12400,UHD 730,15.4,7.3.5,Mesa 26.3.1,',
                'fps,frametime,gpu_core_clock,gpu_vram_used,cpu_mhz,elapsed',
            ]
            for i in range(1, 11):
                unequal_rows.append(f'10,100.0,600,0,1000,{i * 100_000_000}')
            for i in range(1, 91):
                elapsed_ns = 1_000_000_000 + round(i * 1_000_000_000 / 90)
                unequal_rows.append(f'90,{1000.0 / 90:.3f},1200,0,3000,{elapsed_ns}')
            unequal_csv = '\n'.join(unequal_rows) + '\n'
            _, unequal_parsed = linux.read_log(unequal_csv)
            exact_unequal = linux.clock_readings(unequal_parsed, created=10.1, launched=10.0, run_s=2.0)
            self.assertEqual(exact_unequal['cpu_mhz'], 2000)
            self.assertEqual(exact_unequal['gpu_mhz'], 900)
            self.assertEqual(exact_unequal['samples']['cpu_mhz'], [1000, 3000])
            self.assertEqual(exact_unequal['samples']['gpu_mhz'], [600, 1200])

            unequal_leg = run_case(
                unequal_csv, (18.0, ['i915'], 40.0), 'unequal',
                run_s=2.0, first_row_s=0.1,
            )
            self.assertAlmostEqual(unequal_leg['cpu_mhz'], 2000, delta=5)
            self.assertAlmostEqual(unequal_leg['gpu_mhz'], 900, delta=5)
            self.assertAlmostEqual(unequal_leg['samples']['cpu_mhz'][0], 1000, delta=5)
            self.assertAlmostEqual(unequal_leg['samples']['cpu_mhz'][1], 3000, delta=5)
            self.assertAlmostEqual(unequal_leg['samples']['gpu_mhz'][0], 600, delta=5)
            self.assertAlmostEqual(unequal_leg['samples']['gpu_mhz'][1], 1200, delta=5)

            # A row crossing a second boundary splits its time weight between both seconds.
            split_csv = (
                'os,cpu,gpu,ram,kernel,driver,cpuscheduler\n'
                'Arch Linux,i5-12400,UHD 730,15.4,7.3.5,Mesa 26.3.1,\n'
                'fps,frametime,gpu_core_clock,gpu_vram_used,cpu_mhz,elapsed\n'
                '2,500.0,800,0,1000,500000000\n'
                '1,1000.0,1000,0,2000,1500000000\n'
                '2,500.0,1400,0,4000,2000000000\n'
            )
            _, split_parsed = linux.read_log(split_csv)
            exact_split = linux.clock_readings(split_parsed, created=10.5, launched=10.0, run_s=2.0)
            self.assertEqual(exact_split['cpu_mhz'], 2250)
            self.assertEqual(exact_split['gpu_mhz'], 1050)
            self.assertEqual(exact_split['samples']['cpu_mhz'], [1500, 3000])
            self.assertEqual(exact_split['samples']['gpu_mhz'], [900, 1200])

            split_leg = run_case(split_csv, (18.0, ['i915'], 40.0), 'split', run_s=2.0, first_row_s=0.5)
            self.assertAlmostEqual(split_leg['cpu_mhz'], 2250, delta=5)
            self.assertAlmostEqual(split_leg['gpu_mhz'], 1050, delta=5)
            self.assertAlmostEqual(split_leg['samples']['cpu_mhz'][0], 1500, delta=5)
            self.assertAlmostEqual(split_leg['samples']['cpu_mhz'][1], 3000, delta=5)
            self.assertAlmostEqual(split_leg['samples']['gpu_mhz'][0], 900, delta=5)
            self.assertAlmostEqual(split_leg['samples']['gpu_mhz'][1], 1200, delta=5)

            unequal_screen = linux.screen_report(
                args, ['unequal', 'split'],
                {'legs': [
                    {'subject': 'unequal', 'start': 'first', 'disturbed': False, **unequal_leg},
                    {'subject': 'split', 'start': 'first', 'disturbed': False, **split_leg},
                ], 'failures': []},
                sizes={'unequal': 1024, 'split': 2048},
            )
            unequal_run = {
                'kind': 'frameworks', 'started_at': '2026-11-30T04:00:00+00:00',
                'device': {'ro.product.model': '12th Gen Intel Core i5-12400 · UHD 730 · Linux'},
                'protocol': {'run_s': 2.0, 'starts': ['first', 'second'], 'mangohud': 'v0.8.4'},
                'subjects': [{'name': 'unequal', 'label': 'Unequal'}, {'name': 'split', 'label': 'Split'}],
                'scenarios': [unequal_screen],
            }
            unequal_entry = publish.index_entry(unequal_run, 'runs/unequal.json')
            unequal_first = unequal_entry['scenarios']['gauntlet']['starts']['first']['summary']
            self.assertAlmostEqual(unequal_first['unequal']['cpu_mhz'], 2000, delta=5)
            self.assertAlmostEqual(unequal_first['unequal']['gpu_mhz'], 900, delta=5)
            self.assertAlmostEqual(unequal_first['split']['cpu_mhz'], 2250, delta=5)
            self.assertAlmostEqual(unequal_first['split']['gpu_mhz'], 1050, delta=5)

    def test_main_report_keeps_running_subject_when_another_selected_app_is_unbuilt(self):
        publish_spec = importlib.util.spec_from_file_location(
            'publish', BENCHMARK.parents[1] / 'scripts/perf/publish.py')
        publish = importlib.util.module_from_spec(publish_spec)
        publish_spec.loader.exec_module(publish)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir, work = root / 'bin', root / 'work'
            bin_dir.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(0o755)

            present_exe = root / 'present-app'
            present_exe.write_text(
                f'#!{sys.executable}\n'
                'import sys, time\n'
                'print("PERF first_frame 10 ms", flush=True)\n'
                'for frame in range(1, 200):\n'
                '    print(f"PERF update {frame}", flush=True)\n'
                '    time.sleep(0.02)\n'
            )
            present_exe.chmod(0o755)
            # An unbuilt bundle-dir app whose parent folder exists without its executable
            # must also be omitted from app_bytes and reach the per-app failure path.
            missing_dir = root / 'avalonia-publish'
            missing_dir.mkdir()
            missing_exe = missing_dir / 'PerfAvalonia'

            class StubCreated:
                def __init__(self, _folder):
                    self.at = None

                def close(self):
                    pass

            class StubControl:
                def __init__(self, _app):
                    self.stopped = threading.Event()

                def finish(self):
                    pass

            argv = [
                'linux.py', '--output', str(work), '--apps', 'egui,avalonia',
                '--scenario', 'gauntlet:11', '--presents', 'vsync',
                '--max-io-percent', '3',
                '--run', '0.25', '--rounds', '1', '--no-host-lock',
            ]
            with ExitStack() as stack:
                stack.enter_context(patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}))
                stack.enter_context(patch.object(sys, 'argv', argv))
                pressure = stack.enter_context(patch.object(linux, 'IO_PRESSURE'))
                pressure.read_text.return_value = 'some total=1234'
                stack.enter_context(patch.dict(linux.APPS, {'egui': [present_exe], 'avalonia': [missing_exe]}))
                stack.enter_context(patch.object(linux, 'clear_app_state', lambda: None))
                stack.enter_context(patch.object(linux, 'wake_display', lambda *_: None))
                stack.enter_context(patch.object(linux, 'xrandr_query', lambda *_: DisplayTest.XRANDR))
                stack.enter_context(patch.object(linux, 'x_resources', lambda *_: ''))
                stack.enter_context(patch.object(linux, 'mangohud_version', lambda: 'v0.8.4'))
                stack.enter_context(patch.object(linux, 'quiet_idle', lambda *_: 0.1))
                stack.enter_context(patch.object(linux, 'Created', StubCreated))
                stack.enter_context(patch.object(linux, 'Control', StubControl))
                stack.enter_context(patch.object(linux, 'build_presentwatch', lambda _folder: None))
                stack.enter_context(patch.object(linux, 'PresentWatch', PresentAtLaunch))
                stack.enter_context(patch.object(linux, 'display_server', lambda *_: None))
                stack.enter_context(patch.object(linux, 'machine_ticks', lambda: (0, 1)))
                stack.enter_context(patch.object(linux, 'snapshot_processes', lambda: {}))
                stack.enter_context(patch.object(linux, 'tree', lambda pid: {pid}))
                stack.enter_context(patch.object(linux, 'tree_ticks', lambda *_: 0))
                stack.enter_context(patch.object(linux, 'resident_mb', lambda *_: 50.0))
                stack.enter_context(patch.object(linux, 'attachments', lambda *_: (['vulkan'], ['vulkan'])))
                stack.enter_context(patch.object(linux, 'gpu_work', lambda *_: (5.0, ['i915'], 32.0)))
                stack.enter_context(patch.object(linux, 'window_info', lambda *_: ('1280 x 820', (0, 0, 1280, 820))))
                stack.enter_context(patch.object(linux, 'outputs', lambda: {'card0-DP-1': {'status': 'connected', 'enabled': 'enabled', 'dpms': 'On'}}))
                stack.enter_context(patch.object(linux, 'device_name', lambda *_: 'Test CPU · Linux'))
                stack.enter_context(patch.object(linux.versions, 'subject', lambda name, *_: {'name': name, 'label': name}))
                linux.main()

            report = json.loads((work / 'report.json').read_text())
            self.assertEqual(report['protocol']['requested_presents'], ['vsync'])
            self.assertEqual(report['protocol']['max_io_percent'], 3)
            self.assertEqual(report['protocol']['first_frame_reader'], linux.FIRST_FRAME_READER_VERSION)
            entry = publish.index_entry(report, 'runs/partial.json')
            scenario = entry['scenarios']['gauntlet']
            self.assertIn('egui', scenario['app_bytes'])
            self.assertNotIn('avalonia', scenario['app_bytes'])
            for start in ('first', 'second'):
                self.assertIn('fps', scenario['starts'][start]['summary']['egui'])
                self.assertEqual(scenario['starts'][start]['present_mode']['egui'], 'unverified')
                self.assertIn('avalonia', scenario['starts'][start]['failures'])


if __name__ == '__main__':
    unittest.main()
