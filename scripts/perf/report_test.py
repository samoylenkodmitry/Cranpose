import importlib.util
import json
import sys
import tempfile
from pathlib import Path
import unittest
from unittest.mock import MagicMock, patch


SPEC = importlib.util.spec_from_file_location('report', Path(__file__).resolve().parent / 'report.py')
report = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(report)


def regressed_run(main):
    summary = {'cranpose-release': {'cpu_ms_per_frame': 24.0, 'cpu_mcycles_per_frame': 48.0},
               'cranpose': {'cpu_ms_per_frame': 27.0, 'cpu_mcycles_per_frame': 54.0}}
    return {
        'kind': 'nightly',
        'started_at': '2026-12-19T01:30:00+00:00',
        'device': {'ro.product.model': 'EVR-AL00'},
        'main': main,
        'release': 'v0.32.0',
        'subjects': [{'name': 'cranpose-release'}, {'name': 'cranpose'}],
        'scenarios': [{'scenario': 'gauntlet', 'starts': {'first': {'summary': summary}}}],
        'confirmed_regressions': {'gauntlet': {'first': ['cpu_mcycles_per_frame', 'cpu_ms_per_frame']}},
    }


def slower_board(main):
    def side(frame_ms, instructions_k):
        return {'frame_ms': frame_ms, 'instructions_k': instructions_k}

    return {
        'kind': 'esp32-release',
        'started_at': '2026-12-25T02:20:00+00:00',
        'device': {'ro.product.model': 'ES3C35P'},
        'main': main,
        'release': 'v0.32.0',
        'screens': [
            {'screen': 'demo', 'release': side([0.38, 0.38], [60, 60]), 'main': side([1.14, 1.16], [62, 62])},
            {'screen': 'moves', 'release': side([284.2, 284.3], [900, 900]), 'main': side([256.9, 257.1], [800, 800])},
        ],
        'confirmed_regressions': ['demo'],
    }


class Gh:
    """Stands in for every command the report runs; `open_numbers` are the open regression issues."""

    def __init__(self, open_numbers):
        self.open_numbers = open_numbers
        self.gh_calls = []

    def __call__(self, command, **_):
        result = MagicMock(returncode=0, stdout='')
        if command[0] == 'git':
            result.returncode = 1
        else:
            self.gh_calls.append(command)
            if command[:3] == ['gh', 'issue', 'list']:
                result.stdout = json.dumps([{'number': number} for number in self.open_numbers])
        return result

    def issue_commands(self, verb):
        return [call for call in self.gh_calls if call[1:3] == ['issue', verb]]


def report_night(open_numbers, main='a' * 40, run=regressed_run):
    with tempfile.TemporaryDirectory() as folder:
        run_file = Path(folder) / 'run.json'
        run_file.write_text(json.dumps(run(main)))
        gh = Gh(open_numbers)
        with patch.object(sys, 'argv', ['report.py', '--run', str(run_file)]), \
                patch.object(report.subprocess, 'run', gh):
            report.main()
    return gh


class ReportTest(unittest.TestCase):
    def test_a_night_comments_on_the_oldest_open_issue(self):
        gh = report_night([3239, 3209])
        self.assertEqual(gh.issue_commands('create'), [])
        comments = gh.issue_commands('comment')
        self.assertEqual(len(comments), 1)
        self.assertEqual(comments[0][3], '3209')
        self.assertIn('main (aaaaaaaaa)', comments[0][comments[0].index('--body') + 1])

    def test_the_first_night_without_an_open_issue_creates_one(self):
        gh = report_night([])
        self.assertEqual(gh.issue_commands('comment'), [])
        created = gh.issue_commands('create')
        self.assertEqual(len(created), 1)
        self.assertIn('--label', created[0])

    def test_a_board_reports_the_screens_that_main_draws_slower(self):
        gh = report_night([], run=slower_board)
        created = gh.issue_commands('create')[0]
        self.assertIn('in demo on ES3C35P', created[created.index('--title') + 1])
        body = created[created.index('--body') + 1]
        self.assertIn('| demo | 0.38 0.38 | 1.14 1.16 | +202.6% | 60K | 62K |', body)
        self.assertNotIn('moves', body)

    def test_a_night_without_a_regression_reports_nothing(self):
        with tempfile.TemporaryDirectory() as folder:
            run_file = Path(folder) / 'run.json'
            run_file.write_text(json.dumps({'confirmed_regressions': {}}))
            gh = Gh([3209])
            with patch.object(sys, 'argv', ['report.py', '--run', str(run_file)]), \
                    patch.object(report.subprocess, 'run', gh):
                report.main()
        self.assertEqual(gh.gh_calls, [])


if __name__ == '__main__':
    unittest.main()
