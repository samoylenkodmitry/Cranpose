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


def terminate_group(proc: subprocess.Popen[bytes]) -> None:
    try:
        os.killpg(proc.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            return
        proc.wait()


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
    proc = subprocess.Popen(command, start_new_session=True, close_fds=True)

    forwarded_signal = 0

    def forward(signum: int, _frame: object) -> None:
        nonlocal forwarded_signal
        forwarded_signal = signum
        try:
            os.killpg(proc.pid, signum)
        except ProcessLookupError:
            pass

    signal.signal(signal.SIGTERM, forward)
    signal.signal(signal.SIGINT, forward)

    timed_out = False
    try:
        rc = proc.wait(timeout=remaining)
    except subprocess.TimeoutExpired:
        timed_out = True
        elapsed = time.monotonic() - started
        write_spent(budget_file, spent + elapsed)
        print(
            f"with_host_lock: work budget of {budget_secs:.0f}s exhausted after "
            f"{spent + elapsed:.1f}s of work (lock wait excluded); terminating step",
            file=sys.stderr,
        )
        terminate_group(proc)
        return 124

    elapsed = time.monotonic() - started
    write_spent(budget_file, spent + elapsed)
    if timed_out:
        return 124
    if rc < 0:
        return 128 + (-rc)
    if forwarded_signal and rc == 0:
        return 128 + forwarded_signal
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
