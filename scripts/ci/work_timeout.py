#!/usr/bin/env python3
"""Run a command under a work-time budget after the host lock is held."""

from __future__ import annotations

import os
from pathlib import Path
import selectors
import signal
import subprocess
import sys
import time
from typing import Callable

STOP_GRACE_SECS = 5.0
KILL_WAIT_SECS = 5.0
POLL_INTERVAL_SECS = 0.05
MAX_PROBE_SECS = 1.0


def read_spent(budget_file: str) -> float:
    path = Path(budget_file) if budget_file else None
    if path is None or not path.exists():
        return 0.0
    try:
        return max(0.0, float(path.read_text().strip() or "0"))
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


def proc_group_has_live_work(pgid: int, deadline: float) -> bool:
    unreadable = False
    try:
        entries = os.listdir("/proc")
    except OSError:
        return True
    for name in entries:
        if time.monotonic() >= deadline:
            return True
        if not name.isdigit():
            continue
        try:
            stat = Path(f"/proc/{name}/stat").read_text(encoding="ascii", errors="replace")
        except (FileNotFoundError, ProcessLookupError):
            continue
        except PermissionError:
            try:
                if os.getpgid(int(name)) == pgid:
                    return True
            except ProcessLookupError:
                pass
            except OSError:
                unreadable = True
            continue
        except OSError:
            unreadable = True
            continue
        rparen = stat.rfind(")")
        fields = stat[rparen + 2 :].split() if rparen != -1 else ()
        if len(fields) >= 3 and fields[2].isdigit() and int(fields[2]) == pgid and fields[0] not in ("Z", "X", "x"):
            return True
    return unreadable


def ps_group_has_live_work(pgid: int, deadline: float) -> bool:
    probe_end = min(deadline, time.monotonic() + MAX_PROBE_SECS)
    ps_bin = "/bin/ps" if os.path.exists("/bin/ps") else "ps"
    try:
        ps = subprocess.Popen([ps_bin, "-ax", "-o", "pgid=,stat="], stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, close_fds=True)
    except OSError:
        return True
    assert ps.stdout is not None
    chunks, aborted = [], False
    sel = selectors.DefaultSelector()
    try:
        sel.register(ps.stdout, selectors.EVENT_READ)
        fd = ps.stdout.fileno()
        while True:
            left = probe_end - time.monotonic()
            if left <= 0 or not sel.select(left):
                aborted = True
                break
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
            ps.kill()
            ps.poll()
    if aborted:
        return True
    if ps.poll() is None:
        try:
            ps.wait(timeout=max(0.0, probe_end - time.monotonic()))
        except subprocess.TimeoutExpired:
            ps.kill()
            ps.poll()
            return True
    if ps.returncode != 0:
        return True
    for line in b"".join(chunks).decode("ascii", errors="replace").splitlines():
        parts = line.split()
        if len(parts) >= 2 and parts[0].isdigit() and int(parts[0]) == pgid and not parts[1].startswith(("Z", "X")):
            return True
    return False


def group_has_live_work(pgid: int, deadline: float) -> bool:
    if not group_exists(pgid):
        return False
    if time.monotonic() >= deadline:
        return True
    return proc_group_has_live_work(pgid, deadline) if os.path.isdir("/proc") else ps_group_has_live_work(pgid, deadline)


