#!/usr/bin/env python3
"""Which version of each framework a gauntlet run measures, where each app's
gauntlet source is, and moving each framework to its latest stable release.

  versions.py check                 the pinned and the latest version of each
  versions.py bump --record FILE    moves every pin behind its latest release
                                    forward; FILE lists what moved
  versions.py bump --git-pins ...   moves the pins of frameworks that publish
                                    no release (a commit of their repository)
                                    as well; without it they stay where they are
  versions.py revert PIN --record FILE
                                    puts the pin back, as a build of the
                                    moved pin failed, when `bump` moved it
                                    and nothing put it back since; exits 1
                                    when there is nothing to put back
  versions.py write FILE --platform android|desktop
                                    the version every app was built with, as
                                    the nightly hands it to the phone's job

A framework without a pin of ours follows its platform instead: the WebView
or Chrome the device has, the macOS SwiftUI ships with, and the Flutter SDK
and .NET MAUI workload `build_apps.sh` keeps current.

The apps' folders are the one this file is in, or `PERF_APPS_DIR`.
"""

import argparse
import fcntl
import json
import os
import re
import subprocess
import sys
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(os.environ.get('PERF_APPS_DIR') or Path(__file__).resolve().parent)
REPO = Path(__file__).resolve().parents[2]

# The file each app draws the gauntlet in, from the repository's root.
SOURCES = {
    'cranpose': 'benchmarks/compose-vs-cranpose/cranpose-app/src/screens/gauntlet.rs',
    'cranpose-release': 'benchmarks/compose-vs-cranpose/cranpose-app/src/screens/gauntlet.rs',
    'compose': 'benchmarks/compose-vs-cranpose/shared-compose/dev/perfcompare/compose/Gauntlet.kt',
    'views': 'benchmarks/compose-vs-cranpose/views-app/app/src/main/java/dev/perfcompare/views/Gauntlet.kt',
    'flutter': 'benchmarks/compose-vs-cranpose/flutter-app/lib/main.dart',
    'rn': 'benchmarks/compose-vs-cranpose/rn-app/src/Gauntlet.tsx',
    'maui': 'benchmarks/compose-vs-cranpose/maui-app/GauntletPage.cs',
    'avalonia': 'benchmarks/compose-vs-cranpose/avalonia-app/Gauntlet.cs',
    'egui': 'benchmarks/compose-vs-cranpose/egui-app/src/lib.rs',
    'slint': 'benchmarks/compose-vs-cranpose/slint-app/ui/gauntlet.slint',
    'iced': 'benchmarks/compose-vs-cranpose/iced-app/src/lib.rs',
    'gpui': 'benchmarks/compose-vs-cranpose/gpui-app/src/main.rs',
    'swiftui': 'benchmarks/compose-vs-cranpose/swiftui-app/Gauntlet.swift',
    'appkit': 'benchmarks/compose-vs-cranpose/appkit-app/Gauntlet.swift',
    'web': 'benchmarks/compose-vs-cranpose/web-app/src/gauntlet.ts',
    'tauri': 'benchmarks/compose-vs-cranpose/web-app/src/gauntlet.ts',
    'dioxus': 'benchmarks/compose-vs-cranpose/dioxus-app/src/main.rs',
    'xilem': 'benchmarks/compose-vs-cranpose/xilem-app/src/main.rs',
    'rune': 'benchmarks/compose-vs-cranpose/rune-app/src/gauntlet.rs',
    'bui': 'benchmarks/compose-vs-cranpose/bui-app/src/main.rs',
    'ferro': 'benchmarks/compose-vs-cranpose/ferro-app/src/main.rs',
    'zgui': 'benchmarks/compose-vs-cranpose/zgui-app/src/gauntlet.rs',
    'electron': 'benchmarks/compose-vs-cranpose/web-app/src/gauntlet.ts',
    'freya': 'benchmarks/compose-vs-cranpose/freya-app/src/gauntlet.rs',
    'vizia': 'benchmarks/compose-vs-cranpose/vizia-app/src/main.rs',
    'makepad': 'benchmarks/compose-vs-cranpose/makepad-app/src/main.rs',
    'floem': 'benchmarks/compose-vs-cranpose/floem-app/src/gauntlet.rs',
    'fyne': 'benchmarks/compose-vs-cranpose/fyne-app/main.go',
    'skjar': 'benchmarks/compose-vs-cranpose/skjar-app/scenes/src/lib.rs',
    'nativescript': 'benchmarks/compose-vs-cranpose/nativescript-app/app/app.ts',
    'lynx': 'benchmarks/compose-vs-cranpose/lynx-app/page/src/Gauntlet.tsx',
}

