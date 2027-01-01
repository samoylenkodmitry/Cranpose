import json
import sys
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest.mock import MagicMock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import drift  # noqa: E402
import report  # noqa: E402

PROTOCOL = {'run_s': 10.0, 'first_frame_reader': 5, 'rounds': 1}


def nights(values, metric='ram_mb', protocol=PROTOCOL, ends_days_ago=0):
    """One published run a night with these values of main, the last one `ends_days_ago`."""
    last = datetime.now(timezone.utc) - timedelta(days=ends_days_ago, hours=1)
    return [{
        'kind': 'frameworks', 'device': 'EVR-AL00', 'main': f'{night:09x}' + 31 * '0', 'protocol': protocol,
        'started_at': (last - timedelta(days=len(values) - 1 - night)).isoformat(),
        'scenarios': {'gauntlet': {'starts': {'first': {'summary': {'cranpose': {metric: value}}}}}},
    } for night, value in enumerate(values)]


def reported(runs):
    """The text that the check of these runs sends to the regression issue, or None."""
    sent = []

    def gh(command, **_):
        if command[:3] == ['gh', 'issue', 'create']:
            sent.append(command[command.index('--body') + 1])
        return MagicMock(returncode=0, stdout=json.dumps([]))

    with patch.object(sys, 'argv', ['drift.py']), patch.object(drift, 'published_runs', lambda: runs), \
            patch.object(report.subprocess, 'run', gh):
        drift.main()
    return sent[0] if sent else None


class DriftTest(unittest.TestCase):
    def test_a_slow_rise_is_named_with_the_commits_between(self):
        text = reported(nights([100] * 6 + [104, 107, 109] + [112] * 5))
        self.assertIn('| EVR-AL00 | gauntlet | first start after install | MB RAM | 100 | 112 | '
                      '[+12%](https://github.com/samoylenkodmitry/Cranpose/compare/000000004...00000000d) |', text)

    def test_fewer_frames_a_second_are_a_loss(self):
        self.assertIn('| fps | 60 | 50 |', reported(nights([60] * 6 + [50] * 5, metric='fps')))
        self.assertIsNone(reported(nights([50] * 6 + [60] * 5, metric='fps')))

    def test_a_loss_that_stays_is_named_once(self):
        self.assertIsNone(reported(nights([100] * 6 + [112] * 6)))

    def test_a_loss_that_grows_is_named_again(self):
        self.assertIn('| 100 | 123 |', reported(nights([100] * 6 + [112] * 8 + [123] * 5)))

    def test_one_good_night_among_the_last_ones_keeps_a_noisy_metric_out(self):
        self.assertIsNone(reported(nights([100] * 6 + [130, 130, 104, 130, 130])))

    def test_a_new_reader_starts_a_new_history(self):
        earlier = nights([100] * 9, protocol={**PROTOCOL, 'first_frame_reader': 4}, ends_days_ago=5)
        self.assertIsNone(reported(earlier + nights([140] * 5)))

    def test_another_count_of_repetitions_keeps_the_history(self):
        earlier = nights([100] * 9, protocol={**PROTOCOL, 'rounds': 2}, ends_days_ago=5)
        self.assertIsNotNone(reported(earlier + nights([140] * 5)))

    def test_a_device_without_a_run_in_the_last_day_is_left_out(self):
        self.assertIsNone(reported(nights([100] * 6 + [112] * 5, ends_days_ago=2)))


if __name__ == '__main__':
    unittest.main()
