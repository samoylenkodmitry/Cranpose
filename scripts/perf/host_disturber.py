#!/usr/bin/env python3
"""Host CPU and task-creation disturbance detection for effect_launch_gate."""

from __future__ import annotations

import argparse
from collections.abc import Callable
import ctypes
import json
import os
from pathlib import Path
import subprocess
import sys
import threading
import time
from typing import NamedTuple

# Matches benchmarks/compose-vs-cranpose/desktop.py and linux.py defaults.
SAMPLE_INTERVAL_S = 0.5
DEFAULT_MAX_OTHER_CORES = 1.5
# Quiet 10 s Linux Chromium WebGPU launches spawn ~34..42 kernel tasks/s total;
# disturbed CI runs with unlocked parallel builds hit 147..659 tasks/s.
DEFAULT_MAX_FORKS_PER_SEC = 100.0
DEFAULT_QUIET_WAIT_SECS = 10.0
DEFAULT_QUIET_SPAN_S = 1.0
DISTURBER_MIN_CORES = 0.05
DISTURBER_LIMIT = 5
MAX_LEG_ATTEMPTS = 2
# Avoid dividing coarse 10 ms kernel ticks or single unrelated forks by sub-second runs.
MIN_RATE_WINDOW_SECS = 0.5
_LINUX_CLOCK_TICKS = float(os.sysconf("SC_CLK_TCK")) if hasattr(os, "sysconf") else 100.0
_WINDOWS_PROCESS_QUERY_LIMITED = 0x1000
_WINDOWS_TICKS_PER_SEC = 10_000_000.0


class DisturbanceConfig(NamedTuple):
    """Thresholds and timing knobs for per-leg host disturbance checks."""

    max_other_cores: float = DEFAULT_MAX_OTHER_CORES
    max_forks_per_sec: float = DEFAULT_MAX_FORKS_PER_SEC
    sample_interval_s: float = SAMPLE_INTERVAL_S
    quiet_wait_secs: float = DEFAULT_QUIET_WAIT_SECS
    quiet_span_s: float = DEFAULT_QUIET_SPAN_S


class ProcEntry(NamedTuple):
    """Point-in-time scheduling metadata for a single host process."""

    ppid: int
    starttime: int
    command: str
    cpu_secs: float
    children_cpu_secs: float = 0.0
    cmdline: str = ""


class HostSnapshot(NamedTuple):
    """Host-wide CPU, fork-counter, and per-process reading at `monotonic_s`."""

    monotonic_s: float
    procs: dict[int, ProcEntry]
    machine_busy_secs: float | None = None
    total_forks: int | None = None


def config_from_env() -> DisturbanceConfig:
    """Reads disturbance thresholds from `EFFECT_LAUNCH_*` environment overrides."""

    def read_float(name: str, default: float) -> float:
        raw = os.environ.get(name)
        return float(raw) if raw not in (None, "") else default

    return DisturbanceConfig(
        max_other_cores=read_float("EFFECT_LAUNCH_MAX_OTHER_CORES", DEFAULT_MAX_OTHER_CORES),
        max_forks_per_sec=read_float("EFFECT_LAUNCH_MAX_FORKS_PER_SEC", DEFAULT_MAX_FORKS_PER_SEC),
        quiet_wait_secs=read_float("EFFECT_LAUNCH_QUIET_WAIT_SECS", DEFAULT_QUIET_WAIT_SECS),
    )


def parse_proc_stat_totals(text: str, ticks_per_sec: float = _LINUX_CLOCK_TICKS) -> tuple[float | None, int | None]:
    """Parses cumulative busy CPU seconds and fork count from Linux `/proc/stat` text."""
    busy_secs: float | None = None
    total_forks: int | None = None
    for line in text.splitlines():
        if line.startswith("cpu "):
            parts = [int(value) for value in line.split()[1:]]
            if len(parts) >= 4:
                busy_ticks = sum(parts[:3]) + sum(parts[5:8])
                busy_secs = busy_ticks / ticks_per_sec
        elif line.startswith("processes "):
            parts = line.split()
            if len(parts) >= 2:
                total_forks = int(parts[1])
    return busy_secs, total_forks


def parse_shell_times_secs(text: str) -> float:
    """Parses POSIX `sh` `times` output (`XmY.ZZs ...`) into total CPU seconds."""
    total = 0.0
    for token in text.split():
        if "m" not in token or not token.endswith("s"):
            continue
        minutes_str, seconds_str = token[:-1].split("m", 1)
        try:
            total += int(minutes_str) * 60.0 + float(seconds_str)
        except ValueError:
            continue
    return total


