from __future__ import annotations

import argparse
import contextlib
import errno
import math
import os
import signal
import subprocess
import sys
import time

DEFAULT_LOCK_FILE = "/tmp/cranpose-host-capacity.lock"
DEFAULT_TURNSTILE_FILE = "/tmp/cranpose-host-capacity.turnstile.lock"
DEFAULT_MAX_WAIT_SECS = 2700.0


def set_cloexec(fd: int) -> None:
    import fcntl

    flags = fcntl.fcntl(fd, fcntl.F_GETFD)
    fcntl.fcntl(fd, fcntl.F_SETFD, flags | fcntl.FD_CLOEXEC)


def open_lock_fd(path: str) -> int:
    flags = os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_CLOEXEC", 0)
    fd = os.open(path, flags, 0o666)
    try:
        set_cloexec(fd)
    except BaseException:
        os.close(fd)
        raise
    return fd


def close_quietly(fd: int | None) -> None:
    if fd is not None:
        os.close(fd)


def format_wait_seconds(wait_seconds: float) -> str:
    return f"{wait_seconds:g}"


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
        time.sleep(min(0.05, remaining))


@contextlib.contextmanager
def exclusive_lock(max_wait_seconds=None):
    import fcntl

    lock_path = os.environ.get("CRANPOSE_HOST_LOCK_FILE") or DEFAULT_LOCK_FILE
    held = os.environ.get("CRANPOSE_HOST_LOCK_HELD")
    held_file = os.environ.get("CRANPOSE_HOST_LOCK_HELD_FILE")
    same_lock_file = not held_file or held_file == lock_path
    if same_lock_file and held == "exclusive":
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
    deadline = time.monotonic() + max_wait_seconds

    turnstile_fd = open_lock_fd(turnstile_path)
    lock_fd: int | None = None
    try:
        remaining = max(0.0, deadline - time.monotonic())
        if not acquire_fd(turnstile_fd, fcntl.LOCK_EX, wait_seconds=remaining):
            raise TimeoutError(
                f"host lock: gave up waiting for turnstile {turnstile_path} after {max_wait_seconds:.0f}s"
            )
        lock_fd = open_lock_fd(lock_path)
        remaining = max(0.0, deadline - time.monotonic())
        if not acquire_fd(lock_fd, fcntl.LOCK_EX, wait_seconds=remaining):
            raise TimeoutError(
                f"host lock: gave up waiting for exclusive lock {lock_path} after {max_wait_seconds:.0f}s"
            )
    except BaseException:
        close_quietly(lock_fd)
        close_quietly(turnstile_fd)
        raise

    # Release the turnstile once the exclusive lock is held so waiting readers
    # queue on the capacity lock and pass when this leg releases it.
    close_quietly(turnstile_fd)
    os.environ["CRANPOSE_HOST_LOCK_HELD"] = "exclusive"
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
        close_quietly(lock_fd)


def spawn_locked_command(command: list[str]) -> int:
    try:
        proc = subprocess.Popen(command, close_fds=True)
    except FileNotFoundError as error:
        print(f"with_host_lock: {error}", file=sys.stderr, flush=True)
        return 127
    except PermissionError as error:
        print(f"with_host_lock: {error}", file=sys.stderr, flush=True)
        return 126

    forwarded = 0

    def forward(signum: int, _frame: object) -> None:
        nonlocal forwarded
        forwarded = signum
        if proc.poll() is None:
            try:
                proc.send_signal(signum)
            except ProcessLookupError:
                pass

    prev_term = signal.signal(signal.SIGTERM, forward)
    prev_int = signal.signal(signal.SIGINT, forward)
    try:
        rc = proc.wait()
    finally:
        signal.signal(signal.SIGTERM, prev_term)
        signal.signal(signal.SIGINT, prev_int)

    if rc < 0:
        return 128 + (-rc)
    if forwarded and rc == 0:
        return 128 + forwarded
    return rc


def run_locked(argv: list[str], command: list[str]) -> int:
    import fcntl

    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("-s", action="store_true")
    mode.add_argument("-x", action="store_true")
    parser.add_argument("-n", action="store_true")
    parser.add_argument("-w", type=float)
    parser.add_argument("--turnstile")
    parser.add_argument("--label")
    parser.add_argument("--fail-on-timeout", action="store_true")
    parser.add_argument("lock_file")
    args = parser.parse_args(argv)
    if args.w is not None and (not math.isfinite(args.w) or args.w < 0):
        parser.error("wait duration must be finite and nonnegative")
    if not command:
        parser.error("missing command after --")

    operation = fcntl.LOCK_SH if args.s else fcntl.LOCK_EX
    mode_name = "shared" if args.s else "exclusive"
    label = args.label or f"the {mode_name} lock on {args.lock_file}"
    turnstile_fd: int | None = None
    lock_fd: int | None = None
    try:
        if args.turnstile:
            turnstile_fd = open_lock_fd(args.turnstile)
            acquire_fd(turnstile_fd, fcntl.LOCK_EX)
            if args.s:
                close_quietly(turnstile_fd)
                turnstile_fd = None

        lock_fd = open_lock_fd(args.lock_file)
        if acquire_fd(lock_fd, operation, nonblocking=True):
            print(f"host lock: took {label} immediately", flush=True)
        elif args.n:
            return 1
        else:
            print(f"host lock: busy -- waiting for {label}...", flush=True)
            started = time.monotonic()
            if acquire_fd(lock_fd, operation, wait_seconds=args.w):
                elapsed = int(time.monotonic() - started)
                print(f"host lock: took {label} after {elapsed}s", flush=True)
            else:
                close_quietly(lock_fd)
                lock_fd = None
                close_quietly(turnstile_fd)
                turnstile_fd = None
                waited = format_wait_seconds(args.w or 0.0)
                if args.fail_on_timeout:
                    print(
                        f"host lock: gave up waiting for {label} after {waited}s. "
                        "Refusing to measure beside a build instead of reporting an unmeasured number.",
                        file=sys.stderr,
                        flush=True,
                    )
                    return 1
                print(
                    f"host lock: gave up waiting for {label} after {waited}s "
                    "and started anyway. TREAT ANY TIMING RESULT BELOW AS UNMEASURED.",
                    flush=True,
                )

        close_quietly(turnstile_fd)
        turnstile_fd = None
        return spawn_locked_command(command)
    finally:
        close_quietly(turnstile_fd)
        close_quietly(lock_fd)


def main():
    import fcntl

    argv = sys.argv[1:]
    if "--" in argv:
        sep = argv.index("--")
        return run_locked(argv[:sep], argv[sep + 1 :])

    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("-s", action="store_true")
    mode.add_argument("-x", action="store_true")
    parser.add_argument("-n", action="store_true")
    parser.add_argument("-w", type=float)
    parser.add_argument("fd", type=int)
    args = parser.parse_args(argv)
    if args.w is not None and (not math.isfinite(args.w) or args.w < 0):
        parser.error("wait duration must be finite and nonnegative")
    operation = fcntl.LOCK_SH if args.s else fcntl.LOCK_EX
    return 0 if acquire_fd(args.fd, operation, nonblocking=args.n, wait_seconds=args.w) else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ImportError) as error:
        print(f"host lock: {error}", file=sys.stderr)
        sys.exit(2)