# The apps built for the browser, in the order a run lists them: Cranpose's
# first, the plain page last.
BROWSER_APPS = ['cranpose', 'compose', 'flutter', 'egui', 'slint', 'iced', 'dioxus', 'avalonia', 'web']

# The apps each platform runs besides Cranpose's.
PLATFORM_APPS = {
    'android': ['compose', 'views', 'flutter', 'rn', 'nativescript', 'lynx', 'maui', 'avalonia', 'egui',
                'slint', 'web'],
    'desktop': ['compose', 'egui', 'slint', 'iced', 'gpui', 'avalonia', 'swiftui', 'appkit', 'flutter', 'web',
                'tauri', 'dioxus', 'xilem', 'rune', 'bui', 'ferro', 'zgui', 'floem', 'fyne', 'freya', 'vizia', 'makepad', 'electron'],
    # The desktop apps that build on Linux: all but Apple's two.
    'linux': ['gpui', 'compose', 'egui', 'slint', 'iced', 'avalonia', 'flutter', 'web', 'tauri', 'dioxus', 'xilem',
              'rune', 'bui', 'ferro', 'zgui', 'floem', 'fyne', 'freya', 'vizia', 'makepad', 'electron', 'skjar'],
    'browser': BROWSER_APPS[1:],
}

NAMES = {
    'cranpose': 'Cranpose', 'cranpose-release': 'Cranpose', 'compose': 'Compose', 'views': 'Views',
    'flutter': 'Flutter', 'rn': 'React Native', 'maui': '.NET MAUI', 'avalonia': 'Avalonia',
    'egui': 'egui', 'slint': 'Slint', 'iced': 'iced', 'gpui': 'GPUI', 'swiftui': 'SwiftUI', 'appkit': 'AppKit',
    'web': 'Web', 'tauri': 'Tauri', 'dioxus': 'Dioxus', 'xilem': 'Xilem', 'rune': 'Rune', 'bui': 'BUI', 'ferro': 'FerroUI',
    'zgui': 'zgui', 'floem': 'Floem', 'freya': 'Freya', 'vizia': 'Vizia', 'makepad': 'Makepad', 'electron': 'Electron',
    'fyne': 'Fyne', 'nativescript': 'NativeScript', 'lynx': 'Lynx', 'skjar': 'Skjár',
}

SCENARIO_TITLES = {
    'gauntlet': 'Gauntlet',
    'wall': 'Still wall',
    'patchwork': 'Patchwork',
}


# A run's `protocol` names the rule of `in_turn` with this number: an app's place
# moves its first start, so nights of two rules do not compare.
APP_ORDER_VERSION = 1


def in_turn(apps, day=None):
    """`apps` by name, main and the release one after the other on the same
    warm machine, the release first on every other `day` (today in UTC): a
    place in the run favors neither."""
    day = datetime.now(timezone.utc).toordinal() if day is None else day
    return sorted(apps, key=lambda app: (app.removesuffix('-release'), app.endswith('-release') != bool(day % 2)))


def subject_title(app):
    """The subject name shown in a benchmark window or page title."""
    if app == 'cranpose-release':
        return 'Cranpose release'
    return NAMES.get(app, app)


def window_title(app, scenario, tier):
    """The window or page title a benchmark launch shows:
    `Framework · Layout · tier N`."""
    layout = SCENARIO_TITLES.get(scenario, scenario)
    return f'{subject_title(app)} · {layout} · tier {tier}'


def read(path):
    return (HERE / path).read_text()


def run(*command, cwd=HERE):
    return subprocess.run(command, cwd=cwd, check=True, capture_output=True, text=True).stdout.strip()


def locked(app_dir, crate):
    """The version of `crate` the app's Cargo.lock holds."""
    match = re.search(rf'\[\[package\]\]\nname = "{re.escape(crate)}"\nversion = "([^"]+)"', read(f'{app_dir}/Cargo.lock'))
    return match.group(1) if match else '?'


def fetch(url):
    request = urllib.request.Request(url, headers={'User-Agent': 'cranpose-perf-gauntlet'})
    with urllib.request.urlopen(request, timeout=30) as response:
        return response.read().decode()


