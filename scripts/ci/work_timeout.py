#!/usr/bin/env python3
"""Run a command under a work-time budget after the host lock is held."""

from __future__ import annotations

import os
from pathlib import Path
import selectors
import shutil
import signal
import subprocess
import sys
import time
from typing import Callable

STOP_GRACE_SECS = float(os.environ.get("CRANPOSE_HOST_STOP_GRACE_SECS") or 5)
KILL_WAIT_SECS = 5.0
POLL_INTERVAL_SECS = 0.05
MAX_PROBE_SECS = 0.5
SHARE_INTERVAL_SECS = 5.0
CPUS = os.cpu_count() or 1
FULL_SPEED_LOAD = float(os.environ.get("CRANPOSE_HOST_FULL_SPEED_LOAD_PER_CPU") or 1) * CPUS


def host_speed(own_share: float) -> float:
    """The part of a second of work that a second on this host is worth.

    A thread gets CPUs / load of a second once more threads than CPUs want to
    run. The load counts the job's own threads too, so a job that keeps most of
    the CPUs for itself is as fast as its part of them, whatever the load is.
    """
    try:
        return max(FULL_SPEED_LOAD / max(FULL_SPEED_LOAD, os.getloadavg()[0]), min(1.0, own_share))
    except OSError:
        return 1.0


def read_spent(budget_file: str) -> float:
    if not budget_file or not Path(budget_file).exists():
        return 0.0
    try:
        return max(0.0, float(Path(budget_file).read_text().strip() or "0"))
    except ValueError:
        return 0.0


def write_spent(budget_file: str, spent: float) -> None:
    if budget_file:
        path = Path(budget_file)
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"{spent:.3f}\n")


def signal_group(pgid: int, signum: int) -> None:
    try:
        os.killpg(pgid, signum)
    except (ProcessLookupError, PermissionError):
        pass


