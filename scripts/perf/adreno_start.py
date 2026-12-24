#!/usr/bin/env python3
"""Starts Cranpose once on the Adreno tablet, with its data cleared.

The Mate and the Stick have Mali GPUs. Adreno's driver refuses some modules that
Mali's takes (#3601), and wgpu then loses the device. One start shows that. It
counts the frames shown, the devices lost and the shaders that the driver could
not link. A lost device, an app that is gone or no frame fails the step. A
tablet that is not connected gives a warning.
"""

import argparse
import os
import re
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / 'benchmarks/compose-vs-cranpose'))
sys.path.insert(0, str(REPO / 'scripts'))
from android_robot_device import device_lock  # noqa: E402
from measure import APPS, Device, app_layer, launch  # noqa: E402

APP = 'cranpose'
# What the app logs once for each loss: a new device, or none.
LOST = re.compile(r'\[gpu-device\] (opened a new device after|no new device after|the device keeps)')


def connected(serial):
    listed = subprocess.run(['adb', 'devices'], capture_output=True, text=True, timeout=60, check=True).stdout
    return f'{serial}\tdevice' in listed.splitlines()


def shown_frames(device):
    """The frames in the display's history of the app's layer, its last 128."""
    try:
        layer = app_layer(device, APP)
    except ValueError:
        return 0
    rows = [line.split() for line in device.shell('dumpsys', 'SurfaceFlinger', '--latency', layer).splitlines()]
    return sum(len(row) == 3 and 0 < int(row[1]) < 1 << 62 for row in rows)


def first_start(device, apk, span_s):
    """What one first start of `apk` showed after `span_s` seconds."""
    package = APPS[APP]['package']
    device.install(APP, apk)
    device.clear(package)
    _, pid = launch(device, APP, 'gauntlet', ('--ei', 'tier', '3'))
    time.sleep(span_s)
    log = device.adb('logcat', '-d')
    result = {
        'frames': shown_frames(device),
        'lost': sum(bool(LOST.search(line)) for line in log.splitlines() if f' {pid} ' in line),
        'unlinked': log.count('Failed to link shaders'),
        'alive': str(pid) in device.shell('pidof', package, check=False).split(),
    }
    device.shell('am', 'force-stop', package)
    return result


def report(line):
    print(line, flush=True)
    summary = os.environ.get('GITHUB_STEP_SUMMARY')
    if summary:
        with open(summary, 'a') as out:
            out.write(line + '\n')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--serial', required=True)
    parser.add_argument('--apk', required=True, type=Path)
    parser.add_argument('--span', type=float, default=5, help='seconds from the start to the count')
    args = parser.parse_args()
    if not connected(args.serial):
        print(f'::warning title=Adreno start::the tablet {args.serial} is not connected')
        report(f'Adreno start: not run, the tablet {args.serial} is not connected')
        return 0
    with device_lock(args.serial):
        result = first_start(Device(args.serial), args.apk, args.span)
    good = result['alive'] and result['frames'] > 0 and result['lost'] == 0
    report(f'Adreno start: {"good" if good else "FAILED"}, frames shown {result["frames"]}, '
           f'devices lost {result["lost"]}, shaders not linked {result["unlinked"]}, '
           f'the app {"runs" if result["alive"] else "is gone"}')
    return 0 if good else 1


if __name__ == '__main__':
    sys.exit(main())