def stable(version):
    return not re.search(r'[-+]|alpha|beta|rc|dev', version, re.IGNORECASE)


def numbers(version):
    """The version's numbers, padded so `0.14` and `0.14.0` compare equal."""
    parts = [int(part) for part in re.findall(r'\d+', version)]
    return tuple(parts + [0] * (4 - len(parts)))


def newest(versions):
    candidates = [version for version in versions if stable(version)]
    return max(candidates, key=numbers) if candidates else None


def crates_io(crate):
    return json.loads(fetch(f'https://crates.io/api/v1/crates/{crate}'))['crate']['max_stable_version']


def nuget(package):
    return newest(json.loads(fetch(f'https://api.nuget.org/v3-flatcontainer/{package.lower()}/index.json'))['versions'])


def github_head(repo):
    """The newest commit of `repo`'s default branch, for a framework that publishes no release."""
    return json.loads(fetch(f'https://api.github.com/repos/{repo}/commits/HEAD'))['sha']


def maven(base, group, artifact):
    metadata = fetch(f'{base}/{group.replace(".", "/")}/{artifact}/maven-metadata.xml')
    return newest(re.findall(r'<version>([^<]+)</version>', metadata))


def npm(package):
    return json.loads(fetch(f'https://registry.npmjs.org/{package}/latest'))['version']


GOOGLE = 'https://dl.google.com/android/maven2'
CENTRAL = 'https://repo1.maven.org/maven2'


class Pin:
    """A framework version the repository pins: where, what it reads now,
    what its registry offers, and how a newer one is put in."""

    def __init__(self, files, pattern, latest, refresh=None, git=False, browser=None):
        self.files = files
        # The file the browser build reads, one of `files`, where the browser
        # app pins the framework in a place of its own.
        self.browser = browser
        self.pattern = pattern
        self.latest = latest
        self.refresh = refresh
        # A commit of a repository that publishes no release moves most days:
        # it moves only when asked to, in the same pull request as the rest.
        self.git = git

    def current(self, platform=None):
        file = self.browser if platform == 'browser' and self.browser else self.files[0]
        return re.search(self.pattern, read(file)).group(1)

    def newer(self, latest, current):
        # A commit has no order: the newest one differs from the pinned one.
        return latest != current if self.git else numbers(latest) > numbers(current)

    def set(self, version):
        for file in self.files:
            path = HERE / file
            path.write_text(re.sub(self.pattern, lambda match: match.group(0).replace(match.group(1), version),
                                   path.read_text()))
        if self.refresh:
            self.refresh()


def cargo_update(app_dir):
    return lambda: run('cargo', 'update', cwd=HERE / app_dir)


def egui_update():
    """`cargo update`, then the AccessKit adapter and winit eframe's tree
    uses: a second copy beside ours would take the Android adapter's feature
    with it, and nothing would fail."""
    cargo_update('egui-app')()
    manifest = HERE / 'egui-app/Cargo.toml'
    for crate in ('accesskit_winit', 'winit'):
        lock = read('egui-app/Cargo.lock')
        versions = re.findall(rf'\[\[package\]\]\nname = "{crate}"\nversion = "([^"]+)"', lock)
        if len(versions) > 1:
            text = manifest.read_text()
            manifest.write_text(re.sub(rf'({crate} = \{{ version = ")[^"]+"', rf'\g<1>{max(versions, key=numbers)}"', text))
            cargo_update('egui-app')()


def go_module(module):
    """The latest release the Go module proxy knows of `module`."""
    return json.loads(fetch(f'https://proxy.golang.org/{module}/@latest'))['Version'].lstrip('v')


def go_tidy(app_dir):
    return lambda: run('go', 'mod', 'tidy', cwd=HERE / app_dir)


def npm_lock(app_dir):
    return lambda: run('npm', 'install', '--package-lock-only', '--no-audit', '--no-fund', cwd=HERE / app_dir)


def rn_update():
    """React at the newest release React Native's peer range takes, then the
    lock: React Native 0.88.0 takes React ^19.3.0, and the lock refused it
    beside React 19.2.3."""
    package = HERE / 'rn-app/package.json'
    text = package.read_text()
    version = re.search(r'"react-native": "([^"]+)"', text).group(1)
    peer = json.loads(fetch(f'https://registry.npmjs.org/react-native/{version}'))['peerDependencies']['react']
    floor = numbers(peer.lstrip('^'))
    react = newest([release for release in json.loads(fetch('https://registry.npmjs.org/react'))['versions']
                    if numbers(release)[0] == floor[0] and numbers(release) >= floor])
    if peer.startswith('^') and react:
        package.write_text(re.sub(r'"react": "[^"]+"', f'"react": "{react}"', text))
    npm_lock('rn-app')()


