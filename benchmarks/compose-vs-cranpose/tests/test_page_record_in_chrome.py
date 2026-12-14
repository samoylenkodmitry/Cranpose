"""The console script in a real Chrome: a page served by `BrowserServer` that
asks for frames for a while, then stops, loses its WebGL context and logs an
error, leaves all of it in its leg's record, and every frame it moved on to in
its reports. A page whose renderer ended while its Chrome lives fails its leg
from what Chrome's log says, as the harnesses read it. Needs Chrome or
Chromium (`CHROME`, or one on the path); skipped without one."""

import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))

from browser import BrowserServer  # noqa: E402
import desktop  # noqa: E402

MAC_CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
# Frames for half a second, then none; the context is lost after a second.
PAGE = """<!doctype html>
<html><head><meta charset="utf-8"></head><body><canvas id="c" width="8" height="8"></canvas><script>
var gl = document.getElementById('c').getContext('webgl');
var until = performance.now() + 500, moved = 0;
var frame = function () {
  if (performance.now() < until) {
    window.__perfUpdate(++moved);
    requestAnimationFrame(frame);
  }
};
requestAnimationFrame(frame);
setTimeout(function () {
  console.error('the page failed on purpose');
  if (gl) gl.getExtension('WEBGL_lose_context').loseContext();
  else console.log('PERF test no webgl');
}, 1000);
console.log('PERF first_frame');
</script></body></html>"""


# Detached probe canvas deliberately loses its context while the connected
# presenting canvas stays alive.
PROBE_ONLY_PAGE = """<!doctype html>
<html><head><meta charset="utf-8"></head><body><canvas id="c" width="8" height="8"></canvas><script>
var probe = document.createElement('canvas');
probe.dataset.cranposeProbe = '1';
var pgl = probe.getContext('webgl2') || probe.getContext('webgl');
if (pgl) {
  var ext = pgl.getExtension('WEBGL_lose_context');
  if (ext) ext.loseContext();
}
var gl = document.getElementById('c').getContext('webgl');
var moved = 0;
var frame = function () {
  window.__perfUpdate(++moved);
  if (moved < 10) requestAnimationFrame(frame);
};
requestAnimationFrame(frame);
console.log('PERF first_frame');
</script></body></html>"""


def chrome():
    found = os.environ.get('CHROME') or shutil.which('chromium') or shutil.which('google-chrome')
    if not found and Path(MAC_CHROME).exists():
        found = MAC_CHROME
    return found


def tied_chrome(arguments, log=subprocess.DEVNULL):
    """Headless Chrome that quits once its DevTools pipe on fds 3 and 4
    closes, as `launchChrome` in scripts/a11y/chrome.mjs starts it: this
    process holds the pipe's other ends, so Chrome ends with it even after a
    SIGKILL, and leaves no Chrome to move a later measure on the host. Its
    output goes to `log`."""
    commands, to_chrome = os.pipe()
    from_chrome, replies = os.pipe()

    def wire():
        os.setsid()
        os.dup2(commands, 3)
        os.dup2(replies, 4)

    browser = subprocess.Popen(
        # Without the store and keychain switches Chrome on a Linux runner
        # waits for a desktop keyring and never loads a page.
        [chrome(), '--headless=new', '--remote-debugging-pipe', '--no-first-run', '--no-default-browser-check',
         '--password-store=basic', '--use-mock-keychain', '--enable-unsafe-swiftshader', *arguments],
        stdout=log, stderr=subprocess.STDOUT, preexec_fn=wire, pass_fds=(3, 4))
    os.close(commands)
    os.close(replies)
    return browser, (to_chrome, from_chrome)


