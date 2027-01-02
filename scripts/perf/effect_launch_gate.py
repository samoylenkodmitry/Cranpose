#!/usr/bin/env python3
"""Run and gate the many-effect-layers launch pass and footprint benchmark (#2513).

Each launch runs over a fixed wall-clock span from process start (warm-up
included), keeps per-second FPS for every second of the span, records pass
counts through pipeline settle and resting frames, and measures peak and resting
process footprint across separate cold (`first`) and warm (`second`) processes.

Row format:    span_secs <N>, then PLATFORM START METRIC VALUE
Budget format: span_secs <N>, then PLATFORM START METRIC BUDGET SPREAD
"""

from __future__ import annotations

import argparse
from collections.abc import Callable, Iterator
from contextlib import contextmanager, nullcontext
import ctypes
import errno
import json
import os
from pathlib import Path
import plistlib
import queue
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
from typing import NamedTuple
import uuid
from xml.sax.saxutils import escape as xml_escape

_SCRIPT_DIR = str(Path(__file__).resolve().parent)
if _SCRIPT_DIR not in sys.path:
    sys.path.insert(0, _SCRIPT_DIR)
import host_disturber
from host_disturber import DisturbanceConfig
from resident_sampler import ResidentSampler

DISTURBED_EXIT_CODE = 3
_ANDROID_STAT_BEFORE = "__CRANPOSE_PROC_STAT_BEFORE__"
_ANDROID_STAT_BEFORE_END = "__CRANPOSE_PROC_STAT_BEFORE_END__"
_ANDROID_STAT_AFTER = "__CRANPOSE_PROC_STAT_AFTER__"
_ANDROID_TIMES_MARKER = "__CRANPOSE_SHELL_TIMES__"
_ANDROID_DONE_MARKER = "__CRANPOSE_PROC_STAT_DONE__"

STARTS = ("first", "second")
METRICS = (
    "frame0_passes",
    "peak_passes",
    "resting_passes",
    "launch_passes",
    "first_frame_ms",
    "launch_duration_ms",
    "peak_footprint_bytes",
    "resting_footprint_bytes",
    "resting_retained_bytes",
    "peak_texture_bytes",
)
# The anonymous resident pages of a Linux launch, sampled by the gate: the
# total also counts the pages of mapped files, mostly the GPU driver's, whose
# count follows what the page cache and the other processes of the host hold.
# Where a run has them, the gate checks them and only reports the total.
ANON_OF_TOTAL = {
    "peak_footprint_bytes": "peak_anon_bytes",
    "resting_footprint_bytes": "resting_anon_bytes",
}
# The report's name of a metric, where it differs from the budget's.
ENTRY_FIELD_OF_METRIC = {
    "resting_retained_bytes": "resting_retained_texture_bytes",
}
FOOTPRINT_METRICS = frozenset({
    "peak_footprint_bytes",
    "resting_footprint_bytes",
    *ANON_OF_TOTAL.values(),
})
TIME_METRICS = frozenset({
    "first_frame_ms",
    "launch_duration_ms",
})
# What a start draws and holds by the renderer's own count, the same in each
# run of a build. A platform checks them from the day it has a budget for them.
COUNTED_METRICS = frozenset({
    "launch_passes",
    "peak_texture_bytes",
})
# Platforms and starts whose first-frame latency is explicitly budgeted so a
# frame-0 compile wait fails the gate at once.
FIRST_FRAME_BUDGETED_STARTS = frozenset({
    ("ios-sim-metal", "second"),
    ("macos-metal", "second"),
})
BYTE_METRICS = frozenset({
    "peak_footprint_bytes",
    "resting_footprint_bytes",
    "resting_retained_bytes",
    "peak_texture_bytes",
    *ANON_OF_TOTAL.values(),
})
MIN_DISTINCT_COLORS = 8
DEFAULT_SPAN_SECS = 10
# OS kernel and driver memory accounting drifts slightly across runs and runner states.
# Shared CI runners add a 25% (minimum 100 ms) duration slack for scheduling contention.
# Exclusive self-hosted platforms skip the 100 ms floor and keep a 10% share on top of
# the measured repeat spread. Pass counts and resting_retained_bytes keep zero slack.
FOOTPRINT_SHARE = 0.05
TIME_SHARE = 0.25
TIME_MIN_SLACK_MS = 100
EXCLUSIVE_TIME_SHARE = 0.10
EXCLUSIVE_TIME_PLATFORMS = frozenset({
    "linux-vulkan",
    "macos-metal",
    "macos-metal-warm",
    "web-webgpu",
    "web-webgl",
    "ios-sim-metal",
})
# A platform whose adapter draws in software: the hosted Windows VM and the
# Android emulator render on the CPU, so the time of a launch follows the speed
# of the VM (on Windows 209 to 508 ms of one second start over nine nights, in
# the emulator 590 to 3930 ms of a first start over eight, with 7 or 8 passes
# at the peak).
# Its launch time is reported and its passes and memory are gated.
WALL_TIME_REPORTED_PLATFORMS = frozenset({
    "windows-dx12",
    "android-emu",
})
# The driver of the iOS simulator writes commands into a pool of 64 KB blocks.
# How many of them a second start holds at its peak follows the timing: 15.06 to
# 16.37 MB in five runs of one build. Its passes and textures, which are the same
# in each run, are checked instead.
PEAK_REPORTED_STARTS = frozenset({
    ("ios-sim-metal", "second", "peak_footprint_bytes"),
})
METAL_CACHE_MODES = ("auto", "cold", "warm")
DARWIN_BUNDLE_ID_PREFIX = "dev.cranpose.effect-launch."
DARWIN_BUNDLE_ID_RE = re.compile(
    r"^dev\.cranpose\.effect-launch\.(cold|warm)\.(\d+)\.[0-9a-f]{10}$"
)
DARWIN_RUN_RECORDS_DIRNAME = "dev.cranpose.effect-launch.runs"
DARWIN_RUN_RECORD_VERSION = 1
DARWIN_RUN_RECORD_TMP_RE = re.compile(
    r"^dev\.cranpose\.effect-launch\.(cold|warm)\.(\d+)\.[0-9a-f]{10}\.json\.tmp\.(\d+)$"
)
# AGXMetal lazily flips driver-internal slabs in these two categories between
# dirty and reclaimable long after GPU work stops, swinging raw phys_footprint
# by 40..137 MB while MTLDevice.currentAllocatedSize stays constant.
DARWIN_DRIVER_GRAPHICS_CATEGORIES = (
    "Owned physical footprint (unmapped) (graphics)",
    "IOAccelerator (graphics)",
)
DARWIN_EXCL_DRIVER_GFX_SOURCE = "footprint_excl_driver_gfx"
WEB_FOOTPRINT_SOURCE = "chrome_process_tree_rss"


class RowsSpec(NamedTuple):
    span_secs: int
    rows: dict[tuple[str, str, str], int]


class BudgetSpec(NamedTuple):
    span_secs: int
    rows: dict[tuple[str, str, str], tuple[int, int]]


def parse_span_directive(parts: list[str], path: Path, current: int | None) -> int:
    if len(parts) != 2:
        raise RuntimeError(f"bad span_secs directive in {path}: {' '.join(parts)}")
    if current is not None:
        raise RuntimeError(f"duplicate span_secs directive in {path}")
    try:
        span_secs = int(parts[1])
    except ValueError as error:
        raise RuntimeError(f"invalid span_secs directive in {path}: {parts[1]!r}") from error
    if span_secs < 1:
        raise RuntimeError(f"span_secs in {path} must be >= 1 (got {span_secs})")
    return span_secs


def metric_slack(metric: str, budget: int, platform: str = "") -> int:
    if metric in FOOTPRINT_METRICS:
        return int(budget * FOOTPRINT_SHARE)
    if metric in TIME_METRICS:
        if platform in EXCLUSIVE_TIME_PLATFORMS:
            return int(budget * EXCLUSIVE_TIME_SHARE)
        return max(TIME_MIN_SLACK_MS, int(budget * TIME_SHARE))
    return 0


class AppleSimSpec(NamedTuple):
    label: str
    runtime_token: str
    preferred_device_type: str
    device_family_prefix: str
    set_prefix: str
    use_cache_file: bool


DEFAULT_BUDGET = Path(__file__).resolve().with_name("effect_launch_budget.txt")
APPLE_SIM_SCRATCH_ROOT = "/Users/Shared"
APPLE_SIM_STALE_SET_SECONDS = 3600
WATCHOS_SIM_SPEC = AppleSimSpec(
    label="watchOS",
    runtime_token=".watchOS-",
    preferred_device_type="com.apple.CoreSimulator.SimDeviceType.Apple-Watch-Series-9-45mm",
    device_family_prefix="Apple Watch",
    set_prefix="cranpose-watch-bench-",
    use_cache_file=False,
)
IOS_SIM_SPEC = AppleSimSpec(
    label="iOS",
    runtime_token=".iOS-",
    preferred_device_type="com.apple.CoreSimulator.SimDeviceType.iPhone-16",
    device_family_prefix="iPhone",
    set_prefix="cranpose-ios-bench-",
    use_cache_file=True,
)
CORESIMULATOR_DIED = (
    "Mach error -308",
    "device is not booted",
    "Bad or unknown session",
    "in current state: Shut",
    "not available for spawning processes",
)
ANDROID_REMOTE_BIN = "/data/local/tmp/cranpose-effect-layers-launch"
ANDROID_REMOTE_CACHE = "/data/local/tmp/cranpose-effect-layers-pipelines.cache"
RUSAGE_INFO_V4 = 4


class RusageInfoV4(ctypes.Structure):
    _fields_ = [
        ("ri_uuid", ctypes.c_uint8 * 16),
        ("ri_user_time", ctypes.c_uint64),
        ("ri_system_time", ctypes.c_uint64),
        ("ri_pkg_idle_wkups", ctypes.c_uint64),
        ("ri_interrupt_wkups", ctypes.c_uint64),
        ("ri_pageins", ctypes.c_uint64),
        ("ri_wired_size", ctypes.c_uint64),
        ("ri_resident_size", ctypes.c_uint64),
        ("ri_phys_footprint", ctypes.c_uint64),
        ("ri_proc_start_abstime", ctypes.c_uint64),
        ("ri_proc_exit_abstime", ctypes.c_uint64),
        ("ri_child_user_time", ctypes.c_uint64),
        ("ri_child_system_time", ctypes.c_uint64),
        ("ri_child_pkg_idle_wkups", ctypes.c_uint64),
        ("ri_child_interrupt_wkups", ctypes.c_uint64),
        ("ri_child_pageins", ctypes.c_uint64),
        ("ri_child_elapsed_abstime", ctypes.c_uint64),
        ("ri_diskio_bytesread", ctypes.c_uint64),
        ("ri_diskio_byteswritten", ctypes.c_uint64),
        ("ri_cpu_time_qos_default", ctypes.c_uint64),
        ("ri_cpu_time_qos_maintenance", ctypes.c_uint64),
        ("ri_cpu_time_qos_background", ctypes.c_uint64),
        ("ri_cpu_time_qos_utility", ctypes.c_uint64),
        ("ri_cpu_time_qos_legacy", ctypes.c_uint64),
        ("ri_cpu_time_qos_user_initiated", ctypes.c_uint64),
        ("ri_cpu_time_qos_user_interactive", ctypes.c_uint64),
        ("ri_billed_system_time", ctypes.c_uint64),
        ("ri_serviced_system_time", ctypes.c_uint64),
        ("ri_logical_writes", ctypes.c_uint64),
        ("ri_lifetime_max_phys_footprint", ctypes.c_uint64),
        ("ri_instructions", ctypes.c_uint64),
        ("ri_cycles", ctypes.c_uint64),
        ("ri_billed_energy", ctypes.c_uint64),
        ("ri_serviced_energy", ctypes.c_uint64),
        ("ri_interval_max_phys_footprint", ctypes.c_uint64),
        ("ri_runnable_time", ctypes.c_uint64),
    ]


