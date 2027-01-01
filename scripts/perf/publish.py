#!/usr/bin/env python3
"""Adds a comparison run to the perf-data branch the dashboard reads.

The run goes under `runs/`. `index.json` gains one entry per run, holding
each scenario's medians and verdicts for each start (an app's first start
after its install, and its second), so the dashboard draws its trends from
the index and opens a run's file only for its legs. A run that was skipped
publishes nothing; a run that measured no launch publishes nothing and fails.
A browser run's device names its browser's version. The latest browser run
the dashboard can show (both starts kept, a launch measured) names the
current version of its browser on its machine. Each publish drops the earlier
runs of any other version, so a browser update leaves no older results
behind, and publishes no such run that comes late.
Usage: publish.py --run RUN_JSON [--tree DIR] [--no-push]
       publish.py --prune [--tree DIR] [--no-push]  drops those browser runs
                                                  without adding a run
       publish.py --published KIND DEVICE COMMIT   exits 0 when such a run is in
                                                  the index, 1 when not
"""

import argparse
import fcntl
import json
import os
import re
import shutil
import subprocess
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
DATA_BRANCH = 'perf-data'
SUMMARY_METRICS = ['fps', 'shown_fps', 'frame_period_ms', 'mangohud_fps', 'presents_exceed_updates_legs',
                   'updates_exceed_presents_legs',
                   'first_frame_s', 'blank_s', 'cpu_ms_per_frame', 'cpu_mcycles_per_frame',
                   'cpu_minstructions_per_frame', 'gpu_ms_per_frame', 'cpu_cores',
                   'desired_to_present_p50_ms', 'janky_pct', 'ram_mb', 'gpu_ram_mb', 'cpu_mhz', 'gpu_mhz']


# A browser run's device: the machine, the browser and its major version, as
# `Apple M3 Pro · Chrome 158` names them.
BROWSER_DEVICE = re.compile(r'(?P<machine>.+) · (?P<browser>\S+) (?P<version>\d+)')

# The starts a run must keep for the dashboard to show it (`STARTS` of its
# runs.rs).
SHOWN_STARTS = ('first', 'second')


# Attempts at a push GitHub refuses, and the seconds between them, times the
# attempt: on 2026-10-07 a push failed on an Internal Server Error.
PUSH_ATTEMPTS = 3
PUSH_DELAY_S = 2


# The server the data branch lives on.
GITHUB = 'https://github.com'
# Answers git's request for credentials with the job's token.
TOKEN_HELPER = '!f() { test "$1" = get && echo username=x-access-token && echo "password=$GH_TOKEN"; }; f'


def credentials():
    """The environment git runs in. A job that holds a token (`GH_TOKEN`) gives
    it to git when the server asks for credentials, in place of the
    machine's keychain helper: a Mac's login keychain is locked while nobody
    is at the machine, and the helper then fails the push with "failed to get:
    -25308" (the nightly of 2026-10-08). A header would reach the server even
    when `actions/checkout`'s own reaches it, which GitHub refuses as a
    duplicate. The headers the tree inherits are emptied first: a job that
    `actions/checkout` could not clean up leaves its expired token as one in
    the checkout the data tree belongs to, and GitHub refuses it before
    asking for credentials (macm3, 2026-10-10 and 11)."""
    if not os.environ.get('GH_TOKEN'):
        return None
    # These replace the job's own GIT_CONFIG_* settings, so the workflows'
    # core.fsmonitor=false is kept here too.
    settings = [('http.extraheader', ''), (f'http.{GITHUB}/.extraheader', ''),
                ('credential.helper', ''), ('credential.helper', TOKEN_HELPER),
                ('core.fsmonitor', 'false')]
    return {**os.environ, 'GIT_CONFIG_COUNT': str(len(settings)),
            **{f'GIT_CONFIG_KEY_{index}': key for index, (key, _) in enumerate(settings)},
            **{f'GIT_CONFIG_VALUE_{index}': value for index, (_, value) in enumerate(settings)}}


def git(*args, cwd):
    result = subprocess.run(['git', *args], cwd=cwd, capture_output=True, text=True, env=credentials())
    if result.returncode != 0:
        raise RuntimeError(f'git {" ".join(args)} failed: {result.stderr.strip()}')
    return result.stdout.strip()


def disturbed_subjects(scenario, start):
    """Subjects whose legs for `start` all stayed disturbed."""
    legs = [leg for leg in scenario.get('legs', []) if leg.get('start') == start and 'subject' in leg]
    disturbed = sorted({leg['subject'] for leg in legs if leg.get('disturbed')})
    undisturbed = {leg['subject'] for leg in legs if not leg.get('disturbed')}
    return [name for name in disturbed if name not in undisturbed]