PINS = {
    'egui': Pin(['egui-app/Cargo.toml'], r'(?:eframe|egui_extras) = \{ version = "([^"]+)"',
                lambda: crates_io('eframe'), egui_update),
    'slint': Pin(['slint-app/Cargo.toml'], r'slint(?:-build)? = (?:\{ version = )?"([^"]+)"',
                 lambda: crates_io('slint'), cargo_update('slint-app')),
    'iced': Pin(['iced-app/Cargo.toml'], r'iced = \{ version = "([^"]+)"', lambda: crates_io('iced'),
                cargo_update('iced-app')),
    'gpui': Pin(['gpui-app/Cargo.toml'], r'package = "gpui-pre(?:-platform)?", version = "=([^"]+)"',
                lambda: crates_io('gpui-pre'), cargo_update('gpui-app')),
    'avalonia': Pin(['avalonia-app/PerfAvalonia.csproj', 'avalonia-app/Browser/PerfAvalonia.Browser.csproj'],
                    r'Include="Avalonia[.\w]*" Version="([^"]+)"', lambda: nuget('Avalonia'),
                    browser='avalonia-app/Browser/PerfAvalonia.Browser.csproj'),
    'compose': Pin(['compose-app/app/build.gradle.kts'], r'compose-bom:([\d.]+)',
                   lambda: maven(GOOGLE, 'androidx.compose', 'compose-bom')),
    'compose-desktop': Pin(['compose-desktop-app/settings.gradle.kts', 'compose-browser-app/settings.gradle.kts'],
                           r'id\("org.jetbrains.compose"\) version "([^"]+)"',
                           lambda: maven(CENTRAL, 'org.jetbrains.compose', 'org.jetbrains.compose.gradle.plugin'),
                           browser='compose-browser-app/settings.gradle.kts'),
    'views': Pin(['views-app/app/build.gradle.kts'], r'androidx.recyclerview:recyclerview:([\d.]+)',
                 lambda: maven(GOOGLE, 'androidx.recyclerview', 'recyclerview')),
    # React Native's own packages share its version: `@react-native/metro-config`
    # is a peer of it at that version.
    'rn': Pin(['rn-app/package.json'], r'"(?:react-native|@react-native/[a-z-]+)": "([^"]+)"',
              lambda: npm('react-native'), rn_update),
    'lynx': Pin(['lynx-app/app/build.gradle.kts'], r'val lynx = "([^"]+)"',
                lambda: maven(CENTRAL, 'org.lynxsdk.lynx', 'lynx')),
    'nativescript': Pin(['nativescript-app/package.json'], r'"@nativescript/core": "([^"]+)"',
                        lambda: npm('@nativescript/core'), npm_lock('nativescript-app')),
    'web': Pin(['web-app/package.json'], r'"@capacitor/(?:core|android|cli)": "([^"]+)"',
               lambda: npm('@capacitor/core'), npm_lock('web-app')),
    'tauri': Pin(['tauri-app/Cargo.toml'], r'tauri = \{ version = "([^"]+)"', lambda: crates_io('tauri'),
                 cargo_update('tauri-app')),
    'dioxus': Pin(['dioxus-app/Cargo.toml'], r'dioxus = \{ version = "([^"]+)"', lambda: crates_io('dioxus'),
                  cargo_update('dioxus-app')),
    # Masonry's winit crate is released with Xilem, at the same version.
    'xilem': Pin(['xilem-app/Cargo.toml'], r'(?:xilem|masonry_winit) = (?:\{ version = )?"([^"]+)"',
                 lambda: crates_io('xilem'), cargo_update('xilem-app')),
    'electron': Pin(['electron-app/package.json'], r'"electron": "([^"]+)"', lambda: npm('electron'),
                    npm_lock('electron-app')),
    'freya': Pin(['freya-app/Cargo.toml'], r'freya = \{ version = "([^"]+)"', lambda: crates_io('freya'),
                 cargo_update('freya-app')),
    'vizia': Pin(['vizia-app/Cargo.toml'], r'vizia = "([^"]+)"', lambda: crates_io('vizia'),
                 cargo_update('vizia-app')),
    'makepad': Pin(['makepad-app/Cargo.toml'], r'makepad-widgets = "([^"]+)"', lambda: crates_io('makepad-widgets'),
                 cargo_update('makepad-app')),
    'floem': Pin(['floem-app/Cargo.toml'], r'floem(?:_renderer)? = (?:\{ version = )?"([^"]+)"', lambda: crates_io('floem'),
                 cargo_update('floem-app')),
    'bui': Pin(['bui-app/Cargo.toml'], r'blenderui = "([^"]+)"', lambda: crates_io('blenderui'),
               cargo_update('bui-app')),
    # FerroUI's crates link one native library, so they move as one.
    'ferro': Pin(['ferro-app/Cargo.toml'],
                 r'ferroui-(?:view|base|controls|themes-simple) = (?:\{ version = )?"([^"]+)"',
                 lambda: crates_io('ferroui-view'), cargo_update('ferro-app')),
    'rune': Pin(['rune-app/Cargo.toml'], r'github\.com/anomalyco/rune", rev = "([0-9a-f]+)"',
                lambda: github_head('anomalyco/rune'), cargo_update('rune-app'), git=True),
    'zgui': Pin(['zgui-app/Cargo.toml'], r'github\.com/zortax/zgui", rev = "([0-9a-f]+)"',
                lambda: github_head('zortax/zgui'), cargo_update('zgui-app'), git=True),
    'fyne': Pin(['fyne-app/go.mod'], r'fyne\.io/fyne/v2 v([\d.]+)', lambda: go_module('fyne.io/fyne/v2'),
                go_tidy('fyne-app')),
    'skjar': Pin(['skjar-app/build.sh'], r'skjar_rev=([0-9a-f]+)', lambda: github_head('overyonder/skjar'), git=True),
}

