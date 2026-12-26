import argparse
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
from threading import Thread

# Each browser check: the script that drives the page, its arguments after the
# site's URL and the output directory, and its time limit in seconds.
CHECKS = {
    'accessibility': ('scripts/a11y/web-page-check.mjs', [], 180),
    'webgpu': ('scripts/a11y/tests/gpu-smoke.mjs', ['webgpu'], 300),
    'webgl': ('scripts/a11y/tests/gpu-smoke.mjs', ['gl'], 300),
    'music': ('scripts/a11y/tests/music-sound.mjs', [], 120),
    'touch-scroll': ('scripts/a11y/tests/touch-scroll-budget.mjs', [], 180),
    'boot': ('scripts/a11y/tests/boot-messages.mjs', [], 120),
    'combined-floating': ('scripts/a11y/tests/combined-floating-fallback.mjs', [], 120),
    'early-request': ('scripts/a11y/tests/early-request.mjs', [], 90),
    'early-links': ('scripts/a11y/tests/early-links.mjs', [], 120),
    'page-releases': ('scripts/a11y/tests/page-releases.mjs', [], 120),
    'page-text': ('scripts/a11y/tests/page-text.mjs', [], 60),
    'web-effects': ('scripts/a11y/tests/web-effects.mjs', [], 60),
    'web-held-links': ('scripts/a11y/tests/web-held-links.mjs', [], 180),
    'web-held-pipelines': ('scripts/a11y/tests/web-held-pipelines.mjs', [], 90),
    'web-held-paths': ('scripts/a11y/tests/web-held-paths.mjs', [], 60),
    'web-services': ('scripts/a11y/tests/web-services.mjs', [], 60),
    'shared-device': ('scripts/a11y/tests/shared-device-two-renderers.mjs', [], 180),
    'webgl-errors': ('scripts/a11y/tests/webgl-errors.mjs', [], 60),
    'webgl-buffer-writes': ('scripts/a11y/tests/webgl-buffer-writes.mjs', [], 60),
    'effect-launch-webgpu': ('scripts/a11y/tests/effect-launch-web.mjs', ['webgpu'], 240),
    'effect-launch-webgl': ('scripts/a11y/tests/effect-launch-web.mjs', ['gl'], 240),
    'gauntlet-programs': ('scripts/a11y/tests/gauntlet-programs.mjs', [], 300),
    'first-picture-code': ('scripts/a11y/tests/first-picture-code.mjs', ['scripts/perf/first_picture_code_budget.txt'], 60),
}


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, format, *args):
        pass


def _terminate_process(process):
    if process is None or process.poll() is not None:
        return
    if os.name == 'posix':
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            return
    else:
        subprocess.run(['taskkill', '/PID', str(process.pid), '/T', '/F'], check=True)
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        if os.name == 'posix':
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--check', choices=CHECKS, default='accessibility')
    parser.add_argument('--site', type=Path, required=True)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--chrome', default=os.environ.get('CHROME'))
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    if not (args.site / 'index.html').is_file():
        raise RuntimeError('Pass the packaged release website directory')
    chrome = args.chrome or (shutil.which('chromium') or shutil.which('google-chrome'))
    if chrome is None and sys.platform == 'darwin':
        chrome = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome'
    if not chrome:
        raise RuntimeError('Set CHROME to a Chrome or Chromium executable')
    script, extra, timeout = CHECKS[args.check]
    handler = partial(QuietHandler, directory=str(args.site.resolve()))
    with ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
        serving = Thread(target=server.serve_forever)
        serving.start()
        process = None
        log_path = args.output / 'browser.log'
        previous_sigterm = None
        if os.name == 'posix':
            def _handle_sigterm(signum, _frame):
                raise SystemExit(128 + signum)
            previous_sigterm = signal.signal(signal.SIGTERM, _handle_sigterm)
        try:
            url = f'http://127.0.0.1:{server.server_port}/'
            environment = dict(os.environ, CHROME=chrome, A11Y_DEBUG_PORT='0')
            with log_path.open('w') as log:
                process = subprocess.Popen(
                    ['node', script, url, str(args.output.resolve()), *extra],
                    env=environment, stdout=log, stderr=subprocess.STDOUT,
                    start_new_session=os.name == 'posix')
                try:
                    status = process.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    _terminate_process(process)
                    process = None
                    log.flush()
                    if log_path.is_file():
                        print(log_path.read_text(), end='', flush=True)
                    raise
            print(log_path.read_text(), end='', flush=True)
            if status:
                raise RuntimeError(f'Browser robot failed ({status}); see {log_path}')
        finally:
            _terminate_process(process)
            if previous_sigterm is not None:
                signal.signal(signal.SIGTERM, previous_sigterm)
            server.shutdown()
            serving.join(timeout=10)


if __name__ == '__main__':
    main()
