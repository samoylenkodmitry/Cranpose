"""The gauntlet's apps built for a browser, and the server they run from.

`build_apps.sh browser DIR` makes `DIR/APP/index.html` for each app that
targets the browser; `desktop.py --browser DIR` and `frameworks_browser.py`
open each in Chrome with `?tier=N&freeze=K`, as the other apps get theirs on a
command line or in intent extras.

The server serves the folder and adds one script to every page that comes from
it. The script forwards the app's `PERF` console lines to the server, which a
phone's Chrome needs: it logs a page's console nowhere a harness can read.
"""

import concurrent.futures
import gzip
import http.server
import re
import socketserver
import threading
import time
import urllib.parse
from pathlib import Path

import versions

# What a run's `first_frame_s` reads, in its protocol. 5 = an installed Android
# app counts from its first present with content (`first_content.py`), before it
# from its first present of any kind, an empty one too. 4 = the first present
# from the page's first picture of the app on (`PERF_SCRIPT`). 3 = the same,
# but a frame counted as a picture too when it cleared the canvas after its
# draws, which Cranpose does while a pipeline is missing. Before it a page
# counted from the app's `PERF first_frame` line, which comes before the
# picture. 2 = on Linux, a program counts from the first present the X server
# completed on its windows that shows more than one color, or its first such
# change when it had no present; before it from its own line.
FIRST_FRAME_READER_VERSION = 5
# How the server sends a page's files, in a run's protocol: compressed, as a
# web host does. A run without the key sent them as they are on the disk.
PAGE_FILES = 'gzip'
# The files that hosts compress. A picture and a woff2 font hold compressed
# data already.
PACKED_SUFFIXES = {'.css', '.js', '.json', '.mjs', '.otf', '.svg', '.ttf', '.txt', '.wasm'}