def parse_ps_duration_secs(text: str) -> float:
    """Parses BSD/macOS `ps` cumulative CPU time (`MM:SS.cc`, `HH:MM:SS`, or `D-HH:MM:SS`)."""
    days = 0
    rest = text.strip()
    if "-" in rest:
        day_str, rest = rest.split("-", 1)
        days = int(day_str)
    parts = rest.split(":")
    if len(parts) == 2:
        hours, minutes, seconds = 0, int(parts[0]), float(parts[1])
    elif len(parts) == 3:
        hours, minutes, seconds = int(parts[0]), int(parts[1]), float(parts[2])
    else:
        return 0.0
    return days * 86400.0 + hours * 3600.0 + minutes * 60.0 + seconds


def snapshot_linux(
    proc_root: Path = Path("/proc"),
    *,
    ticks_per_sec: float = _LINUX_CLOCK_TICKS,
    now: float | None = None,
    include_cmdline: bool = False,
) -> HostSnapshot:
    """Reads host CPU totals, fork count, and per-process stats from `proc_root`."""
    stamp = time.monotonic() if now is None else now
    busy_secs: float | None = None
    total_forks: int | None = None
    try:
        busy_secs, total_forks = parse_proc_stat_totals(
            (proc_root / "stat").read_text(encoding="utf-8", errors="replace"),
            ticks_per_sec,
        )
    except OSError:
        pass
    procs: dict[int, ProcEntry] = {}
    try:
        entries = list(proc_root.iterdir())
    except OSError:
        entries = []
    for entry in entries:
        if not entry.name.isdigit():
            continue
        try:
            stat_text = (entry / "stat").read_text(encoding="utf-8", errors="replace")
        except OSError:
            continue
        left = stat_text.find("(")
        right = stat_text.rfind(")")
        if left < 0 or right <= left:
            continue
        fields = stat_text[right + 2 :].split()
        if len(fields) <= 19:
            continue
        cmdline = ""
        if include_cmdline:
            try:
                raw_cmd = (entry / "cmdline").read_bytes()
                cmdline = raw_cmd.decode("utf-8", errors="replace").replace("\0", " ")
            except OSError:
                cmdline = ""
        procs[int(entry.name)] = ProcEntry(
            ppid=int(fields[1]),
            starttime=int(fields[19]),
            command=stat_text[left + 1 : right],
            cpu_secs=(int(fields[11]) + int(fields[12])) / ticks_per_sec,
            children_cpu_secs=(int(fields[13]) + int(fields[14])) / ticks_per_sec,
            cmdline=cmdline,
        )
    return HostSnapshot(stamp, procs, busy_secs, total_forks)


def snapshot_darwin(*, now: float | None = None, include_cmdline: bool = False) -> HostSnapshot:
    """Reads per-process cumulative CPU times on macOS through `ps`."""
    stamp = time.monotonic() if now is None else now
    column = "command=" if include_cmdline else "comm="
    done = subprocess.run(
        ["ps", "-A", "-o", f"pid=,ppid=,time=,{column}"],
        capture_output=True,
        text=True,
        check=False,
        timeout=10,
    )
    procs: dict[int, ProcEntry] = {}
    if done.returncode != 0:
        return HostSnapshot(stamp, procs)
    for line in done.stdout.splitlines():
        parts = line.split(None, 3)
        if len(parts) < 4:
            continue
        try:
            pid = int(parts[0])
            ppid = int(parts[1])
            cpu_secs = parse_ps_duration_secs(parts[2])
        except ValueError:
            continue
        raw_cmd = parts[3].strip()
        executable = raw_cmd.split(None, 1)[0] if raw_cmd else "?"
        procs[pid] = ProcEntry(
            ppid=ppid,
            starttime=0,
            command=os.path.basename(executable) or executable,
            cpu_secs=cpu_secs,
            cmdline=raw_cmd if include_cmdline else "",
        )
    return HostSnapshot(stamp, procs)


def _filetime_to_secs(low: int, high: int) -> float:
    return ((high << 32) | low) / _WINDOWS_TICKS_PER_SEC


