"""`BrowserServer` as a page meets it: it serves a built app with the console
script first in its head, hears the lines the script posts back, and tells a
run waiting on a page what that page said when it failed or stayed silent."""

import gzip
import os
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from pathlib import Path

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))

from browser import BrowserServer  # noqa: E402

PAGE = '<!doctype html>\n<html><head><meta charset="utf-8"><title>app</title></head><body>app</body></html>'

CODE = b'\0asm' + b'local.get 0 ' * 400


def fetch(server, path):
    body, headers = fetch_bytes(server, path)
    return body.decode(), headers


def fetch_bytes(server, path, **headers):
    request = urllib.request.Request(f'{server.base}{path}',
                                     headers={name.replace('_', '-'): value for name, value in headers.items()})
    with urllib.request.urlopen(request) as response:
        return response.read(), response.headers


def post(server, text):
    request = urllib.request.Request(f'{server.base}/__perf', data=text.encode(), method='POST')
    urllib.request.urlopen(request).close()


class BrowserServerTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        (Path(folder.name) / 'app').mkdir()
        (Path(folder.name) / 'app' / 'index.html').write_text(PAGE)
        self.code = Path(folder.name) / 'app' / 'app.wasm'
        self.code.write_bytes(CODE)
        (Path(folder.name) / 'app' / 'photo.png').write_bytes(CODE)
        self.server = BrowserServer(Path(folder.name))
        self.addCleanup(self.server.server.server_close)
        self.addCleanup(self.server.server.shutdown)

    def test_a_page_gets_the_script_after_head_opens_and_before_its_own_markup(self):
        body, headers = fetch(self.server, '/app/index.html?tier=8&freeze=0')
        self.assertIn('<head><script src="/__perf.js"></script><meta charset', body)
        self.assertTrue(body.startswith('<!doctype html>'))
        self.assertEqual(headers['Cross-Origin-Opener-Policy'], 'same-origin')
        self.assertEqual(headers['Cache-Control'], 'max-age=3600',
                         "a page's second start takes its files from the browser's cache")
        script, _ = fetch(self.server, '/__perf.js')
        self.assertIn('sendBeacon', script)

    def test_a_browser_that_takes_gzip_gets_the_compressed_file_under_its_own_type(self):
        body, headers = fetch_bytes(self.server, '/app/app.wasm?tier=8', Accept_Encoding='gzip, deflate, br')
        self.assertEqual(headers['Content-Encoding'], 'gzip')
        self.assertEqual(headers['Content-Type'], 'application/wasm', 'the browser compiles it while it arrives')
        self.assertEqual(headers['Cache-Control'], 'max-age=3600')
        self.assertEqual(int(headers['Content-Length']), len(body))
        self.assertLess(len(body), len(CODE))
        self.assertEqual(gzip.decompress(body), CODE)
        with self.assertRaises(urllib.error.HTTPError) as unchanged:
            fetch_bytes(self.server, '/app/app.wasm', Accept_Encoding='gzip',
                        If_Modified_Since=headers['Last-Modified'])
        unchanged.exception.close()
        self.assertEqual(unchanged.exception.code, 304)

    def test_other_browsers_and_files_get_the_bytes_of_the_disk(self):
        for path, accepted in [('/app/app.wasm', 'identity'), ('/app/photo.png', 'gzip')]:
            body, headers = fetch_bytes(self.server, path, Accept_Encoding=accepted)
            self.assertIsNone(headers['Content-Encoding'], path)
            self.assertEqual(body, CODE, path)
        rebuilt = CODE + b'rebuilt'
        self.code.write_bytes(rebuilt)
        os.utime(self.code, (1, 1))
        body, headers = fetch_bytes(self.server, '/app/app.wasm', Accept_Encoding='gzip')
        self.assertEqual(body, rebuilt, 'a file written after the server started')

    def test_a_line_is_heard_with_the_time_it_arrived(self):
        since = self.server.mark()
        self.assertIsNone(self.server.heard_at('PERF first_frame', since))
        before = time.monotonic()
        post(self.server, 'PERF first_frame')
        post(self.server, 'PERF first_frame again')
        arrived = self.server.heard_at('PERF first_frame', since)
        self.assertLessEqual(before, arrived)
        self.assertLessEqual(arrived, time.monotonic())
        self.assertEqual(arrived, self.server.heard[since][0])

    def test_a_posted_line_ends_the_wait_that_names_it(self):
        since = self.server.mark()
        threading.Timer(0.1, post, (self.server, 'PERF ready tier=8')).start()
        self.assertEqual(self.server.wait_for('PERF ready', 5, since), 'PERF ready tier=8')

    def test_a_line_from_before_the_mark_is_not_heard_again(self):
        post(self.server, 'PERF ready old')
        since = self.server.mark()
        with self.assertRaisesRegex(RuntimeError, 'no "PERF ready" within 0.3 s'):
            self.server.wait_for('PERF ready', 0.3, since)

    def test_a_page_error_ends_the_wait_with_what_the_page_said(self):
        since = self.server.mark()
        post(self.server, 'PERF console.error: shader failed to compile')
        post(self.server, 'PERF error Uncaught RuntimeError: unreachable')
        with self.assertRaisesRegex(RuntimeError, 'the page failed: PERF error Uncaught RuntimeError.*shader failed'):
            self.server.wait_for('PERF ready', 5, since)

    def test_what_a_page_said_of_itself_in_a_leg_is_its_record(self):
        post(self.server, 'PERF page beat 9000 8990 540 8990')
        since = self.server.mark()
        started = time.monotonic()
        for line in ('PERF page visibility visible 120', 'PERF first_frame', 'PERF page beat 1120 1100 31 1100',
                     'PERF page probe_context_lost 1200 ',
                     'PERF page context_lost 1500 ', 'PERF page context_restored 1700',
                     'PERF page device_lost 1800 unknown the GPU process exited',
                     # wasm-logger's styled arguments, as the console script joins them.
                     'PERF console.error: %cERROR%c render.rs:1068%c [gpu-device] device lost (Unknown): gone',
                     'PERF console.error: panicked at src/lib.rs:7:5: index out of bounds',
                     'PERF error Uncaught RuntimeError: unreachable', 'PERF page beat 2120 1300 40 -1',
                     'PERF page visibility hidden 2500'):
            post(self.server, line)
        ended = time.monotonic()
        post(self.server, 'PERF page beat 3120 3100 99 3100')
        record = self.server.page_record(since, started, ended)
        self.assertTrue(record['hidden'])
        self.assertEqual([state for _, state in record['visibility']], ['visible', 'hidden'])
        self.assertEqual([(event, detail) for _, event, detail in record['gpu_events']],
                         [('probe_context_lost', ''), ('context_lost', ''), ('context_restored', ''),
                          ('device_lost', 'unknown the GPU process exited')])
        self.assertEqual([text for _, text in record['errors']],
                         ['console.error: %cERROR%c render.rs:1068%c [gpu-device] device lost (Unknown): gone',
                          'console.error: panicked at src/lib.rs:7:5: index out of bounds',
                          'error Uncaught RuntimeError: unreachable'])
        self.assertEqual(record['error_count'], 3)
        # The last beat in the leg came 820 ms of the page's clock after its
        # last frame request, and a beat after the leg's end is not its.
        self.assertEqual(record['frame_requests'], 40)
        self.assertAlmostEqual(record['last_beat_s'] - record['last_frame_request_s'], 0.82, delta=0.011)
        for at, *_ in [*record['visibility'], *record['gpu_events'], *record['errors']]:
            self.assertTrue(0 <= at <= ended - started + 0.01)

    def test_a_shown_page_that_never_asked_for_a_frame_is_no_hidden_one(self):
        since = self.server.mark()
        started = time.monotonic()
        post(self.server, 'PERF page visibility visible 80')
        post(self.server, 'PERF page beat 1080 -1 0 -1')
        record = self.server.page_record(since, started, time.monotonic())
        self.assertFalse(record['hidden'])
        self.assertIsNone(record['last_frame_request_s'])
        self.assertEqual(record['frame_requests'], 0)

    def test_a_shown_page_whose_last_frame_request_waits_at_the_end_is_stalled(self):
        # The page's state, then its last beat: at 9 s of its clock with its
        # last frame request and since when it waits for a frame, arriving
        # some seconds before the leg's end.
        for case, state, waits, before_end, stalled in (
                ('waits since 1.2 s', 'visible', 1200, 0.5, True),
                ('waits for a slow frame', 'visible', 7500, 0.5, False),
                ('asked for no frame', 'visible', -1, 0.5, False),
                ('its thread stopped too', 'visible', 1200, 4.0, False),
                ('hidden', 'hidden', 1200, 0.5, False)):
            with self.subTest(case):
                since = self.server.mark()
                started = time.monotonic() - 1.0
                post(self.server, 'PERF page visibility visible 80')
                post(self.server, f'PERF page visibility {state} 90')
                post(self.server, f'PERF page beat 9000 7500 40 {waits}')
                record = self.server.page_record(since, started, time.monotonic() + before_end)
                self.assertEqual((record['stalled'], record['hidden']), (stalled, state == 'hidden'))

    def test_a_page_that_opens_hidden_while_its_tab_comes_up_is_not_hidden(self):
        for states, hidden in ((['hidden', 'visible'], False), (['hidden', 'visible', 'hidden'], True),
                               (['hidden'], True)):
            since = self.server.mark()
            started = time.monotonic()
            for state in states:
                post(self.server, f'PERF page visibility {state} 50')
            self.assertEqual(self.server.page_record(since, started, time.monotonic())['hidden'], hidden, states)

    def test_a_leg_whose_app_loaded_no_page_has_no_page_record(self):
        since = self.server.mark()
        started = time.monotonic()
        post(self.server, 'PERF first_frame')
        self.assertIsNone(self.server.page_record(since, started, time.monotonic()))

    def test_a_pages_first_frame_is_its_latest_picture_on_the_hosts_clock(self):
        since = self.server.mark()
        # A report of the page's clock 100 arrives 5 ms later, those of its
        # pictures 40 ms later: the least gap maps the clock.
        self.server.heard.extend([
            (100.105, 'PERF page visibility visible 100'),
            (100.246, 'PERF first_frame'),
            (100.340, 'PERF page first_frame 300.0 presented 300.0 since 1797950650000.5'),
            (100.540, 'PERF page first_frame 500.0 presented 500.0 since 1797950650000.5'),
            (100.640, 'PERF page first_frame 500.0 presented 620.0 since 1797950650000.5'),
            (100.641, 'PERF page first_frame 300.0 presented 400.0 since 1797950650000.5'),
        ])
        self.assertAlmostEqual(self.server.first_frame_at(since), 100.505, places=4)
        self.assertAlmostEqual(self.server.first_frame_presented(since), 1797950650.6205, places=4)

    def test_a_page_that_logged_its_line_and_showed_no_picture_has_no_first_frame(self):
        since = self.server.mark()
        self.server.heard.extend([(200.100, 'PERF page visibility visible 100'), (200.250, 'PERF first_frame')])
        self.assertIsNone(self.server.first_frame_at(since))
        self.assertIsNone(self.server.first_frame_presented(since))

    def test_a_silent_page_times_out_with_its_last_lines(self):
        since = self.server.mark()
        post(self.server, 'PERF loading')
        with self.assertRaisesRegex(RuntimeError, 'the page said: PERF loading'):
            self.server.wait_for('PERF ready', 0.3, since)


if __name__ == '__main__':
    unittest.main()


class NativePageServerTest(unittest.TestCase):
    """The page a native web view loads: no isolation headers, and a path
    prefix served from another folder."""

    def test_a_native_page_gets_the_script_its_aliases_and_no_isolation(self):
        page, fonts = tempfile.TemporaryDirectory(), tempfile.TemporaryDirectory()
        self.addCleanup(page.cleanup)
        self.addCleanup(fonts.cleanup)
        (Path(page.name) / 'index.html').write_text(PAGE)
        (Path(fonts.name) / 'Roboto.ttf').write_text('font')
        server = BrowserServer(Path(page.name), isolate=False, aliases={'/fonts/': fonts.name})
        self.addCleanup(server.server.server_close)
        self.addCleanup(server.server.shutdown)
        body, headers = fetch(server, '/index.html')
        self.assertIn('/__perf.js', body)
        self.assertIsNone(headers['Cross-Origin-Opener-Policy'])
        self.assertEqual(fetch(server, '/fonts/Roboto.ttf')[0], 'font')
