#!/usr/bin/env python3
"""Compares two installed builds scenario by scenario, as briefly as the
evidence allows.

Each scenario runs in pairs of legs, A B then B A, measured from outside the
app as `measure.py` measures (SurfaceFlinger frames, /proc CPU, memory). From
the second pair on, after every pair, each deciding metric is settled one of
two ways:
- same: the medians differ by under half the metric's threshold and neither
  build's own range is as wide as the threshold;
- different: the two builds' ranges do not overlap and their medians differ
  by at least the threshold times three with two legs a side, two with three,
  one with four or more. Separate ranges happen by chance a third of the time
  with two legs a side and a thirty-fifth with four, and launch-to-launch
  noise on the Huawei Mate 20 X is about 3% of a heavy scene's frame rate,
  so only a large difference settles early.

The CPU a frame costs is judged in cycles where the phone tells them for both
builds: at a lower clock the same work takes more milliseconds. A rise of the
milliseconds is then a loss only where the phone did not raise its clock in
time, so that every leg of B showed fewer frames than every leg of A.

The scenario stops once every deciding metric is settled. After
`--max-pairs` pairs, a metric whose medians differ by under half the
threshold is the same whatever its spread; anything else still open is
inconclusive.
Every leg is one launch measured from its start command for `--run` seconds,
the same span for both builds. In each pair every build starts twice: first
with its data cleared, as its install leaves it, then a second time. The two
starts are judged apart, and the scenario stops once both are settled. Each
leg keeps the frames of every second from its launch.

Writes `ab.json` in the dashboard's run format: device, subjects, every leg,
and per start the per-subject medians and per-metric verdicts.
"""

import argparse
import json
import statistics
import subprocess
import time
from datetime import datetime, timezone
from pathlib import Path

from browser import FIRST_FRAME_READER_VERSION
from first_content import REMOTE_WATCH, date_first_frames, stage_watch
from measure import (APPS, load_extras, PRESENT_CLOCK_VERSION, REMOTE_MALI_CYCLES, REMOTE_WINDOW, STARTS, AppTarget, Device,
                     device_lock, figure, measure_run, memory_mb, stage_sampler)

# Metric: (threshold, whether the threshold is relative, whether more is better).
DECIDING = {
    'fps': (0.03, True, True),
    'cpu_mcycles_per_frame': (0.03, True, False),
    'cpu_ms_per_frame': (0.03, True, False),
    'desired_to_present_p50_ms': (2.0, False, False),
}
REPORTED = ['first_frame_s', 'blank_s', 'janky_pct', 'interval_p99_ms', 'cpu_cores', 'cpu_mhz', 'gpu_mhz', 'ram_mb', 'gpu_ram_mb']


def metric_values(legs, subject, metric, start):
    return [leg[metric] for leg in legs
            if leg['subject'] == subject and leg['start'] == start and leg.get(metric) is not None]


def verdict(a_values, b_values, threshold, relative, higher_is_better, last):
    """'same', 'better' or 'worse' for B against A, or None while open."""
    legs = min(len(a_values), len(b_values))
    if legs < 2:
        return None
    a_median, b_median = statistics.median(a_values), statistics.median(b_values)
    scale = abs(a_median) if relative else 1.0
    if scale == 0.0:
        return None
    effect = (b_median - a_median) / scale
    spread = max(max(a_values) - min(a_values), max(b_values) - min(b_values)) / scale
    separated = max(a_values) < min(b_values) or max(b_values) < min(a_values)
    if abs(effect) < threshold / 2 and (spread < threshold or last):
        return 'same'
    if separated and abs(effect) >= threshold * max(1, 5 - legs):
        return 'better' if (effect > 0) == higher_is_better else 'worse'
    return None