# Each Rust app's folder and the crate whose locked version names its
# framework.
RUST_CRATES = {
    'egui': ('egui-app', 'eframe'), 'slint': ('slint-app', 'slint'), 'iced': ('iced-app', 'iced'),
    'gpui': ('gpui-app', 'gpui-pre'), 'tauri': ('tauri-app', 'tauri'), 'dioxus': ('dioxus-app', 'dioxus'),
    'xilem': ('xilem-app', 'xilem'), 'bui': ('bui-app', 'blenderui'), 'ferro': ('ferro-app', 'ferroui-view'),
    'freya': ('freya-app', 'freya'),
    'vizia': ('vizia-app', 'vizia'),
    'makepad': ('makepad-app', 'makepad-widgets'),
    'floem': ('floem-app', 'floem'),
}
# Apps that draw in the system's WKWebView on the desktop.
WEBKIT = {'tauri', 'dioxus'}

def chrome_version():
    if sys.platform != 'darwin':
        return run('google-chrome-stable', '--version').split()[-1]
    plist = Path('/Applications/Google Chrome.app/Contents/Info.plist')
    return run('defaults', 'read', str(plist.with_suffix('')), 'CFBundleShortVersionString')


def webkitgtk_version():
    """The WebKitGTK Tauri and Dioxus draw in on Linux."""
    return run('pkg-config', '--modversion', 'webkit2gtk-4.1')


def safari_version():
    """The WebKit of the system: Safari's version."""
    return run('defaults', 'read', '/Applications/Safari.app/Contents/Info', 'CFBundleShortVersionString')


def flutter_version():
    return json.loads(run('flutter', '--version', '--machine'))['frameworkVersion']


def maui_version():
    """The MAUI the installed workload builds the app with: the project's
    `MauiVersion`, which MSBuild reads without restoring, so a build the cache
    kept names it too."""
    return run('dotnet', 'msbuild', '-getProperty:MauiVersion', cwd=HERE / 'maui-app')


def cranpose_version(platform, release=None):
    if release:
        return release
    crate = re.search(r'\[workspace\.package\]\nversion = "([^"]+)"', (REPO / 'Cargo.toml').read_text()).group(1)
    return f'{crate} main {run("git", "rev-parse", "--short=9", "HEAD")}'