def accessibility_differences(scenario, start):
    """Per subject, whether its undisturbed legs of `start` ran with an
    accessibility service `bound`, `unbound` or `both`. Empty where all legs
    had one state, and for a run that did not read it."""
    seen = {}
    for leg in scenario.get('legs', []):
        if leg.get('start') == start and not leg.get('disturbed'):
            states = {leg.get('accessibility_before'), leg.get('accessibility_after')} - {None}
            seen.setdefault(leg['subject'], set()).update(states)
    if len(set().union(*seen.values())) < 2:
        return {}
    return {name: 'both' if len(states) == 2 else 'bound' if True in states else 'unbound'
            for name, states in sorted(seen.items()) if states}


def retried_attempts(scenario, start, judged):
    """Per subject with an undisturbed leg of `start`, the highest recorded
    launch attempt number needed in any round."""
    if 'attempts' in judged:
        return judged['attempts']
    legs_by_subject = {}
    for leg in scenario.get('legs', []):
        if leg.get('start') == start and 'subject' in leg:
            legs_by_subject.setdefault(leg['subject'], []).append(leg)
    failures_by_subject = {}
    for failure in scenario.get('failures', []):
        if failure.get('start') == start and 'subject' in failure:
            failures_by_subject.setdefault(failure['subject'], []).append(failure)
    out = {}
    for name, legs in sorted(legs_by_subject.items()):
        if not any(not leg.get('disturbed') for leg in legs):
            continue
        needed = max(
            (entry['attempt'] for entry in (*legs, *failures_by_subject.get(name, ())) if 'attempt' in entry),
            default=0,
        )
        if needed > 1:
            out[name] = needed
    return out


def start_disturbers(scenario, start, judged, limit=3):
    """Per subject whose legs of `start` all stayed disturbed, the top busy
    processes recorded across those legs."""
    if judged.get('disturbers'):
        return {name: procs[:limit] for name, procs in judged['disturbers'].items() if procs}
    grouped = {}
    for leg in scenario.get('legs', []):
        if leg.get('start') == start and 'subject' in leg:
            grouped.setdefault(leg['subject'], []).append(leg)
    out = {}
    for name, legs in sorted(grouped.items()):
        if not all(leg.get('disturbed') for leg in legs):
            continue
        peaks = {}
        for leg in legs:
            for proc in leg.get('disturbers') or []:
                key = (proc['command'], proc['user'])
                peaks[key] = max(peaks.get(key, 0.0), float(proc['cores']))
        if peaks:
            out[name] = sorted(
                ({'command': c, 'user': u, 'cores': round(v, 2)} for (c, u), v in peaks.items()),
                key=lambda row: (-row['cores'], row['command'], row['user']),
            )[:limit]
    return out


def first_frame_spreads(scenario, start):
    """How many milliseconds apart the watched starts of a subject put its
    first content, for each subject where they do not agree on its place."""
    told = {name: starts.get(start) or {} for name, starts in scenario.get('first_content', {}).items()}
    return {name: content['spread_ms'] for name, content in told.items() if content.get('spread_ms')}


