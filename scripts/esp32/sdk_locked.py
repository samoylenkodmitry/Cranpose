#!/usr/bin/env python3
"""Runs a command while it alone holds the lock on this user's ESP-IDF tools.

Every setup and every ESP-IDF build on a host share ~/.espressif, where embuild
installs ESP-IDF's Python environment with no lock of its own: two builds at
once, as the two boards' nightly jobs run, could replace each other's
packages. The lock lives in this process; the command, which may start
daemons such as sccache, inherits no descriptor of it.

Usage: sdk_locked.py COMMAND [ARGS...]"""
import fcntl
import subprocess
import sys
from pathlib import Path


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    lock = Path.home() / '.espressif' / 'cranpose-sdk.lock'
    lock.parent.mkdir(parents=True, exist_ok=True)
    with lock.open('a') as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        sys.exit(subprocess.run(sys.argv[1:], check=False).returncode)


if __name__ == '__main__':
    main()
