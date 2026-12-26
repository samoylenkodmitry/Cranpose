#!/usr/bin/env python3
"""Measures every framework's app on one scenario, for the dashboard's
framework comparison.

Every app is measured in rounds, one by default, every app once a round, the
order reversed each round so heat and time fall on all alike. Main and the
release follow one another and change places every day (`in_turn`). In a round an
app starts twice: first with its data cleared, as its install leaves it (in
the browser, Chrome's data, its compiled GPU programs among them), then a
second time. Legs are `ab.py`'s: one launch measured from its start command
for `--run` seconds, the same span for every app, slow or not, with nothing
left out. Writes
`frameworks.json` in the dashboard's run format, kind `frameworks`: device,
subjects, every leg with the time of each of its frames since the launch, and
per start the per-app medians.
`--install DIR` first installs each app's `APP.apk` from DIR, as the
nightly hands over the builds macm3 made. `--browser DIR` measures the pages
`build_apps.sh browser DIR` built instead, each open in Chrome on the phone at
each of `--tiers`, one scenario a tier, and writes a run of kind `browser`.
Each of its legs keeps what the page said of itself (`BrowserServer.page_record`);
a leg whose page was hidden, or whose browser stopped its frames for good, is
measured once more and stays in the run, marked `disturbed`, out of the
medians.
Usage: frameworks.py --serial SERIAL --output DIR [--apps compose,cranpose,...]
                     [--install DIR | --browser DIR --tiers N,N] [--main COMMIT]
"""

import argparse
import contextlib
import json
import re
import time
from datetime import datetime, timezone
from pathlib import Path

from ab import DECIDING, REPORTED, leg_record, summarize
from android_benchmark_support import digest
from app_size import artifact_bytes
from browser import FIRST_FRAME_READER_VERSION, PAGE_FILES, BrowserServer
from first_content import date_first_frames, stage_watch
from measure import (APPS, CHROME, load_extras, PRESENT_CLOCK_VERSION, STARTS, AppTarget, Device, PageTarget, RunFailure,
                     device_lock, figure, measure_run, stage_sampler)
import versions

DEFAULT_APPS = 'compose,cranpose,views,flutter,rn,nativescript,lynx,maui,avalonia,egui,slint,web'


def page_note(leg):
    """What the log says of the page of `leg` besides its figures."""
    page = leg.get('page') or {}
    state = next((state for state in ('hidden', 'stalled') if page.get(state)), None)
    if state is None:
        return ''
    return f' the page was {state}, attempt {leg["attempt"]}{", disturbed" if leg["disturbed"] else ""}'


def in_turn(apps, day):
    """`apps` by name, main and the release one after the other on the same
    warm device, the release first on every other `day`: a place in the run
    favors neither."""
    return sorted(apps, key=lambda app: (app.removesuffix('-release'), app.endswith('-release') != bool(day % 2)))


