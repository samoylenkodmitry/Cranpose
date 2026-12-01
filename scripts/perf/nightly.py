#!/usr/bin/env python3
"""Nightly comparison of the latest release against main on an attached
Android device.

1. Resolves main's commit and the newest release tag it contains.
2. Stops when the perf-data branch already holds that pair.
3. Builds the Cranpose benchmark app at the tag, installed as
   `dev.perfcompare.cranpose.release`, and at main. The tag builds in a
   worktree kept across nights, so its build caches stay warm.
4. Installs both under the device lock and runs `ab.py` over the gauntlet.
5. Runs the gauntlet once more when it was judged worse. A metric judged
   worse both times is a confirmed regression.

Writes `run.json`: ab.py's report with both commits and the confirmed
regressions, or the reason the night was skipped.
Usage: nightly.py --serial SERIAL --output DIR [--release-tree DIR]
"""

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
BENCH = Path('benchmarks/compose-vs-cranpose')
ANDROID = BENCH / 'cranpose-app/android'
# The gauntlet alone, which runs at once every stage the other scenarios
# test: the ten scenarios held the device for 33 minutes on 2026-10-11.
SCENARIO = 'gauntlet'

sys.path.insert(0, str(REPO / 'scripts'))
sys.path.insert(0, str(REPO / BENCH))
from android_robot_device import device_lock  # noqa: E402
from measure import Device  # noqa: E402
import publish  # noqa: E402
from publish import published_runs, worktree  # noqa: E402
from release_tag import latest_release, same_as_release  # noqa: E402


def git(*args, cwd=None):
    return subprocess.run(['git', *args], cwd=REPO if cwd is None else cwd, check=True, capture_output=True,
                          text=True).stdout.strip()


def measured_pairs():
    """The (main, release) pairs the data branch already holds."""
    return {(run['main'], run['release']) for run in published_runs() if run['kind'] == 'nightly'}


def release_has(tag, path, needle):
    return needle in git('show', f'{tag}:{path}')


def release_tree_at(tree, tag):
    worktree(tree, tag)
    # The worktree may belong to another checkout or hold an older tag ref that
    # `release_sync.sh` force-moved; sync the tag from this checkout first.
    git('fetch', '-q', str(publish.REPO), f'+refs/tags/{tag}:refs/tags/{tag}', cwd=tree)
    # Forced: the last night's build rewrote files of the tree, and a new
    # release that differs in one of them would refuse the checkout.
    git('checkout', '-q', '-f', '--detach', tag, cwd=tree)
    return tree


# Attempts at a build, and the seconds before the next: on 2026-10-08 a build
# timed out waiting for the Gradle cache lock that a build of another job on
# the machine held.
BUILD_ATTEMPTS = 2
BUILD_RETRY_DELAY_S = 60


def build(tree, suffix=None):
    command = ['./gradlew', '--no-daemon', '-q', '--init-script', str(Path(__file__).with_name('benchmark_abis.gradle')),
               ':app:assembleRelease']
    if suffix:
        command.append('-PperfCompareSuffix=' + suffix)
    # Each tree builds into its own target: one target shared by two trees
    # can hand one tree the other's library.
    environment = dict(os.environ, CARGO_TARGET_DIR=str(tree / BENCH / 'cranpose-app/target'))
    for attempt in range(1, BUILD_ATTEMPTS + 1):
        try:
            subprocess.run(command, cwd=tree / ANDROID, check=True, env=environment)
            break
        except subprocess.CalledProcessError:
            if attempt == BUILD_ATTEMPTS:
                raise
            print(f'the build failed; trying again in {BUILD_RETRY_DELAY_S} s', flush=True)
            time.sleep(BUILD_RETRY_DELAY_S)
    return tree / ANDROID / 'app/build/outputs/apk/release/app-release.apk'


def compare(args, scenarios, output, labels):
    subprocess.run([sys.executable, str(REPO / BENCH / 'ab.py'), '--serial', args.serial,
                    '--a', 'cranpose-release', '--b', 'cranpose', '--label-a', labels[0],
                    '--label-b', labels[1], '--scenarios', ','.join(scenarios),
                    '--output', str(output)], check=True)
    return json.loads((output / 'ab.json').read_text())


def worse(scenario):
    """Per start, the metrics a scenario judged worse."""
    return {start: sorted(metric for metric, verdict in judged['verdicts'].items() if verdict == 'worse')
            for start, judged in scenario['starts'].items()}


def confirmed(first, second):
    """Per scenario and start, the metrics both runs judged worse."""
    earlier = {scenario['scenario']: worse(scenario) for scenario in first['scenarios']}
    found = {}
    for scenario in second['scenarios']:
        again = {start: metrics for start, found_worse in worse(scenario).items()
                 if (metrics := [metric for metric in found_worse
                                 if metric in earlier[scenario['scenario']].get(start, [])])}
        if again:
            found[scenario['scenario']] = again
    return found


def nightly(args):
    main = git('rev-parse', 'HEAD')
    release = latest_release(main, cwd=REPO)
    if release is None:
        return {'skipped': f'main {main[:9]} has no reachable release tag'}
    if same_as_release(main, release, cwd=REPO):
        return {'skipped': f'main {main[:9]} matches {release}'}
    if (main, release) in measured_pairs():
        return {'skipped': f'main {main[:9]} was already measured against {release}'}
    if not release_has(release, ANDROID / 'app/build.gradle.kts', 'perfCompareSuffix'):
        return {'skipped': f'{release} predates installing a second benchmark build'}
    # A scenario the release's app does not know falls back to the feed.
    if not release_has(release, BENCH / 'measure.py', f"'{SCENARIO}': '"):
        return {'skipped': f'{release} draws no {SCENARIO}'}
    if args.apks is None:
        release_apk = build(release_tree_at(args.release_tree, release), '.release')
        main_apk = build(REPO)
    else:
        release_apk = args.apks / 'cranpose-release.apk'
        main_apk = args.apks / 'cranpose.apk'
    with device_lock(args.serial):
        device = Device(args.serial)
        device.install('cranpose-release', release_apk)
        device.install('cranpose', main_apk)
    labels = (release, main[:9])
    report = compare(args, [SCENARIO], args.output / 'ab', labels)
    rechecked = [scenario['scenario'] for scenario in report['scenarios'] if any(worse(scenario).values())]
    regressions = (confirmed(report, compare(args, rechecked, args.output / 'recheck', labels))
                   if rechecked else {})
    return {**report, 'kind': 'nightly', 'main': main, 'release': release,
            'release_commit': git('rev-list', '-n', '1', release), 'confirmed_regressions': regressions}


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--apks', type=Path, help='use the APK pair prepared by framework_apks.py for this checkout')
    parser.add_argument('--release-tree', type=Path, default=Path.home() / 'perf-nightly' / 'release-tree',
                        help='worktree the release builds in, kept across nights')
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    args.release_tree.parent.mkdir(parents=True, exist_ok=True)
    run = nightly(args)
    (args.output / 'run.json').write_text(json.dumps(run, indent=1))
    print(run.get('skipped') or f"compared {run['release']} against main {run['main'][:9]}: "
          f"{len(run['scenarios'])} scenarios, regressions {run['confirmed_regressions'] or 'none'}")


if __name__ == '__main__':
    main()