def leg_record(run, subject, order, start, attempt=1):
    return {
        'subject': subject,
        'order': order,
        # The app's first start after its data was cleared, or its second.
        'start': start,
        'attempt': attempt,
        'fps': run['fps'],
        'frames': run['frames'],
        'run_s': run['run_s'],
        'first_frame_s': run['first_frame_s'],
        # What put the presents on the launch's clock (`measure.clock_offset`).
        'clock_offset_s': run['clock_offset_s'],
        'clock_offset_spread_s': run['clock_offset_spread_s'],
        # What `am start -W` reported, in milliseconds: TotalTime, from the
        # start command to the window the system counts as drawn, and
        # WaitTime, the command's own wait. A first frame far past them was
        # the app's to draw.
        'launch': {key: run['launch'][key] for key in ('TotalTime', 'WaitTime') if key in run['launch']},
        # When each frame was presented, in milliseconds since the launch.
        'frame_ms': run['frame_ms'],
        'fps_by_second': run['fps_by_second'],
        'first_poll_full': run['first_poll_full'],
        'janky_pct': run['janky_pct'],
        'interval_p99_ms': run['interval_p99_ms'],
        'cpu_ms_per_frame': run['cpu_ms_per_frame'],
        # The same time in million cycles, in all and over the run by the cores
        # that share a clock, and the share of the time whose clock the kernel
        # told (`measure.cpu_cycles`).
        'cpu_mcycles_per_frame': run.get('cpu_mcycles_per_frame'),
        'cpu_mcycles_by_cores': run.get('cpu_mcycles_by_cores'),
        'cpu_clock_told': run.get('cpu_clock_told'),
        # The cores the app's processes kept busy, on average over the run.
        'cpu_cores': run['cpu_cores'],
        'gpu_mcycles_per_frame': run.get('gpu_mcycles_per_frame'),
        'cpu_mhz': run.get('cpu_big_mhz'),
        'gpu_mhz': run.get('gpu_mhz'),
        'desired_to_present_p50_ms': run.get('desired_to_present_p50_ms'),
        **memory_mb(run['memory']),
        'throttled': run['throttled'],
        'temperature_before': run['temperature_before'],
        'temperature_after': run['temperature_after'],
        # Whether an accessibility service was bound, for which an app builds
        # its accessibility tree (`measure.accessibility_bound`).
        'accessibility_before': run['accessibility_before'],
        'accessibility_after': run['accessibility_after'],
        # The run at each of the sampler's intervals.
        'samples': run['samples'],
        **page_fields(run.get('page'), attempt),
    }


def page_fields(page, attempt):
    """A page's leg: what the page said of itself, and whether it was
    disturbed: its page was hidden, or the browser stopped its frames for good
    (`BrowserServer.page_record`). A page stalled again at a second attempt is
    measured as it drew: that is what it does to its browser."""
    return {'page': page, 'disturbed': page['hidden'] or (page['stalled'] and attempt == 1)} if page else {}


def summarize(legs, subjects, metrics, start):
    """Per subject: the median of every metric over its undisturbed legs of
    `start`; a disturbed leg stays in the run, marked."""
    undisturbed = [leg for leg in legs if not leg.get('disturbed')]
    return {
        subject: {metric: statistics.median(values) for metric in metrics
                  if (values := metric_values(undisturbed, subject, metric, start))}
        for subject in subjects
    }


def verdicts(legs, subjects, start, last):
    """Per deciding metric, B's verdict against A over the legs of `start`. The
    CPU has one of its two metrics: cycles where every leg has them, else
    milliseconds. Beside cycles, milliseconds count only as the loss that took
    frames."""
    a_values, b_values = ({metric: metric_values(legs, subject, metric, start) for metric in DECIDING}
                          for subject in subjects)
    judged = {metric: verdict(a_values[metric], b_values[metric], *rule, last) for metric, rule in DECIDING.items()}
    if any(len(values['cpu_mcycles_per_frame']) < max(1, len(values['cpu_ms_per_frame']))
           for values in (a_values, b_values)):
        del judged['cpu_mcycles_per_frame']
    elif judged['cpu_ms_per_frame'] != 'worse' or max(b_values['fps']) >= min(a_values['fps']):
        del judged['cpu_ms_per_frame']
    return judged


