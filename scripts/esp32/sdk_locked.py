#!/usr/bin/env python3
"""Runs a command while it alone holds the lock on this user's ESP-IDF tools.

Every setup and every ESP-IDF build on a host share ~/.espressif, where embuild
installs ESP-IDF's Python environment with no lock of its own: two builds at
once, as the two boards' nightly jobs run, could replace each other's
packages. The build functions of board_run.py and setup.sh take the lock
themselves; flashing and measuring hold only a board's own lock. The lock
lives in the process that takes it; a command it runs, which may start
daemons such as sccache, inherits no descriptor of it, and a command run
under the lock that asks for it again goes on at once.

Usage: sdk_locked.py COMMAND [ARGS...]"""
import contextlib
import fcntl
import os
import subprocess
import sys
from pathlib import Path

# Set for the commands run under the lock.
HELD = 'CRANPOSE_SDK_LOCKED'


@contextlib.contextmanager
def sdk_lock():
    """Holds the lock on the ESP-IDF tools for the `with` block, unless a
    process this one runs under holds it."""
    if os.environ.get(HELD):
        yield
        return
    lock = Path.home() / '.espressif' / 'cranpose-sdk.lock'
    lock.parent.mkdir(parents=True, exist_ok=True)
    with lock.open('a') as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        os.environ[HELD] = '1'
        try:
            yield
        finally:
            del os.environ[HELD]


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    with sdk_lock():
        sys.exit(subprocess.run(sys.argv[1:], check=False).returncode)


if __name__ == '__main__':
    main()