def cleanup_group(
    proc: subprocess.Popen[bytes],
    grace_deadline: float,
    budget_deadline: float,
    cancel_time: Callable[[], float | None],
    send_signal: int | None = None,
) -> bool:
    if send_signal is not None:
        signal_group(proc.pid, send_signal)
    killed, kill_deadline = False, 0.0
    while True:
        cancelled_at = None if killed else cancel_time()
        deadline = kill_deadline if killed else (min(cancelled_at + STOP_GRACE_SECS, budget_deadline) if cancelled_at is not None else grace_deadline)
        if proc.poll() is not None and not group_exists(proc.pid):
            return True
        now = time.monotonic()
        if now >= deadline:
            signal_group(proc.pid, signal.SIGKILL)
            if killed:
                return False
            killed, kill_deadline = True, time.monotonic() + KILL_WAIT_SECS
            continue
        if proc.poll() is None:
            try:
                proc.wait(timeout=min(POLL_INTERVAL_SECS, deadline - now))
            except subprocess.TimeoutExpired:
                pass
            continue
        if not group_has_live_work(proc.pid, deadline):
            return True
        left = deadline - time.monotonic()
        if left > 0:
            time.sleep(min(POLL_INTERVAL_SECS, left))


def hold_lock_from_file(survivor_file: str, lock_fd: int) -> int:
    path = Path(survivor_file)
    try:
        raw = path.read_text().strip()
    except OSError:
        return 0
    finally:
        path.unlink(missing_ok=True)
    if raw.isdigit() and group_has_live_work(int(raw), time.monotonic() + MAX_PROBE_SECS):
        subprocess.Popen(
            [sys.executable, os.path.abspath(__file__), "--hold-lock-daemon", raw, str(lock_fd)],
            start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, close_fds=True, pass_fds=(lock_fd,),
        )
    return 0


def run_lock_holder(pgid: int, lock_fd: int) -> int:
    for sig in (signal.SIGHUP, signal.SIGTERM, signal.SIGINT):
        signal.signal(sig, signal.SIG_IGN)
    try:
        while group_has_live_work(pgid, time.monotonic() + MAX_PROBE_SECS):
            try:
                while os.waitpid(-1, os.WNOHANG)[0] != 0:
                    pass
            except ChildProcessError:
                pass
            time.sleep(0.1)
    finally:
        try:
            os.close(lock_fd)
        except OSError:
            pass
    return 0


def main(argv: list[str]) -> int:
    if len(argv) == 4 and argv[1] == "--hold-lock-file":
        return hold_lock_from_file(argv[2], int(argv[3]))
    if len(argv) == 4 and argv[1] == "--hold-lock-daemon":
        return run_lock_holder(int(argv[2]), int(argv[3]))
    args, survivor_file = argv[1:], ""
    if len(args) >= 2 and args[0] == "--survivor-file":
        survivor_file, args = args[1], args[2:]
    if len(args) < 4 or args[2] != "--":
        print("usage: work_timeout.py [--survivor-file PATH] <budget_secs> <budget_file_or_empty> -- <command> [args...]", file=sys.stderr)
        return 64
    try:
        budget_secs = float(args[0])
    except ValueError:
        print(f"work_timeout: invalid budget `{args[0]}`", file=sys.stderr)
        return 64
    if budget_secs <= 0:
        print(f"work_timeout: budget must be positive, got `{args[0]}`", file=sys.stderr)
        return 64
    budget_file, command = args[1], args[3:]
    if survivor_file:
        Path(survivor_file).unlink(missing_ok=True)
    spent = read_spent(budget_file)
    remaining = budget_secs - spent
    if remaining <= 0:
        print(f"with_host_lock: work budget of {budget_secs:.0f}s exhausted ({spent:.1f}s spent, lock wait excluded)", file=sys.stderr)
        return 124
    started = time.monotonic()
    budget_deadline = started + remaining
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
        if not cleanup_group(proc, grace, budget_deadline, lambda: cancelled_at, send_signal=send_sig):
            if survivor_file:
                Path(survivor_file).write_text(f"{proc.pid}\n")
            print(f"with_host_lock: process group {proc.pid} still has live processes {KILL_WAIT_SECS:.0f}s after SIGKILL; holding lock until exit", file=sys.stderr)
        write_spent(budget_file, spent + (time.monotonic() - started))
        return 128 + forwarded_signal if forwarded_signal else 124
    write_spent(budget_file, spent + (time.monotonic() - started))
    assert rc is not None
    return 128 + (-rc) if rc < 0 else rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
