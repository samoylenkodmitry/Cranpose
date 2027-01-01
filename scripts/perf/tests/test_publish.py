import importlib.util
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path
import unittest


PUBLISH = Path(__file__).resolve().parents[1] / 'publish.py'
SPEC = importlib.util.spec_from_file_location('publish', PUBLISH)
publish = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(publish)


def run():
    return {
        'kind': 'nightly',
        'started_at': '2026-10-05T01:30:00+00:00',
        'device': {'ro.product.model': 'EVR-AL00'},
        'main': 'abc123def456',
        'release': 'v0.9.7',
        'subjects': [{'name': 'cranpose-release', 'label': 'v0.9.7', 'package': 'x'},
                     {'name': 'cranpose', 'label': 'abc123def', 'package': 'y'}],
        'duration_s': 420,
        'protocol': {'run_s': 3.0, 'starts': ['first', 'second'], 'max_pairs': 4},
        'scenarios': [{
            'scenario': 'gauntlet',
            'legs': [{}, {}, {}, {}],
            'failures': [{'subject': 'cranpose', 'start': 'first', 'error': 'first'},
                         {'subject': 'cranpose', 'start': 'first', 'error': 'second'},
                         {'subject': 'cranpose-release', 'start': 'second', 'error': 'later'}],
            'starts': {
                'first': {
                    'summary': {'cranpose-release': {'fps': 31.0, 'cpu_ms_per_frame': 61.0},
                                'cranpose': {'fps': 33.5, 'cpu_ms_per_frame': 58.0}},
                    'verdicts': {'fps': 'same', 'cpu_ms_per_frame': 'same', 'desired_to_present_p50_ms': 'same'},
                },
                'second': {
                    'summary': {'cranpose-release': {'fps': 50.0, 'shown_fps': 50.0, 'cpu_ms_per_frame': 33.0,
                                                     'gpu_ms_per_frame': 4.2, 'gpu_mhz': 139,
                                                     'interval_p99_ms': 41.0},
                                'cranpose': {'fps': 52.8, 'shown_fps': 52.8, 'cpu_ms_per_frame': 32.0,
                                             'cpu_mcycles_per_frame': 55.7,
                                             'gpu_ms_per_frame': 3.9, 'gpu_mhz': 139,
                                             'interval_p99_ms': 38.0}},
                    'verdicts': {'fps': 'better', 'cpu_ms_per_frame': 'same',
                                 'desired_to_present_p50_ms': 'same'},
                },
            },
        }],
        'confirmed_regressions': {},
    }


