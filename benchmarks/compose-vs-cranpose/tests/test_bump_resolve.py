"""`versions.py bump` when a framework's latest release does not resolve: its
pin stays where it was, the record says so, and the other pins still move.
`bump` and `write` on small fixture apps: a pin that builds in several places
(egui's targets and `egui_extras`, Avalonia and Compose Multiplatform on the
desktop and in the browser) moves them all, and the versions the nightly
reports are the moved ones. build_apps.sh's lanes and `attempt`, with
`versions.py revert` through its command line: builds that fail at once at
their moved pins each build again at the pin put back."""

import contextlib
import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

BENCHMARK = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(BENCHMARK))
SPEC = importlib.util.spec_from_file_location('versions', BENCHMARK / 'versions.py')
versions = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(versions)


def unresolvable():
    raise subprocess.CalledProcessError(101, ('cargo', 'update'), stderr='error: failed to select a version')


class BumpResolveTest(unittest.TestCase):
    def test_a_release_that_does_not_resolve_keeps_its_pin_and_the_night_goes_on(self):
        with tempfile.TemporaryDirectory() as folder:
            broken, fine, record = Path(folder) / 'broken.toml', Path(folder) / 'fine.toml', Path(folder) / 'bumps.json'
            broken.write_text('broken = "1.0.0"\n')
            fine.write_text('fine = "1.0.0"\n')
            pins = {
                'broken': versions.Pin([str(broken)], r'broken = "([^"]+)"', lambda: '2.0.0', unresolvable),
                'fine': versions.Pin([str(fine)], r'fine = "([^"]+)"', lambda: '2.0.0'),
            }
            argv = ['versions.py', 'bump', '--record', str(record)]
            with patch.object(versions, 'PINS', pins), patch.object(sys, 'argv', argv):
                versions.main()
            moved = json.loads(record.read_text())
            self.assertEqual(broken.read_text(), 'broken = "1.0.0"\n')
            self.assertTrue(moved['broken']['reverted'])
            self.assertEqual(moved['broken']['to'], '2.0.0')
            self.assertIn('2.0.0', fine.read_text())
            self.assertFalse(moved['fine']['reverted'])

    def test_ferroui_moves_as_one_family(self):
        # The crates of FerroUI link one native library, so two versions of
        # them cannot meet in one build.
        with tempfile.TemporaryDirectory() as folder:
            manifest = Path(folder) / 'Cargo.toml'
            manifest.write_text('ferroui-view = { version = "0.4.0", features = ["desktop"] }\n'
                                'ferroui-base = "0.4.0"\n'
                                'ferroui-controls = "0.4.0"\n'
                                'ferroui-themes-simple = "0.4.0"\n')
            ferro = versions.PINS['ferro']
            pin = versions.Pin([str(manifest)], ferro.pattern, ferro.latest)
            self.assertEqual(pin.current(), '0.4.0')
            pin.set('0.5.0')
            self.assertNotIn('0.4.0', manifest.read_text())
            self.assertEqual(manifest.read_text().count('"0.5.0"'), 4)


# What each app of a fixture folder pins before the bump: the browser projects
# of Avalonia and Compose Multiplatform lag the desktop ones, as they did.
FIXTURE_APPS = {
    'egui-app/Cargo.toml': ('eframe = { version = "0.37.0", features = ["wgpu"] }\n'
                            'egui_extras = { version = "0.37", features = ["svg"] }\n'
                            'eframe = { version = "0.37.0", features = ["glow"] }\n'),
    'avalonia-app/PerfAvalonia.csproj': ('<PackageReference Include="Avalonia.Desktop" Version="12.2.0" />\n'
                                         '<PackageReference Include="Avalonia.Themes.Fluent" Version="12.2.0" />\n'),
    'avalonia-app/Browser/PerfAvalonia.Browser.csproj': (
        '<PackageReference Include="Avalonia.Browser" Version="12.1.3" />\n'
        '<PackageReference Include="Avalonia.Themes.Fluent" Version="12.1.3" />\n'),
    'compose-desktop-app/settings.gradle.kts': 'id("org.jetbrains.compose") version "1.12.2"\n',
    'compose-browser-app/settings.gradle.kts': 'id("org.jetbrains.compose") version "1.12.1"\n',
}
LATEST = {'egui': '0.38.0', 'avalonia': '12.3.0', 'compose-desktop': '1.14.0'}


