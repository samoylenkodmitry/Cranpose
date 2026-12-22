#!/usr/bin/env python3
"""usage: in_parallel.py [--jobs N] < COMMANDS
Runs each line of standard input as a shell command, at most N at once, and
prints how long each took. The output of a command shows when it failed.
Exits 1, naming each command that failed, when any failed."""

import argparse
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor, as_completed


def run(command):
    started = time.monotonic()
    done = subprocess.run(['bash', '-c', command], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True, errors='replace')
    return command, done.returncode, done.stdout, time.monotonic() - started


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--jobs', type=int, default=6)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error('--jobs takes a count of one or more')
    commands = [line.strip() for line in sys.stdin if line.strip()]
    if not commands:
        parser.error('no command on standard input')
    failed = []
    with ThreadPoolExecutor(args.jobs) as pool:
        for finished in as_completed([pool.submit(run, command) for command in commands]):
            command, status, output, seconds = finished.result()
            print(f"{'ok  ' if status == 0 else 'FAIL'} {seconds:6.1f} s  {command}", flush=True)
            if status != 0:
                failed.append(command)
                print(output, flush=True)
    if failed:
        print(f'{len(failed)} of {len(commands)} failed:', *(f'  {command}' for command in failed), sep='\n',
              file=sys.stderr)
        sys.exit(1)


if __name__ == '__main__':
    main()
