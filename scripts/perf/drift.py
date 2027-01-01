#!/usr/bin/env python3
"""Reports metrics of main that slowly fell behind its own best nights.

The nightly compares main with the last release, so a loss of a little in each
release never shows there. This reads the published nights of each kind and
device that measured main in the last day. A metric lies `steps` behind when
each of its last `NIGHTS` nights lies that many times `LIMIT` behind the best
median of `NIGHTS` nights in a row, among the last `WINDOW` ones. The night on
which the steps grow reports the metric, so a loss that stays is named once.
Nights that read their values in another way (`protocol`) do not compare: a
new reader starts a new history. The report goes to the open regression issue, as `report.py`
sends its own.
Usage: drift.py (with GH_TOKEN set, after the night's runs were published)
"""

import argparse
import statistics
from datetime import datetime, timedelta, timezone

from publish import published_runs
from report import STARTS, send

SUBJECT = 'cranpose'
NIGHTS = 5
WINDOW = 60
LIMIT = 0.10
METRICS = {'fps': 'fps', 'first_frame_s': 's to the first frame', 'desired_to_present_p50_ms': 'ms to screen',
           'cpu_mcycles_per_frame': 'million CPU cycles/frame',
           'cpu_minstructions_per_frame': 'million instructions/frame', 'cpu_ms_per_frame': 'ms CPU/frame',
           'gpu_ms_per_frame': 'ms GPU/frame', 'ram_mb': 'MB RAM', 'gpu_ram_mb': 'MB GPU memory'}
MORE_IS_BETTER = {'fps'}
# These keys of a protocol say how often a launch is measured and when it is
# repeated. The others say how it is read.
REPETITION = {'deciding', 'max_idle_other_cores', 'max_idle_wait_s', 'max_other_cores', 'max_pairs', 'rounds', 'starts'}


def reading(run):
    """How the run read its values. The first nights name no protocol."""
    return {key: value for key, value in run.get('protocol', {}).items() if key not in REPETITION}


def histories(nights):
    """Per scenario, start and metric, main's (value, commit) night by night,
    of the nights read as the newest one was. Of two runs on one day the last
    counts."""
    found = {}
    for run in nights:
        if reading(run) != reading(nights[-1]):
            continue
        for scenario, measured in run['scenarios'].items():
            for start, judged in (measured.get('starts') or {}).items():
                for metric, value in (judged['summary'].get(SUBJECT) or {}).items():
                    if metric in METRICS and value:
                        found.setdefault((scenario, start, metric), {})[run['started_at'][:10]] = (value, run['main'])
    return {key: list(days.values())[-WINDOW:] for key, days in found.items()}


def spans(nights):
    """The median and the last commit of each `NIGHTS` nights in a row."""
    return [(statistics.median(value for value, _ in span), span[-1][1])
            for end in range(NIGHTS, len(nights) + 1) if (span := nights[end - NIGHTS:end])]


def best_span(metric, nights):
    return (max if metric in MORE_IS_BETTER else min)(spans(nights), key=lambda span: span[0])


def steps(metric, nights):
    """How many times `LIMIT` the last `NIGHTS` nights all lie behind the best ones."""
    if len(nights) < 2 * NIGHTS:
        return 0
    best, _ = best_span(metric, nights)
    worse_by = [best / value - 1 if metric in MORE_IS_BETTER else value / best - 1 for value, _ in nights[-NIGHTS:]]
    return max(0, int(min(worse_by) / LIMIT))


def fell_behind(nights):
    """Per scenario, start and metric, the best nights and the last ones of
    each metric whose loss grew by a step on the last night."""
    found = {}
    for key, history in histories(nights).items():
        metric = key[2]
        before = (steps(metric, history[:end]) for end in range(len(history)))
        if steps(metric, history) > max(before, default=0):
            found[key] = (best_span(metric, history), spans(history)[-1])
    return found


def measured_since(runs, moment):
    """The runs of main, by start, of each kind and device that has one since `moment`."""
    groups = {}
    for run in sorted(runs, key=lambda run: run['started_at']):
        if run.get('main'):
            groups.setdefault((run['kind'], run['device']), []).append(run)
    return {key: nights for key, nights in groups.items()
            if datetime.fromisoformat(nights[-1]['started_at']) >= moment}


def rows(device, found):
    for (scenario, start, metric), ((best, since), (now, main)) in sorted(found.items()):
        yield (f'| {device} | {scenario} | {STARTS.get(start, start)} | {METRICS[metric]} | {best:.3g} | {now:.3g} | '
               f'[{(now - best) / best:+.0%}]'
               f'(https://github.com/samoylenkodmitry/Cranpose/compare/{since[:9]}...{main[:9]}) |')


def main():
    argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter).parse_args()
    yesterday = datetime.now(timezone.utc) - timedelta(days=1)
    table = [row for (_, device), nights in measured_since(published_runs(), yesterday).items()
             for row in rows(device, fell_behind(nights))]
    if not table:
        print('no metric fell further behind its best nights')
        return
    send('Nightly: main fell behind its best nights', '\n'.join([
        f'Main fell behind its own best nights, by at least {LIMIT:.0%} on each of the last {NIGHTS} nights. '
        f'Each value is the median of {NIGHTS} nights. Each link holds the commits between them.',
        '',
        '| device | scenario | start | metric | best nights | last nights | change |',
        '|---|---|---|---|---|---|---|', *table]))


if __name__ == '__main__':
    main()