def index_entry(run, file):
    """What the dashboard needs of a run without opening it."""
    names = [subject['name'] for subject in run['subjects']]
    return {
        'file': file,
        'kind': run['kind'],
        'started_at': run['started_at'],
        'device': run['device']['ro.product.model'],
        'main': run.get('main'),
        'release': run.get('release'),
        'subjects': [{key: subject[key] for key in ('name', 'label', 'source') if key in subject}
                     for subject in run['subjects']],
        'duration_s': run.get('duration_s'),
        # How long each launch was measured, and the starts each round took.
        'protocol': run['protocol'],
        'scenarios': {
            scenario['scenario']: {
                'legs': len(scenario['legs']),
                'app_bytes': scenario.get('app_bytes', {}),
                'unimplemented': scenario.get('unimplemented', []),
                # How far each subject's picture of the screen is from the reference's.
                **({'pictures': scenario['pictures']} if scenario.get('pictures') else {}),
                'starts': {
                    start: {
                        'summary': {name: {metric: judged['summary'][name][metric]
                                           for metric in SUMMARY_METRICS if metric in judged['summary'][name]}
                                    # A subject that does not draw the screen has no
                                    # medians there.
                                    for name in names if name in judged['summary']},
                        'verdicts': judged['verdicts'],
                        # Why a subject has no legs of the start: its first
                        # failure there.
                        'failures': {failure['subject']: failure['error']
                                     for failure in reversed(scenario.get('failures', []))
                                     if failure['start'] == start},
                        # Subjects whose legs of the start all stayed disturbed.
                        'disturbed': disturbed_subjects(scenario, start),
                        # An app builds its accessibility tree for a bound service, so subjects
                        # that ran in different states do not compare in memory and CPU.
                        **({'accessibility': states}
                           if (states := accessibility_differences(scenario, start)) else {}),
                        # Subjects whose first content the watched starts put at
                        # different places.
                        **({'first_frame_spread_ms': spreads}
                           if (spreads := first_frame_spreads(scenario, start)) else {}),
                        # Attempt counts for subjects that succeeded after a disturbed retry,
                        # and top busy processes for subjects that stayed disturbed.
                        **({'attempts': attempts} if (attempts := retried_attempts(scenario, start, judged)) else {}),
                        **({'disturbers': disturbers}
                           if (disturbers := start_disturbers(scenario, start, judged)) else {}),
                        # The metrics a second run judged worse again.
                        'confirmed': run.get('confirmed_regressions', {}).get(scenario['scenario'], {}).get(start, []),
                        # Subjects MangoHud logged no present of, with what it did,
                        # subjects that drew on the CPU, and each subject's present mode.
                        **{key: judged[key] for key in ('no_presents', 'cpu_drawn', 'present_mode') if judged.get(key)},
                    }
                    for start, judged in scenario['starts'].items()
                },
            }
            for scenario in run['scenarios']
        },
    }


def fetch_data_branch(cwd):
    return subprocess.run(['git', 'fetch', '-q', 'origin', DATA_BRANCH], cwd=cwd, env=credentials(),
                          capture_output=True, text=True)


def published_runs():
    """The runs the data branch's index lists, or none before its first run."""
    if fetch_data_branch(REPO).returncode != 0:
        return []
    return json.loads(git('show', f'origin/{DATA_BRANCH}:index.json', cwd=REPO))['runs']


def worktree(tree, revision):
    """`tree` as a worktree of this checkout, made at `revision` when it is
    not one. A tree whose record the checkout lost, because `actions/checkout`
    made the checkout's .git again (macm3, 2026-10-08), is made again: git
    says "not a git repository" in it."""
    if (tree / '.git').exists() and subprocess.run(
            ['git', 'rev-parse', '--git-dir'], cwd=tree, capture_output=True).returncode == 0:
        return
    shutil.rmtree(tree, ignore_errors=True)
    git('worktree', 'prune', cwd=REPO)
    git('worktree', 'add', '-q', '--force', '--detach', str(tree), revision, cwd=REPO)


def data_tree(tree):
    """A worktree on the data branch's latest commit, starting the branch
    when it is new. Fetched in the tree: it may be a worktree of another
    clone than this script's."""
    worktree(tree, 'HEAD')
    fetched = fetch_data_branch(tree)
    if fetched.returncode == 0:
        # Detached at the data branch's head: the branch may be checked out in
        # another worktree, and the push names it.
        # Forced and cleaned: a run whose commit failed left its files in the
        # tree, and the branch has moved since.
        git('checkout', '-q', '-f', '--detach', f'origin/{DATA_BRANCH}', cwd=tree)
        git('clean', '-q', '-f', '-d', cwd=tree)
    elif "couldn't find remote ref" in fetched.stderr:
        git('checkout', '-q', '--orphan', DATA_BRANCH, cwd=tree)
        git('rm', '-q', '-r', '-f', '.', cwd=tree)
        (tree / 'index.json').write_text(json.dumps({'runs': []}, indent=1) + '\n')
    else:
        # A branch that exists must not be started again over a fetch that failed.
        raise RuntimeError(f'git fetch origin {DATA_BRANCH} failed: {fetched.stderr.strip()}')
    return tree


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--run', type=Path)
    parser.add_argument('--published', nargs=3, metavar=('KIND', 'DEVICE', 'COMMIT'))
    parser.add_argument('--prune', action='store_true')
    parser.add_argument('--tree', type=Path, default=Path.home() / 'perf-nightly' / 'data-tree')
    parser.add_argument('--no-push', action='store_true')
    args = parser.parse_args()
    if args.published:
        kind, device, commit = args.published
        found = any(run['kind'] == kind and run['device'] == device and run.get('main') == commit
                    for run in published_runs())
        print(f'{kind} on {device} at {commit[:9]}:', 'published' if found else 'not published')
        raise SystemExit(0 if found else 1)
    if args.prune:
        print(publish(args.tree, stage_pruning, args.no_push) or 'no superseded browser run')
        return
    if not args.run:
        parser.error('--run, --prune or --published is required')
    run = json.loads(args.run.read_text())
    if run.get('skipped'):
        print('nothing to publish:', run['skipped'])
        return
    # A Linux run on a GPU that drove no connected output: its presents
    # reached no display.
    if run.get('display', {}).get('scanout') is False:
        raise SystemExit('nothing to publish: no output of the GPU scanned the run out (no_scanout)')
    # Every launch failed: the phone's browser run of 2026-10-27, after a
    # restart of the adb server took the page server's port from the phone.
    if not any(scenario['legs'] for scenario in run['scenarios']):
        raise SystemExit(f"nothing to publish: the {run['kind']} run measured no launch")
    stamp = run['started_at'][:10]
    device = run['device']['ro.product.model'].replace(' ', '-')
    file = f"runs/{stamp}-{run['kind']}-{(run.get('main') or 'manual')[:9]}-{device}.json"
    beside = raw_logs(run, file, args.run.parent) + screen_pictures(run, file, args.run.parent)
    if publish(args.tree, lambda tree: stage_run(tree, run, file, stamp, device, beside), args.no_push):
        print('published', file)