class BumpPlacesTest(unittest.TestCase):
    """The commands run on the real pins of `versions.py`, with a fixture
    folder for the apps and with the registries' answers and the lock
    refresh (`cargo update`) replaced."""

    def command(self, folder, *arguments):
        pins = {name: versions.PINS[name] for name in LATEST}
        with contextlib.ExitStack() as patches:
            patches.enter_context(patch.object(versions, 'HERE', folder))
            patches.enter_context(patch.object(versions, 'PINS', pins))
            patches.enter_context(patch.object(versions, 'PLATFORM_APPS', {
                platform: ['avalonia', 'compose'] for platform in ('desktop', 'browser')}))
            for name, pin in pins.items():
                patches.enter_context(patch.object(pin, 'latest', lambda name=name: LATEST[name]))
                patches.enter_context(patch.object(pin, 'refresh', None))
            patches.enter_context(patch.object(sys, 'argv', ['versions.py', *arguments]))
            patches.enter_context(contextlib.redirect_stdout(io.StringIO()))
            versions.main()

    def fixture_apps(self, folder):
        for file, text in FIXTURE_APPS.items():
            path = folder / file
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text)

    def test_bump_moves_every_place_a_pin_builds(self):
        with tempfile.TemporaryDirectory() as scratch:
            folder = Path(scratch)
            self.fixture_apps(folder)
            self.command(folder, 'bump', '--record', str(folder / 'bumps.json'))
            texts = {file: (folder / file).read_text() for file in FIXTURE_APPS}
            # eframe on each target and egui_extras beside it: a second egui
            # in the build makes egui_extras' `Context` another type.
            self.assertEqual(texts['egui-app/Cargo.toml'].count('version = "0.38.0"'), 3)
            for file in ('avalonia-app/PerfAvalonia.csproj', 'avalonia-app/Browser/PerfAvalonia.Browser.csproj'):
                self.assertEqual(texts[file].count('Version="12.3.0"'), 2, file)
            for file in ('compose-desktop-app/settings.gradle.kts', 'compose-browser-app/settings.gradle.kts'):
                self.assertEqual(texts[file], 'id("org.jetbrains.compose") version "1.14.0"\n', file)
            for file, text in texts.items():
                for old in ('0.37', '12.2.0', '12.1.3', '1.12.'):
                    self.assertNotIn(old, text, file)

    def test_write_names_the_moved_version_on_the_desktop_and_in_the_browser(self):
        with tempfile.TemporaryDirectory() as scratch:
            folder = Path(scratch)
            self.fixture_apps(folder)
            self.command(folder, 'bump', '--record', str(folder / 'bumps.json'))
            for platform in ('desktop', 'browser'):
                reported = folder / f'{platform}.json'
                self.command(folder, 'write', str(reported), '--platform', platform)
                self.assertEqual(json.loads(reported.read_text()),
                                 {'avalonia': '12.3.0', 'compose': 'Multiplatform 1.14.0'}, platform)

    def test_write_names_the_version_each_platform_builds(self):
        # The browser projects hold their own lines, so a browser result names
        # the version of its project, not the desktop's.
        with tempfile.TemporaryDirectory() as scratch:
            folder = Path(scratch)
            self.fixture_apps(folder)
            expected = {'desktop': {'avalonia': '12.2.0', 'compose': 'Multiplatform 1.12.2'},
                        'browser': {'avalonia': '12.1.3', 'compose': 'Multiplatform 1.12.1'}}
            for platform, names in expected.items():
                reported = folder / f'{platform}.json'
                self.command(folder, 'write', str(reported), '--platform', platform)
                self.assertEqual(json.loads(reported.read_text()), names, platform)


# Two Rust apps of the fixture, each with the version it was pinned at and
# the one `bump` moved it to.
LANE_APPS = {'xilem': ('0.4.0', '0.5.0'), 'dioxus': ('0.7.0', '0.8.0')}

# Stands in for cargo on the path: `revert`'s `cargo update` takes half a
# second, as a real one takes a while, and changes nothing.
SLOW_CARGO = '#!/bin/sh\nsleep 0.5\n'

