#!/usr/bin/env python3
"""Run a command under a work-time budget after the host lock is held.

Wait time spent acquiring the host lock happens before this helper starts, so
it never consumes the budget. When a budget state file is given, cumulative
work seconds across sequential steps of one job are tracked there.
"""

from __future__ import annotations

import os
from pathlib import Path
import signal
import subprocess
import sys
import time


def read_spent(budget_file: str) -> float:
    if not budget_file:
        return 0.0
    path = Path(budget_file)
    if not path.exists():
        return 0.0
    text = path.read_text().strip()
    if not text:
        return 0.0
    try:
        return max(0.0, float(text))
    except ValueError:
        return 0.0


def write_spent(budget_file: str, spent: float) -> None:
    if not budget_file:
        return
    path = Path(budget_file)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(f"{spent:.3f}\n")


def group_alive(pgid: int) -> bool:
    try:
        os.killpg(pgid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def wait_group_exit(pgid: int, timeout: float | None = None) -> bool:
    deadline = None if timeout is None else time.monotonic() + timeout
    while group_alive(pgid):
        if deadline is not None and time.monotonic() >= deadline:
            return False
        time.sleep(0.02)
    return True


def terminate_group(proc: subprocess.Popen[bytes]) -> None:
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    deadline = time.monotonic() + 5.0
    try:
        proc.wait(timeout=max(0.0, deadline - time.monotonic()))
    except subprocess.TimeoutExpired:
        pass
    if proc.poll() is None or not wait_group_exit(
        proc.pid, timeout=max(0.0, deadline - time.monotonic())
    ):
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        if proc.poll() is None:
            proc.wait()
        wait_group_exit(proc.pid)


def main(argv: list[str]) -> int:
    if len(argv) < 5 or argv[3] != "--":
        print(
            "usage: work_timeout.py <budget_secs> <budget_file_or_empty> -- <command> [args...]",
            file=sys.stderr,
        )
        return 64

    try:
        budget_secs = float(argv[1])
    except ValueError:
        print(f"work_timeout: invalid budget `{argv[1]}`", file=sys.stderr)
        return 64
    if budget_secs <= 0:
        print(f"work_timeout: budget must be positive, got `{argv[1]}`", file=sys.stderr)
        return 64

    budget_file = argv[2]
    command = argv[4:]
    spent = read_spent(budget_file)
    remaining = budget_secs - spent
    if remaining <= 0:
        print(
            f"with_host_lock: work budget of {budget_secs:.0f}s exhausted ({spent:.1f}s spent, lock wait excluded)",
            file=sys.stderr,
        )
        return 124

    started = time.monotonic()
    proc: subprocess.Popen[bytes] | None = None
    forwarded_signal = 0

    def forward(signum: int, _frame: object) -> None:
        nonlocal forwarded_signal
        forwarded_signal = signum
        if proc is not None:
            try:
                os.killpg(proc.pid, signum)
            except ProcessLookupError:
                pass

    signal.signal(signal.SIGTERM, forward)
    signal.signal(signal.SIGINT, forward)
    proc = subprocess.Popen(command, start_new_session=True, close_fds=True)
    if forwarded_signal:
        try:
            os.killpg(proc.pid, forwarded_signal)
        except ProcessLookupError:
            pass

    try:
        rc = proc.wait(timeout=remaining)
    except subprocess.TimeoutExpired:
        elapsed = time.monotonic() - started
        write_spent(budget_file, spent + elapsed)
        print(
            f"with_host_lock: work budget of {budget_secs:.0f}s exhausted after "
            f"{spent + elapsed:.1f}s of work (lock wait excluded); terminating step",
            file=sys.stderr,
        )
        terminate_group(proc)
        return 124

    if forwarded_signal:
        wait_group_exit(proc.pid)
    elapsed = time.monotonic() - started
    write_spent(budget_file, spent + elapsed)
    if forwarded_signal:
        return 128 + forwarded_signal
    if rc < 0:
        return 128 + (-rc)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