def publish(tree_path, stage, no_push):
    """Lets `stage` change a data tree at the branch's latest commit, commits
    what it staged under the message it returns and pushes the commit. A
    `stage` that returns no message changes nothing. A refused push stages
    again on the branch's latest commit and tries once more. Returns the
    message. The jobs of a host's device runners share the tree, so each
    holds it alone while it publishes."""
    tree_path.parent.mkdir(parents=True, exist_ok=True)
    with open(tree_path.parent / f'{tree_path.name}.lock', 'a') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        return publish_alone(tree_path, stage, no_push)


def publish_alone(tree_path, stage, no_push):
    """`publish` while the tree's lock is held."""
    for attempt in range(1, PUSH_ATTEMPTS + 1):
        tree = data_tree(tree_path)
        message = stage(tree)
        if not message:
            return None
        # Unsigned: a Mac that signs the user's commits has no one to answer
        # its pinentry at night (macm3, 2026-10-08), and the data holds no
        # user's work.
        git('-c', 'commit.gpgsign=false', 'commit', '-q', '-m', message, cwd=tree)
        if no_push:
            return message
        try:
            git('push', '-q', 'origin', f'HEAD:{DATA_BRANCH}', cwd=tree)
            return message
        except RuntimeError as refused:
            if attempt == PUSH_ATTEMPTS:
                raise
            print(f'{refused}; trying again', flush=True)
            time.sleep(PUSH_DELAY_S * attempt)


def raw_logs(run, file, source):
    """The raw log of each leg that names one, MangoHud's in the run's folder
    `source`, with its place beside the run on the branch, under `mangohud/`
    and the run's name; each leg then names that place."""
    folder = Path('mangohud') / Path(file).stem
    logs = []
    for scenario in run['scenarios']:
        for leg in scenario['legs']:
            if leg.get('mangohud_log'):
                kept = str(folder / Path(leg['mangohud_log']).name)
                logs.append((source / leg['mangohud_log'], kept))
                leg['mangohud_log'] = kept
    return logs


def screen_pictures(run, file, source):
    """The pictures the dashboard shows of each screen, in the folder of the
    run's folder `source` that the screen's `pictures` names, with their places
    beside the run on the branch, under `pictures/` and the run's name; each
    screen then names its folder there."""
    found = []
    for scenario in run['scenarios']:
        pictures = scenario.get('pictures', {})
        shown = sorted((source / pictures['folder']).glob('*.webp')) if 'folder' in pictures else []
        if shown:
            pictures['folder'] = str(Path('pictures') / Path(file).stem / scenario['scenario'])
            found += [(picture, f"{pictures['folder']}/{picture.name}") for picture in shown]
        else:
            pictures.pop('folder', None)
    return found


def drop_earlier_pictures(tree, index, latest):
    """Takes the pictures of the runs before index entry `latest` out of `tree`
    where the dashboard shows `latest` in their place."""
    for entry in index['runs']:
        if any(entry.get(key) != latest[key] for key in ('kind', 'device')) or \
                entry['started_at'] >= latest['started_at']:
            continue
        for scenario in entry['scenarios'].values():
            if folder := scenario.get('pictures', {}).pop('folder', None):
                git('--literal-pathspecs', 'rm', '-q', '-r', '--ignore-unmatch', folder, cwd=tree)


