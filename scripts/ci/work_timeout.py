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

STOP_GRACE_SECS = 5.0
KILL_WAIT_SECS = 5.0
POLL_INTERVAL_SECS = 0.05
MAX_PROBE_SECS = 0.5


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


def proc_live_members(pgid: int, deadline_fn: Callable[[], float]) -> tuple[bool, list[str]]:
    probe_cap = time.monotonic() + MAX_PROBE_SECS
    try:
        entries = os.listdir("/proc")
    except OSError:
        return True, []
    live, unreadable = [], False
    for name in entries:
        if time.monotonic() >= min(probe_cap, deadline_fn()):
            return True, live
        if not name.isdigit():
            continue
        try:
            stat = Path(f"/proc/{name}/stat").read_text(encoding="ascii", errors="replace")
        except (FileNotFoundError, ProcessLookupError):
            continue
        except PermissionError:
            try:
                if os.getpgid(int(name)) == pgid:
                    live.append(f"{name}(?)")
            except ProcessLookupError:
                pass
            except OSError:
                unreadable = True
            continue
        except OSError:
            unreadable = True
            continue
        lp, rp = stat.find("("), stat.rfind(")")
        fields = stat[rp + 2 :].split() if 0 <= lp < rp else ()
        if len(fields) >= 3 and fields[2].isdigit() and int(fields[2]) == pgid and fields[0] not in ("Z", "X", "x"):
            live.append(f"{name}({stat[lp + 1 : rp]})")
    return bool(live) or unreadable, live


def ps_live_members(pgid: int, deadline_fn: Callable[[], float]) -> tuple[bool, list[str]]:
    probe_cap = time.monotonic() + MAX_PROBE_SECS
    ps_bin = shutil.which("ps") or ("/bin/ps" if os.path.exists("/bin/ps") else "")
    if not ps_bin or time.monotonic() >= min(probe_cap, deadline_fn()):
        return True, []
    try:
        ps = subprocess.Popen(
            [ps_bin, "-ax", "-o", "pgid=,pid=,stat=,comm="],
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            start_new_session=True, close_fds=True,
        )
    except OSError:
        return True, []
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
        return True, []
    while ps.poll() is None:
        left = min(probe_cap, deadline_fn()) - time.monotonic()
        if left <= 0:
            kill_probe(ps)
            return True, []
        try:
            ps.wait(timeout=min(POLL_INTERVAL_SECS, left))
        except subprocess.TimeoutExpired:
            pass
    if ps.returncode != 0:
        return True, []
    live = [
        f"{p[1]}({p[3].strip() if len(p) == 4 else '?'})"
        for line in b"".join(chunks).decode("ascii", errors="replace").splitlines()
        if len(p := line.split(None, 3)) >= 3 and p[0].isdigit() and int(p[0]) == pgid and not p[2].startswith(("Z", "X"))
    ]
    return bool(live), live


def probe_live_members(pgid: int, deadline_fn: Callable[[], float]) -> tuple[bool, list[str]]:
    if not group_exists(pgid):
        return False, []
    if time.monotonic() >= deadline_fn():
        return True, []
    return proc_live_members(pgid, deadline_fn) if os.path.isdir("/proc") else ps_live_members(pgid, deadline_fn)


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
    started, budget_deadline = time.monotonic(), time.monotonic() + remaining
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
        left = budget_deadline - time.monotonic()
        if left <= 0:
            timed_out = True
            break
        try:
            rc = proc.wait(timeout=min(POLL_INTERVAL_SECS, left))
        except subprocess.TimeoutExpired:
            continue
        break
    if timed_out or forwarded_signal:
        send_sig = signal.SIGTERM if (timed_out and not forwarded_signal) else None
        if send_sig is not None:
            elapsed = time.monotonic() - started
            write_spent(budget_file, spent + elapsed)
            print(f"with_host_lock: work budget of {budget_secs:.0f}s exhausted after {spent + elapsed:.1f}s of work (lock wait excluded); terminating step", file=sys.stderr)
        grace = (time.monotonic() + STOP_GRACE_SECS) if send_sig is not None else min((cancelled_at or time.monotonic()) + STOP_GRACE_SECS, budget_deadline)
        quiet, survivors = cleanup_group(proc, grace, budget_deadline, lambda: cancelled_at, send_signal=send_sig)
        if not quiet:
            detail = ", ".join(survivors) if survivors else "unknown"
            print(f"with_host_lock: process group {proc.pid} survived SIGKILL after {KILL_WAIT_SECS:.0f}s ({detail}); releasing lock", file=sys.stderr)
        write_spent(budget_file, spent + (time.monotonic() - started))
        return 128 + forwarded_signal if forwarded_signal else 124
    write_spent(budget_file, spent + (time.monotonic() - started))
    assert rc is not None
    return 128 + (-rc) if rc < 0 else rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
