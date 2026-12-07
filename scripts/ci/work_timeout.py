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


STOP_GRACE_SECS = 5.0
KILL_WAIT_SECS = 5.0
POLL_INTERVAL_SECS = 0.05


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


def proc_group_has_live_work(pgid: int) -> bool:
    unreadable = False
    try:
        entries = os.listdir("/proc")
    except OSError:
        return True
    for name in entries:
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
        if rparen == -1:
            continue
        fields = stat[rparen + 2 :].split()
        if len(fields) < 3:
            continue
        try:
            proc_pgid = int(fields[2])
        except ValueError:
            continue
        if proc_pgid == pgid and fields[0] not in ("Z", "X", "x"):
            return True
    return unreadable


def ps_group_has_live_work(pgid: int) -> bool:
    ps_bin = "/bin/ps" if os.path.exists("/bin/ps") else "ps"
    try:
        res = subprocess.run(
            [ps_bin, "-ax", "-o", "pgid=,stat="],
            capture_output=True,
            text=True,
            timeout=1.0,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return True
    if res.returncode != 0:
        return True
    for line in res.stdout.splitlines():
        parts = line.split()
        if len(parts) < 2:
            continue
        try:
            proc_pgid = int(parts[0])
        except ValueError:
            continue
        if proc_pgid == pgid and not parts[1].startswith(("Z", "X")):
            return True
    return False


def group_has_live_work(pgid: int) -> bool:
    if not group_exists(pgid):
        return False
    if os.path.isdir("/proc"):
        return proc_group_has_live_work(pgid)
    return ps_group_has_live_work(pgid)


def wait_group_quiet(proc: subprocess.Popen[bytes], deadline: float) -> bool:
    while True:
        left = deadline - time.monotonic()
        if proc.poll() is None:
            if left <= 0:
                return False
            try:
                proc.wait(timeout=min(POLL_INTERVAL_SECS, left))
            except subprocess.TimeoutExpired:
                pass
            continue
        if not group_has_live_work(proc.pid):
            return True
        if left <= 0:
            return False
        time.sleep(min(POLL_INTERVAL_SECS, left))


def stop_group(
    proc: subprocess.Popen[bytes],
    grace_deadline: float,
    send_signal: int | None = None,
) -> None:
    if send_signal is not None:
        signal_group(proc.pid, send_signal)
    if wait_group_quiet(proc, grace_deadline):
        return
    signal_group(proc.pid, signal.SIGKILL)
    kill_deadline = time.monotonic() + KILL_WAIT_SECS
    if not wait_group_quiet(proc, kill_deadline):
        print(
            f"with_host_lock: process group {proc.pid} still has live processes "
            f"{KILL_WAIT_SECS:.0f}s after SIGKILL; releasing lock",
            file=sys.stderr,
        )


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
    budget_deadline = started + remaining
    proc: subprocess.Popen[bytes] | None = None
    forwarded_signal = 0
    cancelled_at: float | None = None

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

    rc: int | None = None
    while not forwarded_signal:
        left = budget_deadline - time.monotonic()
        if left <= 0:
            elapsed = time.monotonic() - started
            write_spent(budget_file, spent + elapsed)
            print(
                f"with_host_lock: work budget of {budget_secs:.0f}s exhausted after "
                f"{spent + elapsed:.1f}s of work (lock wait excluded); terminating step",
                file=sys.stderr,
            )
            stop_group(
                proc,
                time.monotonic() + STOP_GRACE_SECS,
                send_signal=signal.SIGTERM,
            )
            write_spent(budget_file, spent + (time.monotonic() - started))
            return 124
        try:
            rc = proc.wait(timeout=min(POLL_INTERVAL_SECS, left))
        except subprocess.TimeoutExpired:
            continue
        break

    if forwarded_signal:
        grace_start = cancelled_at if cancelled_at is not None else time.monotonic()
        grace_deadline = min(grace_start + STOP_GRACE_SECS, budget_deadline)
        stop_group(proc, grace_deadline)
        elapsed = time.monotonic() - started
        write_spent(budget_file, spent + elapsed)
        return 128 + forwarded_signal

    elapsed = time.monotonic() - started
    write_spent(budget_file, spent + elapsed)
    assert rc is not None
    if rc < 0:
        return 128 + (-rc)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
