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


# Asks for frames without an end and draws nothing on a GPU.
LOOP_PAGE = """<!doctype html>
<html><head><meta charset="utf-8"></head><body><p>Frames</p><script>
var frame = function () { requestAnimationFrame(frame); };
requestAnimationFrame(frame);
console.log('PERF first_frame');
</script></body></html>"""


# The same page in a browser that gives it no frame while the file `held` says
# yes: a GPU process that stands still would stop the page's timers too, on a
# busy host. The script comes before the harness's one, which is first in the
# head.
HELD_LOOP_PAGE = LOOP_PAGE.replace('<html>', """<html><script>
(function () {
  var own = window.requestAnimationFrame, held = false, waiting = [];
  window.requestAnimationFrame = function (callback) {
    return held ? waiting.push(callback) : own.call(window, callback);
  };
  setInterval(function () {
    fetch('held', {cache: 'no-store'}).then(function (file) { return file.text(); }).then(function (text) {
      held = text === 'yes';
      if (!held) waiting.splice(0).forEach(function (callback) { own.call(window, callback); });
    });
  }, 100);
})();
</script>""")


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

# A page that shows a loading text, then logs its first frame's line and only
# later shows a picture: `line` runs first, `almost` 150 ms after it and
# `picture` 150 ms after that, each in a task of its own.
PICTURE_PAGE = """<!doctype html>
<html><head><meta charset="utf-8"></head><body><p>Loading</p><canvas id="c" width="64" height="64"></canvas><script>
var canvas = document.getElementById('c');
var program = function (gl) {
  var made = gl.createProgram();
  [[gl.VERTEX_SHADER, 'void main() { gl_Position = vec4(0.0, 0.0, 0.0, 1.0); gl_PointSize = 64.0; }'],
   [gl.FRAGMENT_SHADER, 'void main() { gl_FragColor = vec4(1.0, 0.0, 0.0, 1.0); }']].forEach(function (stage) {
    var shader = gl.createShader(stage[0]);
    gl.shaderSource(shader, stage[1]);
    gl.compileShader(shader);
    gl.attachShader(made, shader);
  });
  gl.linkProgram(made);
  gl.useProgram(made);
};
var line = function () { console.log('PERF first_frame'); };
var almost = function () { };
var picture, ready = Promise.resolve();
CASE
var show = function () { picture(); console.log('PERF test picture ' + performance.now().toFixed(1)); };
ready.then(function () {
  setTimeout(function () { line(); setTimeout(function () { almost(); setTimeout(show, 150); }, 150); }, 300);
}, function () { console.log('PERF test picture not possible here'); });
</script></body></html>"""
# Each case's near miss shows nothing of the app, so its picture is the first.
PICTURE_CASES = {
    'a WebGL draw to the canvas, after a clear and a draw that a clear covers': """
      var gl = canvas.getContext('webgl');
      program(gl);
      gl.drawArrays(gl.POINTS, 0, 1);  // A placeholder, before the line.
      almost = function () {
        gl.clear(gl.COLOR_BUFFER_BIT);
        setTimeout(function () { picture(); gl.clear(gl.COLOR_BUFFER_BIT); }, 50);
      };
      picture = function () { gl.drawArrays(gl.POINTS, 0, 1); };""",
    'a WebGL draw to the whole canvas, after one to a canvas smaller than its box': """
      canvas.style.width = canvas.style.height = '100px';
      var gl = canvas.getContext('webgl');
      program(gl);
      almost = function () { gl.drawArrays(gl.POINTS, 0, 1); };
      picture = function () { canvas.width = canvas.height = 100; almost(); };""",
    'a WebGL2 copy to the canvas, after a draw to a target of its own and a copy of the cleared target': """
      var gl = canvas.getContext('webgl2');
      program(gl);
      var aside = gl.createFramebuffer(), color = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, color);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.RGBA8, 64, 64);
      var draw = function () {
        gl.bindFramebuffer(gl.FRAMEBUFFER, aside);
        gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, color);
        gl.drawArrays(gl.POINTS, 0, 1);
      };
      var copy = function () {
        gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
        gl.blitFramebuffer(0, 0, 64, 64, 0, 0, 64, 64, gl.COLOR_BUFFER_BIT, gl.NEAREST);
      };
      almost = function () {
        draw();
        setTimeout(function () { draw(); gl.clearBufferfv(gl.COLOR, 0, [0, 0, 0, 1]); copy(); }, 50);
      };
      picture = function () { draw(); copy(); };""",
    'a WebGPU draw to the canvas, after a clear, a draw to another target and a draw that a submit clears': """
      var context = canvas.getContext('webgpu'), device, pipeline;
      var pass = function (texture, draws) {
        var encoder = device.createCommandEncoder();
        var drawn = encoder.beginRenderPass({colorAttachments: [
          {view: texture.createView(), loadOp: 'clear', storeOp: 'store'}]});
        drawn.setPipeline(pipeline);
        if (draws) drawn.draw(3);
        drawn.end();
        device.queue.submit([encoder.finish()]);
      };
      ready = navigator.gpu.requestAdapter().then(function (adapter) { return adapter.requestDevice(); }).then(function (got) {
        device = got;
        context.configure({device: device, format: 'rgba8unorm'});
        var module = device.createShaderModule({code:
          '@vertex fn v(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {' +
          ' return vec4f(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0); }' +
          '@fragment fn f() -> @location(0) vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }'});
        pipeline = device.createRenderPipeline({layout: 'auto', vertex: {module: module},
                                                fragment: {module: module, targets: [{format: 'rgba8unorm'}]}});
      });
      almost = function () {
        pass(context.getCurrentTexture(), false);
        setTimeout(function () {
          pass(device.createTexture({size: [64, 64], format: 'rgba8unorm', usage: GPUTextureUsage.RENDER_ATTACHMENT}), true);
        }, 50);
        setTimeout(function () {
          var texture = context.getCurrentTexture();
          pass(texture, true);
          pass(texture, false);
        }, 100);
      };
      picture = function () { pass(context.getCurrentTexture(), true); };""",
    'a WebGL draw in a frame after the resize that logs the line, as egui draws': """
      var gl = canvas.getContext('webgl');
      program(gl);
      line = function () {
        new ResizeObserver(function (_, observer) {
          observer.disconnect();
          console.log('PERF first_frame');
        }).observe(canvas);
      };
      picture = function () { gl.drawArrays(gl.POINTS, 0, 1); };""",
    "a worker's bitmap, on a canvas the page puts up after the line": """
      canvas.remove();
      almost = function () { document.body.append(canvas); };
      picture = function () {
        var drawn = new OffscreenCanvas(64, 64);
        drawn.getContext('2d').fillRect(0, 0, 64, 64);
        canvas.getContext('bitmaprenderer').transferFromImageBitmap(drawn.transferToImageBitmap());
      };""",
    'elements and a 2D canvas, painted after the task that logs the line': """
      line = function () { };
      picture = function () {
        console.log('PERF first_frame');
        document.body.append('The app');
        canvas.getContext('2d').fillRect(0, 0, 64, 64);
        for (var until = performance.now() + 50; performance.now() < until;);
      };""",
}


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
         '--password-store=basic', '--use-mock-keychain', '--enable-unsafe-swiftshader',
         # A killed Chrome leaves its copy of the whole app behind on a Mac.
         '--disable-features=MacAppCodeSignClone', *arguments],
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