class IndexEntryTest(unittest.TestCase):
    def test_an_entry_names_the_subjects_whose_first_content_moved_between_watched_starts(self):
        watched = run()
        watched['scenarios'][0]['first_content'] = {
            'cranpose-release': {'first': {'spread_ms': 0.0}, 'second': None},
            'cranpose': {'first': {'spread_ms': 665.9}},
        }
        starts = publish.index_entry(watched, 'runs/x.json')['scenarios']['gauntlet']['starts']
        self.assertEqual(starts['first']['first_frame_spread_ms'], {'cranpose': 665.9})
        self.assertNotIn('first_frame_spread_ms', starts['second'])

    def test_an_entry_carries_each_starts_medians_and_verdicts_without_its_legs(self):
        entry = publish.index_entry(run(), 'runs/x.json')
        gauntlet = entry['scenarios']['gauntlet']
        self.assertEqual(gauntlet['legs'], 4)
        first, second = gauntlet['starts']['first'], gauntlet['starts']['second']
        self.assertEqual(first['summary']['cranpose']['fps'], 33.5)
        self.assertEqual(second['summary']['cranpose']['fps'], 52.8)
        self.assertEqual(second['summary']['cranpose']['shown_fps'], 52.8)
        self.assertEqual(second['summary']['cranpose']['gpu_ms_per_frame'], 3.9)
        self.assertEqual(second['summary']['cranpose']['gpu_mhz'], 139)
        self.assertEqual(second['summary']['cranpose']['cpu_mcycles_per_frame'], 55.7)
        self.assertNotIn('interval_p99_ms', second['summary']['cranpose'], 'only the charted metrics')
        self.assertEqual(first['verdicts']['fps'], 'same')
        self.assertEqual(second['verdicts']['fps'], 'better')
        self.assertEqual(entry['device'], 'EVR-AL00')
        self.assertEqual([subject['label'] for subject in entry['subjects']], ['v0.9.7', 'abc123def'])

    def test_an_entry_says_how_the_run_measured_and_where_its_frames_are(self):
        entry = publish.index_entry(run(), 'runs/x.json')
        self.assertEqual(entry['protocol']['starts'], ['first', 'second'])
        self.assertEqual(entry['file'], 'runs/x.json', 'the dashboard reads the frame times there')
        starts = entry['scenarios']['gauntlet']['starts']
        self.assertEqual((starts['first']['failures'], starts['second']['failures']),
                         ({'cranpose': 'first'}, {'cranpose-release': 'later'}),
                         "a subject's first failure of a start says why it has no frames there")

    def test_an_entry_leaves_out_of_a_screen_the_subject_that_does_not_draw_it(self):
        measured = run()
        measured['scenarios'][0]['app_bytes'] = {'cranpose': 3000000}
        measured['scenarios'][0]['unimplemented'] = ['cranpose-release']
        for start in measured['scenarios'][0]['starts'].values():
            del start['summary']['cranpose-release']
        screen = publish.index_entry(measured, 'runs/x.json')['scenarios']['gauntlet']
        self.assertEqual(screen['app_bytes'], {'cranpose': 3000000})
        self.assertEqual(screen['unimplemented'], ['cranpose-release'])
        starts = screen['starts']
        self.assertEqual(sorted(starts['second']['summary']), ['cranpose'],
                         'a release that knows no such screen has no medians there')

    def test_an_entry_says_how_far_each_picture_is_from_the_expected_one_where_the_run_compared_them(self):
        measured = run()
        self.assertNotIn('pictures', publish.index_entry(measured, 'runs/x.json')['scenarios']['gauntlet'])
        pictures = {'reference': 'Compose', 'frame': 120, 'limit_pct': 2.0, 'changed_pct': {'cranpose': 35.6},
                    'missing': {'cranpose-release': 'the app shows no window'}}
        measured['scenarios'][0]['pictures'] = pictures
        self.assertEqual(publish.index_entry(measured, 'runs/x.json')['scenarios']['gauntlet']['pictures'], pictures)

    def test_an_entry_keeps_each_starts_confirmed_regressions_with_its_medians(self):
        nightly = {**run(), 'confirmed_regressions': {'gauntlet': {'second': ['fps']}}}
        starts = publish.index_entry(nightly, 'runs/x.json')['scenarios']['gauntlet']['starts']
        self.assertEqual((starts['first']['confirmed'], starts['second']['confirmed']), ([], ['fps']))

    def test_an_entry_names_the_subjects_that_ran_with_an_accessibility_service_bound_where_not_all_did(self):
        def legs(start, *states):
            return [{'subject': subject, 'start': start, 'accessibility_before': before,
                     'accessibility_after': after} for subject, before, after in states]

        def accessibility(*states, **fields):
            measured = run()
            measured['scenarios'][0]['legs'] = [{**leg, **fields} for leg in legs('first', *states)]
            starts = publish.index_entry(measured, 'runs/x.json')['scenarios']['gauntlet']['starts']
            self.assertNotIn('accessibility', starts['second'], 'its legs are of the other start')
            return starts['first'].get('accessibility')

        old, new = 'cranpose-release', 'cranpose'
        self.assertEqual(accessibility((old, True, True), (new, False, False)), {old: 'bound', new: 'unbound'})
        self.assertEqual(accessibility((old, True, True), (new, True, False)), {old: 'bound', new: 'both'},
                         'the service died during a launch')
        self.assertEqual(accessibility((old, False, False), (new, False, False), (new, True, True)),
                         {old: 'unbound', new: 'both'})
        for alike in (((old, True, True), (new, True, True)), ((old, False, False), (new, False, False)),
                      ((old, None, None), (new, None, None))):
            self.assertIsNone(accessibility(*alike), f'all legs alike: {alike}')
        self.assertIsNone(accessibility((old, True, True), (new, False, False), disturbed=True),
                          'a disturbed leg is in no median')

    def test_an_entry_marks_subjects_whose_legs_of_a_start_all_stayed_disturbed(self):
        measured = run()
        measured['scenarios'][0]['legs'] = [
            {'subject': 'cranpose', 'start': 'first', 'disturbed': True},
            {'subject': 'cranpose', 'start': 'first', 'disturbed': True},
            {'subject': 'cranpose-release', 'start': 'first', 'disturbed': True},
            {'subject': 'cranpose-release', 'start': 'first', 'disturbed': False},
            {'subject': 'cranpose', 'start': 'second', 'disturbed': False},
            {'subject': 'cranpose-release', 'start': 'second', 'disturbed': False},
        ]
        starts = publish.index_entry(measured, 'runs/x.json')['scenarios']['gauntlet']['starts']
        self.assertEqual(starts['first']['disturbed'], ['cranpose'])
        self.assertEqual(starts['second']['disturbed'], [])

    def test_an_entry_keeps_why_mangohud_logged_no_present_or_a_subject_drew_on_the_cpu_only_where_so(self):
        measured = run()
        reason = "MangoHud's gl hook loaded and logged no present"
        cpu = 'drawn on the CPU by llvmpipe (LLVM 21.1.6, 256 bits)'
        measured['scenarios'][0]['starts']['first']['no_presents'] = {'cranpose-release': reason}
        measured['scenarios'][0]['starts']['first']['cpu_drawn'] = {'cranpose-release': cpu}
        starts = publish.index_entry(measured, 'runs/x.json')['scenarios']['gauntlet']['starts']
        self.assertEqual(starts['first']['no_presents'], {'cranpose-release': reason})
        self.assertEqual(starts['first']['cpu_drawn'], {'cranpose-release': cpu})
        self.assertNotIn('no_presents', starts['second'])
        self.assertNotIn('cpu_drawn', starts['second'])