def stage_run(tree, run, file, stamp, device, beside):
    """Adds `run` as `file`, the files `beside` it, its legs' raw logs and its
    screens' pictures, and the run to the index, drops the browser runs and the
    pictures it supersedes, and returns the commit's message. A browser run that
    a later run of another version supersedes stages nothing and returns None."""
    index = json.loads((tree / 'index.json').read_text())
    index['runs'] = [entry for entry in index['runs'] if entry['file'] != file]
    latest = index_entry(run, file)
    index['runs'].append(latest)
    index['runs'].sort(key=lambda entry: entry['started_at'])
    superseded = superseded_browser_runs(index['runs'])
    if any(entry['file'] == file for entry in superseded):
        machine, browser, _ = browser_of(latest)
        print(f'nothing to publish: a later {browser} run of another version on {machine} supersedes {file}')
        return None
    if any('pictures' in scenario for scenario in latest['scenarios'].values()):
        drop_earlier_pictures(tree, index, latest)
    for found, kept in beside:
        (tree / kept).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(found, tree / kept)
    (tree / file).parent.mkdir(parents=True, exist_ok=True)
    # Compact: every leg keeps the time of each of its frames since the launch.
    (tree / file).write_text(json.dumps(run, separators=(',', ':')) + '\n')
    dropped = drop_browser_runs(tree, index, superseded)
    write_index(tree, index)
    git('add', 'index.json', file, *(kept for _, kept in beside), cwd=tree)
    if run.get('release'):
        what = f"{run['release']} against main {(run.get('main') or '')[:9]}"
    else:
        what = ', '.join(subject['name'] for subject in run['subjects'])
    return f"{run['kind']} {stamp}: {what} on {device}" + (f'; {dropped}' if dropped else '')


def stage_pruning(tree):
    """Drops the superseded browser runs; returns the commit's message, or
    None when there is none."""
    index = json.loads((tree / 'index.json').read_text())
    dropped = drop_browser_runs(tree, index, superseded_browser_runs(index['runs']))
    if dropped:
        write_index(tree, index)
        git('add', 'index.json', cwd=tree)
    return dropped


def write_index(tree, index):
    (tree / 'index.json').write_text(json.dumps(index, indent=1) + '\n')


def browser_of(entry):
    """The machine, the browser and its major version of a browser run's
    index entry; None for any other run."""
    found = BROWSER_DEVICE.fullmatch(entry['device']) if entry.get('kind') == 'browser' else None
    return (found['machine'], found['browser'], int(found['version'])) if found else None


def shown(entry):
    """Whether the dashboard can show the run of index entry `entry`: it kept
    every start and measured a launch (`keeps_starts` and `measured` of its
    runs.rs)."""
    starts = entry.get('protocol', {}).get('starts', [])
    return (all(start in starts for start in SHOWN_STARTS)
            and any(scenario.get('legs') for scenario in entry.get('scenarios', {}).values()))


def superseded_browser_runs(runs):
    """The browser runs of another version that started before the latest
    run of the same browser on the same machine the dashboard can show. An
    update supersedes the older version's runs, and a browser put back to an
    older version supersedes the newer one's, as the dashboard shows each
    machine's latest such run. A later run it cannot show supersedes none."""
    measured = sorted(((entry, found) for entry in runs if (found := browser_of(entry))),
                      key=lambda pair: pair[0]['started_at'])
    latest = {(machine, browser): (version, entry['started_at'])
              for entry, (machine, browser, version) in measured if shown(entry)}
    return [entry for entry, (machine, browser, version) in measured
            if (current := latest.get((machine, browser)))
            and version != current[0] and entry['started_at'] < current[1]]


def drop_browser_runs(tree, index, dropped):
    """Takes the browser runs `dropped` out of `index` and their files out of
    `tree`; says what it dropped, or None."""
    if not dropped:
        return None
    files = {entry['file'] for entry in dropped}
    index['runs'] = [entry for entry in index['runs'] if entry['file'] not in files]
    git('--literal-pathspecs', 'rm', '-q', '--ignore-unmatch', *sorted(files), cwd=tree)
    devices = sorted({entry['device'] for entry in dropped})
    return f"dropped {len(dropped)} runs of superseded browsers: {', '.join(devices)}"


if __name__ == '__main__':
    main()
