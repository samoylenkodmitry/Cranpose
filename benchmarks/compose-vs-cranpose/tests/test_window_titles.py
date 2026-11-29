"""Every benchmark window and browser page names its framework, layout and tier.

Tests the title format, harness launch environment and URL wiring, X11 PID-based
window lookup, live Chrome page title injection, and live OS window titles for
one framework per toolkit family (Rust native, web view, JVM/Kotlin, Go) when
their binaries and a display are present (or required via `PERF_TITLE_LIVE_APPS`).
"""

import argparse
import importlib.util
import json
import os
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest
import urllib.parse
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
sys.path.insert(0, str(BENCHMARK / 'tests'))

import browser  # noqa: E402
import measure  # noqa: E402
import versions  # noqa: E402
from test_page_record_in_chrome import chrome, tied_chrome  # noqa: E402


def _load(name):
    spec = importlib.util.spec_from_file_location(name, BENCHMARK / f'{name}.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


desktop = _load('desktop')
linux = _load('linux')

# Page that starts with the legacy `<title>Gauntlet</title>` after `<head>`,
# matching every benchmark page, and reports `document.title` back via `PERF`.
TITLE_PROBE_PAGE = """<!doctype html>
<html><head><meta charset="utf-8"><title>Gauntlet</title></head><body><script>
console.log('PERF title ' + document.title);
console.log('PERF first_frame');
</script></body></html>"""


def _macos_window_title(pid):
    """The title of the largest on-screen window owned by `pid` on macOS, or None."""
    script = (
        'import CoreGraphics, Foundation\n'
        'let pid = Int32(CommandLine.arguments[1])!\n'
        'let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)'
        ' as? [[String: Any]] ?? []\n'
        'let owned = list.filter { ($0[kCGWindowOwnerPID as String] as? Int32) == pid }\n'
        'let ranked = owned.sorted { first, second in\n'
        '  let firstBounds = first[kCGWindowBounds as String] as? [String: Double] ?? [:]\n'
        '  let secondBounds = second[kCGWindowBounds as String] as? [String: Double] ?? [:]\n'
        '  return (firstBounds["Width"] ?? 0) * (firstBounds["Height"] ?? 0)'
        ' > (secondBounds["Width"] ?? 0) * (secondBounds["Height"] ?? 0)\n'
        '}\n'
        'if let title = ranked.first?[kCGWindowName as String] as? String, !title.isEmpty { print(title) }\n'
    )
    result = subprocess.run(['swift', '-e', script, str(pid)], capture_output=True, text=True, timeout=15)
    return result.stdout.strip() or None


def _process_tree_pids(root):
    """`root` and its descendants, for apps whose launcher spawns a child window process."""
    if sys.platform.startswith('linux'):
        return sorted(linux.tree(root))
    table = desktop.processes()
    return sorted(desktop.tree(root, table, 30.0))


def _wait_for_window_title(pid, timeout_s=20.0):
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        for candidate in _process_tree_pids(pid):
            title = (linux.window_title(candidate) if sys.platform.startswith('linux')
                     else _macos_window_title(candidate) if sys.platform == 'darwin' else None)
            if title:
                return title
        time.sleep(0.2)
    return None


class WindowTitleFormatTest(unittest.TestCase):
    def test_examples_match_brief_format(self):
        self.assertEqual(versions.window_title('cranpose', 'wall', 20), 'Cranpose · Still wall · tier 20')
        self.assertEqual(versions.window_title('cranpose-release', 'gauntlet', 16),
                         'Cranpose release · Gauntlet · tier 16')
        self.assertEqual(versions.window_title('gpui', 'patchwork', 17), 'GPUI · Patchwork · tier 17')

    def test_every_platform_subject_uses_its_card_name(self):
        apps = {'cranpose', 'cranpose-release', *versions.PLATFORM_APPS['desktop'],
                *versions.PLATFORM_APPS['linux'], *versions.PLATFORM_APPS['browser']}
        for app in sorted(apps):
            expected_subject = 'Cranpose release' if app == 'cranpose-release' else versions.NAMES[app]
            for scenario, layout in (('gauntlet', 'Gauntlet'), ('wall', 'Still wall'), ('patchwork', 'Patchwork')):
                self.assertEqual(
                    versions.window_title(app, scenario, 16),
                    f'{expected_subject} · {layout} · tier 16',
                    f'{app} {scenario}',
                )


class HarnessLaunchTitleTest(unittest.TestCase):
    def _record_launch(self, harness, app_name, scenario, tier, template, browser_mode=False):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / 'bin'
            stage = root / 'stage'
            work = root / 'work'
            home = root / 'home'
            folder = root / 'mh'
            for directory in (bin_dir, stage, work, home, folder):
                directory.mkdir()
            shim = bin_dir / 'mangohud'
            shim.write_text('#!/bin/sh\nexec "$@"\n')
            shim.chmod(shim.stat().st_mode | stat.S_IXUSR)
            record = root / 'recorded.json'
            probe = root / 'probe.py'
            probe.write_text(
                'import json, os, sys\n'
                f'with open({str(record)!r}, "w") as out:\n'
                '    json.dump({"env": os.environ.get("PERF_TITLE"), "argv": sys.argv[1:]}, out)\n'
            )
            server = argparse.Namespace(base='http://127.0.0.1:9999')
            with ExitStack() as stack:
                stack.enter_context(patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}))
                cmd = [sys.executable, str(probe), *template]
                if harness == 'linux':
                    stack.enter_context(patch.dict(linux.APPS, {app_name: cmd}))
                    args = argparse.Namespace(scenario=scenario, tier=tier, scale={}, display=':0',
                                              xauthority='', present='uncapped')
                    app = linux.App(app_name, args, server, stage, 'leg', home, folder)
                    app.process.wait(timeout=10)
                    app.stop(work)
                else:
                    if browser_mode:
                        stack.enter_context(patch.object(desktop, 'CHROME_APP', cmd))
                    else:
                        stack.enter_context(patch.dict(desktop.APPS, {app_name: cmd}))
                    args = argparse.Namespace(scenario=scenario, tier=tier, browser=root if browser_mode else None)
                    app = desktop.App(app_name, args, 0, work, server, stage, label='leg')
                    app.process.wait(timeout=10)
                    app.stop()
            return json.loads(record.read_text())

    def test_linux_harness_passes_perf_title_and_encoded_url_title(self):
        for app_name, scenario, tier, expected in (
            ('cranpose', 'wall', 20, 'Cranpose · Still wall · tier 20'),
            ('cranpose-release', 'gauntlet', 16, 'Cranpose release · Gauntlet · tier 16'),
            ('gpui', 'patchwork', 17, 'GPUI · Patchwork · tier 17'),
            ('compose', 'gauntlet', 16, 'Compose · Gauntlet · tier 16'),
            ('fyne', 'wall', 20, 'Fyne · Still wall · tier 20'),
        ):
            recorded = self._record_launch('linux', app_name, scenario, tier, linux.APPS[app_name][1:])
            self.assertEqual(recorded['env'], expected)

        for app_name, expected in (
            ('web', 'Web · Still wall · tier 20'),
            ('electron', 'Electron · Still wall · tier 20'),
        ):
            recorded = self._record_launch('linux', app_name, 'wall', 20, linux.APPS[app_name][1:])
            self.assertEqual(recorded['env'], expected)
            joined = ' '.join(recorded['argv'])
            self.assertIn(f'title={urllib.parse.quote(expected)}', joined)

    def test_desktop_harness_passes_perf_title_and_encoded_url_title(self):
        recorded = self._record_launch('desktop', 'cranpose-release', 'gauntlet', 16,
                                       desktop.APPS['cranpose-release'][1:])
        self.assertEqual(recorded['env'], 'Cranpose release · Gauntlet · tier 16')

        web = self._record_launch('desktop', 'web', 'patchwork', 17, desktop.CHROME_APP[1:])
        self.assertEqual(web['env'], 'Web · Patchwork · tier 17')
        self.assertIn(f'title={urllib.parse.quote("Web · Patchwork · tier 17")}', ' '.join(web['argv']))

        browser_mode = self._record_launch('desktop', 'compose', 'wall', 20, desktop.CHROME_APP[1:],
                                           browser_mode=True)
        self.assertEqual(browser_mode['env'], 'Compose · Still wall · tier 20')
        self.assertIn(f'title={urllib.parse.quote("Compose · Still wall · tier 20")}',
                      ' '.join(browser_mode['argv']))

        electron = self._record_launch('desktop', 'electron', 'wall', 20, desktop.APPS['electron'][1:])
        self.assertEqual(electron['env'], 'Electron · Still wall · tier 20')
        self.assertIn(f'title={urllib.parse.quote("Electron · Still wall · tier 20")}',
                      ' '.join(electron['argv']))

    def test_page_target_and_browser_server_url_include_encoded_title(self):
        server = argparse.Namespace(port=4321)
        target = measure.PageTarget(server, 'cranpose', 10)
        url = target.start_args('gauntlet-tier-10', [])[3]
        params = urllib.parse.parse_qs(urllib.parse.urlparse(url).query)
        self.assertEqual(params['scenario'], ['gauntlet'])
        self.assertEqual(params['title'], ['Cranpose · Gauntlet · tier 10'])

    def test_linux_window_lookup_finds_window_by_pid_with_new_title(self):
        with tempfile.TemporaryDirectory() as tmp:
            bin_dir = Path(tmp)
            expected = 'GPUI · Patchwork · tier 17'
            xdotool = bin_dir / 'xdotool'
            xdotool.write_text(
                '#!/bin/sh\n'
                'if [ "$1" = "search" ]; then echo 0x2a00001; exit 0; fi\n'
                f'if [ "$1" = "getwindowname" ]; then printf "%s\\n" "{expected}"; exit 0; fi\n'
                'exit 1\n'
            )
            xdotool.chmod(xdotool.stat().st_mode | stat.S_IXUSR)
            xwininfo = bin_dir / 'xwininfo'
            xwininfo.write_text(
                '#!/bin/sh\n'
                f'printf \'xwininfo: Window id: 0x2a00001 "{expected}"\\n'
                '  Absolute upper-left X:  100\\n'
                '  Absolute upper-left Y:  100\\n'
                '  Width: 1280\\n'
                '  Height: 820\\n\'\n'
            )
            xwininfo.chmod(xwininfo.stat().st_mode | stat.S_IXUSR)
            with patch.dict(os.environ, {'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}):
                size, geom = linux.window_info(12345, display=':0', xauthority='')
                title = linux.window_title(12345, display=':0', xauthority='')
        self.assertEqual(size, '1280 x 820')
        self.assertEqual(geom, (100, 100, 1280, 820))
        self.assertEqual(title, expected)


@unittest.skipUnless(chrome(), 'no Chrome or Chromium')
class WebViewTitleInChromeTest(unittest.TestCase):
    def test_perf_script_sets_document_title_before_first_frame(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'web').mkdir()
            (root / 'web' / 'index.html').write_text(TITLE_PROBE_PAGE)
            (root / 'cranpose').mkdir()
            (root / 'cranpose' / 'index.html').write_text(TITLE_PROBE_PAGE)
            server = browser.BrowserServer(root)
            self.addCleanup(server.server.server_close)
            self.addCleanup(server.server.shutdown)

            for app_name, scenario, tier, expected in (
                ('web', 'wall', 20, 'Web · Still wall · tier 20'),
                ('cranpose', 'patchwork', 17, 'Cranpose · Patchwork · tier 17'),
            ):
                with self.subTest(app=app_name, scenario=scenario, tier=tier):
                    since = server.mark()
                    url = server.url(app_name, tier, freeze=0, scenario=scenario)
                    proc, pipe = tied_chrome([f'--user-data-dir={root}/profile-{app_name}', url])
                    try:
                        line = server.wait_for('PERF title ', 30, since)
                        self.assertEqual(line, f'PERF title {expected}')
                    finally:
                        proc.kill()
                        proc.wait(timeout=10)
                        for fd in pipe:
                            os.close(fd)


class LiveAppWindowTitleTest(unittest.TestCase):
    """Launches one built benchmark app per toolkit family (Rust native, web
    view, JVM/Kotlin, Go) and verifies the real OS window title.

    Skips any app whose binary or display is absent unless `PERF_TITLE_LIVE_APPS`
    explicitly names it, in which case absence fails the test.
    """

    FAMILIES = (
        # (toolkit family, app key, scenario, tier)
        ('rust-native', 'cranpose', 'wall', 20),
        ('rust-native-release', 'cranpose-release', 'gauntlet', 16),
        ('rust-native-gpui', 'gpui', 'patchwork', 17),
        ('web-view', 'tauri', 'patchwork', 17),
        ('web-view-electron', 'electron', 'wall', 20),
        ('jvm-kotlin', 'compose', 'gauntlet', 16),
        ('go', 'fyne', 'wall', 20),
        ('dotnet', 'avalonia', 'patchwork', 17),
        ('flutter', 'flutter', 'gauntlet', 11),
    )

    def _app_command(self, app_name, scenario, tier, server, profile):
        apps_map = linux.APPS if sys.platform.startswith('linux') else desktop.APPS
        template = apps_map[app_name]
        # `cranpose-release` uses the local `cranpose` binary when testing title override.
        exe = Path(apps_map['cranpose'][0]) if app_name == 'cranpose-release' and not Path(template[0]).exists() else Path(template[0])
        if not exe.exists():
            return None, None
        title = versions.window_title(app_name, scenario, tier)
        page = f'{server.base}/index.html'
        values = {'scenario': scenario, 'tier': tier, 'freeze': 1, 'page': page,
                  'profile': profile, 'title': urllib.parse.quote(title) if app_name == 'cranpose-release' else ''}
        cmd = [str(part).format(**values) for part in template]
        cmd[0] = str(exe)
        return cmd, title

    def test_launched_apps_set_os_window_title_per_toolkit_family(self):
        required = {item.strip() for item in os.environ.get('PERF_TITLE_LIVE_APPS', '').split(',') if item.strip()}
        if sys.platform.startswith('linux'):
            has_display = bool(os.environ.get('DISPLAY')) and bool(linux.shutil.which('xdotool'))
        elif sys.platform == 'darwin':
            # macOS redacts kCGWindowName without Screen Recording permission;
            # only run live inspection when the caller explicitly asks for it.
            has_display = bool(required)
        else:
            has_display = False
        if not has_display:
            if required:
                self.fail('no display available for required PERF_TITLE_LIVE_APPS')
            self.skipTest('no X11 display with xdotool available')

        server = desktop.serve_page()
        self.addCleanup(server.server.server_close)
        self.addCleanup(server.server.shutdown)

        checked = 0
        for family, app_name, scenario, tier in self.FAMILIES:
            if required and app_name not in required:
                continue
            with tempfile.TemporaryDirectory() as tmp:
                profile = Path(tmp) / 'profile'
                cmd, expected = self._app_command(app_name, scenario, tier, server, profile)
                if cmd is None:
                    if app_name in required:
                        self.fail(f'{family} ({app_name}) binary not built')
                    continue
                with self.subTest(family=family, app=app_name):
                    env = {
                        **os.environ,
                        'PERF_SCENARIO': scenario,
                        'PERF_TIER': str(tier),
                        'PERF_FREEZE': '1',
                        'PERF_FONTS': str(desktop.FONTS),
                        'PERF_CHAT': str(desktop.CHAT_ASSETS),
                    }
                    # Pass PERF_TITLE only for `cranpose-release` so every other
                    # app proves its own framework/layout/tier title formatting.
                    if app_name == 'cranpose-release':
                        env['PERF_TITLE'] = expected
                    else:
                        env.pop('PERF_TITLE', None)
                    proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                            env=env, start_new_session=True)
                    try:
                        actual = _wait_for_window_title(proc.pid)
                        self.assertEqual(actual, expected, f'{family} ({app_name}) window title mismatch')
                        checked += 1
                    finally:
                        for sig in (signal.SIGTERM, signal.SIGKILL):
                            try:
                                os.killpg(proc.pid, sig)
                            except ProcessLookupError:
                                break
                            try:
                                proc.wait(timeout=5)
                                break
                            except subprocess.TimeoutExpired:
                                continue
                        if proc.stdout is not None:
                            proc.stdout.close()
        if checked == 0:
            if required:
                self.fail(f'no apps matched PERF_TITLE_LIVE_APPS={sorted(required)}')
            self.skipTest('no built native benchmark apps found in checkout')


if __name__ == '__main__':
    unittest.main()