# Every app reports through the console, whatever its framework calls it:
# `log::info!`, `print`, `println`. The wrapped methods still print there.
PERF_SCRIPT = """\
(function () {
  try {
    var title = new URLSearchParams(location.search).get('title');
    if (title) document.title = title;
  } catch (error) { }
  var report = function (text) {
    try { navigator.sendBeacon('/__perf', text); } catch (error) { }
  };
  // The page's first frame is its first picture of the app: the end of the
  // first task, from the one that logs `PERF first_frame` on, in which a draw
  // reaches a GPU canvas of the page. An app logs the line while it builds
  // the frame; a phone draws it up to 1.5 s later, and Chrome presents frames
  // of its own in between. A page that draws on no GPU canvas shows its
  // elements and 2D canvases when the browser first paints after the line.
  var said = null, gpuCanvases = [], unhook = [];
  var firstPicture = function (at, presented) {
    report('PERF page first_frame ' + at.toFixed(1) + ' presented ' + (presented || at).toFixed(1) +
           ' since ' + performance.timeOrigin.toFixed(1));
  };
  // Chrome presents a paint up to 0.2 s after it, with an earlier, blank one
  // in between, and says when for a frame of 50 ms or more: the one that did
  // the picture's `work`. Its time and the screen's differ by less than the
  // 3 ms taken off, two presents by more.
  var sayPresented = function (work, at) {
    if (!(PerformanceObserver.supportedEntryTypes || []).includes('long-animation-frame')) return;
    new PerformanceObserver(function (list, observer) {
      list.getEntries().forEach(function (frame) {
        if (frame.startTime > work) observer.disconnect();
        else if (frame.paintTime >= work && frame.presentationTime) firstPicture(at, frame.presentationTime - 3);
      });
    }).observe({type: 'long-animation-frame', buffered: true});
  };
  var sayFirstFrame = function () {
    if (said !== null) return;
    said = performance.now();
    // An observer first hears in a task after the browser's next paint, or
    // after this one when the line comes while the browser renders.
    new IntersectionObserver(function (_, hearing) {
      hearing.disconnect();
      var painted = performance.now();
      new PerformanceObserver(function (list, observer) {
        var content = list.getEntriesByName('first-contentful-paint')[0];
        if (!content) return;
        observer.disconnect();
        if (gpuCanvases.some(function (canvas) { return canvas.isConnected; })) return;
        var contentPainted = content.paintTime || content.startTime, later = contentPainted > said;
        var at = later ? contentPainted : painted;
        firstPicture(at);
        sayPresented(later ? contentPainted : said, at);
      }).observe({type: 'paint', buffered: true});
    }).observe(document.documentElement);
  };
  // Until a page's first picture, the images that hold a draw since their last
  // clear, and the canvas of the page that such an image reached in this task.
  // An image is a texture, a renderbuffer or, for the framebuffer of a WebGL
  // canvas, its context. A copy of an image with a draw holds it too. A
  // worker's picture is the bitmap handed to the canvas. A canvas with fewer
  // pixels than its box shows a stretched piece of the app: Slint draws two
  // frames before it sizes the canvas.
  var drawn = new WeakSet(), shown = null, reached = null, inTask = false;
  var endOfTask = function () {
    var picture = said !== null && reached !== null &&
      reached.width + 1 >= reached.clientWidth && reached.height + 1 >= reached.clientHeight;
    inTask = false;
    reached = shown = null;
    if (!picture) return;
    unhook.forEach(function (restore) { restore(); });
    var at = performance.now();
    firstPicture(at);
    sayPresented(at, at);
  };
  var hook = function (type, names, before, after) {
    if (!type) return;
    names.forEach(function (name) {
      var original = type.prototype[name];
      if (!original) return;
      type.prototype[name] = function () {
        if (!inTask) {
          inTask = true;
          Promise.resolve().then(endOfTask);
        }
        if (before) before(this, arguments);
        var made = original.apply(this, arguments);
        if (after) after(this, arguments, made);
        return made;
      };
      unhook.push(function () { type.prototype[name] = original; });
    });
  };
  // WebGL. 0x8CA8 is READ_FRAMEBUFFER, 0x8CA9 DRAW_FRAMEBUFFER, and a bind to
  // FRAMEBUFFER is one to both. 0x8CE0 is COLOR_ATTACHMENT0.
  var bound = {0x8CA8: new WeakMap(), 0x8CA9: new WeakMap()}, attached = new WeakMap();
  var image = function (gl, target) {
    var framebuffer = bound[target].get(gl);
    return framebuffer ? attached.get(framebuffer) || framebuffer : gl;
  };
  var paint = function (gl) {
    drawn.add(image(gl, 0x8CA9));
    if (image(gl, 0x8CA9) === gl && gl.canvas.isConnected) reached = gl.canvas;
  };
  var clear = function (gl) {
    if (gl.isEnabled(gl.SCISSOR_TEST)) return;
    drawn.delete(image(gl, 0x8CA9));
    if (image(gl, 0x8CA9) === gl && reached === gl.canvas) reached = null;
  };
  [window.WebGLRenderingContext, window.WebGL2RenderingContext].forEach(function (type) {
    hook(type, ['bindFramebuffer'], function (gl, args) {
      if (args[0] !== 0x8CA9) bound[0x8CA8].set(gl, args[1]);
      if (args[0] !== 0x8CA8) bound[0x8CA9].set(gl, args[1]);
    });
    hook(type, ['framebufferTexture2D', 'framebufferRenderbuffer', 'framebufferTextureLayer'], function (gl, args) {
      var framebuffer = bound[args[0] === 0x8CA8 ? 0x8CA8 : 0x8CA9].get(gl);
      // Every call but framebufferTextureLayer names a kind before the image.
      var made = typeof args[2] === 'number' ? args[3] : args[2];
      if (args[1] !== 0x8CE0 || !framebuffer) return;
      if (made) attached.set(framebuffer, made);
      else attached.delete(framebuffer);
    });
    hook(type, ['drawArrays', 'drawElements', 'drawArraysInstanced', 'drawElementsInstanced', 'drawRangeElements'], paint);
    hook(type, ['clear'], function (gl, args) { if (args[0] & gl.COLOR_BUFFER_BIT) clear(gl); });
    hook(type, ['clearBufferfv'], function (gl, args) { if (args[0] === gl.COLOR && args[1] === 0) clear(gl); });
    hook(type, ['blitFramebuffer'], function (gl, args) {
      if (args[8] & gl.COLOR_BUFFER_BIT && drawn.has(image(gl, 0x8CA8))) paint(gl);
    });
  });
  // WebGPU. The last submit of a task decides what the canvas shows: Cranpose
  // draws the texts of a frame, finds a pipeline missing and clears the canvas.
  var viewed = new WeakMap(), targets = new WeakMap();
  hook(window.GPUCanvasContext, ['getCurrentTexture'], null, function (context, _, texture) {
    if (context.canvas.isConnected) shown = {canvas: context.canvas, texture: texture};
  });
  hook(window.GPUTexture, ['createView'], null, function (texture, _, view) { viewed.set(view, texture); });
  hook(window.GPUCommandEncoder, ['beginRenderPass'], null, function (_, args, pass) {
    var images = [];
    Array.from(args[0].colorAttachments).forEach(function (attachment) {
      if (!attachment) return;
      var texture = viewed.get(attachment.view) || attachment.view;
      if (attachment.loadOp === 'clear') drawn.delete(texture);
      images.push(texture);
      if (!attachment.resolveTarget) return;
      var resolved = viewed.get(attachment.resolveTarget) || attachment.resolveTarget;
      if (drawn.has(texture)) drawn.add(resolved);
      else drawn.delete(resolved);
      images.push(resolved);
    });
    targets.set(pass, images);
  });
  hook(window.GPURenderPassEncoder, ['draw', 'drawIndexed', 'drawIndirect', 'drawIndexedIndirect', 'executeBundles'],
       function (pass) { (targets.get(pass) || []).forEach(function (texture) { drawn.add(texture); }); });
  hook(window.GPUCommandEncoder, ['copyTextureToTexture'], function (_, args) {
    if (drawn.has(args[0].texture)) drawn.add(args[1].texture);
  });
  hook(window.GPUQueue, ['submit'], function () {
    if (shown) reached = drawn.has(shown.texture) ? shown.canvas : null;
  });
  hook(window.ImageBitmapRenderingContext, ['transferFromImageBitmap'], function (context) {
    if (context.canvas.isConnected) reached = context.canvas;
  });
  ['log', 'info', 'debug', 'warn', 'error'].forEach(function (method) {
    var original = console[method].bind(console);
    console[method] = function () {
      try {
        var text = Array.prototype.map.call(arguments, String).join(' ');
        if (text.indexOf('PERF ') >= 0) {
          if (text.indexOf('PERF first_frame') >= 0) sayFirstFrame();
          report(text);
        }
        // What a page says when it fails is what a run's log needs, though
        // an error here does not end the run.
        else if (method === 'error') report('PERF console.error: ' + text.slice(0, 600));
      } catch (error) { }
      original.apply(null, arguments);
    };
  });
  // winit on the web leaves its event loop's run by throwing: not a failure.
  var failure = function (text) {
    if (String(text).indexOf('Using exceptions for control flow') < 0) report('PERF error ' + text);
  };
  window.addEventListener('error', function (event) { failure(event.message); });
  window.addEventListener('unhandledrejection', function (event) { failure(event.reason); });
  // What a leg's record needs of the page (`BrowserServer.page_record`): when
  // it was hidden, when it lost its WebGL context or its WebGPU device, and
  // until when it asked for frames. A beat each second carries the page's
  // clock, its last frame request and since when it waits for a frame: a beat
  // that stops says the page's thread stopped running.
  var now = function () { return Math.round(performance.now()); };
  var visibility = function () { report('PERF page visibility ' + document.visibilityState + ' ' + now()); };
  visibility();
  document.addEventListener('visibilitychange', visibility);
  // The browser answers every request made before a frame in that frame, so
  // one callback of the script's own beside the first says when it came.
  var lastRequest = -1, requests = 0, waitsSince = -1;
  var requestFrame = window.requestAnimationFrame;
  var frameCame = function () { waitsSince = -1; };
  window.requestAnimationFrame = function (callback) {
    lastRequest = performance.now();
    requests++;
    if (waitsSince < 0) {
      waitsSince = lastRequest;
      requestFrame.call(window, frameCame);
    }
    return requestFrame.call(window, callback);
  };
  // The frames the page's app moved on to, each `TIME:FRAME` on the page's
  // clock, go with the beat: one report a second, not one a frame. Once an
  // app has counted one, every beat reports them, none included, so the
  // reports say until when they hold every frame.
  var updates = null;
  window.__perfUpdate = function (frame) {
    (updates = updates || []).push(performance.now().toFixed(1) + ':' + frame);
  };
  setInterval(function () {
    report('PERF page beat ' + now() + ' ' + Math.round(lastRequest) + ' ' + requests + ' ' + Math.round(waitsSince));
    if (updates) {
      report(('PERF page updates ' + now() + ' ' + updates.join(' ')).trim());
      updates = [];
    }
  }, 1000);
  var watched = new WeakSet();
  var isProbeCanvas = function (el) {
    return Boolean(
      (el && el.dataset && el.dataset.cranposeProbe === '1') ||
      (window.HTMLCanvasElement && el instanceof window.HTMLCanvasElement && !el.isConnected)
    );
  };
  [window.HTMLCanvasElement, window.OffscreenCanvas].forEach(function (type) {
    if (!type) return;
    var getContext = type.prototype.getContext;
    type.prototype.getContext = function (kind) {
      if (!watched.has(this)) {
        watched.add(this);
        this.addEventListener('webglcontextlost', function (event) {
          var kind = isProbeCanvas(this) ? 'probe_context_lost' : 'context_lost';
          report('PERF page ' + kind + ' ' + now() + ' ' + (event.statusMessage || ''));
        });
        this.addEventListener('webglcontextrestored', function () {
          var kind = isProbeCanvas(this) ? 'probe_context_restored' : 'context_restored';
          report('PERF page ' + kind + ' ' + now());
        });
      }
      var context = getContext.apply(this, arguments);
      if (context && kind !== '2d' && gpuCanvases.indexOf(this) < 0) gpuCanvases.push(this);
      return context;
    };
  });
  if (window.GPUAdapter) {
    var requestDevice = GPUAdapter.prototype.requestDevice;
    GPUAdapter.prototype.requestDevice = function () {
      return requestDevice.apply(this, arguments).then(function (device) {
        device.lost.then(function (info) {
          report('PERF page device_lost ' + now() + ' ' + info.reason + ' ' + String(info.message).slice(0, 300));
        });
        return device;
      });
    };
  }
})();
"""
SCRIPT_TAG = b'<script src="/__perf.js"></script>'
# The lines the script posts of the page itself, times on the page's clock in
# milliseconds; a beat's request is -1 before the page's first.
PAGE_VISIBILITY = re.compile(r'PERF page visibility (?P<state>\w+) \d+$')
PAGE_BEAT = re.compile(r'PERF page beat (?P<clock>\d+) (?P<request>-?\d+) (?P<requests>\d+) (?P<waits>-?\d+)$')
PAGE_UPDATES = re.compile(r'PERF page updates (?P<clock>\d+)(?P<frames>( [\d.]+:\d+)*)$')
PAGE_FIRST_FRAME = re.compile(r'PERF page first_frame (?P<clock>[\d.]+) presented (?P<presented>[\d.]+) '
                              r'since (?P<origin>[\d.]+)$')