def processes(browser, kind):
    """The processes of `kind` that Chrome `browser` started: `renderer`, or
    `gpu-process`, which also paces the frames of every page."""
    table = [line.split(None, 2) for line in subprocess.run(
        ['ps', '-A', '-o', 'pid=,ppid=,command='], capture_output=True, text=True, check=True).stdout.splitlines()]
    children = {}
    for pid, parent, *command in table:
        children.setdefault(int(parent), []).append((int(pid), command[0] if command else ''))
    found, pending = [], [browser.pid]
    while pending:
        for pid, command in children.get(pending.pop(), []):
            pending.append(pid)
            if f'--type={kind}' in command:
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

    def test_only_a_page_whose_frames_never_come_back_is_stalled(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        (Path(folder.name) / 'app').mkdir()
        (Path(folder.name) / 'app' / 'index.html').write_text(HELD_LOOP_PAGE)
        held = Path(folder.name) / 'app' / 'held'
        held.write_text('no')
        server = BrowserServer(Path(folder.name))
        self.addCleanup(server.server.server_close)
        self.addCleanup(server.server.shutdown)
        since, started = server.mark(), time.monotonic()
        browser, pipe = tied_chrome([f'--user-data-dir={folder.name}/profile', f'{server.base}/app/index.html'])
        self.addCleanup(stop_chrome, browser, pipe)
        beat = lambda: server.wait_for('PERF page beat', 30, server.mark())  # noqa: E731
        record = lambda: server.page_record(since, started, time.monotonic())  # noqa: E731

        # The page's beats measure each wait, as they come late on a busy host.
        def until(what, holds):
            for _ in range(30):
                if holds(found := record()):
                    return
                beat()
            self.fail(f'{what}: {found}')

        beat()
        # No frame comes, and the page's timers run.
        held.write_text('yes')
        until('the page waits for a frame', lambda found: found['waits_for_frame_since_s'] is not None
              and found['last_beat_s'] - found['waits_for_frame_since_s'] > 1.0)
        before = record()['frame_requests']
        held.write_text('no')
        until('the frames come back', lambda found: found['frame_requests'] > before + 5)
        self.assertEqual((record()['stalled'], record()['hidden']), (False, False))
        # Now they stay away until the leg's end.
        held.write_text('yes')
        until('the page is stalled', lambda found: found['stalled'])
        self.assertFalse(record()['hidden'], record())

    def test_the_first_frame_is_the_first_picture_from_the_line_on(self):
        for case, script in PICTURE_CASES.items():
            with self.subTest(case), tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
                (Path(folder) / 'app').mkdir()
                (Path(folder) / 'app' / 'index.html').write_text(PICTURE_PAGE.replace('CASE', script))
                server = BrowserServer(Path(folder))
                browser, pipe = tied_chrome([f'--user-data-dir={folder}/profile', f'{server.base}/app/index.html'])
                try:
                    if 'not possible' in server.wait_for('PERF test picture', 60):
                        self.skipTest('this Chrome has no WebGPU adapter')
                    # The page's beat comes each second, well after its picture.
                    server.wait_for('PERF page beat', 10, server.mark())
                    said = [line for _, line in server.heard]
                    shown = float(next(line for line in said if 'PERF test picture' in line).split()[-1])
                    words = [line for line in said if line.startswith('PERF page first_frame')][-1].split()
                    first, on_screen = float(words[3]), float(words[5])
                    self.assertEqual([line for line in said if line.startswith('PERF error')], [],
                                     'the script adds no error of its own to the page')
                    # The page says the time inside the task of its picture.
                    self.assertGreaterEqual(first, shown - 1.0)
                    self.assertLess(first, shown + 100.0)
                    # The clocks are read together, and the picture reaches the screen after its
                    # frame. What is left is the way of the page's reports, which a busy host delays.
                    wall, steady = time.time(), time.monotonic()
                    presented = server.first_frame_presented() - wall
                    said_at = server.first_frame_at() - steady + (on_screen - first) / 1000
                    self.assertGreater(said_at, presented - 0.01)
                    self.assertLess(said_at, presented + 0.25)
                finally:
                    stop_chrome(browser, pipe)
                    server.server.shutdown()
                    server.server.server_close()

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
        killed = processes(browser, 'renderer')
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
