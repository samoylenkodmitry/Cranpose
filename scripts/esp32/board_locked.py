#!/usr/bin/env python3
"""Runs a command while it holds the lock of the board on PORT, the lock that
board_run.py, board_ab.py and the nightly hold through each flash and
measurement: a flash from a recipe waits for a measurement of the board to
end, and a measurement for the flash.

Usage: board_locked.py PORT COMMAND [ARGS...]"""
import subprocess
import sys

from board_run import board_lock


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    with board_lock(sys.argv[1]):
        sys.exit(subprocess.run(sys.argv[2:], check=False).returncode)


if __name__ == "__main__":
    main()