class ProcessMemoryCountersEx(ctypes.Structure):
    _fields_ = [
        ("cb", ctypes.c_uint32),
        ("PageFaultCount", ctypes.c_uint32),
        ("PeakWorkingSetSize", ctypes.c_size_t),
        ("WorkingSetSize", ctypes.c_size_t),
        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPagedPoolUsage", ctypes.c_size_t),
        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
        ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
        ("PagefileUsage", ctypes.c_size_t),
        ("PeakPagefileUsage", ctypes.c_size_t),
        ("PrivateUsage", ctypes.c_size_t),
    ]


def require_int(entry: dict, field: str, label: str, *, minimum: int = 0) -> int:
    value = entry.get(field)
    if isinstance(value, bool) or not isinstance(value, int):
        raise RuntimeError(f"{label} field '{field}' must be an integer (got {value!r})")
    if value < minimum:
        raise RuntimeError(f"{label} field '{field}' must be >= {minimum} (got {value})")
    return value


def require_int_list(entry: dict, field: str, label: str, *, non_empty: bool = True) -> list[int]:
    value = entry.get(field)
    if not isinstance(value, list):
        raise RuntimeError(f"{label} field '{field}' must be a list")
    if non_empty and not value:
        raise RuntimeError(f"{label} field '{field}' must not be empty")
    for idx, item in enumerate(value):
        if isinstance(item, bool) or not isinstance(item, int) or item < 0:
            raise RuntimeError(
                f"{label} field '{field}[{idx}]' must be a non-negative integer (got {item!r})"
            )
    return value


def validate_start_entry(platform: str, start: str, entry: object) -> None:
    label = f"report for {platform} {start}"
    if not isinstance(entry, dict):
        raise RuntimeError(f"{label} must be a JSON object")
    if entry.get("benchmark") != "effect_layers_launch":
        raise RuntimeError(f"{label} has unexpected benchmark {entry.get('benchmark')!r}")
    if entry.get("platform") != platform:
        raise RuntimeError(f"{label} platform {entry.get('platform')!r} != {platform!r}")
    if entry.get("start") != start:
        raise RuntimeError(f"{label} start {entry.get('start')!r} != {start!r}")
    require_int(entry, "pid", label, minimum=1)

    passes = require_int_list(entry, "first_frame_passes", label, non_empty=True)
    if sum(passes) <= 0:
        raise RuntimeError(f"{label} has zero total passes in first_frame_passes")
    frame0_passes = require_int(entry, "frame0_passes", label, minimum=0)
    if frame0_passes != passes[0]:
        raise RuntimeError(
            f"{label} frame0_passes ({frame0_passes}) != first_frame_passes[0] ({passes[0]})"
        )
    rest_frames = require_int(entry, "rest_frames", label, minimum=1)
    resting_trace_start = require_int(entry, "resting_trace_start", label, minimum=1)
    if resting_trace_start >= len(passes):
        raise RuntimeError(
            f"{label} resting_trace_start ({resting_trace_start}) leaves no resting passes "
            f"in first_frame_passes (len={len(passes)})"
        )
    resting_tail = passes[resting_trace_start:]
    if len(resting_tail) != rest_frames:
        raise RuntimeError(
            f"{label} resting trace length ({len(resting_tail)}) != rest_frames ({rest_frames})"
        )
    settled_frame = require_int(entry, "settled_frame", label, minimum=0)
    if settled_frame >= resting_trace_start:
        raise RuntimeError(
            f"{label} settled_frame ({settled_frame}) must precede resting_trace_start "
            f"({resting_trace_start})"
        )

    span_secs = require_int(entry, "span_secs", label, minimum=1)
    span_elapsed_ms = require_int(entry, "span_elapsed_ms", label, minimum=span_secs * 1000)
    first_frame_ms = require_int(entry, "first_frame_ms", label, minimum=0)
    launch_duration_ms = require_int(entry, "launch_duration_ms", label, minimum=1)
    if first_frame_ms > launch_duration_ms:
        raise RuntimeError(
            f"{label} first_frame_ms ({first_frame_ms}) > launch_duration_ms ({launch_duration_ms})"
        )
    if launch_duration_ms > span_elapsed_ms:
        raise RuntimeError(
            f"{label} launch_duration_ms ({launch_duration_ms}) > span_elapsed_ms ({span_elapsed_ms})"
        )

    fps_by_second = require_int_list(entry, "fps_by_second", label, non_empty=True)
    if len(fps_by_second) != span_secs:
        raise RuntimeError(
            f"{label} fps_by_second length ({len(fps_by_second)}) != span_secs ({span_secs})"
        )
    total_frames = require_int(entry, "total_frames", label, minimum=1)
    if sum(fps_by_second) != total_frames:
        raise RuntimeError(
            f"{label} sum(fps_by_second) ({sum(fps_by_second)}) != total_frames ({total_frames})"
        )
    idle_polls = require_int(entry, "idle_polls", label, minimum=0)
    resting_frame_count = require_int(entry, "resting_frame_count", label, minimum=0)
    resting_idle_polls = require_int(entry, "resting_idle_polls", label, minimum=0)
    if resting_idle_polls > idle_polls:
        raise RuntimeError(
            f"{label} resting_idle_polls ({resting_idle_polls}) > idle_polls ({idle_polls})"
        )
    if resting_trace_start + resting_frame_count != total_frames:
        raise RuntimeError(
            f"{label} resting_trace_start ({resting_trace_start}) + resting_frame_count "
            f"({resting_frame_count}) != total_frames ({total_frames})"
        )
    resting_checks = resting_frame_count + resting_idle_polls
    if resting_checks < rest_frames:
        raise RuntimeError(
            f"{label} resting checks ({resting_checks}) < rest_frames ({rest_frames})"
        )

    resting_passes = require_int(entry, "resting_passes", label, minimum=0)
    if resting_frame_count == 0 and resting_passes != 0:
        raise RuntimeError(
            f"{label} resting_passes ({resting_passes}) must be 0 when resting_frame_count is 0"
        )
    tail_max = max(resting_tail)
    if resting_passes < tail_max:
        raise RuntimeError(
            f"{label} resting_passes ({resting_passes}) < max(resting trace) ({tail_max})"
        )
    if resting_checks == rest_frames and resting_passes != tail_max:
        raise RuntimeError(
            f"{label} resting_passes ({resting_passes}) != max(resting trace) ({tail_max})"
        )
    peak_passes = require_int(entry, "peak_passes", label, minimum=1)
    expected_peak = max(max(passes), resting_passes)
    if peak_passes != expected_peak:
        raise RuntimeError(
            f"{label} peak_passes ({peak_passes}) != max(first_frame_passes, resting_passes) "
            f"({expected_peak})"
        )

    require_int(entry, "distinct_sample_colors", label, minimum=MIN_DISTINCT_COLORS)
    peak_fp = require_int(entry, "peak_footprint_bytes", label, minimum=1)
    rest_fp = require_int(entry, "resting_footprint_bytes", label, minimum=1)
    if peak_fp < rest_fp:
        raise RuntimeError(
            f"{label} peak_footprint_bytes ({peak_fp}) < resting_footprint_bytes ({rest_fp})"
        )
    source = entry.get("footprint_source")
    if not isinstance(source, str) or not source or source == "external":
        raise RuntimeError(f"{label} has invalid footprint_source {source!r}")
    if platform.startswith("web-"):
        if source != WEB_FOOTPRINT_SOURCE:
            raise RuntimeError(
                f"{label} must report browser process-tree memory "
                f"(expected footprint_source={WEB_FOOTPRINT_SOURCE!r}, got {source!r})"
            )
        require_int(entry, "browser_process_count", label, minimum=2)
        require_int(entry, "gpu_process_peak_rss_bytes", label, minimum=1)

    require_int(entry, "resting_retained_texture_bytes", label, minimum=0)
    gpu_peak = require_int(entry, "gpu_peak_bytes", label, minimum=0)
    gpu_rest = require_int(entry, "gpu_resting_bytes", label, minimum=0)
    if gpu_peak < gpu_rest:
        raise RuntimeError(
            f"{label} gpu_peak_bytes ({gpu_peak}) < gpu_resting_bytes ({gpu_rest})"
        )
    validate_disturbance_fields(entry, label)


def require_non_negative_number(entry: dict, field: str, label: str) -> float:
    value = entry.get(field)
    if isinstance(value, bool) or not isinstance(value, (int, float)) or value < 0:
        raise RuntimeError(f"{label} has invalid {field} {value!r} (expected number >= 0)")
    return float(value)


def validate_disturbance_fields(entry: dict, label: str) -> None:
    if "disturbed" in entry and not isinstance(entry["disturbed"], bool):
        raise RuntimeError(f"{label} has invalid disturbed {entry['disturbed']!r} (expected bool)")
    if "attempts" in entry:
        require_int(entry, "attempts", label, minimum=1)
    for field in ("other_cores", "forks_per_sec"):
        if field in entry:
            require_non_negative_number(entry, field, label)
    if "other_forks" in entry:
        require_int(entry, "other_forks", label, minimum=0)
    if "disturbance_reasons" in entry:
        reasons = entry["disturbance_reasons"]
        if not isinstance(reasons, list) or not all(isinstance(item, str) for item in reasons):
            raise RuntimeError(f"{label} has invalid disturbance_reasons {reasons!r}")
    if "disturbers" in entry:
        disturbers = entry["disturbers"]
        if not isinstance(disturbers, list):
            raise RuntimeError(f"{label} has invalid disturbers {disturbers!r}")
        for row in disturbers:
            if not isinstance(row, dict) or not isinstance(row.get("command"), str):
                raise RuntimeError(f"{label} has invalid disturber row {row!r}")
            require_non_negative_number(row, "cores", f"{label} disturber")


def disturbed_starts_from_report(report: dict) -> dict[tuple[str, str], str]:
    platform = report["platform"]
    found: dict[tuple[str, str], str] = {}
    for start in STARTS:
        entry = report["starts"][start]
        if entry.get("disturbed") is True:
            found[(platform, start)] = host_disturber.format_disturbance(entry)
    return found


def comparison_exit_code(ok: bool, lines: list[str]) -> int:
    if ok:
        return 0
    for line in lines:
        if "  ROSE " in line or line.endswith(" missing from the run") or line.startswith("no budget rows found"):
            return 1
    return DISTURBED_EXIT_CODE


def disturbance_config_from_args(args: argparse.Namespace) -> DisturbanceConfig:
    defaults = host_disturber.config_from_env()
    max_other = getattr(args, "max_other_cores", None)
    max_forks = getattr(args, "max_forks_per_sec", None)
    quiet_wait = getattr(args, "quiet_wait_secs", None)
    return DisturbanceConfig(
        max_other_cores=defaults.max_other_cores if max_other is None else max_other,
        max_forks_per_sec=defaults.max_forks_per_sec if max_forks is None else max_forks,
        quiet_wait_secs=defaults.quiet_wait_secs if quiet_wait is None else quiet_wait,
    )