def compare_scenario(device, scenario, subjects, args, watched):
    legs, judged = [], {}
    for pair in range(args.max_pairs):
        order = subjects if pair % 2 == 0 else subjects[::-1]
        for subject in order:
            AppTarget(subject).reset(device)
            for start in STARTS:
                run = measure_run(device, subject, scenario, args, args.output)
                legs.append(leg_record(run, subject, len(legs), start))
                print(f'{scenario:10} {subject:16} {start:6} fps {run["fps"]:5.1f} '
                      f'cpu/f {figure(run["cpu_ms_per_frame"], "5.2f")} ms '
                      f'{figure(run.get("cpu_mcycles_per_frame"), "5.2f")} Mcycles '
                      f'present {run.get("desired_to_present_p50_ms") or 0:5.1f}', flush=True)
        judged = {start: verdicts(legs, subjects, start, pair == args.max_pairs - 1) for start in STARTS}
        if all(value is not None for start in STARTS for value in judged[start].values()):
            break
    contents = {subject: date_first_frames(device, AppTarget(subject), scenario, args,
                                           [leg for leg in legs if leg['subject'] == subject])
                for subject in subjects} if watched else {}
    return {
        'scenario': scenario,
        'extras': load_extras(scenario, args),
        'legs': legs,
        'first_content': contents,
        'starts': {
            start: {
                'summary': summarize(legs, subjects, [*DECIDING, *REPORTED], start),
                'verdicts': {metric: value or 'inconclusive' for metric, value in judged[start].items()},
            }
            for start in STARTS
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--output', required=True, type=Path)
    parser.add_argument('--a', default='cranpose-release', choices=sorted(APPS))
    parser.add_argument('--b', default='cranpose', choices=sorted(APPS))
    parser.add_argument('--label-a', default='', help='version or commit of A, recorded with the run')
    parser.add_argument('--label-b', default='', help='version or commit of B, recorded with the run')
    parser.add_argument('--scenarios', default='gauntlet')
    parser.add_argument('--run', type=float, default=10.0,
                        help='seconds each leg is measured for, from its start command')
    parser.add_argument('--max-pairs', type=int, default=4)
    parser.add_argument('--interval', type=float, default=0.5)
    parser.add_argument('--clock-ticks', type=int, default=100)
    parser.add_argument('--extra', default='', help='more `am start` extras')
    args = parser.parse_args()
    with device_lock(args.serial):
        compare_builds(args)


def compare_builds(args):
    """Runs the whole comparison: the caller holds the device lock."""
    args.load, args.screenshots = 'heavy', False
    args.started = time.monotonic()
    args.output.mkdir(parents=True, exist_ok=True)
    device = Device(args.serial)
    subjects = [args.a, args.b]
    # `adb install` leaves an app's Java to the interpreter, which verifies
    # classes as the first activity starts (17 ms on the Mi TV stick), and a
    # package installed earlier may be compiled: both builds start compiled.
    for app in subjects:
        device.compile_ahead(app)
    stage_sampler(device)
    watched = stage_watch(device)
    scenarios = args.scenarios.split(',')
    run = {
        'kind': 'ab',
        'started_at': datetime.now(timezone.utc).isoformat(timespec='seconds'),
        'device': {key: device.shell('getprop', key).strip() for key in
                   ['ro.product.model', 'ro.build.version.release', 'ro.hardware']},
        'subjects': [{'name': name, 'package': APPS[name]['package'], 'label': label}
                     for name, label in ((args.a, args.label_a), (args.b, args.label_b))],
        'protocol': {'run_s': args.run, 'starts': list(STARTS), 'max_pairs': args.max_pairs,
                     'present_clock': PRESENT_CLOCK_VERSION, 'written_back': True,
                     **({'first_frame_reader': FIRST_FRAME_READER_VERSION} if watched else {}),
                     'deciding': {metric: rule[0] for metric, rule in DECIDING.items()}},
        'scenarios': [],
    }
    sizes = {app: size for app in subjects if (size := device.apk_bytes(app)) is not None}
    for scenario in scenarios:
        measured = compare_scenario(device, scenario, subjects, args, watched)
        run['scenarios'].append({**measured, 'app_bytes': sizes})
        (args.output / 'ab.json').write_text(json.dumps(run, indent=1))
    run['duration_s'] = round(time.monotonic() - args.started)
    (args.output / 'ab.json').write_text(json.dumps(run, indent=1))
    for scenario in run['scenarios']:
        for start, judged in scenario['starts'].items():
            print('VERDICT', scenario['scenario'], start, len(scenario['legs']), 'legs',
                  json.dumps(judged['verdicts']))
    print('DURATION', run['duration_s'], 's')
    subprocess.run(['adb', '-s', args.serial, 'shell', 'rm', '-f', REMOTE_WINDOW, REMOTE_MALI_CYCLES,
                    REMOTE_WATCH], check=False)


if __name__ == '__main__':
    main()
