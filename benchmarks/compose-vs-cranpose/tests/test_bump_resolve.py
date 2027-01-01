"""`versions.py bump` when a framework's latest release does not resolve: its
pin stays where it was, the record says so, and the other pins still move.
`bump` and `write` on small fixture apps: a pin that builds in several places
(egui's targets and `egui_extras`, Avalonia and Compose Multiplatform on the
desktop and in the browser) moves them all, and the versions the nightly
reports are the moved ones. `build_apps.sh linux` through its command line:
builds that fail at their moved pins while another writer holds bump's
record half written each build again at the pin put back."""

import contextlib
import importlib.util
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from cranpose_build_stub import CARGO_INSTALL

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


# Two Rust apps of the fixture whose pins `bump` moved, with the version each
# was pinned at and the one it moved to.
MOVED = {'xilem': ('0.4.0', '0.5.0'), 'dioxus': ('0.7.0', '0.8.0')}
# Every app folder `build_apps.sh linux` links a target into.
RUST_APPS = ('cranpose', 'gpui', 'egui', 'slint', 'iced', 'dioxus', 'xilem', 'rune', 'bui', 'ferro', 'zgui',
             'floem', 'freya', 'vizia', 'makepad', 'tauri')
# The commit a framework that publishes no release is pinned at, which the
# versions the night reports read.
GIT_PINS = {'rune': 'rune = { git = "https://github.com/anomalyco/rune", rev = "5b1deb98847c" }\n',
            'zgui': 'zgui = { git = "https://github.com/zortax/zgui", rev = "e5ee44fb3c2b" }\n'}

# Holds bump's record locked, as `versions.py revert` does, with half of it
# written for a second, then writes it whole again: what a lane reads of the
# record while another writes it.
WRITER = """import fcntl, pathlib, sys, time
record, held = sys.argv[1], pathlib.Path(sys.argv[2])
with open(record, 'r+') as handle:
    fcntl.flock(handle, fcntl.LOCK_EX)
    text = handle.read()
    handle.seek(0)
    handle.truncate()
    handle.write(text[:len(text) // 2])
    handle.flush()
    held.touch()
    time.sleep(1.0)
    handle.seek(0)
    handle.truncate()
    handle.write(text)
"""

# Stands in for cargo: `update` changes nothing; `build` in an app's folder
# writes the app's program, holding the pin it built with, unless the app
# pins the version `bump` moved it to. Such a build starts WRITER, waits
# until it holds the record half written, and fails.
CARGO = "#!/bin/sh\n" + CARGO_INSTALL + """[ "$1" = build ] || exit 0
app=$(basename "$PWD")
app=${app%-app}
for moved in $FIXTURE_MOVED; do
    if [ "${moved%%=*}" = "$app" ] && grep -q "\\"${moved#*=}\\"" Cargo.toml; then
        python3 "$FIXTURE_WRITER" "$PERF_BUMPS" "$PWD/held" > /dev/null 2>&1 &
        until [ -e "$PWD/held" ]; do sleep 0.01; done
        echo "error: $app does not build at ${moved#*=}"
        exit 1
    fi
done
program=perf-compare-$app
[ "$app" = cranpose ] && program=perf-compare
mkdir -p target/release
grep "^$app = " Cargo.toml > "target/release/$program" || echo built > "target/release/$program"
"""

# What `build_apps.sh linux` asks besides cargo: the .NET installer's
# download and its checksum, Flutter (absent, so its app does not build)
# and Makepad's resources.
TOOLS = {
    'cargo': CARGO,
    'curl': '#!/bin/sh\nwhile [ $# -gt 0 ]; do [ "$1" = -o ] && echo "exit 0" > "$2"; shift; done\n',
    'shasum': ('#!/bin/sh\ncase " $* " in *" --check "*) cat > /dev/null; exit 0;; esac\n'
               'exec python3 -c "import hashlib, sys; print(hashlib.sha256(sys.stdin.buffer.read()).hexdigest())"\n'),
    'flutter': '#!/bin/sh\nexit 1\n',
}


class BuildAppsRevertTest(unittest.TestCase):
    """`build_apps.sh linux` through its command line on fixture apps, with
    stand-ins for the tools it starts."""

    def test_builds_that_fail_while_another_writer_holds_the_record_build_again_at_the_pins_put_back(self):
        with tempfile.TemporaryDirectory() as scratch:
            root = Path(scratch)
            here, tools = root / 'repo/benchmarks/compose-vs-cranpose', root / 'tools'
            here.mkdir(parents=True)
            tools.mkdir()
            for name in ('build_apps.sh', 'versions.py'):
                shutil.copy(BENCHMARK / name, here / name)
            for app in RUST_APPS:
                (here / f'{app}-app').mkdir()
                pin = MOVED.get(app, (None, None))[1]
                (here / f'{app}-app/Cargo.toml').write_text(
                    f'[package]\nname = "{app}"\n' + (f'{app} = {{ version = "{pin}" }}\n' if pin else '')
                    + GIT_PINS.get(app, ''))
            (here / 'makepad-app/resources.py').write_text('import os, sys\nos.makedirs(sys.argv[1])\n')
            for name, text in TOOLS.items():
                (tools / name).write_text(text)
                (tools / name).chmod(0o755)
            (tools / 'writer.py').write_text(WRITER)
            # The host's own configuration may sign every commit, which asks for a
            # passphrase on its screen.
            identity = {'GIT_CONFIG_GLOBAL': os.devnull,
                        'GIT_AUTHOR_NAME': 'fixture', 'GIT_AUTHOR_EMAIL': 'fixture@localhost',
                        'GIT_COMMITTER_NAME': 'fixture', 'GIT_COMMITTER_EMAIL': 'fixture@localhost'}
            for command in (['init', '-q'], ['add', '-A'], ['commit', '-q', '-m', 'fixture']):
                subprocess.run(['git', *command], cwd=root / 'repo', check=True, env={**os.environ, **identity})
            record = root / 'bumps.json'
            record.write_text(json.dumps({app: {'from': old, 'to': new, 'files': [f'{app}-app/Cargo.toml'],
                                                'reverted': False} for app, (old, new) in MOVED.items()}))
            environment = {**os.environ, 'HOME': str(root), 'PATH': f"{tools}:{os.environ['PATH']}",
                           'PERF_BUILD_CACHE': str(root / 'cache'), 'PERF_BUMPS': str(record),
                           'FIXTURE_WRITER': str(tools / 'writer.py'),
                           'FIXTURE_MOVED': ' '.join(f'{app}={new}' for app, (_, new) in MOVED.items())}
            environment.pop('PERF_APPS_DIR', None)
            run = subprocess.run(['bash', str(here / 'build_apps.sh'), 'linux'], env=environment,
                                 capture_output=True, text=True, timeout=300)
            self.assertEqual(run.returncode, 0, run.stdout[-3000:] + run.stderr[-3000:])
            for app, (old, new) in MOVED.items():
                self.assertIn(f'{app} does not build at {new}', run.stdout)
                program = here / f'{app}-app/target/release/perf-compare-{app}'
                self.assertTrue(program.exists(), f'{app} did not build again:\n{run.stdout[-3000:]}')
                self.assertEqual(program.read_text(), f'{app} = {{ version = "{old}" }}\n')
            self.assertEqual({app: entry['reverted'] for app, entry in json.loads(record.read_text()).items()},
                             {app: True for app in MOVED})
            self.assertTrue((here / 'egui-app/target/release/perf-compare-egui').exists())
            self.assertTrue((here / 'cranpose-app/target/release/perf-compare').exists())

if __name__ == '__main__':
    unittest.main()