PAGE_CLOCK = re.compile(r'PERF page (?:visibility \w+|beat|updates|first_frame) (?P<clock>\d+(?:\.\d+)?)\b')
PAGE_GPU_EVENT = re.compile(
    r'PERF page (?P<event>(?:probe_)?context_lost|(?:probe_)?context_restored|device_lost) \d+ ?(?P<detail>.*)$',
    re.DOTALL,
)
# A page that logs an error each frame would fill its leg's record.
PAGE_ERRORS_KEPT = 20
# How long a frame request waits at a leg's end before the page counts as
# stalled, and how long before that end the page's last beat, one a second,
# still says that its timers ran.
STALL_S = 2.0
BEATS_ENDED_S = 2.0


def with_script(page):
    """The page with the script first in its head: before the doctype it
    would put the page in quirks mode."""
    for opening in (rb'(<head[^>]*>)', rb'(<html[^>]*>)', rb'(<!doctype[^>]*>)'):
        page, found = re.subn(opening, lambda match: match.group(1) + SCRIPT_TAG, page, count=1,
                              flags=re.IGNORECASE)
        if found:
            return page
    return SCRIPT_TAG + page


def packed_files(folders):
    """The files under `folders` that a host compresses, each path with its
    time on the disk and its gzip bytes."""
    files = [path for folder in folders for path in Path(folder).rglob('*')
             if path.suffix in PACKED_SUFFIXES and path.is_file()]

    def packed(path):
        return str(path), (path.stat().st_mtime, gzip.compress(path.read_bytes(), 6))

    with concurrent.futures.ThreadPoolExecutor() as pool:
        return dict(pool.map(packed, files))


