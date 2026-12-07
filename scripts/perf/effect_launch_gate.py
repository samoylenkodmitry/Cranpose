#!/usr/bin/env python3
"""Run and gate the many-effect-layers launch pass and footprint benchmark (#2513).

Each launch records the pass count of every first frame through pipeline settle,
the resting frame pass count, and the peak and resting process footprint across
separate cold (`first`) and warm (`second`) starts.

Row format:    PLATFORM START METRIC VALUE
Budget format: PLATFORM START METRIC BUDGET SPREAD
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import time

STARTS = ("first", "second")
METRICS = (
    "frame0_passes",
    "peak_passes",
    "resting_passes",
    "peak_footprint_bytes",
    "resting_footprint_bytes",
    "resting_retained_bytes",
)
FOOTPRINT_METRICS = frozenset({
    "peak_footprint_bytes",
    "resting_footprint_bytes",
})
BYTE_METRICS = frozenset({
    "peak_footprint_bytes",
    "resting_footprint_bytes",
    "resting_retained_bytes",
})
# OS kernel and driver memory accounting drifts slightly across runs and runner states.
# Pass counts and resting_retained_bytes keep zero percentage slack.
FOOTPRINT_SHARE = 0.05


def metric_slack(metric: str, budget: int) -> int:
    if metric in FOOTPRINT_METRICS:
        return int(budget * FOOTPRINT_SHARE)
    return 0
DEFAULT_BUDGET = Path(__file__).resolve().with_name("effect_launch_budget.txt")
WATCHOS_SCRATCH_ROOT = "/Users/Shared"
WATCHOS_SET_PREFIX = "cranpose-watch-bench-"
WATCHOS_STALE_SET_SECONDS = 3600
WATCHOS_DEVICE_TYPE = "com.apple.CoreSimulator.SimDeviceType.Apple-Watch-Series-9-45mm"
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
    return f"{value:>12d}             "


def format_delta(metric: str, delta: int) -> str:
    if metric in BYTE_METRICS:
        return f"{delta:+11d} ({delta / (1024 * 1024):+6.2f} MiB)"
    return f"{delta:+11d}             "


def rows_from_report(report: dict) -> dict[tuple[str, str, str], int]:
    platform = report["platform"]
    starts = report["starts"]
    rows: dict[tuple[str, str, str], int] = {}
    for start in STARTS:
        if start not in starts:
            raise RuntimeError(f"report for {platform} is missing start '{start}'")
        entry = starts[start]
        peak_fp = entry.get("peak_footprint_bytes")
        rest_fp = entry.get("resting_footprint_bytes")
        if peak_fp is None or rest_fp is None:
            raise RuntimeError(f"report for {platform} {start} has null footprint bytes")
        if int(peak_fp) <= 0 or int(rest_fp) <= 0:
            raise RuntimeError(
                f"report for {platform} {start} has non-positive footprint "
                f"(peak={peak_fp}, resting={rest_fp})"
            )
        rows[(platform, start, "frame0_passes")] = int(entry["frame0_passes"])
        rows[(platform, start, "peak_passes")] = int(entry["peak_passes"])
        rows[(platform, start, "resting_passes")] = int(entry["resting_passes"])
        rows[(platform, start, "peak_footprint_bytes")] = int(peak_fp)
        rows[(platform, start, "resting_footprint_bytes")] = int(rest_fp)
        rows[(platform, start, "resting_retained_bytes")] = int(
            entry["resting_retained_texture_bytes"]
        )
    return rows


def render_rows_text(rows: dict[tuple[str, str, str], int]) -> str:
    lines = [
        f"{platform} {start} {metric} {value}"
        for (platform, start, metric), value in rows.items()
    ]
    return "\n".join(lines) + ("\n" if lines else "")


def load_rows(path: Path) -> dict[tuple[str, str, str], int]:
    rows: dict[tuple[str, str, str], int] = {}
    with path.open(encoding="utf-8") as handle:
        for raw in handle:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
            if len(parts) != 4:
                raise RuntimeError(f"bad row line in {path}: {raw.rstrip()}")
            key = (parts[0], parts[1], parts[2])
            if key in rows:
                raise RuntimeError(f"duplicate row key {key} in {path}")
            rows[key] = int(parts[3])
    return rows


def load_budget(
    path: Path, platform_filter: str | None = None
) -> dict[tuple[str, str, str], tuple[int, int]]:
    budgets: dict[tuple[str, str, str], tuple[int, int]] = {}
    with path.open(encoding="utf-8") as handle:
        for raw in handle:
            line = raw.split("#", 1)[0].strip()
            if not line:
                continue
            parts = line.split()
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
    return budgets


def compare_rows(
    rows: dict[tuple[str, str, str], int],
    budgets: dict[tuple[str, str, str], tuple[int, int]],
    platform_filter: str | None = None,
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
        if key not in budgets:
            lines.append(f"{prefix} {format_value(metric, actual)}  ROSE {metric} (no budget)")
            failed = True
            continue
        budget, spread = budgets[key]
        slack = metric_slack(metric, budget)
        margin = spread + slack
        limit = budget + margin
        low = budget - margin
        delta = actual - budget
        if actual > limit:
            verdict = f"ROSE {metric}"
            failed = True
        elif actual < low:
            verdict = f"fell {metric}"
        else:
            verdict = "ok"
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
        peak_mib = entry["peak_footprint_bytes"] / (1024 * 1024)
        rest_mib = entry["resting_footprint_bytes"] / (1024 * 1024)
        gpu_peak_mib = entry["gpu_peak_bytes"] / (1024 * 1024)
        gpu_rest_mib = entry["gpu_resting_bytes"] / (1024 * 1024)
        ret_mib = entry["resting_retained_texture_bytes"] / (1024 * 1024)
        print(
            f"[{platform} {start}] adapter={entry['adapter']} backend={entry['backend']} "
            f"source={entry['footprint_source']} layers={entry['layers']} "
            f"variants={entry['shader_variants']} settled_frame={entry['settled_frame']} "
            f"passes={passes} misses={entry['total_layer_cache_misses']} "
            f"pipelines={entry['pipelines_created']} "
            f"peak={peak_mib:.2f}MiB rest={rest_mib:.2f}MiB "
            f"gpu_peak={gpu_peak_mib:.2f}MiB gpu_rest={gpu_rest_mib:.2f}MiB "
            f"retained={ret_mib:.2f}MiB cache_entries={entry['layer_cache_size']}"
        )


def run_held_process(cmd: list[str], timeout_s: int, needs_external_fp: bool) -> dict:
    proc = subprocess.Popen(
        cmd,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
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
            resting, peak, source = read_external_footprint(target_pid)
            entry["resting_footprint_bytes"] = resting
            entry["peak_footprint_bytes"] = peak
            entry["footprint_source"] = source
        proc.stdin.close()
        proc.wait(timeout=max(1, int(timeout_s)))
        reader.join(timeout=5)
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
    for line in stderr_text.splitlines():
        if line.startswith("pixel_verify distinct_sample_colors="):
            entry["distinct_sample_colors"] = int(line.split("=", 1)[1].strip())
    return entry


def run_android_once(
    serial: str,
    platform: str,
    start: str,
    extra_args: list[str],
    timeout_s: int,
) -> dict:
    remote_cmd = " ".join(
        [
            ANDROID_REMOTE_BIN,
            f"--platform={platform}",
            f"--start={start}",
            f"--cache-file={ANDROID_REMOTE_CACHE}",
            "--verify-pixels",
            *extra_args,
        ]
    )
    done = subprocess.run(
        ["adb", "-s", serial, "shell", remote_cmd],
        text=True,
        capture_output=True,
        timeout=timeout_s,
    )
    if done.returncode != 0:
        raise RuntimeError(
            f"android launch failed ({done.returncode}): {remote_cmd}\n"
            f"stdout:\n{done.stdout}\nstderr:\n{done.stderr}"
        )
    entry = extract_json_line(done.stdout)
    for line in (done.stderr + "\n" + done.stdout).splitlines():
        if line.startswith("pixel_verify distinct_sample_colors="):
            entry["distinct_sample_colors"] = int(line.split("=", 1)[1].strip())
    return entry


def run_pair_native(args: argparse.Namespace) -> dict:
    binary = Path(args.binary).resolve(strict=True)
    extra_args = [
        f"--layers={args.layers}",
        f"--shader-variants={args.shader_variants}",
        f"--rest-frames={args.rest_frames}",
        f"--settle-timeout-ms={args.settle_timeout_ms}",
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
        subprocess.run(
            ["adb", "-s", serial, "shell", "rm", "-f", ANDROID_REMOTE_CACHE],
            check=True,
            timeout=30,
        )
        try:
            first = run_android_once(serial, args.platform, "first", extra_args, args.timeout)
            second = run_android_once(serial, args.platform, "second", extra_args, args.timeout)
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
        # Simulator dyld_sim can stall opening binaries placed on external macOS volumes.
        if args.sim_device and str(binary).startswith("/Volumes/"):
            staged = Path(tmp) / binary.name
            shutil.copy2(binary, staged)
            run_binary = staged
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
            starts_out[start] = run_held_process(cmd, args.timeout, needs_external)
        return {"platform": args.platform, "starts": starts_out}


def retire_watchos_set(scratch: Path | str, devices: str) -> None:
    for verb in ("shutdown", "delete"):
        try:
            subprocess.run(
                ["xcrun", "simctl", "--set", str(scratch), verb, devices],
                check=False,
                timeout=60,
            )
        except subprocess.TimeoutExpired:
            pass


def sweep_stale_watchos_sets() -> None:
    oldest = time.time() - WATCHOS_STALE_SET_SECONDS
    for scratch in Path(WATCHOS_SCRATCH_ROOT).glob(f"{WATCHOS_SET_PREFIX}*"):
        try:
            if scratch.stat().st_mtime > oldest:
                continue
        except FileNotFoundError:
            continue
        retire_watchos_set(scratch, "all")
        shutil.rmtree(scratch, ignore_errors=True)


def run_watchos_sim_session(args: argparse.Namespace, count: int) -> list[dict]:
    binary = Path(args.binary).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix=WATCHOS_SET_PREFIX, dir=WATCHOS_SCRATCH_ROOT) as scratch:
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
        watches = [
            r for r in runtimes if r.get("isAvailable") and ".watchOS-" in r.get("identifier", "")
        ]
        if not watches:
            raise RuntimeError("no available watchOS simulator runtime found")
        runtime = max(watches, key=lambda r: tuple(map(int, r["version"].split("."))))
        device = sim("create", "Cranpose Effect Bench", WATCHOS_DEVICE_TYPE, runtime["identifier"])
        try:
            sim("bootstatus", device, "-b")
            reports: list[dict] = []
            for _ in range(count):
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
                        f"--layers={args.layers}",
                        f"--shader-variants={args.shader_variants}",
                        f"--rest-frames={args.rest_frames}",
                        "--verify-pixels",
                        "--hold-for-stdin",
                    ]
                    starts_out[start] = run_held_process(cmd, args.timeout, True)
                reports.append({"platform": args.platform, "starts": starts_out})
            return reports
        finally:
            retire_watchos_set(scratch, device)


def run_watchos_sim_repeats(args: argparse.Namespace, count: int) -> list[dict]:
    sweep_stale_watchos_sets()
    try:
        return run_watchos_sim_session(args, count)
    except RuntimeError as error:
        if not any(token in str(error) for token in CORESIMULATOR_DIED):
            raise
        print("CoreSimulator died; retrying watchOS bench once in a new device set", flush=True)
        return run_watchos_sim_session(args, count)


def compute_budget_lines(reports: list[dict]) -> list[str]:
    if not reports:
        raise RuntimeError("budget requires at least one report.json path")
    series: dict[tuple[str, str, str], list[int]] = {}
    order: list[tuple[str, str, str]] = []
    for report in reports:
        for key, value in rows_from_report(report).items():
            if key not in series:
                series[key] = []
                order.append(key)
            series[key].append(value)
    lines: list[str] = []
    for key in order:
        platform, start, metric = key
        nums = series[key]
        hi = max(nums)
        spread = hi - min(nums)
        lines.append(f"{platform:<18} {start:<6} {metric:<24} {hi:>11d} {spread:>9d}")
    return lines


def cmd_run_native(args: argparse.Namespace) -> int:
    output = Path(args.output) if args.output else None
    if output is not None:
        output.mkdir(parents=True, exist_ok=True)
    count = max(1, args.repeats)
    if args.watchos_sim:
        reports = run_watchos_sim_repeats(args, count)
    else:
        reports = [run_pair_native(args) for _ in range(count)]
    for rep, report in enumerate(reports, start=1):
        print_launch_summary(report)
        if output is not None and count > 1:
            (output / f"report-{rep}.json").write_text(
                json.dumps(report, indent=2) + "\n", encoding="utf-8"
            )
    latest = reports[-1]
    rows = rows_from_report(latest)
    rows_text = render_rows_text(rows)
    if output is not None:
        (output / "report.json").write_text(json.dumps(latest, indent=2) + "\n", encoding="utf-8")
        (output / "rows.txt").write_text(rows_text, encoding="utf-8")
    if args.print_budget:
        print("\n".join(compute_budget_lines(reports)))
        return 0
    if args.no_compare:
        return 0
    budgets = load_budget(Path(args.budget), args.platform)
    ok, lines = compare_rows(rows, budgets, args.platform)
    print("\n".join(lines))
    return 0 if ok else 1


def cmd_rows(args: argparse.Namespace) -> int:
    report = json.loads(Path(args.report).read_text(encoding="utf-8"))
    sys.stdout.write(render_rows_text(rows_from_report(report)))
    return 0


def cmd_check_report(args: argparse.Namespace) -> int:
    report = json.loads(Path(args.report).read_text(encoding="utf-8"))
    print_launch_summary(report)
    platform = args.platform or report["platform"]
    rows = rows_from_report(report)
    if args.rows_out:
        Path(args.rows_out).write_text(render_rows_text(rows), encoding="utf-8")
    if args.no_compare:
        return 0
    budgets = load_budget(Path(args.budget), platform)
    ok, lines = compare_rows(rows, budgets, platform)
    print("\n".join(lines))
    return 0 if ok else 1


def cmd_compare(args: argparse.Namespace) -> int:
    rows = load_rows(Path(args.rows))
    budgets = load_budget(Path(args.budget), args.platform)
    ok, lines = compare_rows(rows, budgets, args.platform)
    print("\n".join(lines))
    return 0 if ok else 1


def cmd_budget(args: argparse.Namespace) -> int:
    reports = [json.loads(Path(p).read_text(encoding="utf-8")) for p in args.reports]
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
    run_p.add_argument("--android-serial")
    run_p.add_argument("--layers", type=int, default=64)
    run_p.add_argument("--shader-variants", type=int, default=16)
    run_p.add_argument("--rest-frames", type=int, default=6)
    run_p.add_argument("--settle-timeout-ms", type=int, default=30_000)
    run_p.add_argument("--timeout", type=int, default=120)
    run_p.add_argument("--repeats", type=int, default=1)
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
    except RuntimeError as error:
        print(f"effect_launch_gate: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