def validate_report(
    report: object,
    expected_platform: str | None = None,
    expected_span_secs: int | None = None,
) -> dict:
    """Validate report structure, frame evidence, wall-clock span, and footprint."""
    if not isinstance(report, dict):
        raise RuntimeError("report root must be a JSON object")
    platform = report.get("platform")
    if not isinstance(platform, str) or not platform:
        raise RuntimeError(f"report platform must be a non-empty string (got {platform!r})")
    if expected_platform is not None and platform != expected_platform:
        raise RuntimeError(
            f"report platform {platform!r} does not match expected platform {expected_platform!r}"
        )
    starts = report.get("starts")
    if not isinstance(starts, dict):
        raise RuntimeError(f"report for {platform} is missing 'starts' object")
    for start in STARTS:
        if start not in starts:
            raise RuntimeError(f"report for {platform} is missing start '{start}'")
    extra = sorted(set(starts.keys()) - set(STARTS))
    if extra:
        raise RuntimeError(f"report for {platform} has unexpected starts: {', '.join(extra)}")
    for start in STARTS:
        validate_start_entry(platform, start, starts[start])
    first_span = starts["first"]["span_secs"]
    second_span = starts["second"]["span_secs"]
    if first_span != second_span:
        raise RuntimeError(
            f"report for {platform} has unequal start spans: first={first_span}s second={second_span}s"
        )
    if expected_span_secs is not None and first_span != expected_span_secs:
        raise RuntimeError(
            f"report for {platform} span_secs ({first_span}) != budget span_secs ({expected_span_secs})"
        )
    if platform.startswith("web-") and starts["first"]["pid"] == starts["second"]["pid"]:
        raise RuntimeError(
            f"report for {platform} reused browser pid {starts['first']['pid']} across starts"
        )
    return report


def load_report(
    path: Path,
    expected_platform: str | None = None,
    expected_span_secs: int | None = None,
) -> dict:
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise RuntimeError(f"failed to read report {path}: {error}") from error
    return validate_report(raw, expected_platform, expected_span_secs)


def read_darwin_footprint(pid: int) -> tuple[int, int, str]:
    """Return (resting_bytes, peak_bytes, source) via proc_pid_rusage RUSAGE_INFO_V4."""
    libproc = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
    info = RusageInfoV4()
    res = libproc.proc_pid_rusage(ctypes.c_int(pid), ctypes.c_int(RUSAGE_INFO_V4), ctypes.byref(info))
    if res != 0:
        err = ctypes.get_errno()
        raise RuntimeError(f"proc_pid_rusage(pid={pid}) failed with errno {err}")
    resting = int(info.ri_phys_footprint)
    peak = max(resting, int(info.ri_lifetime_max_phys_footprint))
    return resting, peak, "rusage_phys_footprint"


def read_windows_footprint(pid: int) -> tuple[int, int, str]:
    """Return (resting_bytes, peak_bytes, source) via K32GetProcessMemoryInfo."""
    PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    handle = kernel32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, int(pid))
    if not handle:
        err = ctypes.get_last_error()
        raise RuntimeError(f"OpenProcess(pid={pid}) failed with error {err}")
    try:
        counters = ProcessMemoryCountersEx()
        counters.cb = ctypes.sizeof(counters)
        ok = kernel32.K32GetProcessMemoryInfo(handle, ctypes.byref(counters), counters.cb)
        if not ok:
            err = ctypes.get_last_error()
            raise RuntimeError(f"K32GetProcessMemoryInfo(pid={pid}) failed with error {err}")
        resting = int(counters.WorkingSetSize)
        peak = max(resting, int(counters.PeakWorkingSetSize))
        return resting, peak, "win32_working_set"
    finally:
        kernel32.CloseHandle(handle)


def read_darwin_footprint_excl_driver_gfx(
    pid: int, gpu_resting_bytes: int
) -> tuple[int, int, str, int, int]:
    """Return resting footprint excluding unowned AGXMetal driver graphics slabs."""
    if gpu_resting_bytes <= 0:
        raise RuntimeError(
            f"gpu_resting_bytes must be > 0 from the renderer's active Metal device "
            f"(got {gpu_resting_bytes})"
        )
    with tempfile.TemporaryDirectory(prefix="cranpose-effect-fp-") as tmp:
        out_path = Path(tmp) / "footprint.json"
        done = subprocess.run(
            ["footprint", "-p", str(pid), "-f", "bytes", "-j", str(out_path)],
            capture_output=True,
            text=True,
            check=False,
            timeout=30,
        )
        if done.returncode != 0 or not out_path.is_file():
            raise RuntimeError(
                f"footprint(pid={pid}) failed ({done.returncode}): {done.stderr.strip()}"
            )
        data = json.loads(out_path.read_text(encoding="utf-8"))
    processes = data.get("processes")
    if not isinstance(processes, list) or not processes:
        raise RuntimeError(f"footprint(pid={pid}) returned no processes")
    proc_info = next((p for p in processes if p.get("pid") == pid), None)
    if proc_info is None:
        raise RuntimeError(f"footprint(pid={pid}) omitted target process from JSON output")
    fp_total = int(proc_info["footprint"])
    categories = proc_info.get("categories")
    if not isinstance(categories, dict):
        raise RuntimeError(f"footprint(pid={pid}) returned no category map")
    driver_gfx = 0
    for name in DARWIN_DRIVER_GRAPHICS_CATEGORIES:
        cat = categories.get(name)
        if isinstance(cat, dict):
            driver_gfx += int(cat.get("dirty", 0)) + int(cat.get("swapped", 0))
    unowned_driver_gfx = max(0, driver_gfx - gpu_resting_bytes)
    resting = fp_total - unowned_driver_gfx
    if resting <= 0:
        raise RuntimeError(
            f"footprint(pid={pid}) adjusted resting <= 0 "
            f"(total={fp_total}, driver_gfx={driver_gfx}, gpu_resting={gpu_resting_bytes})"
        )
    _, rusage_peak, _ = read_darwin_footprint(pid)
    peak = max(rusage_peak, fp_total, resting)
    return resting, peak, DARWIN_EXCL_DRIVER_GFX_SOURCE, fp_total, unowned_driver_gfx


def read_external_footprint(pid: int) -> tuple[int, int, str]:
    if sys.platform == "darwin":
        return read_darwin_footprint(pid)
    if sys.platform == "win32":
        return read_windows_footprint(pid)
    raise RuntimeError(f"no external footprint reader on {sys.platform}")


def extract_json_line(text: str) -> dict:
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("{") and '"effect_layers_launch"' in stripped:
            return json.loads(stripped)
    raise RuntimeError(f"no effect_layers_launch JSON line found in output:\n{text}")


def format_value(metric: str, value: int) -> str:
    if metric in BYTE_METRICS:
        return f"{value:>12d} ({value / (1024 * 1024):6.2f} MiB)"
    if metric in TIME_METRICS:
        return f"{value:>12d} ms          "
    return f"{value:>12d}             "


def format_delta(metric: str, delta: int) -> str:
    if metric in BYTE_METRICS:
        return f"{delta:+11d} ({delta / (1024 * 1024):+6.2f} MiB)"
    if metric in TIME_METRICS:
        return f"{delta:+11d} ms          "
    return f"{delta:+11d}             "


def rows_from_report(
    report: dict,
    expected_platform: str | None = None,
    expected_span_secs: int | None = None,
) -> dict[tuple[str, str, str], int]:
    validated = validate_report(report, expected_platform, expected_span_secs)
    platform = validated["platform"]
    starts = validated["starts"]
    rows: dict[tuple[str, str, str], int] = {}
    for start in STARTS:
        rows.update(rows_of_start(platform, start, starts[start]))
    return rows


def rows_of_start(platform: str, start: str, entry: dict) -> dict[tuple[str, str, str], int]:
    counted = {
        "launch_passes": sum(entry["first_frame_passes"][: entry["resting_trace_start"]]),
        "peak_texture_bytes": sum(
            require_int(entry, field, f"{platform} {start}", minimum=0)
            for field in ("peak_retained_texture_bytes", "peak_transient_texture_bytes")
        ),
    }
    rows = {
        (platform, start, metric): counted[metric]
        if metric in counted
        else entry[ENTRY_FIELD_OF_METRIC.get(metric, metric)]
        for metric in METRICS
    }
    for anon in ANON_OF_TOTAL.values():
        if anon in entry:
            rows[(platform, start, anon)] = require_int(entry, anon, f"{platform} {start}", minimum=1)
    return rows


def budget_margin(key: tuple[str, str, str], budget: int, spread: int) -> int:
    platform, _, metric = key
    return spread + metric_slack(metric, budget, platform)


SlowCheck = Callable[[dict], str | None]


def slow_second_start(
    platform: str, budgets: dict[tuple[str, str, str], tuple[int, int]]
) -> SlowCheck:
    """Names the times of a second start over their limits, where nothing else is
    over. A second start lasts a few display frames, so one late wake of the host
    puts it over. A compile wait of the framework is there in the rerun too."""

    def slow(entry: dict) -> str | None:
        over: dict[str, str] = {}
        for key, value in rows_of_start(platform, "second", entry).items():
            if key not in budgets:
                continue
            budget, spread = budgets[key]
            limit = budget + budget_margin(key, budget, spread)
            if value > limit:
                over[key[2]] = f"{key[2]} {value} > {limit}"
        if not over or not TIME_METRICS.issuperset(over):
            return None
        return ", ".join(over.values())

    return slow


def reported_only(key: tuple[str, str, str], rows: dict[tuple[str, str, str], int]) -> bool:
    """Whether the run reports the row without a limit: the launch time of a
    software adapter, an unbudgeted first-frame time, the peak of a simulator's
    second start, or a total footprint that the run checks by its anonymous
    pages."""
    platform, start, metric = key
    if key in PEAK_REPORTED_STARTS:
        return True
    if metric in TIME_METRICS and platform in WALL_TIME_REPORTED_PLATFORMS:
        return True
    if metric == "first_frame_ms" and (platform, start) not in FIRST_FRAME_BUDGETED_STARTS:
        return True
    anon = ANON_OF_TOTAL.get(metric)
    return anon is not None and (platform, start, anon) in rows


def budgeted_by_total(
    key: tuple[str, str, str], budgets: dict[tuple[str, str, str], tuple[int, int]]
) -> bool:
    """Whether the row is anonymous pages of a start whose budget checks the total."""
    platform, start, metric = key
    return any(
        anon == metric and (platform, start, total) in budgets
        for total, anon in ANON_OF_TOTAL.items()
    )


def render_rows_text(rows: dict[tuple[str, str, str], int], span_secs: int) -> str:
    lines = [f"span_secs {span_secs}"]
    lines.extend(
        f"{platform} {start} {metric} {value}"
        for (platform, start, metric), value in rows.items()
    )
    return "\n".join(lines) + "\n"


