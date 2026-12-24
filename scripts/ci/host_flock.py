import argparse
import contextlib
import errno
import math
import os
import sys
import time

DEFAULT_LOCK_FILE = "/tmp/cranpose-host-capacity.lock"
DEFAULT_TURNSTILE_FILE = "/tmp/cranpose-host-capacity.turnstile.lock"
DEFAULT_MAX_WAIT_SECS = 2700.0
DEFAULT_OVERDUE_SECS = 1200.0
POLL_SECS = 0.05


def acquire_fd(fd, operation, *, nonblocking=False, wait_seconds=None):
    import fcntl

    if wait_seconds is not None and (not math.isfinite(wait_seconds) or wait_seconds < 0):
        raise ValueError("wait duration must be finite and nonnegative")
    if not nonblocking and wait_seconds is None:
        fcntl.flock(fd, operation)
        return True
    deadline = time.monotonic() + (wait_seconds or 0.0)
    while True:
        try:
            fcntl.flock(fd, operation | fcntl.LOCK_NB)
            return True
        except OSError as error:
            if error.errno not in (errno.EACCES, errno.EAGAIN):
                raise
        remaining = deadline - time.monotonic()
        if nonblocking or remaining <= 0:
            return False
        time.sleep(min(POLL_SECS, remaining))


def overdue_seconds():
    """How long a job of a push goes ahead of a waiting measurement.

    The nightly names a shorter time for the hours from 1 to 5 UTC: pushes kept
    samarch-1 busy all through its night of 2026-12-23, so each of the robot
    suite's three waits took the whole 20 minutes. The hour counts when a wait
    begins, so a nightly that works into the day waits as long there as one that
    starts by day.
    """
    night = os.environ.get("CRANPOSE_HOST_LOCK_NIGHT_OVERDUE_SECS")
    if night and 1 <= time.gmtime().tm_hour < 5:
        return float(night)
    return float(os.environ.get("CRANPOSE_HOST_LOCK_OVERDUE_SECS") or DEFAULT_OVERDUE_SECS)


def wait_alone(turnstile, lock, lock_path, max_wait_seconds, parent=None):
    """Takes `lock` for a measurement; False when that took too long.

    Builds queue behind the turnstile, so a stream of them cannot starve the
    measurement. A job that goes first passes it, and while one works the
    measurement cannot get the lock: it lets the builds through beside that job.
    Once the measurement is overdue it stops them all. A step of CI works for 20
    minutes at most, so it then gets the lock within its 45 minutes.

    With `parent` the wait ends when that process does: this one has the
    turnstile from it and would keep it shut.
    """
    import fcntl

    began = time.monotonic()
    overdue_at = began + overdue_seconds()
    is_overdue = False
    with open(lock_path + ".first", "a") as first, open(lock_path + ".overdue", "a") as overdue:
        while parent is None or os.getppid() == parent:
            now = time.monotonic()
            if now < overdue_at and not acquire_fd(first.fileno(), fcntl.LOCK_EX, nonblocking=True):
                fcntl.flock(turnstile, fcntl.LOCK_UN)
            elif acquire_fd(turnstile, fcntl.LOCK_EX, nonblocking=True):
                if now >= overdue_at and not is_overdue:
                    is_overdue = True
                    fcntl.flock(overdue, fcntl.LOCK_EX)
                    print("host lock: the measurement is overdue; no other job goes ahead of it now", flush=True)
                if acquire_fd(lock, fcntl.LOCK_EX, nonblocking=True):
                    return True
            fcntl.flock(first, fcntl.LOCK_UN)
            if now >= began + max_wait_seconds:
                return False
            time.sleep(POLL_SECS)
    return False


def exclusive_lock(max_wait_seconds=None):
    """The machine alone: for a measurement."""
    return _capacity_lock("exclusive", max_wait_seconds)


def shared_lock(max_wait_seconds=None):
    """Beside builds, never beside a measurement: for work that takes cores."""
    return _capacity_lock("shared", max_wait_seconds)


@contextlib.contextmanager
def _capacity_lock(mode, max_wait_seconds):
    import fcntl

    lock_path = os.environ.get("CRANPOSE_HOST_LOCK_FILE") or DEFAULT_LOCK_FILE
    held = os.environ.get("CRANPOSE_HOST_LOCK_HELD")
    held_file = os.environ.get("CRANPOSE_HOST_LOCK_HELD_FILE")
    same_lock_file = not held_file or held_file == lock_path
    if same_lock_file and held in ("exclusive", mode):
        yield
        return
    if same_lock_file and held == "shared":
        raise RuntimeError("cannot take exclusive host lock inside a shared host lock")

    turnstile_path = (
        os.environ.get("CRANPOSE_HOST_LOCK_TURNSTILE_FILE") or DEFAULT_TURNSTILE_FILE
    )
    if max_wait_seconds is None:
        max_wait_seconds = float(
            os.environ.get("CRANPOSE_HOST_LOCK_MAX_WAIT_SECS", DEFAULT_MAX_WAIT_SECS)
        )
    began = time.monotonic()
    with open(lock_path, "a") as lock:
        with open(turnstile_path, "a") as turnstile:
            if mode == "exclusive":
                took = wait_alone(turnstile.fileno(), lock.fileno(), lock_path, max_wait_seconds)
            else:
                took = acquire_fd(turnstile.fileno(), fcntl.LOCK_EX, wait_seconds=max_wait_seconds)
        if took and mode == "shared":
            remaining = max(0.0, began + max_wait_seconds - time.monotonic())
            took = acquire_fd(lock.fileno(), fcntl.LOCK_SH, wait_seconds=remaining)
        if not took:
            raise TimeoutError(
                f"host lock: gave up waiting for {mode} lock {lock_path} after {max_wait_seconds:.0f}s"
            )
        os.environ["CRANPOSE_HOST_LOCK_HELD"] = mode
        os.environ["CRANPOSE_HOST_LOCK_HELD_FILE"] = lock_path
        try:
            yield
        finally:
            if held is None:
                os.environ.pop("CRANPOSE_HOST_LOCK_HELD", None)
            else:
                os.environ["CRANPOSE_HOST_LOCK_HELD"] = held
            if held_file is None:
                os.environ.pop("CRANPOSE_HOST_LOCK_HELD_FILE", None)
            else:
                os.environ["CRANPOSE_HOST_LOCK_HELD_FILE"] = held_file


def main():
    import fcntl

    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("-s", action="store_true")
    mode.add_argument("-x", action="store_true")
    parser.add_argument("-n", action="store_true")
    parser.add_argument("-w", type=float)
    parser.add_argument("--measurement", nargs=3, metavar=("TURNSTILE_FD", "LOCK_FILE", "PARENT_PID"))
    parser.add_argument("fd", type=int)
    args = parser.parse_args()
    if args.w is not None and (not math.isfinite(args.w) or args.w < 0):
        parser.error("wait duration must be finite and nonnegative")
    if args.measurement:
        turnstile, lock_path, parent = args.measurement
        return 0 if wait_alone(int(turnstile), args.fd, lock_path, args.w, int(parent)) else 1
    operation = fcntl.LOCK_SH if args.s else fcntl.LOCK_EX
    return 0 if acquire_fd(args.fd, operation, nonblocking=args.n, wait_seconds=args.w) else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ImportError) as error:
        print(f"host lock: {error}", file=sys.stderr)
        sys.exit(2)