def snapshot_windows(
    seed_pids: set[int] | None = None, *, now: float | None = None
) -> HostSnapshot:
    """Reads system busy CPU time and seeded process CPU times via Win32 kernel32."""
    stamp = time.monotonic() if now is None else now
    if sys.platform != "win32":
        return HostSnapshot(stamp, {})

    class FileTime(ctypes.Structure):
        _fields_ = [("dwLowDateTime", ctypes.c_uint32), ("dwHighDateTime", ctypes.c_uint32)]

    kernel32 = ctypes.windll.kernel32
    idle, kernel, user = FileTime(), FileTime(), FileTime()
    busy_secs: float | None = None
    if kernel32.GetSystemTimes(ctypes.byref(idle), ctypes.byref(kernel), ctypes.byref(user)):
        idle_s = _filetime_to_secs(idle.dwLowDateTime, idle.dwHighDateTime)
        kernel_s = _filetime_to_secs(kernel.dwLowDateTime, kernel.dwHighDateTime)
        user_s = _filetime_to_secs(user.dwLowDateTime, user.dwHighDateTime)
        busy_secs = max(0.0, (kernel_s - idle_s) + user_s)
    procs: dict[int, ProcEntry] = {}
    for pid in seed_pids or ():
        handle = kernel32.OpenProcess(_WINDOWS_PROCESS_QUERY_LIMITED, False, int(pid))
        if not handle:
            continue
        try:
            created, exited, proc_kernel, proc_user = FileTime(), FileTime(), FileTime(), FileTime()
            if kernel32.GetProcessTimes(
                handle,
                ctypes.byref(created),
                ctypes.byref(exited),
                ctypes.byref(proc_kernel),
                ctypes.byref(proc_user),
            ):
                cpu_s = _filetime_to_secs(proc_kernel.dwLowDateTime, proc_kernel.dwHighDateTime) + _filetime_to_secs(
                    proc_user.dwLowDateTime, proc_user.dwHighDateTime
                )
                start = (created.dwHighDateTime << 32) | created.dwLowDateTime
                procs[int(pid)] = ProcEntry(ppid=0, starttime=start, command=str(pid), cpu_secs=cpu_s)
        finally:
            kernel32.CloseHandle(handle)
    return HostSnapshot(stamp, procs, busy_secs, None)


def snapshot_host(seed_pids: set[int], *, include_cmdline: bool = False) -> HostSnapshot:
    """Takes a platform-appropriate host scheduling snapshot."""
    if sys.platform.startswith("linux"):
        return snapshot_linux(include_cmdline=include_cmdline)
    if sys.platform == "darwin":
        return snapshot_darwin(include_cmdline=include_cmdline)
    if sys.platform == "win32":
        return snapshot_windows(seed_pids)
    return HostSnapshot(time.monotonic(), {})


def expand_excluded_pids(
    procs: dict[int, ProcEntry],
    seed_pids: set[int],
    profile_markers: tuple[str, ...] = (),
) -> set[int]:
    """Returns `seed_pids`, all descendants in `procs`, and entries matching `profile_markers`."""
    children: dict[int, list[int]] = {}
    excluded = set(seed_pids)
    for pid, entry in procs.items():
        children.setdefault(entry.ppid, []).append(pid)
        if profile_markers and entry.cmdline and any(marker in entry.cmdline for marker in profile_markers):
            excluded.add(pid)
    pending = list(excluded)
    while pending:
        current = pending.pop()
        for child in children.get(current, ()):
            if child not in excluded:
                excluded.add(child)
                pending.append(child)
    return excluded


def _same_process(before: ProcEntry, after: ProcEntry) -> bool:
    if before.starttime or after.starttime:
        return before.starttime == after.starttime
    return before.command == after.command and after.cpu_secs >= before.cpu_secs


def evaluate_totals(
    *,
    other_cores: float,
    other_forks: int,
    wall_secs: float,
    config: DisturbanceConfig,
    disturbers: list[dict] | None = None,
) -> dict:
    """Applies disturbance thresholds to measured external CPU cores and task creations."""
    span = max(MIN_RATE_WINDOW_SECS, wall_secs)
    rounded_cores = round(max(0.0, other_cores), 2)
    forks = max(0, int(other_forks))
    forks_per_sec = round(forks / span, 1)
    reasons: list[str] = []
    if rounded_cores > config.max_other_cores:
        reasons.append(f"other_cores {rounded_cores:.2f} > {config.max_other_cores:g}")
    if forks_per_sec > config.max_forks_per_sec:
        reasons.append(f"forks_per_sec {forks_per_sec:.1f} > {config.max_forks_per_sec:g}")
    disturbed = bool(reasons)
    summary: dict = {
        "disturbed": disturbed,
        "other_cores": rounded_cores,
        "forks_per_sec": forks_per_sec,
        "other_forks": forks,
        "wall_secs": round(span, 3),
    }
    if disturbed:
        summary["disturbance_reasons"] = reasons
        if disturbers:
            summary["disturbers"] = disturbers
    return summary