def load_rows(path: Path) -> RowsSpec:
    span_secs: int | None = None
    rows: dict[tuple[str, str, str], int] = {}
    with path.open(encoding="utf-8") as handle:
        for raw in handle:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if parts[0] == "span_secs":
                span_secs = parse_span_directive(parts, path, span_secs)
                continue
            if len(parts) != 4:
                raise RuntimeError(f"bad row line in {path}: {raw.rstrip()}")
            key = (parts[0], parts[1], parts[2])
            if key in rows:
                raise RuntimeError(f"duplicate row key {key} in {path}")
            rows[key] = int(parts[3])
    if span_secs is None:
        raise RuntimeError(f"missing span_secs directive in {path}")
    return RowsSpec(span_secs, rows)


def load_budget(path: Path, platform_filter: str | None = None) -> BudgetSpec:
    span_secs: int | None = None
    budgets: dict[tuple[str, str, str], tuple[int, int]] = {}
    with path.open(encoding="utf-8") as handle:
        for raw in handle:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if parts[0] == "span_secs":
                span_secs = parse_span_directive(parts, path, span_secs)
                continue
            if len(parts) != 5:
                raise RuntimeError(f"bad budget line in {path}: {raw.rstrip()}")
            platform, start, metric = parts[0], parts[1], parts[2]
            if platform_filter is not None and platform != platform_filter:
                continue
            budget = int(parts[3])
            spread = int(parts[4])
            if budget < 0 or spread < 0:
                raise RuntimeError(f"negative budget or spread in {path}: {raw.rstrip()}")
            key = (platform, start, metric)
            if key in budgets:
                raise RuntimeError(f"duplicate budget key {key} in {path}")
            budgets[key] = (budget, spread)
    if span_secs is None:
        raise RuntimeError(f"missing span_secs directive in {path}")
    return BudgetSpec(span_secs, budgets)


def compare_rows(
    rows: dict[tuple[str, str, str], int],
    budgets: dict[tuple[str, str, str], tuple[int, int]],
    platform_filter: str | None = None,
    *,
    disturbed_starts: dict[tuple[str, str], str] | None = None,
) -> tuple[bool, list[str]]:
    if platform_filter is not None:
        rows = {k: v for k, v in rows.items() if k[0] == platform_filter}
        budgets = {k: v for k, v in budgets.items() if k[0] == platform_filter}
    if not budgets:
        target = platform_filter or "all platforms"
        return False, [f"no budget rows found for {target}"]
    failed = False
    lines: list[str] = []
    ordered_keys = list(budgets.keys()) + [k for k in rows.keys() if k not in budgets]
    for key in ordered_keys:
        platform, start, metric = key
        prefix = f"{platform:<18} {start:<6} {metric:<24}"
        if key not in rows:
            lines.append(f"{prefix} missing from the run")
            failed = True
            continue
        actual = rows[key]
        if key not in budgets and (
            metric in COUNTED_METRICS
            or reported_only(key, rows)
            or budgeted_by_total(key, budgets)
        ):
            lines.append(f"{prefix} {format_value(metric, actual)}  reported")
            continue
        if key not in budgets:
            lines.append(f"{prefix} {format_value(metric, actual)}  ROSE {metric} (no budget)")
            failed = True
            continue
        budget, spread = budgets[key]
        margin = budget_margin(key, budget, spread)
        limit = budget + margin
        low = budget - margin
        delta = actual - budget
        is_disturbed = disturbed_starts is not None and (platform, start) in disturbed_starts
        if actual > limit:
            if is_disturbed:
                assert disturbed_starts is not None
                detail = disturbed_starts[(platform, start)]
                verdict = f"disturbed {metric} ({detail})" if detail else f"disturbed {metric}"
            else:
                verdict = f"ROSE {metric}"
            failed = True
        elif actual < low:
            verdict = f"fell {metric}"
            if is_disturbed:
                verdict = f"{verdict} (disturbed)"
        else:
            verdict = "ok (disturbed)" if is_disturbed else "ok"
        lines.append(
            f"{prefix} {format_value(metric, actual)}  "
            f"budget {budget:>11d} (+{margin:<9d})  "
            f"delta {format_delta(metric, delta)}  {verdict}"
        )
    return (not failed), lines


def print_launch_summary(report: dict) -> None:
    platform = report["platform"]
    for start in STARTS:
        entry = report["starts"][start]
        passes = entry["first_frame_passes"]
        passes_preview = (
            str(passes)
            if len(passes) <= 24
            else f"[{', '.join(str(p) for p in passes[:12])}, ...({len(passes)} total)..., "
                 f"{', '.join(str(p) for p in passes[-6:])}]"
        )
        peak_mib = entry["peak_footprint_bytes"] / (1024 * 1024)
        rest_mib = entry["resting_footprint_bytes"] / (1024 * 1024)
        gpu_peak_mib = entry["gpu_peak_bytes"] / (1024 * 1024)
        gpu_rest_mib = entry["gpu_resting_bytes"] / (1024 * 1024)
        ret_mib = entry["resting_retained_texture_bytes"] / (1024 * 1024)
        fps_by_s = entry["fps_by_second"]
        mean_fps = entry["total_frames"] / entry["span_secs"]
        extra = ""
        if "gpu_process_rss_bytes" in entry:
            extra = (
                f" procs={entry.get('browser_process_count', 0)}"
                f" gpu_proc={entry['gpu_process_rss_bytes'] / (1024 * 1024):.2f}MiB"
            )
        if entry.get("attempts", 1) > 1:
            extra += f" attempts={entry['attempts']}"
        if "first_attempt" in entry:
            earlier = entry["first_attempt"]
            extra += (
                f" attempt_1_first_ms={earlier['first_frame_ms']}"
                f" attempt_1_launch_ms={earlier['launch_duration_ms']}"
            )
        if "other_cores" in entry:
            extra += f" other_cores={entry['other_cores']:.2f}"
        if "forks_per_sec" in entry:
            extra += f" forks_per_s={entry['forks_per_sec']:.1f}"
        if "peak_anon_bytes" in entry and "resting_anon_bytes" in entry:
            extra += (
                f" anon_peak={entry['peak_anon_bytes'] / (1024 * 1024):.2f}MiB"
                f" file_at_peak={entry['peak_sample_file_bytes'] / (1024 * 1024):.2f}MiB"
                f" anon_rest={entry['resting_anon_bytes'] / (1024 * 1024):.2f}MiB"
                f" file_rest={entry['resting_file_bytes'] / (1024 * 1024):.2f}MiB"
            )
        if entry.get("disturbed"):
            detail = host_disturber.format_disturbance(entry)
            extra += f" disturbed=true({detail})" if detail else " disturbed=true"
        print(
            f"[{platform} {start}] pid={entry['pid']} adapter={entry.get('adapter', '?')} "
            f"backend={entry.get('backend', '?')} source={entry['footprint_source']} "
            f"span={entry['span_secs']}s first_ms={entry['first_frame_ms']} "
            f"launch_ms={entry['launch_duration_ms']} presented={entry['total_frames']} "
            f"idle_polls={entry['idle_polls']} fps_by_s={fps_by_s} "
            f"mean_fps={mean_fps:.1f} settled_frame={entry['settled_frame']} "
            f"passes={passes_preview} colors={entry['distinct_sample_colors']} "
            f"peak={peak_mib:.2f}MiB rest={rest_mib:.2f}MiB "
            f"gpu_peak={gpu_peak_mib:.2f}MiB gpu_rest={gpu_rest_mib:.2f}MiB "
            f"retained={ret_mib:.2f}MiB{extra}"
        )


