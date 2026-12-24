#!/usr/bin/env python3
"""Usage: worker_slot.py FD TICKET QUEUE SLOTS

Waits until fewer than SLOTS of the commands that came earlier are left.

The caller holds the file TICKET open as FD. This script locks it and gives it
the next number in the folder QUEUE. The lock belongs to the open file, so the
caller keeps its place after this script ends, until it closes FD or dies. If
the caller dies in the line, this script leaves the place when its turn comes.
"""
import fcntl
import os
from pathlib import Path
import sys
import time

SAY_EVERY_SECS = float(os.environ.get("CRANPOSE_WORKER_SLOT_SAY_SECS", "60"))


def numbers(queue):
    return sorted(int(entry.name) for entry in queue.iterdir() if entry.name.isdigit())


def folders_of_older(queue, number):
    """Where the commands work that came before that number and still live."""
    folders = []
    for older in numbers(queue):
        if older >= number:
            break
        ticket = queue / str(older)
        with ticket.open() as file:
            try:
                fcntl.flock(file, fcntl.LOCK_SH | fcntl.LOCK_NB)
                ticket.unlink()
            except BlockingIOError:
                folders.append(file.read())
    return folders


def main():
    fd, ticket, queue, slots = int(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]), int(sys.argv[4])
    began, said = time.monotonic(), None
    queue.mkdir(exist_ok=True)
    with (queue / "gate").open("w") as gate:
        fcntl.flock(gate, fcntl.LOCK_EX)
        fcntl.flock(fd, fcntl.LOCK_EX)
        os.write(fd, os.getcwd().encode())
        number = max(numbers(queue), default=0) + 1
        ticket.rename(queue / str(number))
        while True:
            older = folders_of_older(queue, number)
            fcntl.flock(gate, fcntl.LOCK_UN)
            now = time.monotonic()
            if len(older) < slots:
                break
            if said is None or now - said >= SAY_EVERY_SECS:
                said = now
                print(f"worker slot: waits since {now - began:.0f}s for one of {slots}, {len(older) - slots} ahead in"
                      f" line; at work: {', '.join(older[:slots])}", file=sys.stderr, flush=True)
            time.sleep(1)
            fcntl.flock(gate, fcntl.LOCK_EX)
    if said is not None:
        print(f"worker slot: took one after {now - began:.0f}s", file=sys.stderr, flush=True)


if __name__ == "__main__":
    main()