def evaluate_snapshots(
    snapshots: list[HostSnapshot],
    seed_pids: set[int],
    config: DisturbanceConfig = DisturbanceConfig(),
    *,
    profile_markers: tuple[str, ...] = (),
    extra_own_cpu_secs: float | None = None,
) -> dict:
    """Computes external host CPU usage and fork burst rate across consecutive snapshots."""
    if len(snapshots) < 2:
        return evaluate_totals(other_cores=0.0, other_forks=0, wall_secs=1.0, config=config)
    excluded = set(seed_pids)
    for snap in snapshots:
        excluded |= expand_excluded_pids(snap.procs, excluded, profile_markers)

    first_snap, last_snap = snapshots[0], snapshots[-1]
    raw_wall_secs = max(0.001, last_snap.monotonic_s - first_snap.monotonic_s)
    wall_secs = max(MIN_RATE_WINDOW_SECS, raw_wall_secs)
    initial_own = {(pid, entry.starttime, entry.command) for pid, entry in first_snap.procs.items() if pid in excluded}
    initial_other = {(pid, entry.starttime, entry.command) for pid, entry in first_snap.procs.items() if pid not in excluded}
    own_new: set[tuple[int, int, str]] = set()
    other_new: set[tuple[int, int, str]] = set()

    other_proc_secs = 0.0
    own_proc_secs = 0.0
    by_command: dict[str, float] = {}
    for before, after in zip(snapshots, snapshots[1:]):
        for pid, cur in after.procs.items():
            identity = (pid, cur.starttime, cur.command)
            if pid in excluded:
                if identity not in initial_own:
                    own_new.add(identity)
            elif identity not in initial_other:
                other_new.add(identity)
            earlier = before.procs.get(pid)
            delta = cur.cpu_secs - earlier.cpu_secs if earlier and _same_process(earlier, cur) else cur.cpu_secs
            if delta <= 0.0:
                continue
            if pid in excluded:
                own_proc_secs += delta
            else:
                other_proc_secs += delta
                by_command[cur.command] = by_command.get(cur.command, 0.0) + delta

    other_secs = other_proc_secs
    if first_snap.machine_busy_secs is not None and last_snap.machine_busy_secs is not None:
        machine_delta = max(0.0, last_snap.machine_busy_secs - first_snap.machine_busy_secs)
        first_tree_secs = sum(
            entry.cpu_secs + entry.children_cpu_secs
            for pid, entry in first_snap.procs.items()
            if pid in excluded
        )
        last_tree_secs = sum(
            entry.cpu_secs + entry.children_cpu_secs
            for pid, entry in last_snap.procs.items()
            if pid in excluded
        )
        own_tree_delta = max(0.0, last_tree_secs - first_tree_secs)
        own_with_reaped = max(own_proc_secs, own_tree_delta)
        if extra_own_cpu_secs is not None:
            own_with_reaped = max(own_with_reaped, extra_own_cpu_secs)
        other_secs = max(other_proc_secs, machine_delta - own_with_reaped)

    if (
        first_snap.total_forks is not None
        and last_snap.total_forks is not None
        and last_snap.total_forks >= first_snap.total_forks
    ):
        other_forks = max(0, (last_snap.total_forks - first_snap.total_forks) - len(own_new))
    else:
        other_forks = len(other_new)

    disturbers = [
        {"command": command, "cores": round(spent / wall_secs, 2)}
        for command, spent in by_command.items()
        if round(spent / wall_secs, 2) >= DISTURBER_MIN_CORES
    ]
    disturbers.sort(key=lambda row: (-row["cores"], row["command"]))
    return evaluate_totals(
        other_cores=other_secs / wall_secs,
        other_forks=other_forks,
        wall_secs=wall_secs,
        config=config,
        disturbers=disturbers[:DISTURBER_LIMIT],
    )