def run_held_process(
    cmd: list[str],
    timeout_s: int,
    needs_external_fp: bool,
    *,
    exclude_darwin_driver_gfx: bool = False,
    on_spawn: Callable[[int | None], None] | None = None,
    disturbance_config: DisturbanceConfig | None = None,
    profile_markers: tuple[str, ...] = (),
) -> dict:
    monitor = (
        host_disturber.HostDisturberMonitor(
            disturbance_config,
            profile_markers=profile_markers,
            track_self_times=True,
        ).start()
        if disturbance_config is not None
        else None
    )
    monitor_stopped = False
    try:
        proc = subprocess.Popen(
            cmd,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
    except BaseException:
        if monitor is not None:
            monitor.stop()
        raise
    if monitor is not None:
        monitor.exclude_pid(proc.pid)
    sampler = ResidentSampler(proc.pid).start() if sys.platform.startswith("linux") else None
    stderr_text = ""
    stdout_lines: list[str] = []
    entry: dict | None = None
    line_queue: queue.Queue[str | None] = queue.Queue()

    def pump_stdout() -> None:
        assert proc.stdout is not None
        try:
            for line in proc.stdout:
                line_queue.put(line)
        finally:
            line_queue.put(None)

    reader = threading.Thread(target=pump_stdout, daemon=True)
    reader.start()
    try:
        if on_spawn is not None:
            on_spawn(proc.pid)
        assert proc.stdin is not None
        deadline = time.monotonic() + timeout_s
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise RuntimeError(
                    f"timed out after {timeout_s}s waiting for JSON report: {' '.join(cmd)}"
                )
            try:
                line = line_queue.get(timeout=remaining)
            except queue.Empty as exc:
                raise RuntimeError(
                    f"timed out after {timeout_s}s waiting for JSON report: {' '.join(cmd)}"
                ) from exc
            if line is None:
                break
            stdout_lines.append(line)
            stripped = line.strip()
            if stripped.startswith("{") and '"effect_layers_launch"' in stripped:
                entry = json.loads(stripped)
                if sampler is not None and entry.get("pid") in (None, proc.pid):
                    entry.update(sampler.stop())
                if monitor is not None and isinstance(entry.get("pid"), int):
                    monitor.exclude_pid(entry["pid"])
                break
        if entry is None:
            proc.wait(timeout=max(1, int(timeout_s)))
            assert proc.stderr is not None
            stderr_text = proc.stderr.read()
            raise RuntimeError(
                f"command exited ({proc.returncode}) without JSON report: {' '.join(cmd)}\n"
                f"stdout:\n{''.join(stdout_lines)}\nstderr:\n{stderr_text}"
            )
        if needs_external_fp and (
            entry.get("resting_footprint_bytes") is None
            or entry.get("peak_footprint_bytes") is None
        ):
            target_pid = int(entry.get("pid") or proc.pid)
            if exclude_darwin_driver_gfx and sys.platform == "darwin":
                if entry.get("backend") != "Metal":
                    raise RuntimeError(
                        f"native macOS driver graphics accounting requires Metal backend "
                        f"(got {entry.get('backend')!r})"
                    )
                gpu_rest = require_int(entry, "gpu_resting_bytes", "launch", minimum=1)
                resting, peak, source, raw_rest, unowned_gfx = (
                    read_darwin_footprint_excl_driver_gfx(target_pid, gpu_rest)
                )
                entry["raw_resting_footprint_bytes"] = raw_rest
                entry["driver_unowned_graphics_bytes"] = unowned_gfx
            else:
                resting, peak, source = read_external_footprint(target_pid)
            entry["resting_footprint_bytes"] = resting
            entry["peak_footprint_bytes"] = peak
            entry["footprint_source"] = source
        proc.stdin.close()
        proc.wait(timeout=max(1, int(timeout_s)))
        reader.join(timeout=5)
        if monitor is not None:
            host_disturber.apply_disturbance(entry, monitor.stop())
            monitor_stopped = True
        assert proc.stderr is not None
        stderr_text = proc.stderr.read()
        if proc.returncode != 0:
            raise RuntimeError(
                f"command failed ({proc.returncode}): {' '.join(cmd)}\n"
                f"stdout:\n{''.join(stdout_lines)}\nstderr:\n{stderr_text}"
            )
    except BaseException:
        if proc.poll() is None:
            proc.kill()
            proc.wait(timeout=10)
        raise
    finally:
        if monitor is not None and not monitor_stopped:
            monitor.stop()
        if on_spawn is not None:
            on_spawn(None)
    for line in stderr_text.splitlines():
        if line.startswith("pixel_verify distinct_sample_colors="):
            entry["distinct_sample_colors"] = int(line.split("=", 1)[1].strip())
    return entry


def _extract_marked_section(text: str, start_marker: str, end_marker: str) -> str | None:
    start_idx = text.find(start_marker)
    if start_idx < 0:
        return None
    body_start = start_idx + len(start_marker)
    end_idx = text.find(end_marker, body_start)
    if end_idx < 0:
        return None
    return text[body_start:end_idx]


def run_android_once(
    serial: str,
    platform: str,
    start: str,
    extra_args: list[str],
    timeout_s: int,
    *,
    disturbance_config: DisturbanceConfig | None = None,
) -> dict:
    bench_cmd = " ".join(
        [
            ANDROID_REMOTE_BIN,
            f"--platform={platform}",
            f"--start={start}",
            f"--cache-file={ANDROID_REMOTE_CACHE}",
            "--verify-pixels",
            *extra_args,
        ]
    )
    remote_cmd = (
        f"printf '%s\\n' '{_ANDROID_STAT_BEFORE}'; cat /proc/stat; "
        f"printf '%s\\n' '{_ANDROID_STAT_BEFORE_END}'; "
        f"{bench_cmd}; rc=$?; "
        f"printf '%s\\n' '{_ANDROID_STAT_AFTER}'; cat /proc/stat; "
        f"printf '%s\\n' '{_ANDROID_TIMES_MARKER}'; times; "
        f"printf '%s\\n' '{_ANDROID_DONE_MARKER}'; exit $rc"
        if disturbance_config is not None
        else bench_cmd
    )
    started = time.monotonic()
    done = subprocess.run(
        ["adb", "-s", serial, "shell", remote_cmd],
        text=True,
        capture_output=True,
        timeout=timeout_s,
    )
    wall_secs = time.monotonic() - started
    if done.returncode != 0:
        raise RuntimeError(
            f"android launch failed ({done.returncode}): {remote_cmd}\n"
            f"stdout:\n{done.stdout}\nstderr:\n{done.stderr}"
        )
    entry = extract_json_line(done.stdout)
    if disturbance_config is not None:
        before_stat = _extract_marked_section(done.stdout, _ANDROID_STAT_BEFORE, _ANDROID_STAT_BEFORE_END)
        after_stat = _extract_marked_section(done.stdout, _ANDROID_STAT_AFTER, _ANDROID_TIMES_MARKER)
        times_text = _extract_marked_section(done.stdout, _ANDROID_TIMES_MARKER, _ANDROID_DONE_MARKER)
        if before_stat is not None and after_stat is not None:
            own_cpu = host_disturber.parse_shell_times_secs(times_text or "")
            summary = host_disturber.evaluate_proc_stat_pair(
                before_stat,
                after_stat,
                wall_secs=wall_secs,
                own_cpu_secs=own_cpu,
                config=disturbance_config,
            )
            host_disturber.apply_disturbance(entry, summary)
    for line in (done.stderr + "\n" + done.stdout).splitlines():
        if line.startswith("pixel_verify distinct_sample_colors="):
            entry["distinct_sample_colors"] = int(line.split("=", 1)[1].strip())
    return entry


def resolve_metal_cache_mode(args: argparse.Namespace) -> str | None:
    mode = getattr(args, "metal_cache", "auto")
    is_native_macos = (
        sys.platform == "darwin"
        and args.platform.startswith("macos-")
        and not args.sim_device
        and not args.watchos_sim
        and not args.ios_sim
        and not args.android_serial
    )
    if not is_native_macos:
        if mode != "auto":
            raise RuntimeError(f"--metal-cache={mode} applies only to native macOS runs")
        return None
    if mode != "auto":
        return mode
    if args.platform == "macos-metal":
        return "cold"
    if args.platform == "macos-metal-warm":
        return "warm"
    return None


def darwin_user_cache_dir() -> Path:
    done = subprocess.run(
        ["getconf", "DARWIN_USER_CACHE_DIR"],
        text=True,
        capture_output=True,
        check=True,
        timeout=10,
    )
    base = done.stdout.strip()
    if not base:
        raise RuntimeError("getconf DARWIN_USER_CACHE_DIR returned an empty path")
    return Path(base)


def pid_is_dead(pid: int) -> bool:
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return True
    except PermissionError:
        return False
    return False


def remove_darwin_bundle_cache(cache_root: Path, bundle_id: str) -> bool:
    if not DARWIN_BUNDLE_ID_RE.match(bundle_id):
        raise RuntimeError(f"refusing to delete non-gate cache entry: {bundle_id!r}")
    all_gone = True
    for parent in (cache_root, Path.home() / "Library" / "Caches"):
        target = parent / bundle_id
        if target.exists():
            shutil.rmtree(target, ignore_errors=True)
        if target.exists():
            all_gone = False
    return all_gone


def darwin_run_records_dir(cache_root: Path) -> Path:
    return cache_root / DARWIN_RUN_RECORDS_DIRNAME


def write_darwin_run_record(
    records_dir: Path, bundle_id: str, staged_dir: Path, child_pid: int | None
) -> None:
    if not DARWIN_BUNDLE_ID_RE.match(bundle_id):
        raise RuntimeError(f"refusing to write non-gate run record: {bundle_id!r}")
    records_dir.mkdir(parents=True, exist_ok=True)
    record_path = records_dir / f"{bundle_id}.json"
    tmp_path = records_dir / f"{bundle_id}.json.tmp.{os.getpid()}"
    payload = {
        "version": DARWIN_RUN_RECORD_VERSION,
        "gate_pid": os.getpid(),
        "bundle_id": bundle_id,
        "staged_dir": str(staged_dir),
        "child_pid": child_pid,
    }
    tmp_path.write_text(json.dumps(payload), encoding="utf-8")
    os.replace(tmp_path, record_path)


def remove_darwin_run_record(records_dir: Path, bundle_id: str) -> None:
    if not DARWIN_BUNDLE_ID_RE.match(bundle_id):
        raise RuntimeError(f"refusing to delete non-gate run record: {bundle_id!r}")
    for candidate in (
        records_dir / f"{bundle_id}.json",
        records_dir / f"{bundle_id}.json.tmp.{os.getpid()}",
    ):
        try:
            candidate.unlink()
        except FileNotFoundError:
            pass


def darwin_allowed_temp_roots() -> set[Path]:
    roots = set()
    for raw in (tempfile.gettempdir(), "/tmp"):
        try:
            roots.add(Path(raw).resolve())
        except OSError:
            pass
    done = subprocess.run(
        ["getconf", "DARWIN_USER_TEMP_DIR"],
        text=True,
        capture_output=True,
        check=False,
        timeout=5,
    )
    user_tmp = done.stdout.strip() if done.returncode == 0 else ""
    if user_tmp:
        try:
            roots.add(Path(user_tmp).resolve())
        except OSError:
            pass
    return roots


def is_safe_darwin_staged_dir(staged_dir: Path, mode: str) -> bool:
    if not staged_dir.is_absolute() or staged_dir.is_symlink():
        return False
    if not staged_dir.name.startswith(f"cranpose-effect-{mode}-"):
        return False
    try:
        parent_resolved = staged_dir.parent.resolve()
    except OSError:
        return False
    return parent_resolved in darwin_allowed_temp_roots()


DARWIN_PROC_PIDPATH_MAX = 4096
DARWIN_TASK_AUDIT_TOKEN = 15
DARWIN_AUDIT_TOKEN_COUNT = 8
DARWIN_AUDIT_TOKEN = ctypes.c_uint32 * DARWIN_AUDIT_TOKEN_COUNT
_DARWIN_LIBSYSTEM: ctypes.CDLL | None = None
_DARWIN_SELF_TASK: int = 0


def _darwin_libsystem() -> tuple[ctypes.CDLL, int]:
    global _DARWIN_LIBSYSTEM, _DARWIN_SELF_TASK
    if _DARWIN_LIBSYSTEM is None:
        lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
        token_ptr = ctypes.POINTER(DARWIN_AUDIT_TOKEN)
        lib.task_name_for_pid.argtypes = [
            ctypes.c_uint32,
            ctypes.c_int,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.task_name_for_pid.restype = ctypes.c_int
        lib.task_info.argtypes = [
            ctypes.c_uint32,
            ctypes.c_uint32,
            ctypes.c_void_p,
            ctypes.POINTER(ctypes.c_uint32),
        ]
        lib.task_info.restype = ctypes.c_int
        lib.mach_port_deallocate.argtypes = [ctypes.c_uint32, ctypes.c_uint32]
        lib.mach_port_deallocate.restype = ctypes.c_int
        lib.proc_pidpath_audittoken.argtypes = [token_ptr, ctypes.c_void_p, ctypes.c_uint32]
        lib.proc_pidpath_audittoken.restype = ctypes.c_int
        lib.proc_signal_with_audittoken.argtypes = [token_ptr, ctypes.c_int]
        lib.proc_signal_with_audittoken.restype = ctypes.c_int
        _DARWIN_SELF_TASK = ctypes.c_uint32.in_dll(lib, "mach_task_self_").value
        _DARWIN_LIBSYSTEM = lib
    return _DARWIN_LIBSYSTEM, _DARWIN_SELF_TASK


def darwin_pid_is_zombie(pid: int) -> bool:
    if sys.platform != "darwin" or pid <= 0:
        return False
    try:
        done = subprocess.run(
            ["/bin/ps", "-p", str(pid), "-o", "stat="],
            text=True,
            capture_output=True,
            check=False,
            timeout=5,
        )
    except (OSError, subprocess.SubprocessError):
        return False
    return done.returncode == 0 and done.stdout.strip().startswith("Z")


def darwin_pid_is_gone(pid: int) -> bool:
    return pid_is_dead(pid) or darwin_pid_is_zombie(pid)


def darwin_process_audit_token(pid: int) -> tuple[str, ctypes.Array[ctypes.c_uint32] | None]:
    """Capture the Mach audit token for `pid` with status ok / gone / error."""
    if sys.platform != "darwin" or pid <= 0:
        return "error", None
    lib, self_task = _darwin_libsystem()
    port = ctypes.c_uint32(0)
    if lib.task_name_for_pid(self_task, pid, ctypes.byref(port)) != 0:
        return ("gone", None) if darwin_pid_is_gone(pid) else ("error", None)
    try:
        token = DARWIN_AUDIT_TOKEN()
        count = ctypes.c_uint32(DARWIN_AUDIT_TOKEN_COUNT)
        kr = lib.task_info(
            port.value, DARWIN_TASK_AUDIT_TOKEN, ctypes.byref(token), ctypes.byref(count)
        )
        if kr != 0 or count.value != DARWIN_AUDIT_TOKEN_COUNT:
            return ("gone", None) if darwin_pid_is_gone(pid) else ("error", None)
        return "ok", token
    finally:
        lib.mach_port_deallocate(self_task, port.value)


def darwin_audit_token_executable(token: ctypes.Array[ctypes.c_uint32]) -> tuple[str, Path | None]:
    """Return the executable path for `token` on macOS with status ok / gone / unlinked / error."""
    if sys.platform != "darwin":
        return "error", None
    lib, _ = _darwin_libsystem()
    buf = ctypes.create_string_buffer(DARWIN_PROC_PIDPATH_MAX)
    ctypes.set_errno(0)
    length = lib.proc_pidpath_audittoken(ctypes.byref(token), buf, DARWIN_PROC_PIDPATH_MAX)
    if length > 0:
        return "ok", Path(os.fsdecode(buf.raw[:length]))
    err = ctypes.get_errno()
    if err == errno.ESRCH:
        return "gone", None
    if err == errno.ENOENT:
        return "unlinked", None
    return "error", None


def regular_file_identity(path: Path) -> tuple[int, int] | None:
    try:
        info = path.lstat()
    except OSError:
        return None
    if not stat.S_ISREG(info.st_mode):
        return None
    return info.st_dev, info.st_ino


def read_darwin_bundle_executable_name(contents_dir: Path) -> tuple[str, str | None]:
    plist_path = contents_dir / "Info.plist"
    if plist_path.is_symlink():
        return "absent", None
    try:
        with plist_path.open("rb") as handle:
            info = plistlib.load(handle)
    except FileNotFoundError:
        return "absent", None
    except OSError:
        return "error", None
    except (plistlib.InvalidFileException, ValueError):
        return "absent", None
    name = info.get("CFBundleExecutable") if isinstance(info, dict) else None
    if not isinstance(name, str) or Path(name).name != name or name in ("", ".", ".."):
        return "absent", None
    return "ok", name


def validated_darwin_staged_executable(
    staged_dir: Path, bundle_id: str, mode: str
) -> tuple[str, Path | None]:
    if not is_safe_darwin_staged_dir(staged_dir, mode):
        return "absent", None
    app_dir = staged_dir / f"{bundle_id}.app"
    contents_dir = app_dir / "Contents"
    macos_dir = contents_dir / "MacOS"
    if any(part.is_symlink() for part in (staged_dir, app_dir, contents_dir, macos_dir)):
        return "absent", None
    if not macos_dir.is_dir():
        return "absent", None
    try:
        macos_resolved = macos_dir.resolve()
        staged_parent = staged_dir.resolve().parent
    except OSError:
        return "error", None
    if staged_parent not in darwin_allowed_temp_roots():
        return "absent", None
    plist_status, exec_name = read_darwin_bundle_executable_name(contents_dir)
    if plist_status != "ok" or exec_name is None:
        return plist_status, None
    expected_exe = macos_resolved / exec_name
    if expected_exe.is_symlink():
        return "absent", None
    return "ok", expected_exe


def kill_and_wait_darwin_token(token: ctypes.Array[ctypes.c_uint32]) -> bool:
    lib, _ = _darwin_libsystem()
    deadline = time.monotonic() + 2.0
    while True:
        # XNU returns EINVAL (22) for signal 0 in proc_signal_with_audittoken.
        # Repeating SIGKILL on the same audit token is atomic and reports ESRCH on exit.
        rc = lib.proc_signal_with_audittoken(ctypes.byref(token), signal.SIGKILL)
        if rc == errno.ESRCH:
            return True
        if rc != 0 or time.monotonic() >= deadline:
            return False
        time.sleep(0.05)


def terminate_darwin_pid_if_staged(
    pid: int,
    expected_exe: Path,
    expected_identity: tuple[int, int] | None = None,
) -> bool:
    """Validate and signal `pid` with one captured Mach audit token."""
    token_status, token = darwin_process_audit_token(pid)
    if token_status != "ok" or token is None:
        return token_status == "gone"
    path_status, exe_path = darwin_audit_token_executable(token)
    if path_status == "unlinked":
        return (
            expected_identity is not None
            and regular_file_identity(expected_exe) == expected_identity
        )
    if path_status != "ok" or exe_path is None:
        return path_status == "gone"
    if exe_path.is_symlink() or expected_exe.is_symlink():
        return False
    try:
        resolved = exe_path.resolve(strict=False)
    except OSError:
        return False
    if resolved != expected_exe:
        return True
    return kill_and_wait_darwin_token(token)


def terminate_abandoned_darwin_children_by_path(expected_exe: Path) -> bool:
    done = subprocess.run(
        ["ps", "-axo", "pid=,uid=,svuid="],
        text=True,
        capture_output=True,
        check=False,
        timeout=5,
    )
    if done.returncode != 0:
        return False
    self_pid = os.getpid()
    self_uid = os.geteuid()
    self_svuid = self_uid
    rows: list[tuple[int, int, int]] = []
    for line in done.stdout.splitlines():
        parts = line.split()
        if not parts:
            continue
        if len(parts) != 3:
            return False
        try:
            pid, uid, svuid = int(parts[0]), int(parts[1]), int(parts[2])
        except ValueError:
            return False
        if pid == self_pid:
            self_svuid = svuid
        rows.append((pid, uid, svuid))
    expected_identity = regular_file_identity(expected_exe)
    all_dead = True
    for pid, uid, svuid in rows:
        if pid <= 0 or pid == self_pid or uid != self_uid or svuid != self_svuid:
            continue
        if not terminate_darwin_pid_if_staged(pid, expected_exe, expected_identity):
            all_dead = False
    return all_dead


def sweep_stale_darwin_bundle_caches(
    cache_root: Path, keep_bundles: set[str] | None = None
) -> None:
    """Remove abandoned gate-owned bundle cache directories whose gate exited."""
    kept = keep_bundles or set()
    for parent in (cache_root, Path.home() / "Library" / "Caches"):
        try:
            entries = list(parent.iterdir())
        except OSError:
            continue
        for entry in entries:
            if entry.name in kept:
                continue
            match = DARWIN_BUNDLE_ID_RE.match(entry.name)
            if match is None:
                continue
            if pid_is_dead(int(match.group(2))):
                shutil.rmtree(entry, ignore_errors=True)


def recover_abandoned_darwin_runs(cache_root: Path) -> None:
    """Recover staged `.app` dirs, cache entries, and children left by killed gate runs."""
    records_dir = darwin_run_records_dir(cache_root)
    unresolved_bundles: set[str] = set()
    records_readable = True
    entries: list[Path] = []
    try:
        records_stat = records_dir.stat()
    except FileNotFoundError:
        records_stat = None
    except OSError:
        records_stat = None
        records_readable = False
    if records_stat is not None and stat.S_ISDIR(records_stat.st_mode):
        try:
            entries = list(records_dir.iterdir())
        except OSError:
            records_readable = False
    for entry in entries:
        tmp_match = DARWIN_RUN_RECORD_TMP_RE.match(entry.name)
        if tmp_match is not None:
            if pid_is_dead(int(tmp_match.group(3))):
                try:
                    entry.unlink()
                except OSError:
                    pass
            continue
        if not entry.name.endswith(".json"):
            continue
        stem = entry.name[:-5]
        stem_match = DARWIN_BUNDLE_ID_RE.match(stem)
        if stem_match is None:
            continue
        mode, stem_pid = stem_match.group(1), int(stem_match.group(2))
        if not pid_is_dead(stem_pid):
            continue
        try:
            record = json.loads(entry.read_text(encoding="utf-8"))
        except (OSError, UnicodeDecodeError, json.JSONDecodeError):
            unresolved_bundles.add(stem)
            continue
        if not isinstance(record, dict):
            unresolved_bundles.add(stem)
            continue
        bundle_id = record.get("bundle_id")
        gate_pid = record.get("gate_pid")
        staged_raw = record.get("staged_dir")
        child_pid = record.get("child_pid")
        if bundle_id != stem or gate_pid != stem_pid or not isinstance(staged_raw, str):
            unresolved_bundles.add(stem)
            continue
        staged_dir = Path(staged_raw)
        target_status, expected_exe = validated_darwin_staged_executable(
            staged_dir, bundle_id, mode
        )
        child_done = target_status != "error"
        if target_status == "ok" and expected_exe is not None:
            if isinstance(child_pid, int) and not isinstance(child_pid, bool):
                child_done = terminate_darwin_pid_if_staged(child_pid, expected_exe)
            if child_done:
                child_done = terminate_abandoned_darwin_children_by_path(expected_exe)
        if not child_done:
            unresolved_bundles.add(bundle_id)
            continue
        cache_gone = remove_darwin_bundle_cache(cache_root, bundle_id)
        staged_gone = True
        if is_safe_darwin_staged_dir(staged_dir, mode) and staged_dir.exists():
            shutil.rmtree(staged_dir, ignore_errors=True)
            staged_gone = not staged_dir.exists()
        if cache_gone and staged_gone:
            try:
                entry.unlink()
            except FileNotFoundError:
                pass
            except OSError:
                unresolved_bundles.add(bundle_id)
        else:
            unresolved_bundles.add(bundle_id)
    if records_readable:
        sweep_stale_darwin_bundle_caches(cache_root, unresolved_bundles)


def allocate_darwin_staged_dir(records_dir: Path, bundle_id: str, mode: str) -> Path:
    base_tmp = Path(tempfile.gettempdir())
    for _ in range(16):
        candidate = base_tmp / f"cranpose-effect-{mode}-{os.getpid()}-{uuid.uuid4().hex[:10]}"
        # Persist the staging path before mkdir so a SIGKILL right after mkdir is still tracked.
        write_darwin_run_record(records_dir, bundle_id, candidate, None)
        try:
            os.mkdir(candidate, 0o700)
            return candidate
        except FileExistsError:
            remove_darwin_run_record(records_dir, bundle_id)
    raise RuntimeError(f"failed to create unique staging directory under {base_tmp}")


@contextmanager
def staged_darwin_bundle(
    binary: Path, mode: str
) -> Iterator[tuple[Path, Callable[[int | None], None]]]:
    """Stage `binary` inside a disposable `.app` bundle with its own Metal cache domain."""
    if mode not in ("cold", "warm"):
        raise RuntimeError(f"unexpected Metal cache mode: {mode!r}")
    cache_root = darwin_user_cache_dir()
    records_dir = darwin_run_records_dir(cache_root)
    recover_abandoned_darwin_runs(cache_root)
    bundle_id = f"{DARWIN_BUNDLE_ID_PREFIX}{mode}.{os.getpid()}.{uuid.uuid4().hex[:10]}"
    exec_name = binary.name
    tmp_dir = allocate_darwin_staged_dir(records_dir, bundle_id, mode)

    def set_child_pid(child_pid: int | None) -> None:
        write_darwin_run_record(records_dir, bundle_id, tmp_dir, child_pid)

    try:
        app_dir = tmp_dir / f"{bundle_id}.app"
        macos_dir = app_dir / "Contents" / "MacOS"
        macos_dir.mkdir(parents=True)
        plist = (
            '<?xml version="1.0" encoding="UTF-8"?>\n'
            '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN"'
            ' "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
            "<plist version=\"1.0\"><dict>\n"
            f"<key>CFBundleIdentifier</key><string>{xml_escape(bundle_id)}</string>\n"
            f"<key>CFBundleExecutable</key><string>{xml_escape(exec_name)}</string>\n"
            "<key>CFBundlePackageType</key><string>APPL</string>\n"
            "<key>CFBundleVersion</key><string>1</string>\n"
            "</dict></plist>\n"
        )
        staged_exe = macos_dir / exec_name
        shutil.copy2(binary, staged_exe)
        (app_dir / "Contents" / "Info.plist").write_text(plist, encoding="utf-8")
        yield staged_exe, set_child_pid
    finally:
        cache_gone = remove_darwin_bundle_cache(cache_root, bundle_id)
        shutil.rmtree(tmp_dir, ignore_errors=True)
        if cache_gone and not tmp_dir.exists():
            remove_darwin_run_record(records_dir, bundle_id)


@contextmanager
def translate_sigterm_to_exit() -> Iterator[None]:
    if not hasattr(signal, "SIGTERM"):
        yield
        return

    def handle(signum: int, _frame: object) -> None:
        raise SystemExit(128 + signum)

    previous = signal.signal(signal.SIGTERM, handle)
    try:
        yield
    finally:
        signal.signal(signal.SIGTERM, previous)


def acquire_host_lock():
    if sys.platform == "win32":
        return nullcontext()
    ci_dir = str(Path(__file__).resolve().parents[1] / "ci")
    if ci_dir not in sys.path:
        sys.path.insert(0, ci_dir)
    import host_flock  # type: ignore[import-not-found]

    return host_flock.exclusive_lock()


def warmup_darwin_metal_cache(
    args: argparse.Namespace,
    binary: Path,
    on_spawn: Callable[[int | None], None] | None = None,
) -> None:
    """Run one unmeasured 1 s launch to populate the staged bundle's Metal cache."""
    with tempfile.TemporaryDirectory(prefix="cranpose-effect-warmup-") as tmp:
        cache_file = Path(tmp) / "warmup-pipelines.cache"
        cmd = [
            str(binary),
            f"--platform={args.platform}",
            "--start=first",
            f"--cache-file={cache_file}",
            f"--layers={args.layers}",
            f"--shader-variants={args.shader_variants}",
            "--rest-frames=1",
            "--span-secs=1",
            "--hold-for-stdin",
        ]
        run_held_process(cmd, args.timeout, needs_external_fp=False, on_spawn=on_spawn)


def _rerun_cold_first_if_disturbed(
    platform: str,
    fresh_target: str,
    run_once: Callable[[], dict],
    disturbance: DisturbanceConfig,
) -> dict:
    report = run_once()
    if not report["starts"]["first"].get("disturbed"):
        return report
    detail = host_disturber.format_disturbance(report["starts"]["first"])
    suffix = f" ({detail})" if detail else ""
    print(
        f"[{platform} first] attempt 1 disturbed{suffix}; rerunning once in {fresh_target}",
        flush=True,
    )
    host_disturber.wait_until_quiet(disturbance)
    retried = run_once()
    retried["starts"]["first"]["attempts"] = host_disturber.MAX_LEG_ATTEMPTS
    return retried


def run_native_repeats(
    args: argparse.Namespace, count: int, metal_mode: str | None, slow_second: SlowCheck | None
) -> list[dict]:
    binary = Path(args.binary).resolve(strict=True)
    disturbance = disturbance_config_from_args(args)
    if metal_mode == "cold":
        reports: list[dict] = []
        for _ in range(count):
            def run_cold_pair() -> dict:
                with staged_darwin_bundle(binary, "cold") as (staged_exe, set_child_pid):
                    return run_pair_native(
                        args,
                        binary_override=staged_exe,
                        on_spawn=set_child_pid,
                        retry_first=False,
                        slow_second=slow_second,
                    )

            reports.append(
                _rerun_cold_first_if_disturbed(args.platform, "a fresh bundle", run_cold_pair, disturbance)
            )
        return reports
    if metal_mode == "warm":
        with staged_darwin_bundle(binary, "warm") as (staged_exe, set_child_pid):
            warmup_darwin_metal_cache(args, staged_exe, on_spawn=set_child_pid)
            return [
                run_pair_native(
                    args, binary_override=staged_exe, on_spawn=set_child_pid, slow_second=slow_second
                )
                for _ in range(count)
            ]
    return [
        run_pair_native(args, binary_override=binary, slow_second=slow_second) for _ in range(count)
    ]


def run_pair_native(
    args: argparse.Namespace,
    *,
    binary_override: Path | None = None,
    on_spawn: Callable[[int | None], None] | None = None,
    retry_first: bool = True,
    slow_second: SlowCheck | None = None,
) -> dict:
    binary = binary_override if binary_override is not None else Path(args.binary).resolve(strict=True)
    disturbance = disturbance_config_from_args(args)
    extra_args = [
        f"--layers={args.layers}",
        f"--shader-variants={args.shader_variants}",
        f"--rest-frames={args.rest_frames}",
        f"--span-secs={args.span_secs}",
    ]
    if args.android_serial:
        serial = args.android_serial
        subprocess.run(
            ["adb", "-s", serial, "push", str(binary), ANDROID_REMOTE_BIN],
            check=True,
            timeout=120,
        )
        subprocess.run(
            ["adb", "-s", serial, "shell", "chmod", "755", ANDROID_REMOTE_BIN],
            check=True,
            timeout=30,
        )
        clear_remote_cache = lambda: subprocess.run(
            ["adb", "-s", serial, "shell", "rm", "-f", ANDROID_REMOTE_CACHE],
            check=True,
            timeout=30,
        )
        clear_remote_cache()
        try:
            first_runner = lambda _attempt: run_android_once(
                serial, args.platform, "first", extra_args, args.timeout, disturbance_config=disturbance
            )
            first = (
                host_disturber.run_with_single_retry(
                    f"{args.platform} first", first_runner, disturbance, prepare_retry=clear_remote_cache
                )
                if retry_first
                else first_runner(1)
            )
            second = host_disturber.run_with_single_retry(
                f"{args.platform} second",
                lambda _attempt: run_android_once(
                    serial, args.platform, "second", extra_args, args.timeout, disturbance_config=disturbance
                ),
                disturbance,
                slow_fn=slow_second,
            )
        finally:
            subprocess.run(
                ["adb", "-s", serial, "shell", "rm", "-f", ANDROID_REMOTE_BIN],
                check=False,
                timeout=30,
            )
            subprocess.run(
                ["adb", "-s", serial, "shell", "rm", "-f", ANDROID_REMOTE_CACHE],
                check=False,
                timeout=30,
            )
        return {"platform": args.platform, "starts": {"first": first, "second": second}}

    needs_external = sys.platform in ("darwin", "win32")
    with tempfile.TemporaryDirectory(prefix="cranpose-effect-cache-") as tmp:
        cache_file = Path(tmp) / "pipelines.cache"
        run_binary = binary
        profile_markers: tuple[str, ...] = ()
        # Simulator dyld_sim can stall opening binaries placed on external macOS volumes.
        if args.sim_device and str(binary).startswith("/Volumes/"):
            staged = Path(tmp) / binary.name
            shutil.copy2(binary, staged)
            run_binary = staged
            profile_markers = (tmp,)
        starts_out: dict[str, dict] = {}
        for start in STARTS:
            base_cmd: list[str]
            if args.sim_device:
                base_cmd = ["xcrun", "simctl"]
                if args.sim_set:
                    base_cmd += ["--set", args.sim_set]
                base_cmd += ["spawn", args.sim_device, str(run_binary)]
            else:
                base_cmd = [str(run_binary)]
            cmd = [
                *base_cmd,
                f"--platform={args.platform}",
                f"--start={start}",
                f"--cache-file={cache_file}",
                "--verify-pixels",
                *extra_args,
            ]
            if needs_external:
                cmd.append("--hold-for-stdin")
            exclude_gfx = sys.platform == "darwin" and not args.sim_device
            run_one = lambda _attempt, cmd=cmd, exclude_gfx=exclude_gfx: run_held_process(
                cmd,
                args.timeout,
                needs_external,
                exclude_darwin_driver_gfx=exclude_gfx,
                on_spawn=on_spawn,
                disturbance_config=disturbance,
                profile_markers=profile_markers,
            )
            if start == "first" and not retry_first:
                starts_out[start] = run_one(1)
            else:
                prepare = (lambda: cache_file.unlink(missing_ok=True)) if start == "first" else None
                starts_out[start] = host_disturber.run_with_single_retry(
                    f"{args.platform} {start}",
                    run_one,
                    disturbance,
                    prepare_retry=prepare,
                    slow_fn=slow_second if start == "second" else None,
                )
        return {"platform": args.platform, "starts": starts_out}


def retire_apple_sim_set(scratch: Path | str, devices: str) -> None:
    for verb in ("shutdown", "delete"):
        try:
            subprocess.run(
                ["xcrun", "simctl", "--set", str(scratch), verb, devices],
                check=False,
                timeout=60,
            )
        except subprocess.TimeoutExpired:
            pass


def sweep_stale_apple_sim_sets(spec: AppleSimSpec) -> None:
    oldest = time.time() - APPLE_SIM_STALE_SET_SECONDS
    for scratch in Path(APPLE_SIM_SCRATCH_ROOT).glob(f"{spec.set_prefix}*"):
        try:
            if scratch.stat().st_mtime > oldest:
                continue
        except FileNotFoundError:
            continue
        retire_apple_sim_set(scratch, "all")
        shutil.rmtree(scratch, ignore_errors=True)


def select_apple_sim_device_type(runtime: dict, spec: AppleSimSpec) -> str:
    supported = runtime.get("supportedDeviceTypes") or []
    for entry in supported:
        if entry.get("identifier") == spec.preferred_device_type:
            return spec.preferred_device_type
    for entry in reversed(supported):
        name = entry.get("name", "")
        ident = entry.get("identifier", "")
        if name.startswith(spec.device_family_prefix) and ident:
            return ident
    return spec.preferred_device_type


def run_apple_sim_session(
    args: argparse.Namespace,
    count: int,
    spec: AppleSimSpec,
    *,
    retry_first_in_place: bool | None = None,
    slow_second: SlowCheck | None = None,
) -> list[dict]:
    binary = Path(args.binary).resolve(strict=True)
    disturbance = disturbance_config_from_args(args)
    retry_first = (not spec.use_cache_file) if retry_first_in_place is None else retry_first_in_place
    with tempfile.TemporaryDirectory(
        prefix=spec.set_prefix, dir=APPLE_SIM_SCRATCH_ROOT
    ) as scratch:
        # Stage on the internal volume so dyld_sim never blocks on external-volume TCC.
        staged = Path(scratch) / binary.name
        shutil.copy2(binary, staged)

        def sim(*sim_args: str) -> str:
            done = subprocess.run(
                ["xcrun", "simctl", "--set", scratch, *sim_args],
                text=True,
                capture_output=True,
                timeout=180,
            )
            if done.returncode != 0:
                raise RuntimeError(
                    f"simctl {' '.join(sim_args)} failed ({done.returncode}):\n{done.stderr}"
                )
            return done.stdout.strip()

        runtimes = json.loads(sim("list", "runtimes", "--json"))["runtimes"]
        matching = [
            r
            for r in runtimes
            if r.get("isAvailable") and spec.runtime_token in r.get("identifier", "")
        ]
        if not matching:
            raise RuntimeError(f"no available {spec.label} simulator runtime found")
        runtime = max(matching, key=lambda r: tuple(map(int, r["version"].split("."))))
        device_type = select_apple_sim_device_type(runtime, spec)
        device = sim("create", "Cranpose Effect Bench", device_type, runtime["identifier"])
        try:
            sim("bootstatus", device, "-b")
            reports: list[dict] = []
            for rep in range(count):
                cache_dir = Path(scratch) / f"cache-{rep}"
                cache_dir.mkdir(parents=True, exist_ok=True)
                cache_file = cache_dir / "pipelines.cache"
                starts_out: dict[str, dict] = {}
                for start in STARTS:
                    cmd = [
                        "xcrun",
                        "simctl",
                        "--set",
                        scratch,
                        "spawn",
                        device,
                        str(staged),
                        f"--platform={args.platform}",
                        f"--start={start}",
                    ]
                    if spec.use_cache_file:
                        cmd.append(f"--cache-file={cache_file}")
                    cmd += [
                        f"--layers={args.layers}",
                        f"--shader-variants={args.shader_variants}",
                        f"--rest-frames={args.rest_frames}",
                        f"--span-secs={args.span_secs}",
                        "--verify-pixels",
                        "--hold-for-stdin",
                    ]
                    run_one = lambda _attempt, cmd=cmd: run_held_process(
                        cmd,
                        args.timeout,
                        True,
                        disturbance_config=disturbance,
                        profile_markers=(scratch,),
                    )
                    if start == "first" and not retry_first:
                        starts_out[start] = run_one(1)
                    else:
                        prepare = (lambda cf=cache_file: cf.unlink(missing_ok=True)) if start == "first" else None
                        starts_out[start] = host_disturber.run_with_single_retry(
                            f"{args.platform} {start}",
                            run_one,
                            disturbance,
                            prepare_retry=prepare,
                            slow_fn=slow_second if start == "second" else None,
                        )
                reports.append({"platform": args.platform, "starts": starts_out})
            return reports
        finally:
            retire_apple_sim_set(scratch, device)


def run_apple_sim_repeats(
    args: argparse.Namespace, count: int, spec: AppleSimSpec, slow_second: SlowCheck | None
) -> list[dict]:
    sweep_stale_apple_sim_sets(spec)
    disturbance = disturbance_config_from_args(args)
    # GPU simulators keep compiled shaders inside the device's OS cache across
    # processes, so each repeat needs a fresh simulator device for a true cold
    # `first` start.
    batch_sizes = [1] * count if spec.use_cache_file else [count]
    reports: list[dict] = []
    for batch in batch_sizes:
        def run_batch(b: int = batch) -> list[dict]:
            try:
                return run_apple_sim_session(args, b, spec, slow_second=slow_second)
            except RuntimeError as error:
                if not any(token in str(error) for token in CORESIMULATOR_DIED):
                    raise
                print(
                    f"CoreSimulator died; retrying {spec.label} bench once in a new device set",
                    flush=True,
                )
                return run_apple_sim_session(args, b, spec, slow_second=slow_second)

        if spec.use_cache_file and batch == 1:
            reports.append(
                _rerun_cold_first_if_disturbed(
                    args.platform, "a new device set", lambda: run_batch(1)[0], disturbance
                )
            )
        else:
            reports.extend(run_batch())
    return reports


def compute_budget_lines(reports: list[dict]) -> list[str]:
    if not reports:
        raise RuntimeError("budget requires at least one report.json path")
    span_secs: int | None = None
    series: dict[tuple[str, str, str], list[int]] = {}
    order: list[tuple[str, str, str]] = []
    for report in reports:
        validated = validate_report(report)
        rep_span = validated["starts"]["first"]["span_secs"]
        if span_secs is None:
            span_secs = rep_span
        elif rep_span != span_secs:
            raise RuntimeError(
                f"budget reports disagree on span_secs: {span_secs}s vs {rep_span}s"
            )
        rows = rows_from_report(validated, expected_span_secs=span_secs)
        for key, value in rows.items():
            if reported_only(key, rows):
                continue
            if key not in series:
                series[key] = []
                order.append(key)
            if validated["starts"][key[1]].get("disturbed") is True:
                continue
            series[key].append(value)
    assert span_secs is not None
    lines = [f"span_secs {span_secs}"]
    for key in order:
        platform, start, metric = key
        nums = series[key]
        if not nums:
            raise RuntimeError(f"all budget reports for {platform} {start} were disturbed")
        hi = max(nums)
        spread = hi - min(nums)
        lines.append(f"{platform:<18} {start:<6} {metric:<24} {hi:>11d} {spread:>9d}")
    return lines


def cmd_run_native(args: argparse.Namespace) -> int:
    if args.span_secs < 1:
        raise RuntimeError(f"--span-secs must be >= 1 (got {args.span_secs})")
    budget: BudgetSpec | None = None
    if not args.print_budget and not args.no_compare:
        budget = load_budget(Path(args.budget), args.platform)
        if args.span_secs != budget.span_secs:
            raise RuntimeError(
                f"requested --span-secs ({args.span_secs}) != budget span_secs ({budget.span_secs})"
            )
    if args.watchos_sim and args.ios_sim:
        raise RuntimeError("--watchos-sim and --ios-sim are mutually exclusive")
    metal_mode = resolve_metal_cache_mode(args)
    output = Path(args.output) if args.output else None
    if output is not None:
        output.mkdir(parents=True, exist_ok=True)
    count = max(1, args.repeats)
    slow_second = slow_second_start(args.platform, budget.rows) if budget is not None else None
    with translate_sigterm_to_exit(), acquire_host_lock():
        if sys.platform == "darwin":
            recover_abandoned_darwin_runs(darwin_user_cache_dir())
        if args.watchos_sim:
            reports = run_apple_sim_repeats(args, count, WATCHOS_SIM_SPEC, slow_second)
        elif args.ios_sim:
            reports = run_apple_sim_repeats(args, count, IOS_SIM_SPEC, slow_second)
        else:
            reports = run_native_repeats(args, count, metal_mode, slow_second)
    expected_span = budget.span_secs if budget is not None else args.span_secs
    for rep, report in enumerate(reports, start=1):
        validate_report(report, args.platform, expected_span_secs=expected_span)
        print_launch_summary(report)
        if output is not None and count > 1:
            (output / f"report-{rep}.json").write_text(
                json.dumps(report, indent=2) + "\n", encoding="utf-8"
            )
    latest = reports[-1]
    rows = rows_from_report(latest, args.platform, expected_span_secs=expected_span)
    rows_text = render_rows_text(rows, latest["starts"]["first"]["span_secs"])
    if output is not None:
        (output / "report.json").write_text(json.dumps(latest, indent=2) + "\n", encoding="utf-8")
        (output / "rows.txt").write_text(rows_text, encoding="utf-8")
    if args.print_budget:
        print("\n".join(compute_budget_lines(reports)))
        return 0
    if budget is None:
        return 0
    ok, lines = compare_rows(rows, budget.rows, args.platform, disturbed_starts=disturbed_starts_from_report(latest))
    print("\n".join(lines))
    return comparison_exit_code(ok, lines)


def cmd_rows(args: argparse.Namespace) -> int:
    report = load_report(Path(args.report))
    span_secs = report["starts"]["first"]["span_secs"]
    sys.stdout.write(render_rows_text(rows_from_report(report), span_secs))
    return 0


def cmd_check_report(args: argparse.Namespace) -> int:
    budget = None if args.no_compare else load_budget(Path(args.budget), args.platform)
    expected_span = budget.span_secs if budget is not None else None
    report = load_report(Path(args.report), args.platform, expected_span_secs=expected_span)
    platform = args.platform or report["platform"]
    rows = rows_from_report(report, platform, expected_span_secs=expected_span)
    print_launch_summary(report)
    if args.rows_out:
        span_secs = report["starts"]["first"]["span_secs"]
        Path(args.rows_out).write_text(render_rows_text(rows, span_secs), encoding="utf-8")
    if budget is None:
        return 0
    ok, lines = compare_rows(rows, budget.rows, platform, disturbed_starts=disturbed_starts_from_report(report))
    print("\n".join(lines))
    return comparison_exit_code(ok, lines)


def cmd_compare(args: argparse.Namespace) -> int:
    rows_spec = load_rows(Path(args.rows))
    budget = load_budget(Path(args.budget), args.platform)
    if rows_spec.span_secs != budget.span_secs:
        raise RuntimeError(
            f"rows span_secs ({rows_spec.span_secs}) != budget span_secs ({budget.span_secs})"
        )
    ok, lines = compare_rows(rows_spec.rows, budget.rows, args.platform)
    print("\n".join(lines))
    return 0 if ok else 1


def cmd_budget(args: argparse.Namespace) -> int:
    reports = [load_report(Path(p)) for p in args.reports]
    print("\n".join(compute_budget_lines(reports)))
    return 0


def default_host_platform() -> str:
    if sys.platform == "darwin":
        return "macos-metal"
    if sys.platform == "win32":
        return "windows-dx12"
    return "linux-vulkan"


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    run_p = sub.add_parser("run-native")
    run_p.add_argument("--platform", default=default_host_platform())
    run_p.add_argument("--binary", required=True)
    run_p.add_argument("--budget", default=str(DEFAULT_BUDGET))
    run_p.add_argument("--output")
    run_p.add_argument("--sim-device")
    run_p.add_argument("--sim-set")
    run_p.add_argument("--watchos-sim", action="store_true")
    run_p.add_argument("--ios-sim", action="store_true")
    run_p.add_argument("--android-serial")
    run_p.add_argument("--layers", type=int, default=64)
    run_p.add_argument("--shader-variants", type=int, default=16)
    run_p.add_argument("--rest-frames", type=int, default=6)
    run_p.add_argument("--span-secs", type=int, default=DEFAULT_SPAN_SECS)
    run_p.add_argument("--timeout", type=int, default=120)
    run_p.add_argument("--repeats", type=int, default=1)
    run_p.add_argument("--metal-cache", choices=METAL_CACHE_MODES, default="auto")
    run_p.add_argument("--max-other-cores", type=float, default=None)
    run_p.add_argument("--max-forks-per-sec", type=float, default=None)
    run_p.add_argument("--quiet-wait-secs", type=float, default=None)
    run_p.add_argument("--print-budget", action="store_true")
    run_p.add_argument("--no-compare", action="store_true")

    rows_p = sub.add_parser("rows")
    rows_p.add_argument("report")

    check_p = sub.add_parser("check-report")
    check_p.add_argument("report")
    check_p.add_argument("--budget", default=str(DEFAULT_BUDGET))
    check_p.add_argument("--platform")
    check_p.add_argument("--rows-out")
    check_p.add_argument("--no-compare", action="store_true")

    cmp_p = sub.add_parser("compare")
    cmp_p.add_argument("rows")
    cmp_p.add_argument("budget")
    cmp_p.add_argument("--platform")

    bud_p = sub.add_parser("budget")
    bud_p.add_argument("reports", nargs="+")
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        if args.cmd == "run-native":
            return cmd_run_native(args)
        if args.cmd == "rows":
            return cmd_rows(args)
        if args.cmd == "check-report":
            return cmd_check_report(args)
        if args.cmd == "compare":
            return cmd_compare(args)
        if args.cmd == "budget":
            return cmd_budget(args)
        raise RuntimeError(f"unknown subcommand: {args.cmd}")
    except (RuntimeError, TimeoutError) as error:
        print(f"effect_launch_gate: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
