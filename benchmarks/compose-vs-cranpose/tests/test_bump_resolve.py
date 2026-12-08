"""`versions.py bump` when a framework's latest release does not resolve: its
pin stays where it was, the record says so, and the other pins still move.
`bump` and `write` on small fixture apps: a pin that builds in several places
(egui's targets and `egui_extras`, Avalonia and Compose Multiplatform on the
desktop and in the browser) moves them all, and the versions the nightly
reports are the moved ones."""

import contextlib
import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import threading
import time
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
    def test_two_pins_put_back_at_once_both_stay_put_back_in_the_record(self):
        # build_apps.sh builds the Rust apps side by side, so two failed
        # builds can put their pins back at the same time.
        with tempfile.TemporaryDirectory() as folder:
            record = Path(folder) / 'bumps.json'
            pins, moved = {}, {}
            for name in ('first', 'second'):
                manifest = Path(folder) / f'{name}.toml'
                manifest.write_text(f'{name} = "2.0.0"\n')
                pins[name] = versions.Pin([str(manifest)], rf'{name} = "([^"]+)"', lambda: '2.0.0',
                                          refresh=lambda: time.sleep(0.3))
                moved[name] = {'from': '1.0.0', 'to': '2.0.0', 'files': [str(manifest)], 'reverted': False}
            record.write_text(json.dumps(moved))

            def revert(name):
                with patch.object(sys, 'argv', ['versions.py', 'revert', name, '--record', str(record)]), \
                        contextlib.redirect_stdout(io.StringIO()):
                    versions.main()

            with patch.object(versions, 'PINS', pins):
                both = [threading.Thread(target=revert, args=(name,)) for name in pins]
                for thread in both:
                    thread.start()
                for thread in both:
                    thread.join()
            reverted = json.loads(record.read_text())
            self.assertEqual({name: entry['reverted'] for name, entry in reverted.items()},
                             {'first': True, 'second': True})
            self.assertEqual((Path(folder) / 'first.toml').read_text(), 'first = "1.0.0"\n')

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


if __name__ == '__main__':
    unittest.main()