def evaluate_proc_stat_pair(
    before_text: str,
    after_text: str,
    *,
    wall_secs: float,
    own_cpu_secs: float,
    config: DisturbanceConfig = DisturbanceConfig(),
    ticks_per_sec: float = _LINUX_CLOCK_TICKS,
) -> dict:
    """Evaluates guest `/proc/stat` snapshots captured around a remote (Android) leg."""
    busy_before, forks_before = parse_proc_stat_totals(before_text, ticks_per_sec)
    busy_after, forks_after = parse_proc_stat_totals(after_text, ticks_per_sec)
    span = max(0.001, wall_secs)
    other_cores = 0.0
    if busy_before is not None and busy_after is not None:
        other_cores = max(0.0, (busy_after - busy_before) - max(0.0, own_cpu_secs)) / span
    other_forks = 0
    if forks_before is not None and forks_after is not None and forks_after >= forks_before:
        other_forks = forks_after - forks_before
    return evaluate_totals(other_cores=other_cores, other_forks=other_forks, wall_secs=span, config=config)


def apply_disturbance(entry: dict, summary: dict, attempts: int = 1) -> None:
    """Records disturbance readings and attempt count onto a launch report entry."""
    entry["disturbed"] = bool(summary["disturbed"])
    entry["other_cores"] = summary["other_cores"]
    entry["forks_per_sec"] = summary["forks_per_sec"]
    entry["other_forks"] = summary["other_forks"]
    entry["attempts"] = attempts
    if summary.get("disturbance_reasons"):
        entry["disturbance_reasons"] = list(summary["disturbance_reasons"])
    else:
        entry.pop("disturbance_reasons", None)
    if summary["disturbed"] and summary.get("disturbers"):
        entry["disturbers"] = list(summary["disturbers"])
    else:
        entry.pop("disturbers", None)


def format_disturbance(entry: dict) -> str:
    """Formats a short human-readable summary of why `entry` was marked disturbed."""
    parts = list(entry.get("disturbance_reasons") or ())
    if not parts and entry.get("disturbed"):
        if "other_cores" in entry:
            parts.append(f"other_cores {entry['other_cores']:.2f}")
        if "forks_per_sec" in entry:
            parts.append(f"forks_per_sec {entry['forks_per_sec']:.1f}")
    top = entry.get("disturbers") or ()
    if top:
        formatted = ", ".join(f"{row['command']} {row['cores']:g}c" for row in top[:3])
        parts.append(f"top: {formatted}")
    return "; ".join(parts)


class HostDisturberMonitor:
    """Samples host processes on a background thread during a single launch leg."""

    def __init__(
        self,
        config: DisturbanceConfig = DisturbanceConfig(),
        *,
        seed_pids: set[int] | None = None,
        profile_markers: tuple[str, ...] = (),
        snapshot_fn: Callable[[set[int], bool], HostSnapshot] | None = None,
        track_self_times: bool = False,
    ) -> None:
        self._config = config
        self._lock = threading.Lock()
        self._seed_pids: set[int] = {os.getpid()}
        if seed_pids:
            self._seed_pids.update(seed_pids)
        self._profile_markers = tuple(marker for marker in profile_markers if marker)
        self._snapshot_fn = snapshot_fn or (
            lambda seeds, with_cmd: snapshot_host(seeds, include_cmdline=with_cmd)
        )
        self._track_self_times = track_self_times
        self._start_times: os.times_result | None = None
        self._snapshots: list[HostSnapshot] = []
        self._stop_event = threading.Event()
        self._thread: threading.Thread | None = None

    def exclude_pid(self, pid: int) -> None:
        if pid > 0:
            with self._lock:
                self._seed_pids.add(int(pid))

    def _take_snapshot(self) -> None:
        with self._lock:
            seeds = set(self._seed_pids)
        snap = self._snapshot_fn(seeds, bool(self._profile_markers))
        with self._lock:
            self._snapshots.append(snap)

    def _loop(self) -> None:
        interval = max(0.05, self._config.sample_interval_s)
        while not self._stop_event.wait(interval):
            self._take_snapshot()

    def start(self) -> HostDisturberMonitor:
        if self._track_self_times:
            self._start_times = os.times()
        self._take_snapshot()
        self._thread = threading.Thread(target=self._loop, daemon=True)
        self._thread.start()
        return self

    def stop(self) -> dict:
        self._stop_event.set()
        if self._thread is not None:
            self._thread.join(timeout=5.0)
        self._take_snapshot()
        extra_own: float | None = None
        if self._track_self_times and self._start_times is not None:
            end_times = os.times()
            extra_own = max(
                0.0,
                (end_times.user - self._start_times.user)
                + (end_times.system - self._start_times.system)
                + (end_times.children_user - self._start_times.children_user)
                + (end_times.children_system - self._start_times.children_system),
            )
        with self._lock:
            snaps = list(self._snapshots)
            seeds = set(self._seed_pids)
        return evaluate_snapshots(
            snaps,
            seeds,
            self._config,
            profile_markers=self._profile_markers,
            extra_own_cpu_secs=extra_own,
        )