# The scratch repositories take nothing from the machine's git: not a hook's
# repository a test run inherits, nor global signing or hooks.
ENV = {key: value for key, value in os.environ.items() if not key.startswith('GIT_')}
ENV.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM='1', GIT_AUTHOR_NAME='test',
           GIT_AUTHOR_EMAIL='test@example.com', GIT_COMMITTER_NAME='test', GIT_COMMITTER_EMAIL='test@example.com')

# Refuses the first push it receives, as GitHub did with an Internal Server
# Error on 2026-10-07.
REFUSE_ONCE = """#!/bin/sh
if [ ! -e "$GIT_DIR/refused" ]; then touch "$GIT_DIR/refused"; echo "Internal Server Error" >&2; exit 1; fi
"""


def git(*args, cwd):
    return subprocess.run(['git', *args], cwd=cwd, check=True, capture_output=True, text=True,
                          env=ENV).stdout.strip()


# Stands in for git on the path: a push writes down the configuration the
# environment hands it, then the real git runs.
RECORD_PUSH = """#!/bin/sh
if [ "$1" = push ]; then env | grep -E '^GIT_CONFIG_(COUNT|KEY|VALUE)' > "$PUSH_RECORD"; fi
exec "$REAL_GIT" "$@"
"""


def scratch_repo(root):
    """A clone of this script's repository with the data branch already
    holding an earlier run, and the bare origin it pushes to."""
    origin, repo = root / 'origin.git', root / 'repo'
    git('init', '-q', '--bare', str(origin), cwd=root)
    git('init', '-q', '-b', 'main', str(repo), cwd=root)
    (repo / 'scripts/perf').mkdir(parents=True)
    shutil.copy(PUBLISH, repo / 'scripts/perf/publish.py')
    git('add', '-A', cwd=repo)
    git('commit', '-q', '-m', 'start', cwd=repo)
    git('remote', 'add', 'origin', str(origin), cwd=repo)
    git('push', '-q', 'origin', 'main', cwd=repo)
    git('checkout', '-q', '--orphan', 'perf-data', cwd=repo)
    git('rm', '-q', '-r', '-f', '--cached', '.', cwd=repo)
    earlier = {'file': 'runs/earlier.json', 'started_at': '2026-10-04T01:30:00+00:00'}
    (repo / 'index.json').write_text(json.dumps({'runs': [earlier]}))
    git('add', 'index.json', cwd=repo)
    git('commit', '-q', '-m', 'earlier', cwd=repo)
    git('push', '-q', 'origin', 'perf-data', cwd=repo)
    git('checkout', '-q', '-f', 'main', cwd=repo)
    (root / 'run.json').write_text(json.dumps(run()))
    return origin, repo


# A Mac whose git signs every commit with a key only a person can unlock.
SIGNING = '[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = false\n'


def publish_run(root, repo, environment=None, mode=None):
    """Runs publish.py in `repo` in `mode`, by default publishing the run
    of `run.json`."""
    if environment is None:
        machine = root / 'machine-gitconfig'
        machine.write_text(SIGNING)
        environment = {**ENV, 'GIT_CONFIG_GLOBAL': str(machine)}
    return subprocess.run(
        ['python3', 'scripts/perf/publish.py', *(mode or ['--run', str(root / 'run.json')]),
         '--tree', str(root / 'tree')],
        cwd=repo, capture_output=True, text=True, env=environment)