def stop_chrome(browser, pipe):
    """Stops Chrome and its helper subprocesses before its profile directory is removed."""
    try:
        os.killpg(browser.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    except OSError:
        browser.kill()
    browser.wait(timeout=10)
    for end in pipe:
        os.close(end)


def renderers(browser):
    """The renderer processes Chrome `browser` started."""
    table = [line.split(None, 2) for line in subprocess.run(
        ['ps', '-A', '-o', 'pid=,ppid=,command='], capture_output=True, text=True, check=True).stdout.splitlines()]
    children = {}
    for pid, parent, *command in table:
        children.setdefault(int(parent), []).append((int(pid), command[0] if command else ''))
    found, pending = [], [browser.pid]
    while pending:
        for pid, command in children.get(pending.pop(), []):
            pending.append(pid)
            if '--type=renderer' in command:
                found.append(pid)
    return found


@unittest.skipUnless(chrome(), 'no Chrome or Chromium')
class PageRecordInChromeTest(unittest.TestCase):
    def test_a_page_that_stops_asking_for_frames_and_loses_its_context_says_so(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        (Path(folder.name) / 'app').mkdir()
        (Path(folder.name) / 'app' / 'index.html').write_text(PAGE)
        server = BrowserServer(Path(folder.name))
        self.addCleanup(server.server.server_close)
        self.addCleanup(server.server.shutdown)
        since, started = server.mark(), time.monotonic()
        browser, pipe = tied_chrome([f'--user-data-dir={folder.name}/profile', f'{server.base}/app/index.html'])
        self.addCleanup(stop_chrome, browser, pipe)
        server.wait_for('PERF first_frame', 60, since)
        # Two beats after the context's loss.
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            record = server.page_record(since, started, time.monotonic())
            if record and record['gpu_events'] and record['last_beat_s'] > record['gpu_events'][0][0] + 1.5:
                break
            time.sleep(0.2)
        self.assertIsNotNone(record, 'the page posted no line of its own')
        self.assertEqual(record['visibility'][0][1], 'visible')
        self.assertFalse(record['hidden'])
        self.assertEqual([event for _, event, _ in record['gpu_events']][:1], ['context_lost'])
        self.assertIn('console.error: the page failed on purpose', [text for _, text in record['errors']])
        # The page asked for about 30 frames in its half second, then no more:
        # its last request came well before its last beat.
        self.assertGreater(record['frame_requests'], 5)
        self.assertGreater(record['last_beat_s'] - record['last_frame_request_s'], 1.0)
        # Every frame the page moved on to came in its reports, each on the
        # host's clock inside the leg, and the reports went on after the last.
        updates, covered = server.page_updates(since)
        self.assertGreater(len(updates), 5)
        self.assertEqual([frame for _, frame in updates], list(range(1, len(updates) + 1)))
        self.assertEqual([when for when, _ in updates], sorted(when for when, _ in updates))
        self.assertGreater(updates[0][0], started)
        self.assertLess(updates[-1][0], time.monotonic())
        self.assertGreater(covered - updates[-1][0], 1.0)

    def test_a_detached_probe_canvas_context_loss_is_distinguished_from_presenting_canvas(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        (Path(folder.name) / 'app').mkdir()
        (Path(folder.name) / 'app' / 'index.html').write_text(PROBE_ONLY_PAGE)
        server = BrowserServer(Path(folder.name))
        self.addCleanup(server.server.server_close)
        self.addCleanup(server.server.shutdown)
        since, started = server.mark(), time.monotonic()
        browser, pipe = tied_chrome([f'--user-data-dir={folder.name}/profile', f'{server.base}/app/index.html'])
        self.addCleanup(stop_chrome, browser, pipe)
        server.wait_for('PERF first_frame', 60, since)
        deadline = time.monotonic() + 20
        record = None
        while time.monotonic() < deadline:
            record = server.page_record(since, started, time.monotonic())
            if record and record['gpu_events']:
                break
            time.sleep(0.2)
        self.assertIsNotNone(record, 'the page posted no line of its own')
        events = [event for _, event, _ in record['gpu_events']]
        self.assertIn('probe_context_lost', events, f'expected probe_context_lost, got {events!r}')
        self.assertNotIn('context_lost', events, f'probe canvas must not record presenting context_lost: {events!r}')

    def test_a_page_whose_renderer_ended_fails_its_leg_while_chrome_lives(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        (Path(folder.name) / 'app').mkdir()
        (Path(folder.name) / 'app' / 'index.html').write_text(PAGE)
        server = BrowserServer(Path(folder.name))
        self.addCleanup(server.server.server_close)
        self.addCleanup(server.server.shutdown)
        log = Path(folder.name) / 'chrome.log'
        since, started = server.mark(), time.monotonic()
        with log.open('w') as output:
            browser, pipe = tied_chrome([f'--user-data-dir={folder.name}/profile', '--enable-logging=stderr',
                                         f'{server.base}/app/index.html'], output)
        self.addCleanup(stop_chrome, browser, pipe)
        server.wait_for('PERF first_frame', 60, since)
        # The renderer dies right after the page's first frame.
        killed = renderers(browser)
        self.assertTrue(killed, 'Chrome started no renderer')
        for pid in killed:
            os.kill(pid, signal.SIGKILL)
        deadline = time.monotonic() + 30
        while 'sad_tab' not in log.read_text(errors='replace') and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertIsNone(browser.poll(), 'Chrome lives on')
        # What the harnesses do at the end of a leg, before they take its end.
        server.hear_renderer_end(log.read_text(errors='replace').splitlines())
        record = server.page_record(since, started, time.monotonic())
        with self.assertRaisesRegex(RuntimeError, "its page failed: error the page's renderer ended: Tab "):
            desktop.check_page('web', record, 10.0)


if __name__ == '__main__':
    unittest.main()