class BrowserServer:
    """Serves `root` on a free local port and hears the pages' `PERF` lines,
    each with the `time.monotonic()` it arrived at. `isolate` sends the
    headers a browser app needs; `aliases` serves a path prefix from another
    folder. The files are compressed here, before the first page loads, so no
    run waits for it or shares the processor with it."""

    def __init__(self, root, inject=True, isolate=True, aliases=None):
        self.root = root
        # (time.monotonic() on arrival, line)
        self.heard = []
        self.condition = threading.Condition()
        owner = self
        packed = packed_files([root, *(aliases or {}).values()])

        class Handler(http.server.SimpleHTTPRequestHandler):
            extensions_map = {**http.server.SimpleHTTPRequestHandler.extensions_map,
                              '.wasm': 'application/wasm', '.mjs': 'text/javascript'}

            def __init__(self, *args, **kwargs):
                super().__init__(*args, directory=str(root), **kwargs)

            def translate_path(self, path):
                for prefix, folder in (aliases or {}).items():
                    if path.startswith(prefix):
                        return str(Path(folder) / Path(path.split('?')[0]).name)
                return super().translate_path(path)

            def end_headers(self):
                # Cross-origin isolation, which Flutter's and Kotlin's
                # multi-threaded WebAssembly builds ask for. A page's second
                # start takes its files, and the browser the code it compiled
                # from them, from the browser's cache, as a site's second
                # visit does: each first start begins in a browser whose data
                # was cleared, so no earlier run's build is in that cache.
                if isolate:
                    self.send_header('Cross-Origin-Opener-Policy', 'same-origin')
                    self.send_header('Cross-Origin-Embedder-Policy', 'require-corp')
                    self.send_header('Cache-Control', 'max-age=3600')
                super().end_headers()

            def do_GET(self):
                path = self.path.split('?')[0]
                if path == '/__perf.js':
                    self.reply(PERF_SCRIPT.encode(), 'text/javascript')
                elif inject and (path.endswith(('.html', '/'))):
                    page = self.translate_path(path)
                    if path.endswith('/'):
                        page += '/index.html'
                    try:
                        body = Path(page).read_bytes()
                    except OSError:
                        self.send_error(404)
                        return
                    self.reply(with_script(body), 'text/html; charset=utf-8')
                elif not self.sent_packed(path):
                    super().do_GET()

            def sent_packed(self, path):
                """Sends the compressed file to a browser that takes gzip.
                False when it takes none, or the file changed since."""
                file = self.translate_path(path)
                if file not in packed or 'gzip' not in self.headers.get('Accept-Encoding', ''):
                    return False
                modified, body = packed[file]
                if Path(file).stat().st_mtime != modified:
                    return False
                modified = self.date_time_string(int(modified))
                known = self.headers.get('If-Modified-Since') == modified
                self.send_response(304 if known else 200)
                self.send_header('Last-Modified', modified)
                if not known:
                    self.send_header('Content-Type', self.guess_type(file))
                    self.send_header('Content-Encoding', 'gzip')
                    self.send_header('Vary', 'Accept-Encoding')
                    self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                if not known:
                    self.wfile.write(body)
                return True

            def do_POST(self):
                length = int(self.headers.get('Content-Length', 0))
                owner.hear(self.rfile.read(length).decode(errors='replace'))
                self.send_response(204)
                self.end_headers()

            def reply(self, body, content_type):
                self.send_response(200)
                self.send_header('Content-Type', content_type)
                self.send_header('Content-Length', str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass

        self.server = socketserver.ThreadingTCPServer(('127.0.0.1', 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()
        self.server.server_close()

    @property
    def base(self):
        return f'http://127.0.0.1:{self.port}'

    def url(self, app, tier, freeze=0, scenario='gauntlet'):
        title = urllib.parse.quote(versions.window_title(app, scenario, tier))
        return f'{self.base}/{app}/index.html?tier={tier}&freeze={freeze}&scenario={scenario}&title={title}'

    def hear(self, text):
        with self.condition:
            self.heard.append((time.monotonic(), text))
            self.condition.notify_all()

    def heard_at(self, text, since=0):
        """When the first line holding `text` since `since` arrived, on
        `time.monotonic()`; None while none has."""
        with self.condition:
            return next((at for at, line in self.heard[since:] if text in line), None)

    def mark(self):
        """A place in what was heard, for `wait_for` to count from."""
        return len(self.heard)

    def hear_renderer_end(self, log):
        """Hears the end of the page's renderer that Chrome's log lines `log`
        tell of as an uncaught error of the page, which fails its leg: a
        renderer that ended says nothing itself, and its Chrome lives on."""
        if end := next((found[1] for line in log if (found := SAD_TAB.search(line))), None):
            self.hear(f"PERF error the page's renderer ended: {end}")

    def page_record(self, since, started, ended):
        """What the page of a leg said of itself in the lines heard since
        `since` that arrived between `started` and `ended` (both on
        `time.monotonic()`), each at the seconds after `started` it arrived:
        its visibility at its start and at each change, its WebGL context
        losses and restores and its WebGPU device losses, its console errors
        and uncaught errors (a Rust panic logs one; Cranpose logs a
        `[gpu-device]` one when it loses its device), the first uncaught
        error apart from the first `PAGE_ERRORS_KEPT` errors kept (`fatal`),
        its last beat, its last frame request and, when the browser never
        answered one, since when the page waits for a frame. `hidden` says the
        page was hidden after it was shown, or never shown: a page that opens
        hidden while its tab comes up is not. `stalled` says the browser
        stopped the frames of a shown page for good: at the leg's end a frame
        request had waited for more than `STALL_S` while the page's timers
        ran. A frame that comes late, however late, stalls nothing. None when
        no page spoke."""
        with self.condition:
            lines = [(round(at - started, 2), line) for at, line in self.heard[since:] if started <= at <= ended]
        if not any(line.startswith('PERF page ') for _, line in lines):
            return None
        record = {'hidden': False, 'visibility': [], 'gpu_events': [], 'errors': [], 'error_count': 0,
                  'fatal': None, 'last_beat_s': None, 'frame_requests': 0, 'last_frame_request_s': None,
                  'waits_for_frame_since_s': None}
        for at, line in lines:
            if found := PAGE_VISIBILITY.match(line):
                record['visibility'].append([at, found['state']])
            elif found := PAGE_BEAT.match(line):
                clock = int(found['clock'])
                record['last_beat_s'] = at
                record['frame_requests'] = int(found['requests'])
                # The beat's own clock dates its requests on the host's.
                for key, asked in (('last_frame_request_s', found['request']),
                                   ('waits_for_frame_since_s', found['waits'])):
                    record[key] = round(at - (clock - int(asked)) / 1000, 2) if int(asked) >= 0 else None
            elif found := PAGE_GPU_EVENT.match(line):
                record['gpu_events'].append([at, found['event'], found['detail'][:300]])
            elif line.startswith(('PERF console.error', 'PERF error')):
                said = [at, line[len('PERF '):][:300]]
                record['error_count'] += 1
                if len(record['errors']) < PAGE_ERRORS_KEPT:
                    record['errors'].append(said)
                if record['fatal'] is None and line.startswith('PERF error'):
                    record['fatal'] = said
        states = [state for _, state in record['visibility']]
        shown = next((index for index, state in enumerate(states) if state == 'visible'), None)
        record['hidden'] = bool(states) and (shown is None or 'hidden' in states[shown:])
        asked, beat = record['waits_for_frame_since_s'], record['last_beat_s']
        record['stalled'] = (not record['hidden'] and asked is not None and beat - asked > STALL_S
                             and ended - started - beat < BEATS_ENDED_S)
        return record

    def _page_clock_offset(self, lines):
        gaps = [at - float(found['clock']) / 1000 for at, line in lines if (found := PAGE_CLOCK.match(line))]
        return min(gaps) if gaps else None

    def _first_picture(self, since):
        """The page's report of its first picture of the app (`PERF_SCRIPT`)
        and the lines heard since `since`; None while it has none. A page that
        puts up its GPU canvas after the line says its elements' paint, then
        the canvas's picture, and each again once it was presented: the latest
        picture is the app's, and its last report holds."""
        with self.condition:
            lines = list(self.heard[since:])
        pictures = [found for _, line in reversed(lines) if (found := PAGE_FIRST_FRAME.match(line))]
        return max(pictures, key=lambda found: float(found['clock']), default=None), lines

    def first_frame_at(self, since=0):
        """When a page on this host had its first picture, mapped from its
        `performance.now()` clock onto `time.monotonic()` by the least arrival
        gap across the page's timestamped reports; None while it has none."""
        picture, lines = self._first_picture(since)
        return self._page_clock_offset(lines) + float(picture['clock']) / 1000 if picture else None

    def first_frame_presented(self, since=0):
        """When the browser presented the page's first picture, on the wall
        clock of the page's own machine, for a harness that counts every
        present of the browser, blank ones too. The time of the picture where
        the browser does not say."""
        picture, _ = self._first_picture(since)
        return (float(picture['origin']) + float(picture['presented'])) / 1000 if picture else None

    def page_updates(self, since):
        """The frames a page's app moved on to, as its reports heard since
        `since` list them: each `(when, frame)` on `time.monotonic()`, and the
        time until which the reports hold every frame, None before the first.
        The page's clock goes onto the host's by the least gap between a
        report's arrival and its own clock: a report arrives after it is sent."""
        with self.condition:
            lines = list(self.heard[since:])
        reports = [(at, found) for at, line in lines if (found := PAGE_UPDATES.match(line))]
        if not reports:
            return [], None
        offset = self._page_clock_offset(lines)
        updates = [(offset + float(time) / 1000, int(frame)) for _, found in reports
                   for time, frame in (entry.split(':') for entry in found['frames'].split())]
        return updates, offset + max(int(found['clock']) for _, found in reports) / 1000

    def wait_for(self, text, timeout, since=0):
        """Waits until a page has reported a line holding `text`; the page's
        own error, if it reports one first, ends the wait."""
        deadline = time.monotonic() + timeout
        with self.condition:
            while True:
                for _, line in self.heard[since:]:
                    if text in line:
                        return line
                    if line.startswith('PERF error'):
                        said = ' | '.join(heard[:300] for _, heard in self.heard[since:] if 'console.error' in heard)
                        raise RuntimeError(f'the page failed: {line}' + (f' ({said})' if said else ''))
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    said = ' | '.join(line[:200] for _, line in self.heard[max(since, len(self.heard) - 3):])
                    raise RuntimeError(f'no "{text}" within {timeout} s' + (f'; the page said: {said}' if said else ''))
                self.condition.wait(remaining)


# The line Chrome's log (`--enable-logging=stderr`) gives a page whose
# renderer ended, killed, crashed or out of memory.
SAD_TAB = re.compile(r'sad_tab\.cc:\d+\] (Tab \w+: \S*)')