def group_exists(pgid: int) -> bool:
    try:
        os.killpg(pgid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def kill_probe(ps: subprocess.Popen[bytes]) -> None:
    signal_group(ps.pid, signal.SIGKILL)
    ps.poll()


def ps_rows(columns: str, deadline_fn: Callable[[], float]) -> list[list[str]] | None:
    """Each process as its columns, or None when `ps` does not answer in time."""
    probe_cap = time.monotonic() + MAX_PROBE_SECS
    ps_bin = shutil.which("ps") or ("/bin/ps" if os.path.exists("/bin/ps") else "")
    if not ps_bin or time.monotonic() >= min(probe_cap, deadline_fn()):
        return None
    try:
        ps = subprocess.Popen(
            [ps_bin, "-eo", columns], env={**os.environ, "LC_ALL": "C"},
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            start_new_session=True, close_fds=True,
        )
    except OSError:
        return None
    assert ps.stdout is not None
    chunks, aborted, sel = [], False, selectors.DefaultSelector()
    try:
        sel.register(ps.stdout, selectors.EVENT_READ)
        fd = ps.stdout.fileno()
        while True:
            left = min(probe_cap, deadline_fn()) - time.monotonic()
            if left <= 0:
                aborted = True
                break
            if not sel.select(min(POLL_INTERVAL_SECS, left)):
                continue
            data = os.read(fd, 65536)
            if not data:
                break
            chunks.append(data)
    except OSError:
        aborted = True
    finally:
        sel.close()
        ps.stdout.close()
        if aborted:
            kill_probe(ps)
    if aborted:
        return None
    while ps.poll() is None:
        left = min(probe_cap, deadline_fn()) - time.monotonic()
        if left <= 0:
            kill_probe(ps)
            return None
        try:
            ps.wait(timeout=min(POLL_INTERVAL_SECS, left))
        except subprocess.TimeoutExpired:
            pass
    if ps.returncode != 0:
        return None
    last = columns.count(",")
    return [line.split(None, last) for line in b"".join(chunks).decode("ascii", errors="replace").splitlines()]


def ps_live_members(pgid: int, deadline_fn: Callable[[], float]) -> tuple[bool, list[str]]:
    rows = ps_rows("pgid=,pid=,stat=,comm=", deadline_fn)
    if rows is None:
        return True, []
    live = [
        f"{p[1]}({p[3].strip() if len(p) == 4 else '?'})"
        for p in rows
        if len(p) >= 3 and p[0].isdigit() and int(p[0]) == pgid and not p[2].startswith(("Z", "X", "x"))
    ]
    return bool(live), live


def cpu_share(root: int, deadline_fn: Callable[[], float]) -> float | None:
    """The part of the host's CPUs that a process and its descendants use now."""
    rows = ps_rows("pid=,ppid=,pcpu=", deadline_fn)
    if rows is None:
        return None
    percent = {int(row[0]): float(row[2]) for row in rows if len(row) == 3}
    children: dict[int, list[int]] = {}
    for row in rows:
        if len(row) == 3:
            children.setdefault(int(row[1]), []).append(int(row[0]))
    total, tree = 0.0, [root]
    while tree:
        pid = tree.pop()
        total += percent.get(pid, 0.0)
        tree.extend(children.get(pid, []))
    return total / 100 / CPUS


def probe_live_members(pgid: int, deadline_fn: Callable[[], float]) -> tuple[bool, list[str]]:
    if not group_exists(pgid):
        return False, []
    if time.monotonic() >= deadline_fn():
        return True, []
    return ps_live_members(pgid, deadline_fn)


def cleanup_group(
    proc: subprocess.Popen[bytes],
    grace_deadline: float,
    budget_deadline: float,
    cancel_time: Callable[[], float | None],
    send_signal: int | None = None,
) -> tuple[bool, list[str]]:
    if send_signal is not None:
        signal_group(proc.pid, send_signal)
    killed, kill_deadline, survivors = False, 0.0, []

    def active_deadline() -> float:
        if killed:
            return kill_deadline
        cat = cancel_time()
        return min(cat + STOP_GRACE_SECS, budget_deadline) if cat is not None else grace_deadline

    while True:
        if proc.poll() is not None and not group_exists(proc.pid):
            return True, []
        now, deadline = time.monotonic(), active_deadline()
        if now >= deadline:
            signal_group(proc.pid, signal.SIGKILL)
            if killed:
                if proc.poll() is None and not any(s.startswith(f"{proc.pid}(") for s in survivors):
                    survivors.append(f"{proc.pid}(child)")
                return False, survivors
            killed, kill_deadline = True, time.monotonic() + KILL_WAIT_SECS
            survivors.clear()
            continue
        if proc.poll() is None:
            try:
                proc.wait(timeout=min(POLL_INTERVAL_SECS, deadline - now))
            except subprocess.TimeoutExpired:
                pass
            continue
        has_live, found = probe_live_members(proc.pid, active_deadline)
        if not has_live:
            return True, []
        if found:
            survivors = found
        left = active_deadline() - time.monotonic()
        if left > 0:
            time.sleep(min(POLL_INTERVAL_SECS, left))


def main(argv: list[str]) -> int:
    if len(argv) < 5 or argv[3] != "--":
        print("usage: work_timeout.py <budget_secs> <budget_file_or_empty> -- <command> [args...]", file=sys.stderr)
        return 64
    try:
        budget_secs = float(argv[1])
    except ValueError:
        print(f"work_timeout: invalid budget `{argv[1]}`", file=sys.stderr)
        return 64
    if budget_secs <= 0:
        print(f"work_timeout: budget must be positive, got `{argv[1]}`", file=sys.stderr)
        return 64
    budget_file, command = argv[2], argv[4:]
    spent = read_spent(budget_file)
    remaining = budget_secs - spent
    if remaining <= 0:
        print(f"with_host_lock: work budget of {budget_secs:.0f}s exhausted ({spent:.1f}s spent, lock wait excluded)", file=sys.stderr)
        return 124
    started = counted_until = time.monotonic()
    budget_deadline = started + remaining
    worked = 0.0
    own_share, share_due = 0.0, started + SHARE_INTERVAL_SECS

    def count_work() -> float:
        nonlocal worked, counted_until
        now = time.monotonic()
        worked += (now - counted_until) * host_speed(own_share)
        counted_until = now
        return worked

    proc: subprocess.Popen[bytes] | None = None
    forwarded_signal, cancelled_at = 0, None

    def forward(signum: int, _frame: object) -> None:
        nonlocal forwarded_signal, cancelled_at
        forwarded_signal = signum
        if cancelled_at is None:
            cancelled_at = time.monotonic()
        if proc is not None:
            signal_group(proc.pid, signum)

    signal.signal(signal.SIGTERM, forward)
    signal.signal(signal.SIGINT, forward)
    proc = subprocess.Popen(command, start_new_session=True, close_fds=True)
    if forwarded_signal:
        signal_group(proc.pid, forwarded_signal)
    rc, timed_out = None, False
    while not forwarded_signal:
        left = remaining - count_work()
        budget_deadline = counted_until + left
        if left <= 0:
            timed_out = True
            break
        try:
            rc = proc.wait(timeout=min(POLL_INTERVAL_SECS, left))
        except subprocess.TimeoutExpired:
            if time.monotonic() >= share_due:
                measured = cpu_share(proc.pid, lambda: 0.0 if forwarded_signal else budget_deadline)
                own_share = own_share if measured is None else measured
                share_due = time.monotonic() + SHARE_INTERVAL_SECS
            continue
        break
    if timed_out or forwarded_signal:
        send_sig = signal.SIGTERM if (timed_out and not forwarded_signal) else None
        if send_sig is not None:
            write_spent(budget_file, spent + count_work())
            print(f"with_host_lock: work budget of {budget_secs:.0f}s exhausted after {spent + worked:.1f}s of work (lock wait excluded); terminating step", file=sys.stderr)
        grace = (time.monotonic() + STOP_GRACE_SECS) if send_sig is not None else min((cancelled_at or time.monotonic()) + STOP_GRACE_SECS, budget_deadline)
        quiet, survivors = cleanup_group(proc, grace, budget_deadline, lambda: cancelled_at, send_signal=send_sig)
        if not quiet:
            detail = ", ".join(survivors) if survivors else "unknown"
            print(f"with_host_lock: process group {proc.pid} survived SIGKILL after {KILL_WAIT_SECS:.0f}s ({detail}); releasing lock", file=sys.stderr)
        write_spent(budget_file, spent + count_work())
        return 128 + forwarded_signal if forwarded_signal else 124
    write_spent(budget_file, spent + count_work())
    elapsed = counted_until - started
    if elapsed - worked >= 1:
        print(f"with_host_lock: overloaded host; {elapsed:.0f}s count as {worked:.0f}s of the work budget", file=sys.stderr)
    assert rc is not None
    return 128 + (-rc) if rc < 0 else rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