def version(app, platform, release=None):
    """The version of `app`'s framework this checkout builds, on `platform`."""
    if app == 'cranpose':
        return cranpose_version(platform)
    if app == 'cranpose-release':
        return cranpose_version(platform, release)
    if app == 'compose':
        return (f'BOM {PINS["compose"].current()}' if platform == 'android'
                else f'Multiplatform {PINS["compose-desktop"].current(platform)}')
    if app in RUST_CRATES:
        found = locked(*RUST_CRATES[app])
        if app in WEBKIT and platform == 'linux':
            return f'{found}, WebKitGTK {webkitgtk_version()}'
        return f'{found}, WKWebView {safari_version()}' if app in WEBKIT and platform == 'desktop' else found
    if app in PINS and PINS[app].git:
        return PINS[app].current()[:9]
    if app == 'flutter':
        return flutter_version()
    if app == 'maui':
        return maui_version()
    if app in ('swiftui', 'appkit'):
        return f'macOS {run("sw_vers", "-productVersion")}'
    if app == 'web':
        capacitor = PINS['web'].current()
        return f'Chrome {chrome_version()}' if platform in ('desktop', 'browser', 'linux') else f'Capacitor {capacitor}'
    return PINS[app].current(platform)


def subject(app, platform, versions=None, release=None):
    """A run's subject: the app, its framework and version, and its source.
    A version no file or tool on this machine names reads as unknown, so a
    night's measurements are kept."""
    found = (versions or {}).get(app)
    if not found:
        try:
            found = version(app, platform, release)
        except (OSError, subprocess.CalledProcessError) as error:
            print(f'{app}: no version: {error}', flush=True)
            found = 'unknown'
    return {'name': app, 'label': f'{NAMES[app]} {found}', 'version': found, 'source': SOURCES[app]}


def put_back(name, record_path):
    """Puts pin `name` back where it was when `bump`'s record says it moved
    and nothing put it back since. build_apps.sh builds apps side by side,
    and two of them can fail at once: the check and the change both hold the
    record's lock, so each reads a whole record and keeps the other's change.
    Returns whether it put the pin back."""
    try:
        handle = open(record_path, 'r+')
    except FileNotFoundError:
        print(f'{name}: no record at {record_path}, so nothing to put back')
        return False
    with handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        record = json.load(handle)
        moved = record.get(name)
        if not moved or moved['reverted']:
            print(f'{name}: nothing to put back')
            return False
        PINS[name].set(moved['from'])
        moved['reverted'] = True
        handle.seek(0)
        handle.truncate()
        json.dump(record, handle, indent=1)
    print(f'{name}: back to {moved["from"]}, as {moved["to"]} did not build')
    return True


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('command', choices=['check', 'bump', 'revert', 'write'])
    parser.add_argument('target', nargs='?', help='the pin to revert, or the file to write')
    parser.add_argument('--record', type=Path)
    parser.add_argument('--git-pins', action='store_true',
                        help='bump also the pins that name a commit of a repository')
    parser.add_argument('--platform', choices=['android', 'desktop', 'browser', 'linux'])
    args = parser.parse_args()

    if args.command == 'write':
        apps = PLATFORM_APPS[args.platform]
        Path(args.target).write_text(json.dumps({app: subject(app, args.platform)['version'] for app in apps},
                                                indent=1))
        return

    if args.command == 'revert':
        sys.exit(0 if put_back(args.target, args.record) else 1)

    record = json.loads(args.record.read_text()) if args.record and args.record.exists() else {}

    for name, pin in PINS.items():
        current = pin.current()
        try:
            latest = pin.latest()
        except Exception as error:  # a registry that does not answer leaves the pin alone
            print(f'{name:16} {current:>12}  latest unknown: {error}')
            continue
        behind = latest and pin.newer(latest, current)
        held = behind and pin.git and not args.git_pins
        print(f'{name:16} {current:>12}  latest {latest}{"  <- behind" if behind else ""}'
              f'{", moves with --git-pins" if held else ""}')
        if args.command == 'bump' and behind and not held:
            texts = {file: read(file) for file in pin.files}
            try:
                pin.set(latest)
            except subprocess.CalledProcessError as error:
                # A release that does not resolve keeps its pin where it was,
                # so the rest of the night still runs.
                for file, text in texts.items():
                    (HERE / file).write_text(text)
                why = ' '.join((error.stderr or '').strip().splitlines()[-3:])
                print(f'{name}: stays at {current}, as {latest} did not resolve: {why}')
                record[name] = {'from': current, 'to': latest, 'files': pin.files, 'reverted': True}
                continue
            record[name] = {'from': current, 'to': latest, 'files': pin.files, 'reverted': False}
    if args.record:
        args.record.write_text(json.dumps(record, indent=1))


if __name__ == '__main__':
    main()
