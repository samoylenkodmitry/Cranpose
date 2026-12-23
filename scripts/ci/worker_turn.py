"""Waits until a worker's command may run beside those of the other workers.

    worker_turn.py FD TICKET CI_WORK_FILE BESIDE_CI ALONE QUIET_SECS MAX_WAIT_SECS

FD is open on TICKET, a file of the caller in the queue's directory. The caller
keeps its place as long as FD stays open: this process locks the file through
FD and gives it the next number. The kernel frees the lock of a caller that dies.

A command runs once fewer commands with a lower number are left, running or
waiting, than may run at once: BESIDE_CI while a job of CI works on the host,
ALONE after QUIET_SECS without one. CI leaves its lock between two steps of a
job, and such a gap is no end of its work.
"""

import fcntl
import os
import pathlib
import sys
import time

POLL_SECS = 0.5


def is_locked(path, operation):
    """Whether another process holds a lock on the file that excludes this one."""
    with open(path) as file:
        try:
            fcntl.flock(file, operation | fcntl.LOCK_NB)
        except BlockingIOError:
            return True
    return False


def number(ticket):
    """Moves the ticket to the next number of its queue."""
    with open(ticket.parent / "last", "a+") as last:
        fcntl.flock(last, fcntl.LOCK_EX)
        last.seek(0)
        value = int(last.read() or 0) + 1
        last.truncate(0)
        last.write(str(value))
        last.flush()
        ticket.rename(ticket.parent / str(value))
    return value


def ahead(queue, own):
    """How many commands with a lower number are left. Removes those that ended."""
    count = 0
    for name in os.listdir(queue):
        if not name.isdigit() or int(name) >= own:
            continue
        try:
            if is_locked(queue / name, fcntl.LOCK_SH):
                count += 1
            else:
                (queue / name).unlink()
        except FileNotFoundError:
            pass
    return count


def main():
    fd, ticket, ci_work = int(sys.argv[1]), pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3])
    beside_ci, alone = int(sys.argv[4]), int(sys.argv[5])
    quiet_secs, max_wait_secs = float(sys.argv[6]), float(sys.argv[7])
    caller = os.getppid()
    fcntl.flock(fd, fcntl.LOCK_EX)
    own = number(ticket)
    start = ci_seen = time.monotonic()
    told = False
    # A caller that is killed leaves this process behind with its place.
    while os.getppid() == caller:
        now = time.monotonic()
        left = ahead(ticket.parent, own)
        if left < beside_ci:
            break
        if left < alone:
            if ci_work.exists() and is_locked(ci_work, fcntl.LOCK_EX):
                ci_seen = now
            elif now - ci_seen >= quiet_secs:
                break
        if now - start >= max_wait_secs:
            print(f"with_host_lock: gave up waiting for a turn after {now - start:.0f}s and starts anyway", flush=True)
            return
        if not told:
            print(f"with_host_lock: {left} commands of workers are ahead; waiting for a turn", flush=True)
            told = True
        time.sleep(POLL_SECS)
    if told:
        print(f"with_host_lock: took a turn after {time.monotonic() - start:.0f}s", flush=True)


main()