def measure_scenario(device, name, extras, targets, args, install_errors, watched):
    """Measures every app of `targets` (app to target) on one scenario: its
    record in the run. With `watched`, the first frames of installed apps count
    from their content."""
    # An app whose first launch fails leaves its legs out and the run goes
    # on: a page can fail where the browser lacks what its framework needs.
    legs = []
    failures = [{'subject': app, 'round': 0, 'start': start, 'error': error}
                for app, error in install_errors.items() for start in STARTS]
    running = [app for app in targets if app not in install_errors]
    for round_index in range(args.rounds):
        for app in running if round_index % 2 == 0 else running[::-1]:
            target = targets[app]
            try:
                target.reset(device)
            except RuntimeError as failure:
                print(f'{app:10} clear failed: {failure}', flush=True)
                failures.extend({'subject': app, 'round': round_index, 'start': start, 'error': str(failure)[:300]}
                                for start in STARTS)
                continue
            for start in STARTS:
                # A second attempt only after a disturbed first one.
                for attempt in (1, 2):
                    try:
                        if attempt == 2 and start == STARTS[0]:
                            target.reset(device)
                        run = measure_run(device, target, name, args, args.output)
                    except (RuntimeError, ValueError) as failure:
                        print(f'{app:10} {start:6} failed: {failure}', flush=True)
                        # Kept, so the dashboard shows why the app has no frames.
                        failures.append({'subject': app, 'round': round_index, 'start': start, 'attempt': attempt,
                                         'error': str(failure)[:300],
                                         **({'page': failure.page} if isinstance(failure, RunFailure) and failure.page
                                            else {})})
                        break
                    leg = leg_record(run, app, len(legs), start, attempt)
                    legs.append(leg)
                    print(f'{app:10} {start:6} fps {run["fps"]:5.1f} cpu/f {figure(run["cpu_ms_per_frame"], "6.1f")} '
                          f'frames {run["frames"]:4d} first frame {figure(run["first_frame_s"], "4.1f")} s '
                          f'run {run["run_s"]:4.1f} s{page_note(leg)}', flush=True)
                    if not leg.get('disturbed'):
                        break
    contents = {app: date_first_frames(device, targets[app], name, args, [leg for leg in legs if leg['subject'] == app])
                for app in running} if watched else {}
    return {
        'scenario': name,
        'extras': extras,
        'legs': legs,
        'first_content': contents,
        'failures': failures,
        'starts': {start: {'summary': summarize(legs, list(targets), [*DECIDING, *REPORTED], start), 'verdicts': {}}
                   for start in STARTS},
    }


def measure_frameworks(args):
    """Runs the whole comparison: the caller holds the device lock."""
    device = Device(args.serial)
    if not args.browser:
        return compare(args, device, None)
    with contextlib.closing(BrowserServer(args.browser)) as server, device.reverse(server.port):
        return compare(args, device, server)