def wait_until_quiet(
    config: DisturbanceConfig,
    *,
    snapshot_fn: Callable[[set[int], bool], HostSnapshot] | None = None,
    sleep_fn: Callable[[float], None] = time.sleep,
) -> dict | None:
    """Waits up to `config.quiet_wait_secs` for external load to drop below thresholds."""
    if config.quiet_wait_secs <= 0.0:
        return None
    take = snapshot_fn or (lambda seeds, with_cmd: snapshot_host(seeds, include_cmdline=with_cmd))
    seeds = {os.getpid()}
    deadline = time.monotonic() + config.quiet_wait_secs
    last: dict | None = None
    while True:
        before = take(seeds, False)
        remaining = deadline - time.monotonic()
        if remaining <= 0.0:
            return last
        sleep_fn(min(max(0.05, config.quiet_span_s), remaining))
        after = take(seeds, False)
        last = evaluate_snapshots([before, after], seeds, config)
        if not last["disturbed"] or time.monotonic() >= deadline:
            return last


def run_with_single_retry(
    label: str,
    run_attempt: Callable[[int], dict],
    config: DisturbanceConfig,
    *,
    prepare_retry: Callable[[], None] | None = None,
    quiet_fn: Callable[[DisturbanceConfig], dict | None] = wait_until_quiet,
    slow_fn: Callable[[dict], str | None] | None = None,
) -> dict:
    """Runs `run_attempt(1)` and reruns once with `run_attempt(2)` when marked disturbed
    or when `slow_fn` names a time over its limit. The rerun carries the first attempt."""
    first = run_attempt(1)
    first["attempts"] = 1
    if first.get("disturbed"):
        detail = format_disturbance(first)
        reason = f"disturbed ({detail})" if detail else "disturbed"
    else:
        slow = slow_fn(first) if slow_fn is not None else None
        if slow is None:
            return first
        reason = f"slow ({slow})"
    print(f"[{label}] attempt 1 {reason}; rerunning once", flush=True)
    if prepare_retry is not None:
        prepare_retry()
    quiet_fn(config)
    second = run_attempt(2)
    second["attempts"] = MAX_LEG_ATTEMPTS
    second["first_attempt"] = first
    return second


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Monitor external host disturbance during a leg.")
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("monitor", "wait-quiet"):
        cmd = sub.add_parser(name)
        cmd.add_argument("--max-other-cores", type=float, default=DEFAULT_MAX_OTHER_CORES)
        cmd.add_argument("--max-forks-per-sec", type=float, default=DEFAULT_MAX_FORKS_PER_SEC)
        if name == "monitor":
            cmd.add_argument("--sample-interval-s", type=float, default=SAMPLE_INTERVAL_S)
            cmd.add_argument("--exclude-pid", type=int, action="append", default=[])
            cmd.add_argument("--profile-marker", action="append", default=[])
        else:
            cmd.add_argument("--quiet-wait-secs", type=float, default=DEFAULT_QUIET_WAIT_SECS)
            cmd.add_argument("--quiet-span-s", type=float, default=DEFAULT_QUIET_SPAN_S)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _build_parser().parse_args(argv)
    if args.command == "wait-quiet":
        config = DisturbanceConfig(
            max_other_cores=args.max_other_cores,
            max_forks_per_sec=args.max_forks_per_sec,
            quiet_wait_secs=args.quiet_wait_secs,
            quiet_span_s=args.quiet_span_s,
        )
        wait_until_quiet(config)
        return 0
    config = DisturbanceConfig(
        max_other_cores=args.max_other_cores,
        max_forks_per_sec=args.max_forks_per_sec,
        sample_interval_s=args.sample_interval_s,
    )
    seeds = set(args.exclude_pid)
    seeds.add(os.getpid())
    ppid = os.getppid()
    if ppid > 1:
        seeds.add(ppid)
    monitor = HostDisturberMonitor(
        config,
        seed_pids=seeds,
        profile_markers=tuple(args.profile_marker),
    ).start()
    print("ready", flush=True)
    for line in sys.stdin:
        parts = line.strip().split()
        if not parts:
            continue
        if parts[0] == "exclude" and len(parts) == 2 and parts[1].isdigit():
            monitor.exclude_pid(int(parts[1]))
        elif parts[0] == "stop":
            break
    summary = monitor.stop()
    print(json.dumps(summary, separators=(",", ":")), flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
