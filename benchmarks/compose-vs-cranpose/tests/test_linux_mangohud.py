"""`linux.py` counts MangoHud's presents from the launch beside the app's own
updates, marks a leg whose presents outnumber its updates, and marks every
leg of a display whose GPU scans nothing out."""
import argparse
import importlib.util
import os
import sys
import tempfile
import unittest
from pathlib import Path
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

    def test_the_run_names_the_mode_each_connected_output_shows(self):
        self.assertEqual(linux.current_modes(self.XRANDR), 'DP-1 1920 x 1080 at 200 Hz')
        self.assertIsNone(linux.current_modes('Screen 0: minimum 320 x 200, current 1024 x 768\n'
                                              'DP-1 disconnected (normal left inverted right)\n'))

    def test_every_toolkit_draws_at_a_scale_of_one_whatever_dpi_the_server_names(self):
        scale = linux.scale_one('Xft*dpi:\t96\nXft.dpi:\t130\n')
        self.assertEqual(scale['GDK_DPI_SCALE'], '0.7385')
        self.assertEqual(scale['WINIT_X11_SCALE_FACTOR'], '1')
        self.assertNotIn('GDK_DPI_SCALE', linux.scale_one(''))

    def test_each_present_setting_names_the_screens_it_ran(self):
        self.assertEqual(linux.screen_key('wall', 'vsync'), 'wall-vsync')
        sentence = linux.present_sentence(['uncapped', 'vsync'], ['gauntlet', 'wall', 'patchwork'])
        self.assertTrue(sentence.startswith('every subject presents with no wait for the display'))
        self.assertIn('on gauntlet, wall and patchwork; ', sentence)
        self.assertTrue(sentence.endswith('on gauntlet-vsync, wall-vsync and patchwork-vsync'))


class CpuDrawingTest(unittest.TestCase):
    def test_an_app_with_no_render_engine_work_or_a_software_renderer_drew_on_the_cpu(self):
        self.assertFalse(linux.drawn_on_cpu(151.0, 'Intel(R) UHD Graphics 730 (ADL-S GT1)'))
        self.assertTrue(linux.drawn_on_cpu(0.0, None))
        self.assertTrue(linux.drawn_on_cpu(3.0, 'llvmpipe (LLVM 21.1.6, 256 bits)'))
        # This test's own process holds no DRM file.
        self.assertEqual(linux.gpu_work([os.getpid()]), (0.0, []))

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


class PageUpdatesTest(unittest.TestCase):
    def test_a_pages_frames_go_onto_the_hosts_clock_and_cover_until_its_last_report(self):
        server = linux.desktop.BrowserServer(BENCHMARK)
        server.hear('PERF page updates 1000 900.0:1 950.5:2')
        server.hear('PERF page beat 1000 950 2')
        # A second with no frame still says how far the reports reach.
        server.hear('PERF page updates 2000')
        updates, covered = server.page_updates(0)
        self.assertEqual([frame for _, frame in updates], [1, 2])
        self.assertAlmostEqual(updates[1][0] - updates[0][0], 0.0505, places=6)
        # Each report holds the frames before its own clock.
        self.assertAlmostEqual(covered - updates[0][0], 1.1, places=6)
        self.assertEqual(server.page_updates(server.mark()), ([], None))


class OutputReaderTest(unittest.TestCase):
    def test_interleaved_mangohud_stderr_does_not_kill_the_update_reader(self):
        # On 2026-11-29 (wall-cranpose-1-second-1), MangoHud's background thread
        # wrote its stderr error between `eprintln!`'s `"PERF update "` and
        # `"9\n"`, crashing `App.read` with ValueError and leaving updates stuck
        # at 8 frames while presents kept running.
        lines = [
            b'PERF first_frame\n',
            b'PERF update 1\n',
            b'PERF update 8\n',
            b'PERF update [2026-11-29 02:18:27.974] [MANGOHUD] [error] [cpu.cpp:794] Failed to initialize CPU power data\n',
            b'9\n',
            b'PERF update 10\n',
            b'PERF update 11[2026-11-29 02:18:28.000] [MANGOHUD] [info] trailing\n',
            b'[2026-11-29 02:18:28.005] prefix PERF update 12 PERF update 13\n',
        ]
        with tempfile.TemporaryDirectory() as folder:
            app = linux.App.__new__(linux.App)
            app.log = Path(folder) / 'wall-cranpose-1-second-1.log'
            app.updates = []
            app.first_frame = None
            app.lines = []
            app.read_error = None
            app.process = argparse.Namespace(stdout=iter(lines))
            app.read()
            self.assertIsNone(app.read_error)
            self.assertIsNotNone(app.first_frame)
            self.assertEqual([frame for _, frame in app.updates], [1, 8, 10, 11, 12, 13])
            saved = app.log.read_text()
            self.assertIn('Failed to initialize CPU power data', saved)

    def test_unexpected_reader_error_is_recorded_instead_of_dying_silently(self):
        class BrokenPipe:
            def __iter__(self):
                yield b'PERF update 1\n'
                raise OSError('broken pipe')

        with tempfile.TemporaryDirectory() as folder:
            app = linux.App.__new__(linux.App)
            app.log = Path(folder) / 'broken.log'
            app.updates = []
            app.first_frame = None
            app.lines = []
            app.read_error = None
            app.process = argparse.Namespace(stdout=BrokenPipe())
            app.read()
            self.assertIsInstance(app.read_error, OSError)
            self.assertEqual([frame for _, frame in app.updates], [1])


if __name__ == '__main__':
    unittest.main()