# Runs a fixture build of an app: it fails while the app pins the version
# that moved, and otherwise records the pin it built with. The builds of both
# fixture apps fail at the same moment, so their pins go back at once.
FIXTURE_BUILD = """
fixture_build() {
    local manifest=$PERF_APPS_DIR/$1-app/Cargo.toml
    if grep -q "\\"$2\\"" "$manifest"; then
        touch "$PERF_APPS_DIR/$1-app/failed"
        until [ "$(ls "$PERF_APPS_DIR"/*-app/failed | wc -l)" -ge 2 ]; do sleep 0.01; done
        echo "$1 does not build at $2"
        return 1
    fi
    grep "^$1 = " "$manifest" > "$PERF_APPS_DIR/$1-app/built"
}
"""


def script_functions(*names):
    """The shell functions `names` as build_apps.sh defines them."""
    text = (BENCHMARK / 'build_apps.sh').read_text()
    return '\n'.join(re.search(rf'^{name}\(\) {{\n.*?^}}\n', text, re.M | re.S).group(0) for name in names)


class LaneRevertTest(unittest.TestCase):
    def lanes(self, folder, moved):
        """Builds every fixture app in a lane of its own at once, with `bump`'s
        record naming `moved`; returns the script's run and the record."""
        apps, tools = folder / 'apps', folder / 'tools'
        for app, (old, new) in LANE_APPS.items():
            (apps / f'{app}-app').mkdir(parents=True)
            (apps / f'{app}-app/Cargo.toml').write_text(f'{app} = {{ version = "{new}" }}\n')
        tools.mkdir()
        (tools / 'cargo').write_text(SLOW_CARGO)
        (tools / 'cargo').chmod(0o755)
        record = folder / 'bumps.json'
        record.write_text(json.dumps({app: {'from': LANE_APPS[app][0], 'to': LANE_APPS[app][1],
                                            'files': [f'{app}-app/Cargo.toml'], 'reverted': False}
                                      for app in moved}))
        lines = [f'in_lane {app} attempt {app} fixture_build {app} {new}' for app, (_, new) in LANE_APPS.items()]
        script = '\n'.join([
            'set -euo pipefail',
            f'here={BENCHMARK}',
            f'cache={folder / "cache"}',
            'lanes=2',
            'lane_jobs=()',
            script_functions('attempt', 'in_lane', 'lanes_done'),
            FIXTURE_BUILD,
            *lines,
            'lanes_done',
        ])
        environment = dict(os.environ, PERF_BUMPS=str(record), PERF_APPS_DIR=str(apps),
                           PATH=f"{tools}:{os.environ['PATH']}")
        run = subprocess.run(['bash', '-c', script], env=environment, capture_output=True, text=True, timeout=120)
        return run, json.loads(record.read_text()), apps

    def test_lanes_that_fail_at_once_at_their_moved_pins_both_build_at_the_pins_put_back(self):
        with tempfile.TemporaryDirectory() as scratch:
            run, record, apps = self.lanes(Path(scratch), moved=LANE_APPS)
            self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
            for app, (old, new) in LANE_APPS.items():
                self.assertIn(f'{app} does not build at {new}', run.stdout)
                self.assertIn(f'{app}: back to {old}, as {new} did not build', run.stdout)
                self.assertEqual((apps / f'{app}-app/built').read_text(), f'{app} = {{ version = "{old}" }}\n')
            self.assertEqual({app: entry['reverted'] for app, entry in record.items()},
                             {app: True for app in LANE_APPS})

    def test_a_lane_whose_pin_did_not_move_fails_once_and_the_other_builds_again(self):
        with tempfile.TemporaryDirectory() as scratch:
            run, record, apps = self.lanes(Path(scratch), moved=['xilem'])
            self.assertNotEqual(run.returncode, 0)
            self.assertIn('dioxus: nothing to put back', run.stdout)
            self.assertEqual(run.stdout.count('dioxus does not build at 0.8.0'), 1)
            self.assertFalse((apps / 'dioxus-app/built').exists())
            self.assertEqual((apps / 'xilem-app/built').read_text(), 'xilem = { version = "0.4.0" }\n')
            self.assertEqual(record, {'xilem': {'from': '0.4.0', 'to': '0.5.0',
                                                'files': ['xilem-app/Cargo.toml'], 'reverted': True}})


if __name__ == '__main__':
    unittest.main()