def compare(args, device, server):
    """The comparison on `device`, of the pages of `server` or, without one,
    of the installed apps."""
    args.load, args.screenshots = 'heavy', False
    if args.tier is not None:
        args.load = 'default'
        args.extra = f'--ei tier {args.tier} {args.extra}'.strip()
    args.started = time.monotonic()
    args.output.mkdir(parents=True, exist_ok=True)
    apps = args.apps.split(',')
    install_errors = {}
    apks = {app: args.install / f'{app}.apk' for app in apps} if args.install else {}
    if server:
        # The first tier keeps the scenario's name, so its series goes on;
        # each heavier tier is a scenario of its own.
        loads = [(args.scenario if index == 0 else f'{args.scenario}-tier-{tier}', f'tier {tier}, in Chrome',
                  {app: PageTarget(server, app, tier) for app in apps}) for index, tier in enumerate(args.tiers)]
    else:
        loads = [(args.scenario, load_extras(args.scenario, args),
                  {app: AppTarget(app) for app in apps})]
        for app, apk in apks.items():
            try:
                device.install(app, apk)
            except RuntimeError as error:
                install_errors[app] = str(error)[:300]
                print(f'{app}: {error}', flush=True)
    stage_sampler(device)
    # A page tells its first picture itself.
    watched = server is None and stage_watch(device)
    # The versions macm3 built with, and the browser or WebView the web page
    # runs in.
    folder = args.browser or args.install
    built = json.loads((folder / 'versions.json').read_text()) if folder and (
        folder / 'versions.json').exists() else {}
    chrome = re.search(r'versionName=(\S+)', device.shell('dumpsys', 'package', CHROME))
    if args.browser:
        built['web'] = f'Chrome {chrome.group(1)}' if chrome else 'Chrome'
    else:
        webview = device.shell('dumpsys', 'package', 'com.google.android.webview')
        if match := re.search(r'versionName=(\S+)', webview):
            built['web'] = f'WebView {match.group(1)}, {built.get("web") or versions.version("web", "android")}'
    scenarios = [measure_scenario(device, name, extras, targets, args, install_errors, watched)
                 for name, extras, targets in loads]
    if args.browser:
        sizes = {app: artifact_bytes(args.browser / app) for app in apps}
    elif apks:
        sizes = {app: apk.stat().st_size for app, apk in apks.items() if apk.is_file()}
    else:
        sizes = {app: size for app in apps if (size := device.apk_bytes(app)) is not None}
    for scenario in scenarios:
        scenario['app_bytes'] = sizes
    identity = {key: device.shell('getprop', key).strip() for key in
                ['ro.product.model', 'ro.build.version.release', 'ro.hardware']}
    if args.browser:
        # The dashboard lists a device's latest comparison: the browser's has
        # a card of its own.
        identity['ro.product.model'] += f' · Chrome {chrome.group(1).split(".")[0]}' if chrome else ' · Chrome'
        subjects = [versions.subject(app, 'browser', built, args.release) for app in apps]
    else:
        subjects = [{**versions.subject(app, 'android', built, args.release), 'package': APPS[app]['package']}
                    for app in apps]
        for subject in subjects:
            apk = apks.get(subject['name'])
            if apk and apk.is_file():
                subject['apk_sha256'] = digest(apk)
    return {
        'kind': 'browser' if args.browser else 'frameworks',
        'started_at': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'main': args.main,
        'release': args.release,
        'device': identity,
        'subjects': subjects,
        'protocol': {'run_s': args.run, 'starts': list(STARTS), 'rounds': args.rounds,
                     'present_clock': PRESENT_CLOCK_VERSION, 'written_back': True,
                     **({'first_frame_reader': FIRST_FRAME_READER_VERSION} if server or watched else {}),
                     **({'page_files': PAGE_FILES} if server else {})},
        'scenarios': scenarios,
        'duration_s': round(time.monotonic() - args.started),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--apps', help='by default every app built, or every page in `--browser`')
    parser.add_argument('--scenario', default='gauntlet')
    parser.add_argument('--rounds', type=int, default=1,
                        help="rounds, in each of which every app starts with its data cleared, then once more")
    parser.add_argument('--run', type=float, default=10.0,
                        help='seconds each launch is measured for, from its start command')
    parser.add_argument('--interval', type=float, default=0.5)
    parser.add_argument('--clock-ticks', type=int, default=100)
    parser.add_argument('--extra', default='', help='more `am start` extras')
    parser.add_argument('--install', type=Path, help='folder of APP.apk builds to install first')
    parser.add_argument('--browser', type=Path, metavar='DIR',
                        help='folder of pages `build_apps.sh browser` built, to open in Chrome')
    parser.add_argument('--tiers', type=lambda tiers: [int(tier) for tier in tiers.split(',')], default='8,10',
                        help="the gauntlet's tiers in Chrome on the phone, one scenario each: first the lightest at "
                             "which no app reaches 60 fps and the heaviest still draw 5, then heavier ones that "
                             "make Cranpose's losses large (README)")
    parser.add_argument('--main', help="the commit the Cranpose app was built at, recorded with the run")
    parser.add_argument('--release', help='the release tag `cranpose-release` was built at')
    parser.add_argument('--tier', type=int, choices=range(1, 17), help='native Gauntlet tier')
    args = parser.parse_args()
    args.release = args.release or None
    if args.tier is not None and (args.browser or args.scenario != 'gauntlet'):
        parser.error('--tier selects the native Gauntlet workload')
    if not args.apps:
        if args.browser:
            args.apps = ','.join(name for name in versions.BROWSER_APPS if (args.browser / name / 'index.html').exists())
        elif args.install:
            apps = in_turn((apk.stem for apk in args.install.glob('*.apk')
                            if apk.stem != 'cranpose-release' or args.release),
                           datetime.now(timezone.utc).toordinal())
            if not apps:
                parser.error(f'no benchmark APKs in {args.install}')
            args.apps = ','.join(apps)
        else:
            args.apps = DEFAULT_APPS
    with device_lock(args.serial):
        run = measure_frameworks(args)
    (args.output / 'frameworks.json').write_text(json.dumps(run, indent=1))
    for scenario in run['scenarios']:
        for start, judged in scenario['starts'].items():
            for app, values in judged['summary'].items():
                print(f'{scenario["scenario"]} {app:10} {start:6} ' + (
                    f'fps {values["fps"]:5.1f} cpu/f {figure(values.get("cpu_ms_per_frame"), "6.1f")}'
                    if values else 'no legs'))
    print('DURATION', run['duration_s'], 's')


if __name__ == '__main__':
    main()