class PublishPushTest(unittest.TestCase):
    def test_a_run_that_measured_no_launch_fails_and_publishes_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            failed = run()
            failed['scenarios'][0]['legs'] = []
            (root / 'run.json').write_text(json.dumps(failed))
            published = publish_run(root, repo)
            self.assertNotEqual(published.returncode, 0)
            self.assertIn('measured no launch', published.stderr)
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            self.assertEqual([entry['file'] for entry in index['runs']], ['runs/earlier.json'])

    def test_a_linux_run_with_no_scanout_fails_and_publishes_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            (root / 'run.json').write_text(json.dumps({**run(), 'display': {'scanout': False}}))
            published = publish_run(root, repo)
            self.assertNotEqual(published.returncode, 0)
            self.assertIn('no_scanout', published.stderr)
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            self.assertEqual([entry['file'] for entry in index['runs']], ['runs/earlier.json'])

    def test_each_legs_raw_mangohud_log_lands_beside_the_run_and_the_leg_names_it(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            (root / 'mangohud').mkdir()
            (root / 'mangohud/gauntlet-cranpose-1-first-1.csv.gz').write_bytes(b'raw log')
            linux = run()
            linux['display'] = {'scanout': True}
            linux['scenarios'][0]['legs'] = [{'subject': 'cranpose', 'start': 'first',
                                              'mangohud_log': 'mangohud/gauntlet-cranpose-1-first-1.csv.gz'}]
            (root / 'run.json').write_text(json.dumps(linux))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            kept = 'mangohud/2026-10-05-nightly-abc123def-EVR-AL00/gauntlet-cranpose-1-first-1.csv.gz'
            self.assertEqual(git('show', f'perf-data:{kept}', cwd=origin), 'raw log')
            stored = json.loads(git('show', 'perf-data:runs/2026-10-05-nightly-abc123def-EVR-AL00.json', cwd=origin))
            self.assertEqual(stored['scenarios'][0]['legs'][0]['mangohud_log'], kept)

    def test_a_runs_pictures_land_beside_it_in_place_of_the_devices_earlier_ones(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            (root / 'pictures/gauntlet').mkdir(parents=True)
            compared = {'reference': 'Compose', 'frame': 10, 'limit_pct': 2.0, 'missing': {}, 'folder': 'pictures/gauntlet'}
            folders = []
            for day, percent in (('05', 0.0), ('06', 7.2)):
                (root / 'pictures/gauntlet/cranpose.webp').write_text(f'window of {day}')
                (root / 'pictures/gauntlet/cranpose.png').write_text('the whole window stays on the machine')
                night = run()
                night['started_at'] = night['started_at'].replace('2026-10-05', f'2026-10-{day}')
                night['scenarios'][0]['pictures'] = {**compared, 'changed_pct': {'cranpose': percent}}
                (root / 'run.json').write_text(json.dumps(night))
                published = publish_run(root, repo)
                self.assertEqual(published.returncode, 0, published.stderr)
                folders.append(f'pictures/2026-10-{day}-nightly-abc123def-EVR-AL00/gauntlet')
            kept = git('ls-tree', '-r', '--name-only', 'perf-data', 'pictures', cwd=origin).splitlines()
            self.assertEqual(kept, [f'{folders[1]}/cranpose.webp'])
            self.assertEqual(git('show', f'perf-data:{kept[0]}', cwd=origin), 'window of 06')
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            nights = [entry['scenarios']['gauntlet']['pictures'] for entry in index['runs'][-2:]]
            self.assertEqual([night.get('folder') for night in nights], [None, folders[1]])
            self.assertEqual([night['changed_pct']['cranpose'] for night in nights], [0.0, 7.2])

    def test_a_refused_push_is_made_again_on_the_latest_data_commit(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            hook = origin / 'hooks/pre-receive'
            hook.write_text(REFUSE_ONCE)
            hook.chmod(0o755)
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            self.assertIn('Internal Server Error', published.stdout)
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            self.assertEqual([entry['file'] for entry in index['runs']],
                             ['runs/earlier.json', 'runs/2026-10-05-nightly-abc123def-EVR-AL00.json'])

    def test_two_jobs_of_one_host_publishing_at_once_both_land(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            (root / 'other.json').write_text(json.dumps({**run(), 'main': 'def456abc789'}))
            machine = root / 'machine-gitconfig'
            machine.write_text(SIGNING)
            environment = {**ENV, 'GIT_CONFIG_GLOBAL': str(machine)}
            jobs = [subprocess.Popen(['python3', 'scripts/perf/publish.py', '--run', str(root / name),
                                      '--tree', str(root / 'tree')],
                                     cwd=repo, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                     env=environment)
                    for name in ('run.json', 'other.json')]
            for job in jobs:
                _, stderr = job.communicate()
                self.assertEqual(job.returncode, 0, stderr)
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            self.assertEqual(len(index['runs']), 3, index)

    def push_with_token(self, root, machine_config):
        """Publishes once without a token and once with the job's, on a
        machine whose git configuration is `machine_config`, and returns the
        environment git pushed with the token in."""
        origin, repo = scratch_repo(root)
        tools = root / 'tools'
        tools.mkdir()
        (tools / 'git').write_text(RECORD_PUSH)
        (tools / 'git').chmod(0o755)
        record = root / 'push-record'
        machine = root / 'machine-gitconfig'
        machine.write_text(SIGNING + machine_config)
        environment = {**ENV, 'PATH': f'{tools}{os.pathsep}{ENV["PATH"]}', 'REAL_GIT': shutil.which('git'),
                       'PUSH_RECORD': str(record), 'GIT_CONFIG_GLOBAL': str(machine)}
        self.assertEqual(publish_run(root, repo, environment).returncode, 0)
        self.assertFalse(record.exists() and record.read_text(), 'a job without a token pushes as the machine does')
        (root / 'run.json').write_text(json.dumps({**run(), 'main': 'def456abc789'}))
        published = publish_run(root, repo, {**environment, 'GH_TOKEN': 'job-token'})
        self.assertEqual(published.returncode, 0, published.stderr)
        pushed = dict(line.split('=', 1) for line in record.read_text().splitlines())
        return {**environment, **pushed, 'GH_TOKEN': 'job-token'}

    def test_a_job_with_a_token_answers_git_with_it_in_place_of_the_machines_helper(self):
        with tempfile.TemporaryDirectory() as folder:
            pushed = self.push_with_token(Path(folder), '[credential]\n\thelper = !echo password=the-keychain\n')
            # What git is asked for with the push's environment: the job's token.
            asked = subprocess.run(['git', 'credential', 'fill'], input='protocol=https\nhost=github.com\n\n',
                                   capture_output=True, text=True, check=True, env=pushed).stdout
            self.assertIn('username=x-access-token', asked)
            self.assertIn('password=job-token', asked)
            self.assertNotIn('the-keychain', asked)

    def test_a_header_an_earlier_job_left_in_the_checkout_does_not_reach_the_server(self):
        with tempfile.TemporaryDirectory() as folder:
            # A job actions/checkout could not clean up leaves its token as a
            # header, which GitHub refuses once the job ended (macm3, 2026-10-11).
            pushed = self.push_with_token(
                Path(folder), '[http "https://github.com/"]\n\textraheader = AUTHORIZATION: basic expired\n')
            sent = subprocess.run(['git', 'config', '--get-urlmatch', 'http.extraheader',
                                   'https://github.com/samoylenkodmitry/Cranpose'],
                                  capture_output=True, text=True, env=pushed).stdout
            self.assertEqual(sent.strip(), '')

    def test_a_data_tree_the_checkout_lost_its_record_of_is_made_again(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            self.assertEqual(publish_run(root, repo).returncode, 0)
            # actions/checkout makes the checkout's .git again and the tree,
            # which lives beside it, no longer belongs to any repository.
            shutil.rmtree(repo / '.git/worktrees')
            self.assertNotEqual(subprocess.run(['git', 'status'], cwd=root / 'tree', env=ENV,
                                               capture_output=True).returncode, 0)
            (root / 'run.json').write_text(json.dumps({**run(), 'main': 'def456abc789'}))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            self.assertEqual(len(index['runs']), 3)

    def test_a_data_tree_left_dirty_by_a_failed_commit_follows_a_branch_that_moved(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            self.assertEqual(publish_run(root, repo).returncode, 0)
            # The commit of a later night failed after it wrote its run, and
            # another job pushed to the branch since.
            (root / 'tree/index.json').write_text(json.dumps({'runs': [{'file': 'runs/stale.json'}]}))
            git('add', 'index.json', cwd=root / 'tree')
            git('clone', '-q', '-b', 'perf-data', str(origin), str(root / 'other'), cwd=root)
            index = json.loads((root / 'other/index.json').read_text())
            index['runs'].append({'file': 'runs/other.json', 'started_at': '2026-10-06T01:30:00+00:00'})
            (root / 'other/index.json').write_text(json.dumps(index))
            git('add', 'index.json', cwd=root / 'other')
            git('commit', '-q', '-m', 'other', cwd=root / 'other')
            git('push', '-q', 'origin', 'perf-data', cwd=root / 'other')
            (root / 'run.json').write_text(json.dumps({**run(), 'main': 'def456abc789'}))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            files = [entry['file'] for entry in json.loads(git('show', 'perf-data:index.json', cwd=origin))['runs']]
            # The index lists runs by start; the stale entry of the failed night is not among them.
            self.assertEqual(files, ['runs/earlier.json', 'runs/2026-10-05-nightly-abc123def-EVR-AL00.json',
                                     'runs/2026-10-05-nightly-def456abc-EVR-AL00.json', 'runs/other.json'])

    def test_a_data_branch_that_cannot_be_fetched_is_not_started_again(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            publish_run(root, repo)
            git('remote', 'set-url', 'origin', str(root / 'gone.git'), cwd=repo)
            (root / 'run.json').write_text(json.dumps({**run(), 'main': 'def456abc789'}))
            published = publish_run(root, repo)
            self.assertNotEqual(published.returncode, 0)
            self.assertIn('git fetch origin perf-data failed', published.stderr)
            self.assertNotIn('already exists', published.stderr)

    def test_a_data_branch_the_remote_lacks_is_started(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            git('push', '-q', 'origin', '--delete', 'perf-data', cwd=repo)
            git('branch', '-q', '-D', 'perf-data', cwd=repo)
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            index = json.loads(git('show', 'perf-data:index.json', cwd=origin))
            self.assertEqual([entry['file'] for entry in index['runs']],
                             ['runs/2026-10-05-nightly-abc123def-EVR-AL00.json'])

    def test_index_entry_records_retry_attempts_and_disturbers(self):
        report = run()
        report['subjects'] = [
            {'name': 'cranpose', 'label': 'Cranpose'},
            {'name': 'egui', 'label': 'egui 0.36.2'},
            {'name': 'zgui', 'label': 'zgui 0.1.0'},
        ]
        report['scenarios'] = [{
            'scenario': 'gauntlet',
            'legs': [
                {'subject': 'cranpose', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': False},
                {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': True,
                 'disturbers': [{'command': 'rustc', 'user': 's', 'cores': 4.0}]},
                {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 2, 'disturbed': False},
                {'subject': 'zgui', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': True,
                 'disturbers': [{'command': 'rustc', 'user': 's', 'cores': 6.4}]},
                {'subject': 'zgui', 'round': 0, 'start': 'first', 'attempt': 2, 'disturbed': True,
                 'disturbers': [{'command': 'rustc', 'user': 's', 'cores': 5.1},
                                {'command': 'cargo', 'user': 's', 'cores': 1.2}]},
            ],
            'failures': [],
            'starts': {
                'first': {
                    'summary': {'cranpose': {'fps': 60.0}, 'egui': {'fps': 50.0}, 'zgui': {}},
                    'verdicts': {},
                },
            },
        }]
        entry = publish.index_entry(report, 'runs/test.json')
        first = entry['scenarios']['gauntlet']['starts']['first']
        self.assertEqual(first['disturbed'], ['zgui'])
        self.assertEqual(first['attempts'], {'egui': 2})
        self.assertEqual(first['disturbers'], {'zgui': [
            {'command': 'rustc', 'user': 's', 'cores': 6.4},
            {'command': 'cargo', 'user': 's', 'cores': 1.2},
        ]})

    def test_index_entry_reads_round_and_attempt_across_failed_attempt_and_two_rounds(self):
        report = run()
        report['subjects'] = [
            {'name': 'cranpose', 'label': 'Cranpose'},
            {'name': 'egui', 'label': 'egui 0.36.2'},
            {'name': 'floem', 'label': 'Floem 0.1.0'},
        ]
        report['scenarios'] = [{
            'scenario': 'gauntlet',
            'legs': [
                {'subject': 'cranpose', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': False},
                {'subject': 'cranpose', 'round': 1, 'start': 'first', 'attempt': 1, 'disturbed': False},
                {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': True},
                {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 3, 'disturbed': False},
                {'subject': 'floem', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': False},
                {'subject': 'floem', 'round': 1, 'start': 'first', 'attempt': 1, 'disturbed': True},
                {'subject': 'floem', 'round': 1, 'start': 'first', 'attempt': 2, 'disturbed': False},
            ],
            'failures': [
                {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 2, 'error': 'window closed'},
            ],
            'starts': {
                'first': {
                    'summary': {'cranpose': {'fps': 60.0}, 'egui': {'fps': 50.0}, 'floem': {'fps': 45.0}},
                    'verdicts': {},
                },
            },
        }]
        entry = publish.index_entry(report, 'runs/test-rounds.json')
        first = entry['scenarios']['gauntlet']['starts']['first']
        self.assertEqual(first['attempts'], {'egui': 3, 'floem': 2})

    def test_macos_and_browser_reports_preserve_retry_attempts_in_index_entry(self):
        for kind, device, file_name in [
            ('frameworks', 'Apple M3 Pro', 'runs/macos-retry.json'),
            ('browser', 'Apple M3 Pro · Chrome 156', 'runs/browser-retry.json'),
        ]:
            report = run()
            report['kind'] = kind
            report['device'] = {'ro.product.model': device}
            report['subjects'] = [
                {'name': 'cranpose', 'label': 'Cranpose'},
                {'name': 'egui', 'label': 'egui 0.36.2'},
            ]
            report['scenarios'] = [{
                'scenario': 'gauntlet',
                'legs': [
                    {'subject': 'cranpose', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': False},
                    {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 1, 'disturbed': True},
                    {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 3, 'disturbed': False},
                ],
                'failures': [
                    {'subject': 'egui', 'round': 0, 'start': 'first', 'attempt': 2, 'error': 'window closed'},
                ],
                'starts': {
                    'first': {
                        'summary': {'cranpose': {'fps': 60.0}, 'egui': {'fps': 50.0}},
                        'attempts': {'egui': 3},
                        'verdicts': {},
                    },
                    'second': {
                        'summary': {'cranpose': {'fps': 60.0}, 'egui': {'fps': 50.0}},
                        'attempts': {},
                        'verdicts': {},
                    },
                },
            }]
            entry = publish.index_entry(report, file_name)
            self.assertEqual(entry['scenarios']['gauntlet']['starts']['first']['attempts'], {'egui': 3})
            self.assertNotIn('attempts', entry['scenarios']['gauntlet']['starts']['second'])

    def test_linux_report_preserves_per_subject_present_mode_in_index_entry(self):
        report = run()
        report['kind'] = 'frameworks'
        report['subjects'] = [
            {'name': 'cranpose', 'label': 'Cranpose'},
            {'name': 'vizia', 'label': 'Vizia 0.4.0'},
        ]
        report['scenarios'] = [{
            'scenario': 'wall',
            'legs': [],
            'failures': [],
            'starts': {
                'first': {
                    'summary': {'cranpose': {'fps': 180.0}, 'vizia': {'fps': 187.0}},
                    'present_mode': {'cranpose': 'Vulkan FIFO', 'vizia': 'GL swap interval 1'},
                    'verdicts': {},
                },
                'second': {
                    'summary': {'cranpose': {'fps': 181.0}, 'vizia': {'fps': 187.5}},
                    'present_mode': {},
                    'verdicts': {},
                },
            },
        }]
        entry = publish.index_entry(report, 'runs/linux-present-mode.json')
        self.assertEqual(
            entry['scenarios']['wall']['starts']['first']['present_mode'],
            {'cranpose': 'Vulkan FIFO', 'vizia': 'GL swap interval 1'},
        )
        self.assertNotIn('present_mode', entry['scenarios']['wall']['starts']['second'])


def measured(kind, device, started_at, starts=('first', 'second')):
    """The index entry of a run of `kind` on `device` that kept `starts` and
    measured a launch, named as publish.py names its file."""
    file = f"runs/{started_at[:10]}-{kind}-abc123def-{device.replace(' ', '-')}.json"
    return {'file': file, 'kind': kind, 'started_at': started_at, 'device': device,
            'protocol': {'starts': list(starts)}, 'scenarios': {'gauntlet': {'legs': 2 * len(starts)}}}


def seed_data(root, origin, entries):
    """Adds `entries` to the data branch's index, with a file for each."""
    seed = root / 'seed'
    git('clone', '-q', '-b', 'perf-data', str(origin), str(seed), cwd=root)
    index = json.loads((seed / 'index.json').read_text())
    for entry in entries:
        (seed / entry['file']).parent.mkdir(parents=True, exist_ok=True)
        (seed / entry['file']).write_text('{}\n')
    index['runs'] = sorted(index['runs'] + entries, key=lambda entry: entry['started_at'])
    (seed / 'index.json').write_text(json.dumps(index))
    git('add', '-A', cwd=seed)
    git('commit', '-q', '-m', 'seed', cwd=seed)
    git('push', '-q', 'origin', 'perf-data', cwd=seed)


def data_files(origin):
    """The files of the data branch's index, and the run files on the branch."""
    index = [entry['file'] for entry in json.loads(git('show', 'perf-data:index.json', cwd=origin))['runs']]
    return index, sorted(git('-c', 'core.quotePath=false', 'ls-tree', '-r', '--name-only', 'perf-data', 'runs', cwd=origin).splitlines())


MAC_157_OLD = measured('browser', 'Apple M3 Pro · Chrome 157', '2026-10-01T02:00:00+00:00')
MAC_157 = measured('browser', 'Apple M3 Pro · Chrome 157', '2026-10-02T02:00:00+00:00')
PHONE_157 = measured('browser', 'EVR-AL00 · Chrome 157', '2026-10-02T03:00:00+00:00')
MAC_DESKTOP = measured('frameworks', 'Apple M3 Pro', '2026-10-02T04:00:00+00:00')
MAC_158 = measured('browser', 'Apple M3 Pro · Chrome 158', '2026-10-03T02:00:00+00:00')
LINUX = measured('frameworks', '12th Gen Intel Core i5-12400 · Intel(R) UHD Graphics 730 (ADL-S GT1) · Linux',
                 '2026-10-03T03:00:00+00:00')


class SupersededBrowserTest(unittest.TestCase):
    def test_a_browser_update_drops_that_machines_older_version_runs_and_nothing_else(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            seed_data(root, origin, [MAC_157_OLD, MAC_157, PHONE_157, MAC_DESKTOP, MAC_158, LINUX])
            browser = {**run(), 'kind': 'browser', 'release': None,
                       'device': {'ro.product.model': 'Apple M3 Pro · Chrome 158'}}
            (root / 'run.json').write_text(json.dumps(browser))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            new = 'runs/2026-10-05-browser-abc123def-Apple-M3-Pro-·-Chrome-158.json'
            kept = [PHONE_157['file'], MAC_DESKTOP['file'], MAC_158['file'], LINUX['file']]
            index, files = data_files(origin)
            self.assertEqual(index, [*kept, 'runs/earlier.json', new])
            self.assertEqual(files, sorted([*kept, new]), 'the dropped runs leave the branch with their entries')
            self.assertIn('dropped 2 runs of superseded browsers: Apple M3 Pro · Chrome 157',
                          git('log', '-1', '--format=%s', 'perf-data', cwd=origin))

    def test_a_browser_put_back_to_an_older_version_drops_the_newer_versions_runs(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            seed_data(root, origin, [MAC_158])
            browser = {**run(), 'kind': 'browser', 'release': None, 'started_at': '2026-10-05T02:00:00+00:00',
                       'device': {'ro.product.model': 'Apple M3 Pro · Chrome 157'}}
            (root / 'run.json').write_text(json.dumps(browser))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            self.assertEqual(data_files(origin)[0],
                             ['runs/earlier.json', 'runs/2026-10-05-browser-abc123def-Apple-M3-Pro-·-Chrome-157.json'],
                             "the dashboard shows the machine's latest run, so the newer version's runs go")

    def test_a_later_run_the_dashboard_cannot_show_drops_no_run_of_the_version_it_shows(self):
        # The dashboard shows a machine's latest run that kept both starts.
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            seed_data(root, origin, [MAC_157_OLD, MAC_157])
            browser = {**run(), 'kind': 'browser', 'release': None,
                       'protocol': {**run()['protocol'], 'starts': ['first']},
                       'device': {'ro.product.model': 'Apple M3 Pro · Chrome 158'}}
            (root / 'run.json').write_text(json.dumps(browser))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            new = 'runs/2026-10-05-browser-abc123def-Apple-M3-Pro-·-Chrome-158.json'
            index, files = data_files(origin)
            self.assertEqual(index, [MAC_157_OLD['file'], MAC_157['file'], 'runs/earlier.json', new])
            self.assertEqual(files, sorted([MAC_157_OLD['file'], MAC_157['file'], new]))
            self.assertNotIn('dropped', git('log', '-1', '--format=%s', 'perf-data', cwd=origin))

    def test_an_earlier_run_of_a_superseded_version_published_late_publishes_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            seed_data(root, origin, [MAC_158])
            head = git('rev-parse', 'perf-data', cwd=origin)
            browser = {**run(), 'kind': 'browser', 'release': None, 'started_at': '2026-10-02T05:00:00+00:00',
                       'device': {'ro.product.model': 'Apple M3 Pro · Chrome 157'}}
            (root / 'run.json').write_text(json.dumps(browser))
            published = publish_run(root, repo)
            self.assertEqual(published.returncode, 0, published.stderr)
            self.assertIn('nothing to publish: a later Chrome run of another version on Apple M3 Pro supersedes',
                          published.stdout)
            self.assertNotIn('published runs/', published.stdout)
            self.assertEqual(git('rev-parse', 'perf-data', cwd=origin), head, 'no commit, no file left behind')
            self.assertEqual(data_files(origin), ([MAC_158['file'], 'runs/earlier.json'], [MAC_158['file']]))

    def test_prune_drops_the_superseded_runs_once_without_a_run(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            origin, repo = scratch_repo(root)
            seed_data(root, origin, [MAC_157_OLD, MAC_157, PHONE_157, MAC_DESKTOP, MAC_158, LINUX])
            pruned = publish_run(root, repo, mode=['--prune'])
            self.assertEqual(pruned.returncode, 0, pruned.stderr)
            kept = [PHONE_157['file'], MAC_DESKTOP['file'], MAC_158['file'], LINUX['file']]
            self.assertEqual(data_files(origin), ([*kept, 'runs/earlier.json'], sorted(kept)))
            head = git('rev-parse', 'perf-data', cwd=origin)
            again = publish_run(root, repo, mode=['--prune'])
            self.assertEqual(again.returncode, 0, again.stderr)
            self.assertIn('no superseded browser run', again.stdout)
            self.assertEqual(git('rev-parse', 'perf-data', cwd=origin), head, 'nothing left to drop, nothing pushed')


if __name__ == '__main__':
    unittest.main()
