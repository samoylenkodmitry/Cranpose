#!/usr/bin/env python3
"""Command-line integration tests for scripts/perf/effect_launch_gate.py."""

from __future__ import annotations

from collections.abc import Callable
import copy
import json
import os
from pathlib import Path
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest

GATE_SCRIPT = Path(__file__).resolve().parent.parent / "effect_launch_gate.py"
DISTURBER_SCRIPT = Path(__file__).resolve().parent.parent / "host_disturber.py"
sys.path.insert(0, str(GATE_SCRIPT.parent))
import effect_launch_gate as gate
import host_disturber


def run_gate(*args: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(GATE_SCRIPT), *args],
        text=True,
        capture_output=True,
        check=False,
        env=env,
    )


def write_fake_darwin_macho_bench(path: Path) -> Path:
    src = path.with_suffix(".c")
    src.write_text(
        r"""#include <limits.h>
#include <mach-o/dyld.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static volatile sig_atomic_t g_exec_sleep = 0;

static void on_sigusr1(int sig) {
    (void)sig;
    g_exec_sleep = 1;
}

int main(void) {
    signal(SIGUSR1, on_sigusr1);
    char raw[PATH_MAX];
    char resolved[PATH_MAX];
    uint32_t size = sizeof(raw);
    if (_NSGetExecutablePath(raw, &size) != 0 || realpath(raw, resolved) == NULL) {
        return 2;
    }
    const char *app = strstr(resolved, ".app/Contents/MacOS/");
    char bundle[256] = "";
    if (app != NULL) {
        const char *slash = app;
        while (slash > resolved && slash[-1] != '/') {
            slash--;
        }
        size_t len = (size_t)(app - slash);
        if (len >= sizeof(bundle)) {
            len = sizeof(bundle) - 1;
        }
        memcpy(bundle, slash, len);
        bundle[len] = '\0';
    }
    const char *cache = getenv("FAKE_DARWIN_CACHE_DIR");
    if (cache != NULL && bundle[0] != '\0') {
        char dir1[PATH_MAX], dir2[PATH_MAX], marker[PATH_MAX];
        snprintf(dir1, sizeof(dir1), "%s/%s", cache, bundle);
        snprintf(dir2, sizeof(dir2), "%s/com.apple.metal", dir1);
        snprintf(marker, sizeof(marker), "%s/entry.bin", dir2);
        mkdir(dir1, 0755);
        mkdir(dir2, 0755);
        FILE *mf = fopen(marker, "wb");
        if (mf != NULL) {
            fputs("compiled", mf);
            fclose(mf);
        }
    }
    const char *ready = getenv("FAKE_READY_FILE");
    if (ready != NULL && ready[0] != '\0') {
        char tmp[PATH_MAX];
        snprintf(tmp, sizeof(tmp), "%s.tmp", ready);
        FILE *rf = fopen(tmp, "wb");
        if (rf == NULL) {
            return 3;
        }
        fprintf(rf, "{\"pid\":%d,\"exe\":\"%s\",\"bundle_id\":\"%s\"}\n", (int)getpid(), resolved, bundle);
        fclose(rf);
        rename(tmp, ready);
    }
    const char *sleep_env = getenv("FAKE_SLEEP_SECS");
    unsigned int remaining = sleep_env != NULL ? (unsigned int)atoi(sleep_env) : 0U;
    while (!g_exec_sleep && remaining > 0U) {
        remaining = sleep(remaining);
    }
    if (g_exec_sleep) {
        execl("/bin/sleep", "sleep", "30", (char *)NULL);
        _exit(99);
    }
    return 0;
}
""",
        encoding="utf-8",
    )
    subprocess.run(["cc", "-O0", str(src), "-o", str(path)], check=True)
    return path


def isolated_lock_env(root: Path) -> dict[str, str]:
    env = os.environ.copy()
    env.pop("CRANPOSE_HOST_LOCK_HELD", None)
    env.pop("CRANPOSE_HOST_LOCK_HELD_FILE", None)
    env["CRANPOSE_HOST_LOCK_FILE"] = str(root / "host-capacity.lock")
    env["CRANPOSE_HOST_LOCK_TURNSTILE_FILE"] = str(root / "host-capacity.turnstile.lock")
    env["CRANPOSE_HOST_LOCK_MAX_WAIT_SECS"] = "15"
    # Keep unrelated fake-bench contract tests insulated from parallel CI builds.
    env.setdefault("EFFECT_LAUNCH_MAX_OTHER_CORES", "1000")
    env.setdefault("EFFECT_LAUNCH_MAX_FORKS_PER_SEC", "100000")
    env.setdefault("EFFECT_LAUNCH_QUIET_WAIT_SECS", "0")
    return env


def write_fake_bench(path: Path) -> Path:
    script = f"""#!{sys.executable}
import json, os, pathlib, plistlib, sys, time
args = dict(a[2:].split("=", 1) for a in sys.argv[1:] if a.startswith("--") and "=" in a)
flags = {{a for a in sys.argv[1:] if a.startswith("--") and "=" not in a}}
exe = pathlib.Path(sys.argv[0]).resolve()
bundle_id = None
plist_path = exe.parent.parent / "Info.plist"
if plist_path.is_file():
    with plist_path.open("rb") as fh:
        bundle_id = plistlib.load(fh).get("CFBundleIdentifier")
cache_hit = False
cache_dir_str = os.environ.get("FAKE_DARWIN_CACHE_DIR", "")
if bundle_id and cache_dir_str:
    marker = pathlib.Path(cache_dir_str) / bundle_id / "com.apple.metal" / "entry.bin"
    cache_hit = marker.is_file()
    marker.parent.mkdir(parents=True, exist_ok=True)
    marker.write_bytes(b"compiled")
t_enter = time.monotonic()
ready_file = os.environ.get("FAKE_READY_FILE")
if ready_file:
    pathlib.Path(ready_file).write_text(json.dumps({{
        "pid": os.getpid(),
        "exe": str(exe),
        "bundle_id": bundle_id,
    }}), encoding="utf-8")
sleep_s = float(os.environ.get("FAKE_SLEEP_SECS", "0"))
if sleep_s > 0:
    time.sleep(sleep_s)
t_leave = time.monotonic()
log_file = os.environ.get("FAKE_LOG_FILE")
if log_file:
    with open(log_file, "a", encoding="utf-8") as fh:
        fh.write(json.dumps({{
            "start": args["start"],
            "span": int(args["span-secs"]),
            "rest": int(args["rest-frames"]),
            "exe": str(exe),
            "bundle_id": bundle_id,
            "cache_hit": cache_hit,
            "pid": os.getpid(),
            "enter": t_enter,
            "leave": t_leave,
        }}) + "\\n")
span = int(args["span-secs"])
entry = {{
    "benchmark": "effect_layers_launch",
    "platform": args["platform"],
    "start": args["start"],
    "adapter": "FakeGPU (IntegratedGpu)",
    "backend": os.environ.get("FAKE_BACKEND", "Metal" if sys.platform == "darwin" else "Vulkan"),
    "width": 800,
    "height": 880,
    "density": 2.0,
    "layers": int(args["layers"]),
    "shader_variants": int(args["shader-variants"]),
    "rest_frames": int(args["rest-frames"]),
    "span_secs": span,
    "span_elapsed_ms": span * 1000,
    "first_frame_ms": 15 if cache_hit else 60,
    "launch_duration_ms": 95 if cache_hit else 410,
    "total_frames": 4,
    "idle_polls": 100,
    "resting_trace_start": 4,
    "resting_frame_count": 0,
    "resting_idle_polls": 96,
    "pid": os.getpid(),
    "fps_by_second": [4] + [0] * (span - 1),
    "first_frame_passes": [4, 9, 2, 1] + [0] * int(args["rest-frames"]),
    "frame0_passes": 4,
    "peak_passes": 9,
    "resting_passes": 0,
    "settled_frame": 2,
    "total_layer_cache_misses": 64,
    "total_layer_cache_hits": 128,
    "pipelines_created": 16,
    "peak_footprint_bytes": None if os.environ.get("FAKE_EXTERNAL_FP") else 128_000_000,
    "resting_footprint_bytes": None if os.environ.get("FAKE_EXTERNAL_FP") else 44_000_000,
    "footprint_source": "external" if os.environ.get("FAKE_EXTERNAL_FP") else ("rusage_phys_footprint" if sys.platform == "darwin" else "proc_status_rss_hwm"),
    "gpu_peak_bytes": max(16_000_000, int(os.environ.get("FAKE_GPU_REST_BYTES", "13000000"))),
    "gpu_resting_bytes": int(os.environ.get("FAKE_GPU_REST_BYTES", "13000000")),
    "wasm_peak_bytes": 0,
    "wasm_resting_bytes": 0,
    "peak_retained_texture_bytes": 2_000_000,
    "resting_retained_texture_bytes": 0,
    "peak_transient_texture_bytes": 1_000_000,
    "resting_transient_texture_bytes": 0,
    "layer_cache_bytes": 0,
    "layer_cache_size": 0,
    "offscreen_pool_bytes": 0,
    "distinct_sample_colors": 42,
}}
print(json.dumps(entry), flush=True)
if "--hold-for-stdin" in flags:
    sys.stdin.read()
if "--verify-pixels" in flags:
    print("pixel_verify distinct_sample_colors=42", file=sys.stderr, flush=True)
"""
    path.write_text(script, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return path


def sample_start(
    start: str,
    *,
    platform: str = "linux-vulkan",
    pid: int = 1234,
    span_secs: int = 4,
    frame0: int = 4,
    peak: int = 8,
    resting: int = 0,
    launch_ms: int = 240,
    peak_fp: int = 64 * 1024 * 1024,
    rest_fp: int = 48 * 1024 * 1024,
    retained: int = 4 * 1024 * 1024,
    colors: int = 42,
) -> dict:
    passes = [frame0, peak, 2, 1, resting, resting, resting, resting, resting, resting]
    settling_frames = 4
    if resting > 0:
        fps_by_second = [48, *([60] * (span_secs - 1))]
        total_frames = sum(fps_by_second)
        resting_frame_count = total_frames - settling_frames
        idle_polls = 0
        resting_idle_polls = 0
    else:
        fps_by_second = [settling_frames, *([0] * (span_secs - 1))]
        total_frames = settling_frames
        resting_frame_count = 0
        idle_polls = 200
        resting_idle_polls = 196
    is_web = platform.startswith("web-")
    entry = {
        "benchmark": "effect_layers_launch",
        "platform": platform,
        "start": start,
        "adapter": "TestGPU (DiscreteGpu)",
        "backend": "BrowserWebGpu" if platform == "web-webgpu" else "Vulkan",
        "width": 800,
        "height": 880,
        "density": 2.0,
        "layers": 64,
        "shader_variants": 16,
        "rest_frames": 6,
        "span_secs": span_secs,
        "span_elapsed_ms": span_secs * 1000 + 2,
        "first_frame_ms": min(45, launch_ms),
        "launch_duration_ms": launch_ms,
        "total_frames": total_frames,
        "idle_polls": idle_polls,
        "resting_trace_start": settling_frames,
        "resting_frame_count": resting_frame_count,
        "resting_idle_polls": resting_idle_polls,
        "pid": pid,
        "fps_by_second": fps_by_second,
        "first_frame_passes": passes,
        "frame0_passes": frame0,
        "peak_passes": max(max(passes), resting),
        "resting_passes": resting,
        "settled_frame": 2,
        "total_layer_cache_misses": 64,
        "total_layer_cache_hits": 256,
        "pipelines_created": 24,
        "peak_footprint_bytes": peak_fp,
        "resting_footprint_bytes": rest_fp,
        "footprint_source": "chrome_process_tree_rss" if is_web else "proc_status_rss_hwm",
        "gpu_peak_bytes": 12 * 1024 * 1024,
        "gpu_resting_bytes": 8 * 1024 * 1024,
        "wasm_peak_bytes": 16 * 1024 * 1024 if is_web else 0,
        "wasm_resting_bytes": 16 * 1024 * 1024 if is_web else 0,
        "peak_retained_texture_bytes": retained,
        "resting_retained_texture_bytes": retained,
        "peak_transient_texture_bytes": 2 * 1024 * 1024,
        "resting_transient_texture_bytes": 0,
        "layer_cache_bytes": retained,
        "layer_cache_size": 60,
        "offscreen_pool_bytes": 0,
        "distinct_sample_colors": colors,
    }
    if is_web:
        entry["browser_process_count"] = 4
        entry["browser_peak_process_count"] = 5
        entry["browser_rss_bytes"] = 18 * 1024 * 1024
        entry["gpu_process_rss_bytes"] = 20 * 1024 * 1024
        entry["gpu_process_peak_rss_bytes"] = 26 * 1024 * 1024
        entry["renderer_rss_bytes"] = 10 * 1024 * 1024
        entry["other_process_rss_bytes"] = 0
    return entry


def sample_report(platform: str = "linux-vulkan", **overrides: int) -> dict:
    first = sample_start("first", platform=platform, pid=1001, **overrides)
    second = sample_start(
        "second",
        platform=platform,
        pid=1002,
        span_secs=overrides.get("span_secs", 4),
        frame0=overrides.get("frame0", 4),
        peak=overrides.get("peak", 6),
        resting=overrides.get("resting", 0),
        launch_ms=overrides.get("launch_ms", 140),
        peak_fp=overrides.get("peak_fp", 56 * 1024 * 1024),
        rest_fp=overrides.get("rest_fp", 44 * 1024 * 1024),
        retained=overrides.get("retained", 4 * 1024 * 1024),
        colors=overrides.get("colors", 42),
    )
    return {"platform": platform, "starts": {"first": first, "second": second}}


def write_json(path: Path, data: object) -> Path:
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    return path


class EffectLaunchGateCliTests(unittest.TestCase):
    def test_budget_rows_check_report_and_platform_isolation(self) -> None:
        report = sample_report("linux-vulkan")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rep_path = write_json(root / "report.json", report)
            bud_res = run_gate("budget", str(rep_path))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            bud_path = root / "budget.txt"
            bud_path.write_text(
                "# comment\n" + bud_res.stdout + "macos-metal first frame0_passes 1 0\n",
                encoding="utf-8",
            )

            rows_res = run_gate("rows", str(rep_path))
            self.assertEqual(rows_res.returncode, 0, rows_res.stderr)
            rows_lines = rows_res.stdout.strip().splitlines()
            self.assertEqual(rows_lines[0], "span_secs 4")
            self.assertEqual(len(rows_lines), 21)

            rows_out = root / "rows.txt"
            chk = run_gate(
                "check-report",
                str(rep_path),
                "--budget",
                str(bud_path),
                "--rows-out",
                str(rows_out),
            )
            self.assertEqual(chk.returncode, 0, chk.stdout + chk.stderr)
            self.assertTrue(rows_out.is_file())
            self.assertIn("presented=4 idle_polls=200 fps_by_s=[4, 0, 0, 0]", chk.stdout)
            verdict_lines = [
                line for line in chk.stdout.splitlines() if line.startswith("linux-vulkan")
            ]
            self.assertEqual(len(verdict_lines), 20)
            self.assertEqual(sum(line.endswith("ok") for line in verdict_lines), 18)
            self.assertEqual(sum(line.endswith("reported") for line in verdict_lines), 2)

    def test_budget_tracks_max_and_spread_across_repeats(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            r1 = write_json(root / "r1.json", sample_report("watchos-sim-pixels", peak=6, launch_ms=300, peak_fp=50_000_000, rest_fp=40_000_000))
            r2 = write_json(root / "r2.json", sample_report("watchos-sim-pixels", peak=8, launch_ms=420, peak_fp=55_000_000, rest_fp=40_000_000))
            r3 = write_json(root / "r3.json", sample_report("watchos-sim-pixels", peak=7, launch_ms=350, peak_fp=52_000_000, rest_fp=40_000_000))
            res = run_gate("budget", str(r1), str(r2), str(r3))
            self.assertEqual(res.returncode, 0, res.stderr)
            bud_lines = res.stdout.strip().splitlines()
            self.assertEqual(bud_lines[0], "span_secs 4")
            by_key = {
                (p.split()[0], p.split()[1], p.split()[2]): (int(p.split()[3]), int(p.split()[4]))
                for p in bud_lines[1:]
            }
            self.assertEqual(by_key[("watchos-sim-pixels", "first", "peak_passes")], (8, 2))
            self.assertEqual(by_key[("watchos-sim-pixels", "first", "launch_duration_ms")], (420, 120))
            self.assertEqual(by_key[("watchos-sim-pixels", "first", "peak_footprint_bytes")], (55_000_000, 5_000_000))

    def test_check_report_rejects_over_budget_and_allows_slack_and_improvement(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Shared runner keeps 25% share and 100 ms minimum floor.
            base_a = write_json(
                root / "a.json",
                sample_report("watchos-sim-pixels", peak=8, launch_ms=400, peak_fp=100_000_000, retained=4_000_000),
            )
            base_b = write_json(
                root / "b.json",
                sample_report("watchos-sim-pixels", peak=8, launch_ms=380, peak_fp=99_000_000, retained=3_000_000),
            )
            bud_res = run_gate("budget", str(base_a), str(base_b))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            bud_path = root / "budget.txt"
            bud_path.write_text(bud_res.stdout, encoding="utf-8")

            # peak_fp budget=100M, spread=1M, 5% slack=5M -> 106M allowed.
            # launch_ms budget=400, spread=20, 25% slack=100 -> 520 allowed.
            # retained budget=4M, spread=1M, 0% slack -> 5M allowed.
            within = write_json(
                root / "within.json",
                sample_report("watchos-sim-pixels", peak=8, launch_ms=520, peak_fp=106_000_000, retained=5_000_000),
            )
            ok = run_gate("check-report", str(within), "--budget", str(bud_path))
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

            regressed = write_json(
                root / "regressed.json",
                sample_report("watchos-sim-pixels", peak=9, launch_ms=521, peak_fp=106_000_001, retained=5_000_001),
            )
            bad = run_gate("check-report", str(regressed), "--budget", str(bud_path))
            self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
            self.assertIn("ROSE peak_passes", bad.stdout)
            self.assertIn("ROSE launch_duration_ms", bad.stdout)
            self.assertIn("ROSE peak_footprint_bytes", bad.stdout)
            self.assertIn("ROSE resting_retained_bytes", bad.stdout)

            improved = write_json(
                root / "improved.json",
                sample_report("watchos-sim-pixels", rest_fp=35_000_000),
            )
            imp = run_gate("check-report", str(improved), "--budget", str(bud_path))
            self.assertEqual(imp.returncode, 0, imp.stdout + imp.stderr)
            self.assertIn("fell resting_footprint_bytes", imp.stdout)

    def test_software_adapter_launch_time_is_reported_and_passes_stay_gated(self) -> None:
        for platform in ["windows-dx12", "android-emu"]:
            with self.subTest(platform=platform), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                a = write_json(root / "a.json", sample_report(platform, peak=8, launch_ms=209, peak_fp=100_000_000))
                b = write_json(root / "b.json", sample_report(platform, peak=8, launch_ms=320, peak_fp=100_000_000))
                bud_res = run_gate("budget", str(a), str(b))
                self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
                self.assertNotIn("launch_duration_ms", bud_res.stdout)
                bud_path = root / "budget.txt"
                bud_path.write_text(bud_res.stdout, encoding="utf-8")

                # The hosted VM took 508 ms for a second start that took 209 ms on a quicker night.
                slow = write_json(root / "slow.json", sample_report(platform, peak=8, launch_ms=508, peak_fp=100_000_000))
                ok = run_gate("check-report", str(slow), "--budget", str(bud_path))
                self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
                self.assertRegex(ok.stdout, r"launch_duration_ms +508 ms +reported")

                more_passes = write_json(root / "passes.json", sample_report(platform, peak=9, launch_ms=508, peak_fp=100_000_000))
                bad = run_gate("check-report", str(more_passes), "--budget", str(bud_path))
                self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
                self.assertIn("ROSE peak_passes", bad.stdout)

    def test_a_simulator_start_is_checked_by_what_it_draws_and_not_by_its_drivers_peak(self) -> None:
        mib = 1024 * 1024
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            base = write_json(root / "base.json", sample_report("ios-sim-metal", peak_fp=15 * mib, rest_fp=13 * mib))
            bud_res = run_gate("budget", str(base))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            self.assertRegex(bud_res.stdout, r"ios-sim-metal +second launch_passes +\d+ +0")
            self.assertRegex(bud_res.stdout, r"ios-sim-metal +second peak_texture_bytes +\d+ +0")
            self.assertRegex(bud_res.stdout, r"ios-sim-metal +first +peak_footprint_bytes")
            self.assertNotRegex(bud_res.stdout, r"second peak_footprint_bytes")
            bud_path = root / "budget.txt"
            bud_path.write_text(bud_res.stdout, encoding="utf-8")

            def check(change: str, start: str, value: Callable[[dict], None]) -> subprocess.CompletedProcess[str]:
                report = sample_report("ios-sim-metal", peak_fp=15 * mib, rest_fp=13 * mib)
                value(report["starts"][start])
                path = write_json(root / f"{change}.json", report)
                return run_gate("check-report", str(path), "--budget", str(bud_path))

            driver = check("driver", "second", lambda entry: entry.update(peak_footprint_bytes=17 * mib))
            self.assertEqual(driver.returncode, 0, driver.stdout + driver.stderr)
            self.assertRegex(driver.stdout, r"second peak_footprint_bytes .* reported")

            first = check("first", "first", lambda entry: entry.update(peak_footprint_bytes=17 * mib))
            self.assertEqual(first.returncode, 1, first.stdout + first.stderr)
            self.assertIn("ROSE peak_footprint_bytes", first.stdout)

            # A frame that draws one pass more, below the busiest frame.
            def one_pass_more(entry: dict) -> None:
                entry["first_frame_passes"][entry["resting_trace_start"] - 1] += 1

            passes = check("passes", "second", one_pass_more)
            self.assertEqual(passes.returncode, 1, passes.stdout + passes.stderr)
            self.assertIn("ROSE launch_passes", passes.stdout)
            self.assertNotIn("ROSE peak_passes", passes.stdout)

            def one_texture_more(entry: dict) -> None:
                entry["peak_transient_texture_bytes"] += 4

            textures = check("textures", "second", one_texture_more)
            self.assertEqual(textures.returncode, 1, textures.stdout + textures.stderr)
            self.assertIn("ROSE peak_texture_bytes", textures.stdout)

            # A platform with no budget for the counts reports them.
            old_budget = "".join(
                line for line in bud_res.stdout.splitlines(keepends=True)
                if "launch_passes" not in line and "peak_texture_bytes" not in line
            )
            bud_path.write_text(old_budget, encoding="utf-8")
            reported = check("reported", "second", one_pass_more)
            self.assertEqual(reported.returncode, 0, reported.stdout + reported.stderr)
            self.assertRegex(reported.stdout, r"second launch_passes .* reported")

    def test_second_start_first_frame_ms_is_gated_on_ios_sim_and_macos_metal(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for platform in ("ios-sim-metal", "macos-metal"):
                rep_a = sample_report(platform, launch_ms=55)
                rep_a["starts"]["second"]["first_frame_ms"] = 20
                rep_b = sample_report(platform, launch_ms=52)
                rep_b["starts"]["second"]["first_frame_ms"] = 24
                a = write_json(root / f"{platform}-a.json", rep_a)
                b = write_json(root / f"{platform}-b.json", rep_b)
                bud_res = run_gate("budget", str(a), str(b))
                self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
                self.assertIn(f"{platform:<18} second first_frame_ms", bud_res.stdout)
                self.assertNotIn(f"{platform:<18} first  first_frame_ms", bud_res.stdout)
                bud_path = root / f"{platform}-budget.txt"
                bud_path.write_text(bud_res.stdout, encoding="utf-8")

                # budget=24, spread=4, exclusive 10% slack=2 -> limit 30 ms.
                within = sample_report(platform, launch_ms=55)
                within["starts"]["second"]["first_frame_ms"] = 30
                ok = run_gate(
                    "check-report",
                    str(write_json(root / f"{platform}-ok.json", within)),
                    "--budget",
                    str(bud_path),
                )
                self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

                slow = sample_report(platform, launch_ms=66)
                slow["starts"]["second"]["first_frame_ms"] = 66
                bad = run_gate(
                    "check-report",
                    str(write_json(root / f"{platform}-bad.json", slow)),
                    "--budget",
                    str(bud_path),
                )
                self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
                self.assertIn("ROSE first_frame_ms", bad.stdout)

    def test_exclusive_host_drops_100ms_timing_floor(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            a = write_json(root / "a.json", sample_report("macos-metal-warm", launch_ms=100))
            b = write_json(root / "b.json", sample_report("macos-metal-warm", launch_ms=95))
            bud_path = root / "budget.txt"
            bud_path.write_text(run_gate("budget", str(a), str(b)).stdout, encoding="utf-8")

            # budget=100, spread=5, exclusive 10% share=10 (no 100 ms floor) -> 115 allowed, 116 fails.
            ok_rep = write_json(root / "ok.json", sample_report("macos-metal-warm", launch_ms=115))
            ok = run_gate("check-report", str(ok_rep), "--budget", str(bud_path))
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

            bad_rep = write_json(root / "bad.json", sample_report("macos-metal-warm", launch_ms=116))
            bad = run_gate("check-report", str(bad_rep), "--budget", str(bud_path))
            self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
            self.assertIn("ROSE launch_duration_ms", bad.stdout)

    def test_metal_cache_flag_rejects_simulator_and_android_runs(self) -> None:
        cases = (
            ("sim-device", ("--platform", "ios-sim-metal", "--sim-device", "fake-udid")),
            ("ios-sim", ("--platform", "ios-sim-metal", "--ios-sim")),
            ("watchos-sim", ("--platform", "watchos-sim-pixels", "--watchos-sim")),
            ("android-serial", ("--platform", "android-emu", "--android-serial", "fake-serial")),
            ("non-macos-platform", ("--platform", "linux-vulkan")),
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_bin = root / "bench"
            fake_bin.write_text("", encoding="utf-8")
            for name, target_flags in cases:
                for mode in ("cold", "warm"):
                    with self.subTest(case=name, mode=mode):
                        out_dir = root / f"out-{name}-{mode}"
                        res = run_gate(
                            "run-native",
                            *target_flags,
                            "--binary",
                            str(fake_bin),
                            "--output",
                            str(out_dir),
                            "--metal-cache",
                            mode,
                            "--no-compare",
                        )
                        self.assertEqual(res.returncode, 2, res.stdout + res.stderr)
                        self.assertIn("applies only to native macOS runs", res.stderr)
                        self.assertFalse(out_dir.exists(), "invalid mode must fail before setup")

    @unittest.skipIf(sys.platform == "win32", "host flock applies on Unix hosts")
    def test_run_native_serializes_overlapping_runs_with_host_lock(self) -> None:
        platform = "macos-metal" if sys.platform == "darwin" else "linux-vulkan"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = write_fake_bench(root / "effect-layers-launch")
            log_a = root / "a.jsonl"
            log_b = root / "b.jsonl"
            base_env = isolated_lock_env(root)
            base_env["FAKE_SLEEP_SECS"] = "0.2"
            if sys.platform == "darwin":
                base_env["FAKE_DARWIN_CACHE_DIR"] = subprocess.check_output(
                    ["getconf", "DARWIN_USER_CACHE_DIR"], text=True
                ).strip()

            env_a = {**base_env, "FAKE_LOG_FILE": str(log_a)}
            env_b = {**base_env, "FAKE_LOG_FILE": str(log_b)}
            cmd = [
                sys.executable,
                str(GATE_SCRIPT),
                "run-native",
                "--platform",
                platform,
                "--binary",
                str(bench),
                "--span-secs",
                "1",
                "--no-compare",
            ]
            proc_a = subprocess.Popen(cmd, env=env_a, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            proc_b = subprocess.Popen(cmd, env=env_b, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            out_a, err_a = proc_a.communicate(timeout=30)
            out_b, err_b = proc_b.communicate(timeout=30)
            self.assertEqual(proc_a.returncode, 0, out_a + err_a)
            self.assertEqual(proc_b.returncode, 0, out_b + err_b)

            recs_a = [json.loads(line) for line in log_a.read_text(encoding="utf-8").splitlines()]
            recs_b = [json.loads(line) for line in log_b.read_text(encoding="utf-8").splitlines()]
            span_a = (min(r["enter"] for r in recs_a), max(r["leave"] for r in recs_a))
            span_b = (min(r["enter"] for r in recs_b), max(r["leave"] for r in recs_b))
            self.assertTrue(
                span_a[1] <= span_b[0] or span_b[1] <= span_a[0],
                f"concurrent runs overlapped: A={span_a} B={span_b}",
            )

            shared_env = {**base_env, "CRANPOSE_HOST_LOCK_HELD": "shared"}
            shared_res = run_gate(
                "run-native",
                "--platform",
                platform,
                "--binary",
                str(bench),
                "--span-secs",
                "1",
                "--no-compare",
                env=shared_env,
            )
            self.assertEqual(shared_res.returncode, 2, shared_res.stdout + shared_res.stderr)
            self.assertIn("shared host lock", shared_res.stderr)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin Metal bundle isolation runs on macOS")
    def test_repeated_cold_and_warm_starts_isolate_bundle_cache(self) -> None:
        cache_root = Path(
            subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip()
        )
        shared_metal = cache_root / "com.apple.metal"
        shared_before = shared_metal.stat().st_ino if shared_metal.exists() else None
        shared_files_before = (
            sorted(p.name for p in shared_metal.iterdir()) if shared_metal.exists() else None
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = write_fake_bench(root / "effect-layers-launch")
            cold_log = root / "cold.jsonl"
            env = isolated_lock_env(root)
            env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
            env["FAKE_LOG_FILE"] = str(cold_log)

            res = run_gate(
                "run-native",
                "--platform",
                "macos-metal",
                "--binary",
                str(bench),
                "--metal-cache",
                "cold",
                "--repeats",
                "2",
                "--span-secs",
                "1",
                "--no-compare",
                env=env,
            )
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
            cold_recs = [json.loads(line) for line in cold_log.read_text(encoding="utf-8").splitlines()]
            self.assertEqual(len(cold_recs), 4)
            r1_first, r1_second, r2_first, r2_second = cold_recs
            self.assertNotEqual(Path(r1_first["exe"]), bench.resolve())
            self.assertEqual(r1_first["exe"], r1_second["exe"])
            self.assertEqual(r2_first["exe"], r2_second["exe"])
            self.assertNotEqual(r1_first["exe"], r2_first["exe"])
            self.assertNotEqual(r1_first["bundle_id"], r2_first["bundle_id"])
            self.assertFalse(r1_first["cache_hit"])
            self.assertTrue(r1_second["cache_hit"])
            self.assertFalse(r2_first["cache_hit"])
            self.assertTrue(r2_second["cache_hit"])
            for rec in (r1_first, r2_first):
                self.assertFalse(Path(rec["exe"]).exists(), f"leftover staged exe: {rec['exe']}")
                self.assertFalse((cache_root / rec["bundle_id"]).exists())

            warm_log = root / "warm.jsonl"
            env_warm = {**env, "FAKE_LOG_FILE": str(warm_log)}
            warm_res = run_gate(
                "run-native",
                "--platform",
                "macos-metal-warm",
                "--binary",
                str(bench),
                "--metal-cache",
                "warm",
                "--repeats",
                "2",
                "--span-secs",
                "1",
                "--no-compare",
                env=env_warm,
            )
            self.assertEqual(warm_res.returncode, 0, warm_res.stdout + warm_res.stderr)
            warm_recs = [json.loads(line) for line in warm_log.read_text(encoding="utf-8").splitlines()]
            self.assertEqual(len(warm_recs), 5)
            bundle_ids = {rec["bundle_id"] for rec in warm_recs}
            self.assertEqual(len(bundle_ids), 1)
            self.assertFalse(warm_recs[0]["cache_hit"])
            self.assertTrue(all(rec["cache_hit"] for rec in warm_recs[1:]))
            warm_bid = warm_recs[0]["bundle_id"]
            self.assertFalse(Path(warm_recs[0]["exe"]).exists())
            self.assertFalse((cache_root / warm_bid).exists())

        self.assertEqual(
            shared_metal.stat().st_ino if shared_metal.exists() else None,
            shared_before,
        )
        self.assertEqual(
            sorted(p.name for p in shared_metal.iterdir()) if shared_metal.exists() else None,
            shared_files_before,
        )
        self.assertEqual(list(cache_root.glob("com.apple.metal.cranpose-bak*")), [])

    @unittest.skipIf(sys.platform == "win32", "SIGTERM cleanup check runs on Unix hosts")
    def test_sigterm_interrupt_cleans_staged_copy_and_kills_child(self) -> None:
        is_darwin = sys.platform == "darwin"
        cache_root = (
            Path(subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip())
            if is_darwin
            else None
        )
        shared_before = (
            (cache_root / "com.apple.metal").stat().st_ino
            if cache_root is not None and (cache_root / "com.apple.metal").exists()
            else None
        )
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = write_fake_bench(root / "effect-layers-launch")
            ready = root / "ready.json"
            env = isolated_lock_env(root)
            env["FAKE_READY_FILE"] = str(ready)
            env["FAKE_SLEEP_SECS"] = "30"
            if cache_root is not None:
                env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
            cmd = [
                sys.executable,
                str(GATE_SCRIPT),
                "run-native",
                "--platform",
                "macos-metal" if is_darwin else "linux-vulkan",
                "--binary",
                str(bench),
                "--span-secs",
                "1",
                "--no-compare",
            ]
            if is_darwin:
                cmd += ["--metal-cache", "cold"]
            proc = subprocess.Popen(cmd, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            deadline = time.monotonic() + 10.0
            while not ready.is_file():
                self.assertIsNone(proc.poll(), "gate exited before fake bench became ready")
                self.assertLess(time.monotonic(), deadline, "timed out waiting for fake bench")
                time.sleep(0.02)
            info = json.loads(ready.read_text(encoding="utf-8"))
            proc.send_signal(signal.SIGTERM)
            proc.communicate(timeout=15)
            self.assertEqual(proc.returncode, 128 + signal.SIGTERM)

            with self.assertRaises(ProcessLookupError):
                os.kill(int(info["pid"]), 0)
            if is_darwin:
                assert cache_root is not None
                self.assertFalse(Path(info["exe"]).exists(), "staged bundle survived SIGTERM")
                self.assertFalse((cache_root / info["bundle_id"]).exists(), "bundle cache survived SIGTERM")
                self.assertEqual(
                    (cache_root / "com.apple.metal").stat().st_ino
                    if (cache_root / "com.apple.metal").exists()
                    else None,
                    shared_before,
                )

            # Host lock must be released after SIGTERM.
            quick_env = isolated_lock_env(root)
            if cache_root is not None:
                quick_env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
            followup = run_gate(
                "run-native",
                "--platform",
                "macos-metal" if is_darwin else "linux-vulkan",
                "--binary",
                str(bench),
                "--span-secs",
                "1",
                "--no-compare",
                env=quick_env,
            )
            self.assertEqual(followup.returncode, 0, followup.stdout + followup.stderr)

    @unittest.skipUnless(sys.platform == "darwin", "SIGKILL staged-bundle recovery runs on macOS")
    def test_sigkill_interrupt_recovers_staged_copy_cache_and_orphan_child_on_next_run(self) -> None:
        cache_root = Path(
            subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip()
        )
        records_dir = cache_root / "dev.cranpose.effect-launch.runs"
        shared_metal = cache_root / "com.apple.metal"
        shared_before = shared_metal.stat().st_ino if shared_metal.exists() else None
        orphan_pid: int | None = None
        staged_dir: Path | None = None
        bundle_id: str | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                bench = write_fake_darwin_macho_bench(root / "effect-layers-launch")
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                ready = root / "ready.json"
                env = isolated_lock_env(root)
                env["FAKE_READY_FILE"] = str(ready)
                env["FAKE_SLEEP_SECS"] = "30"
                env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
                cmd = [
                    sys.executable,
                    str(GATE_SCRIPT),
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                ]
                proc = subprocess.Popen(
                    cmd, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE
                )
                deadline = time.monotonic() + 10.0
                while not ready.is_file():
                    self.assertIsNone(proc.poll(), "gate exited before fake bench became ready")
                    self.assertLess(time.monotonic(), deadline, "timed out waiting for fake bench")
                    time.sleep(0.02)
                info = json.loads(ready.read_text(encoding="utf-8"))
                orphan_pid = int(info["pid"])
                bundle_id = str(info["bundle_id"])
                staged_exe = Path(info["exe"])
                # <staged_dir>/<bundle_id>.app/Contents/MacOS/<name>
                staged_dir = staged_exe.parents[3]
                record_path = records_dir / f"{bundle_id}.json"

                # Wait until the gate has persisted child_pid in the run record before SIGKILL.
                rec_deadline = time.monotonic() + 5.0
                while time.monotonic() < rec_deadline:
                    if record_path.is_file():
                        rec = json.loads(record_path.read_text(encoding="utf-8"))
                        if rec.get("child_pid") == orphan_pid:
                            break
                    time.sleep(0.02)
                self.assertTrue(record_path.is_file(), "run record missing before SIGKILL")
                self.assertEqual(
                    json.loads(record_path.read_text(encoding="utf-8")).get("child_pid"),
                    orphan_pid,
                )

                os.kill(proc.pid, signal.SIGKILL)
                proc.communicate(timeout=15)
                self.assertEqual(proc.returncode, -signal.SIGKILL)

                # SIGKILL skips finally: staged copy, bundle cache, record, and child remain.
                self.assertTrue(staged_dir.is_dir(), "expected staged dir left behind after SIGKILL")
                self.assertTrue(
                    (cache_root / bundle_id).is_dir(),
                    "expected bundle cache left behind after SIGKILL",
                )
                self.assertTrue(record_path.is_file(), "expected run record left behind after SIGKILL")
                os.kill(orphan_pid, 0)

                # Next run takes the exclusive lock and recovers every abandoned resource.
                quick_env = isolated_lock_env(root)
                quick_env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
                recovery = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(recovery_bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env=quick_env,
                )
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                with self.assertRaises(ProcessLookupError):
                    os.kill(orphan_pid, 0)
                orphan_pid = None
                self.assertFalse(staged_dir.exists(), "staged dir survived recovery run")
                staged_dir = None
                self.assertFalse(
                    (cache_root / bundle_id).exists(), "bundle cache survived recovery run"
                )
                self.assertFalse(record_path.exists(), "run record survived recovery run")
                bundle_id = None
                self.assertEqual(
                    shared_metal.stat().st_ino if shared_metal.exists() else None,
                    shared_before,
                )
        finally:
            if orphan_pid is not None:
                try:
                    os.kill(orphan_pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if staged_dir is not None and staged_dir.exists():
                shutil.rmtree(staged_dir, ignore_errors=True)
            if bundle_id is not None:
                target = cache_root / bundle_id
                if target.exists():
                    shutil.rmtree(target, ignore_errors=True)
                rec = records_dir / f"{bundle_id}.json"
                if rec.exists():
                    rec.unlink()

    @unittest.skipUnless(sys.platform == "darwin", "Darwin staging recovery runs on macOS")
    def test_sigkill_right_after_staging_mkdir_recovers_staged_dir_and_record(self) -> None:
        cache_root = Path(
            subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip()
        )
        records_dir = cache_root / "dev.cranpose.effect-launch.runs"
        shared_metal = cache_root / "com.apple.metal"
        shared_before = shared_metal.stat().st_ino if shared_metal.exists() else None
        staged_dir: Path | None = None
        record_path: Path | None = None
        proc: subprocess.Popen[str] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                bench = write_fake_bench(root / "effect-layers-launch")
                gap_ready = root / "gap_mkdir.json"
                driver = root / "driver_mkdir_gap.py"
                driver.write_text(
                    f"""import json, os, pathlib, sys, time
sys.path.insert(0, {str(GATE_SCRIPT.parent)!r})
import effect_launch_gate as gate
orig_mkdir = os.mkdir
def hooked_mkdir(path, mode=0o777, *args, **kwargs):
    orig_mkdir(path, mode, *args, **kwargs)
    name = pathlib.Path(path).name
    if name.startswith("cranpose-effect-cold-"):
        os.mkdir = orig_mkdir
        out = pathlib.Path({str(gap_ready)!r})
        tmp_out = out.with_suffix(".tmp")
        tmp_out.write_text(json.dumps({{"staged_dir": str(path), "gate_pid": os.getpid()}}), encoding="utf-8")
        os.replace(tmp_out, out)
        time.sleep(30)
os.mkdir = hooked_mkdir
sys.argv = [{str(GATE_SCRIPT)!r}] + sys.argv[1:]
raise SystemExit(gate.main())
""",
                    encoding="utf-8",
                )
                env = isolated_lock_env(root)
                proc = subprocess.Popen(
                    [
                        sys.executable,
                        str(driver),
                        "run-native",
                        "--platform",
                        "macos-metal",
                        "--metal-cache",
                        "cold",
                        "--binary",
                        str(bench),
                        "--span-secs",
                        "1",
                        "--no-compare",
                    ],
                    env=env,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )
                deadline = time.monotonic() + 10.0
                while not gap_ready.is_file():
                    self.assertIsNone(proc.poll(), "driver exited before staging mkdir")
                    self.assertLess(time.monotonic(), deadline, "timed out waiting for mkdir gap")
                    time.sleep(0.02)
                info = json.loads(gap_ready.read_text(encoding="utf-8"))
                staged_dir = Path(info["staged_dir"])
                gate_pid = int(info["gate_pid"])
                self.assertTrue(staged_dir.is_dir(), "staged dir missing right after mkdir")
                matches = list(records_dir.glob(f"dev.cranpose.effect-launch.cold.{gate_pid}.*.json"))
                self.assertEqual(
                    len(matches),
                    1,
                    f"expected run record written before mkdir for pid {gate_pid}, got {matches}",
                )
                record_path = matches[0]
                rec = json.loads(record_path.read_text(encoding="utf-8"))
                self.assertEqual(rec.get("staged_dir"), str(staged_dir))
                self.assertIsNone(rec.get("child_pid"))

                os.kill(proc.pid, signal.SIGKILL)
                proc.communicate(timeout=15)
                self.assertEqual(proc.returncode, -signal.SIGKILL)
                self.assertTrue(staged_dir.is_dir(), "staged dir should remain after SIGKILL")
                self.assertTrue(record_path.is_file(), "record should remain after SIGKILL")

                recovery = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env=isolated_lock_env(root),
                )
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                self.assertFalse(staged_dir.exists(), "staged dir survived mkdir-gap recovery")
                staged_dir = None
                self.assertFalse(record_path.exists(), "record survived mkdir-gap recovery")
                record_path = None
                self.assertEqual(
                    shared_metal.stat().st_ino if shared_metal.exists() else None,
                    shared_before,
                )
        finally:
            if proc is not None and proc.poll() is None:
                try:
                    os.kill(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.communicate(timeout=5)
            if staged_dir is not None and staged_dir.exists():
                shutil.rmtree(staged_dir, ignore_errors=True)
            if record_path is not None and record_path.exists():
                record_path.unlink()

    @unittest.skipUnless(sys.platform == "darwin", "Darwin staging recovery runs on macOS")
    def test_sigkill_after_popen_before_child_pid_record_recovers_orphan_and_dir(self) -> None:
        cache_root = Path(
            subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip()
        )
        records_dir = cache_root / "dev.cranpose.effect-launch.runs"
        shared_metal = cache_root / "com.apple.metal"
        shared_before = shared_metal.stat().st_ino if shared_metal.exists() else None
        orphan_pid: int | None = None
        staged_dir: Path | None = None
        bundle_id: str | None = None
        proc: subprocess.Popen[str] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                bench = write_fake_darwin_macho_bench(root / "effect-layers-launch")
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                ready = root / "ready.json"
                gap_ready = root / "gap_popen.json"
                driver = root / "driver_popen_gap.py"
                driver.write_text(
                    f"""import json, os, pathlib, sys, time
sys.path.insert(0, {str(GATE_SCRIPT.parent)!r})
import effect_launch_gate as gate
orig_write = gate.write_darwin_run_record
def hooked_write(rec_dir, bid, sdir, child_pid):
    if child_pid is not None:
        out = pathlib.Path({str(gap_ready)!r})
        tmp_out = out.with_suffix(".tmp")
        tmp_out.write_text(
            json.dumps({{"child_pid": child_pid, "bundle_id": bid, "staged_dir": str(sdir)}}),
            encoding="utf-8",
        )
        os.replace(tmp_out, out)
        time.sleep(30)
    return orig_write(rec_dir, bid, sdir, child_pid)
gate.write_darwin_run_record = hooked_write
sys.argv = [{str(GATE_SCRIPT)!r}] + sys.argv[1:]
raise SystemExit(gate.main())
""",
                    encoding="utf-8",
                )
                env = isolated_lock_env(root)
                env["FAKE_READY_FILE"] = str(ready)
                env["FAKE_SLEEP_SECS"] = "30"
                env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
                proc = subprocess.Popen(
                    [
                        sys.executable,
                        str(driver),
                        "run-native",
                        "--platform",
                        "macos-metal",
                        "--metal-cache",
                        "cold",
                        "--binary",
                        str(bench),
                        "--span-secs",
                        "1",
                        "--no-compare",
                    ],
                    env=env,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )
                deadline = time.monotonic() + 10.0
                while not (gap_ready.is_file() and ready.is_file()):
                    self.assertIsNone(proc.poll(), "driver exited before popen gap")
                    self.assertLess(time.monotonic(), deadline, "timed out waiting for popen gap")
                    time.sleep(0.02)
                info = json.loads(gap_ready.read_text(encoding="utf-8"))
                orphan_pid = int(info["child_pid"])
                bundle_id = str(info["bundle_id"])
                staged_dir = Path(info["staged_dir"])
                record_path = records_dir / f"{bundle_id}.json"
                self.assertTrue(record_path.is_file(), "initial run record missing")
                self.assertIsNone(
                    json.loads(record_path.read_text(encoding="utf-8")).get("child_pid"),
                    "child_pid must still be absent when killing inside Popen gap",
                )

                os.kill(proc.pid, signal.SIGKILL)
                proc.communicate(timeout=15)
                self.assertEqual(proc.returncode, -signal.SIGKILL)
                os.kill(orphan_pid, 0)
                self.assertTrue(staged_dir.is_dir(), "staged dir missing after SIGKILL")
                self.assertTrue((cache_root / bundle_id).is_dir(), "bundle cache missing")

                quick_env = isolated_lock_env(root)
                quick_env["FAKE_DARWIN_CACHE_DIR"] = str(cache_root)
                recovery = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(recovery_bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env=quick_env,
                )
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                with self.assertRaises(ProcessLookupError):
                    os.kill(orphan_pid, 0)
                orphan_pid = None
                self.assertFalse(staged_dir.exists(), "staged dir survived popen-gap recovery")
                staged_dir = None
                self.assertFalse(
                    (cache_root / bundle_id).exists(), "bundle cache survived popen-gap recovery"
                )
                self.assertFalse(record_path.exists(), "record survived popen-gap recovery")
                bundle_id = None
                self.assertEqual(
                    shared_metal.stat().st_ino if shared_metal.exists() else None,
                    shared_before,
                )
        finally:
            if proc is not None and proc.poll() is None:
                try:
                    os.kill(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.communicate(timeout=5)
            if orphan_pid is not None:
                try:
                    os.kill(orphan_pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if staged_dir is not None and staged_dir.exists():
                shutil.rmtree(staged_dir, ignore_errors=True)
            if bundle_id is not None:
                target = cache_root / bundle_id
                if target.exists():
                    shutil.rmtree(target, ignore_errors=True)
                rec = records_dir / f"{bundle_id}.json"
                if rec.exists():
                    rec.unlink()

    @unittest.skipUnless(sys.platform == "darwin", "Darwin staging recovery runs on macOS")
    def test_sigkill_recovery_spares_unrelated_processes_naming_staged_path(self) -> None:
        cache_root = Path(
            subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip()
        )
        records_dir = cache_root / "dev.cranpose.effect-launch.runs"
        records_dir.mkdir(parents=True, exist_ok=True)
        dead_proc = subprocess.Popen([sys.executable, "-c", ""])
        dead_pid = dead_proc.pid
        dead_proc.wait(timeout=5)
        base_tmp = Path(tempfile.gettempdir())
        staged_dir = base_tmp / f"cranpose-effect-cold-{dead_pid}-ab51234567"
        bundle_id = f"dev.cranpose.effect-launch.cold.{dead_pid}.ab51234567"
        record_path = records_dir / f"{bundle_id}.json"
        observers: list[subprocess.Popen[str]] = []
        orphan: subprocess.Popen[bytes] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                macho = write_fake_darwin_macho_bench(root / "effect-layers-launch")
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                macos_dir = staged_dir / f"{bundle_id}.app" / "Contents" / "MacOS"
                macos_dir.mkdir(parents=True, mode=0o700)
                (staged_dir / f"{bundle_id}.app" / "Contents" / "Info.plist").write_text(
                    '<?xml version="1.0" encoding="UTF-8"?>\n'
                    "<plist version=\"1.0\"><dict>"
                    "<key>CFBundleExecutable</key><string>effect-layers-launch</string>"
                    "</dict></plist>\n",
                    encoding="utf-8",
                )
                staged_exe = macos_dir / "effect-layers-launch"
                shutil.copy2(macho, staged_exe)
                ready = root / "orphan_ready.json"
                orphan = subprocess.Popen(
                    [str(staged_exe)],
                    env={**os.environ, "FAKE_READY_FILE": str(ready), "FAKE_SLEEP_SECS": "30"},
                )
                observer_pid = subprocess.Popen(
                    [sys.executable, "-c", "import time; time.sleep(30)", str(staged_exe)],
                    text=True,
                )
                observer_scan = subprocess.Popen(
                    [sys.executable, "-c", "import time; time.sleep(30)", "--watch", str(staged_exe)],
                    text=True,
                )
                observers.extend([observer_pid, observer_scan])
                deadline = time.monotonic() + 10.0
                while not ready.is_file():
                    self.assertIsNone(orphan.poll(), "staged Mach-O orphan exited early")
                    self.assertLess(time.monotonic(), deadline, "timed out waiting for orphan")
                    time.sleep(0.02)
                # Point child_pid at observer_pid to cover both the direct PID and scan paths.
                record_path.write_text(
                    json.dumps(
                        {
                            "bundle_id": bundle_id,
                            "gate_pid": dead_pid,
                            "staged_dir": str(staged_dir),
                            "child_pid": observer_pid.pid,
                        }
                    ),
                    encoding="utf-8",
                )
                recovery = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(recovery_bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env={**isolated_lock_env(root), "FAKE_DARWIN_CACHE_DIR": str(cache_root)},
                )
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                orphan.wait(timeout=5)
                self.assertEqual(orphan.returncode, -signal.SIGKILL)
                orphan = None
                self.assertIsNone(observer_pid.poll(), "observer matching child_pid args was killed")
                self.assertIsNone(observer_scan.poll(), "observer naming staged path was killed")
                os.kill(observer_pid.pid, 0)
                os.kill(observer_scan.pid, 0)
                self.assertFalse(staged_dir.exists(), "staged dir survived recovery")
                self.assertFalse(record_path.exists(), "run record survived recovery")
        finally:
            for proc in observers:
                if proc.poll() is None:
                    proc.kill()
                proc.wait(timeout=5)
            if orphan is not None:
                if orphan.poll() is None:
                    orphan.kill()
                orphan.wait(timeout=5)
            if staged_dir.exists():
                shutil.rmtree(staged_dir, ignore_errors=True)
            if record_path.exists():
                record_path.unlink()

    def _launch_manual_darwin_staged_orphan(
        self,
        root: Path,
        suffix: str,
        plist_exec: str | None,
        exe_name: str = "effect-layers-launch",
    ) -> tuple[Path, Path, Path, Path, subprocess.Popen[bytes]]:
        cache_root = Path(
            subprocess.check_output(["getconf", "DARWIN_USER_CACHE_DIR"], text=True).strip()
        )
        records_dir = cache_root / "dev.cranpose.effect-launch.runs"
        records_dir.mkdir(parents=True, exist_ok=True)
        dead_proc = subprocess.Popen([sys.executable, "-c", ""])
        dead_pid = dead_proc.pid
        dead_proc.wait(timeout=5)
        bundle_id = f"dev.cranpose.effect-launch.cold.{dead_pid}.{suffix}"
        staged_dir = Path(tempfile.gettempdir()) / f"cranpose-effect-cold-{dead_pid}-{suffix}"
        record_path = records_dir / f"{bundle_id}.json"
        macho = write_fake_darwin_macho_bench(root / f"effect-layers-launch-{suffix}")
        contents_dir = staged_dir / f"{bundle_id}.app" / "Contents"
        macos_dir = contents_dir / "MacOS"
        macos_dir.mkdir(parents=True, mode=0o700)
        if plist_exec is not None:
            (contents_dir / "Info.plist").write_text(
                '<?xml version="1.0" encoding="UTF-8"?>\n'
                "<plist version=\"1.0\"><dict>"
                f"<key>CFBundleExecutable</key><string>{plist_exec}</string>"
                "</dict></plist>\n",
                encoding="utf-8",
            )
        staged_exe = macos_dir / exe_name
        shutil.copy2(macho, staged_exe)
        ready = root / f"orphan_ready_{suffix}.json"
        orphan = subprocess.Popen(
            [str(staged_exe)],
            env={
                **os.environ,
                "FAKE_DARWIN_CACHE_DIR": str(cache_root),
                "FAKE_READY_FILE": str(ready),
                "FAKE_SLEEP_SECS": "30",
            },
        )
        deadline = time.monotonic() + 10.0
        while not ready.is_file():
            self.assertIsNone(orphan.poll(), "staged Mach-O orphan exited early")
            self.assertLess(time.monotonic(), deadline, "timed out waiting for orphan")
            time.sleep(0.02)
        record_path.write_text(
            json.dumps(
                {
                    "bundle_id": bundle_id,
                    "gate_pid": dead_pid,
                    "staged_dir": str(staged_dir),
                    "child_pid": orphan.pid,
                }
            ),
            encoding="utf-8",
        )
        return cache_root, staged_dir, record_path, staged_exe, orphan

    @unittest.skipUnless(sys.platform == "darwin", "Darwin bundle recovery runs on macOS")
    def test_sigkill_recovery_skips_bundle_without_info_plist(self) -> None:
        staged_dir: Path | None = None
        record_path: Path | None = None
        orphan: subprocess.Popen[bytes] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                cache_root, staged_dir, record_path, _, orphan = (
                    self._launch_manual_darwin_staged_orphan(root, "a0b1c2d3e4", plist_exec=None)
                )
                recovery = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(recovery_bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env={**isolated_lock_env(root), "FAKE_DARWIN_CACHE_DIR": str(cache_root)},
                )
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                self.assertFalse(record_path.exists(), "missing-plist record was not processed")
                self.assertIsNone(orphan.poll(), "process in bundle lacking Info.plist was killed")
                os.kill(orphan.pid, 0)
        finally:
            if orphan is not None:
                if orphan.poll() is None:
                    orphan.kill()
                orphan.wait(timeout=5)
            if staged_dir is not None and staged_dir.exists():
                shutil.rmtree(staged_dir, ignore_errors=True)
            if record_path is not None and record_path.exists():
                record_path.unlink()

    @unittest.skipUnless(sys.platform == "darwin", "Darwin bundle recovery runs on macOS")
    def test_sigkill_recovery_handles_identity_change_during_validation(self) -> None:
        staged_dirs: list[Path] = []
        records: list[Path] = []
        procs: list[subprocess.Popen[bytes]] = []
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                cache_root, dir_exec, rec_exec, exe_exec, proc_exec = (
                    self._launch_manual_darwin_staged_orphan(
                        root, "e1e2e3e4e5", plist_exec="effect-layers-launch"
                    )
                )
                staged_dirs.append(dir_exec)
                records.append(rec_exec)
                procs.append(proc_exec)
                _, dir_exit, rec_exit, exe_exit, proc_exit = (
                    self._launch_manual_darwin_staged_orphan(
                        root, "f1f2f3f4f5", plist_exec="effect-layers-launch"
                    )
                )
                staged_dirs.append(dir_exit)
                records.append(rec_exit)
                procs.append(proc_exit)
                driver = root / "run_with_race.py"
                driver.write_text(
                    "import os, pathlib, signal, sys, time\n"
                    f"sys.path.insert(0, {str(GATE_SCRIPT.parent)!r})\n"
                    "import effect_launch_gate as gate\n"
                    f"exec_pid, exec_path = {proc_exec.pid}, {str(exe_exec.resolve())!r}\n"
                    f"exit_pid, exit_path = {proc_exit.pid}, {str(exe_exit.resolve())!r}\n"
                    "seen = set()\n"
                    "def unwrap_path(result):\n"
                    "    return result[1] if isinstance(result, tuple) else result\n"
                    "hook_name = (\n"
                    "    'darwin_audit_token_executable'\n"
                    "    if hasattr(gate, 'darwin_audit_token_executable')\n"
                    "    else 'darwin_process_executable'\n"
                    ")\n"
                    "orig = getattr(gate, hook_name)\n"
                    "def wrapped(handle):\n"
                    "    result = orig(handle)\n"
                    "    path = unwrap_path(result)\n"
                    "    if path is not None:\n"
                    "        resolved = str(path.resolve(strict=False))\n"
                    "        if resolved == exec_path and 'exec' not in seen:\n"
                    "            seen.add('exec')\n"
                    "            os.kill(exec_pid, signal.SIGUSR1)\n"
                    "            while unwrap_path(orig(handle)) == path:\n"
                    "                time.sleep(0.01)\n"
                    "        elif resolved == exit_path and 'exit' not in seen:\n"
                    "            seen.add('exit')\n"
                    "            os.kill(exit_pid, signal.SIGKILL)\n"
                    "            while unwrap_path(orig(handle)) is not None:\n"
                    "                time.sleep(0.01)\n"
                    "    return result\n"
                    "setattr(gate, hook_name, wrapped)\n"
                    "rc = gate.main(sys.argv[1:])\n"
                    "assert seen == {'exec', 'exit'}, f'expected both races, saw {seen}'\n"
                    "sys.exit(rc)\n",
                    encoding="utf-8",
                )
                recovery = subprocess.run(
                    [
                        sys.executable,
                        str(driver),
                        "run-native",
                        "--platform",
                        "macos-metal",
                        "--metal-cache",
                        "cold",
                        "--binary",
                        str(recovery_bench),
                        "--span-secs",
                        "1",
                        "--no-compare",
                    ],
                    text=True,
                    capture_output=True,
                    check=False,
                    timeout=30,
                    env={**isolated_lock_env(root), "FAKE_DARWIN_CACHE_DIR": str(cache_root)},
                )
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                self.assertIsNone(proc_exec.poll(), "re-execed process sharing PID was killed")
                os.kill(proc_exec.pid, 0)
                proc_exit.wait(timeout=5)
                self.assertFalse(dir_exit.exists(), "exited orphan staged dir survived recovery")
                self.assertFalse(rec_exit.exists(), "exited orphan record survived recovery")
        finally:
            for proc in procs:
                if proc.poll() is None:
                    proc.kill()
                proc.wait(timeout=5)
            for staged_dir in staged_dirs:
                if staged_dir.exists():
                    shutil.rmtree(staged_dir, ignore_errors=True)
            for record_path in records:
                if record_path.exists():
                    record_path.unlink()

    @unittest.skipUnless(sys.platform == "darwin", "Darwin bundle recovery runs on macOS")
    def test_sigkill_recovery_keeps_bundle_and_record_on_lookup_error_then_recovers(self) -> None:
        cache_dir: Path | None = None
        staged_dir: Path | None = None
        record_path: Path | None = None
        orphan: subprocess.Popen[bytes] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                cache_root, staged_dir, record_path, _, orphan = (
                    self._launch_manual_darwin_staged_orphan(
                        root, "c1c2c3c4c5", plist_exec="effect-layers-launch"
                    )
                )
                cache_dir = cache_root / record_path.stem
                self.assertTrue(cache_dir.is_dir(), "expected staged orphan cache marker")
                driver = root / "run_with_lookup_error.py"
                driver.write_text(
                    "import sys\n"
                    f"sys.path.insert(0, {str(GATE_SCRIPT.parent)!r})\n"
                    "import effect_launch_gate as gate\n"
                    f"blocked_pid = {orphan.pid}\n"
                    "real_lib, self_task = gate._darwin_libsystem()\n"
                    "class FailingLib:\n"
                    "    def task_name_for_pid(self, task, pid, port_ptr):\n"
                    "        if pid == blocked_pid:\n"
                    "            return 5\n"
                    "        return real_lib.task_name_for_pid(task, pid, port_ptr)\n"
                    "    def __getattr__(self, name):\n"
                    "        return getattr(real_lib, name)\n"
                    "gate._darwin_libsystem = lambda: (FailingLib(), self_task)\n"
                    "sys.exit(gate.main(sys.argv[1:]))\n",
                    encoding="utf-8",
                )
                env = {**isolated_lock_env(root), "FAKE_DARWIN_CACHE_DIR": str(cache_root)}
                cli_args = [
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(recovery_bench),
                    "--span-secs",
                    "1",
                    "--no-compare",
                ]
                first = subprocess.run(
                    [sys.executable, str(driver), *cli_args],
                    text=True,
                    capture_output=True,
                    check=False,
                    timeout=30,
                    env=env,
                )
                self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
                self.assertIsNone(orphan.poll(), "orphan exited during failed lookup")
                self.assertTrue(staged_dir.is_dir(), "staged dir removed after lookup failure")
                self.assertTrue(cache_dir.is_dir(), "bundle cache removed after lookup failure")
                self.assertTrue(record_path.is_file(), "run record removed after lookup failure")

                second = run_gate(*cli_args, env=env)
                self.assertEqual(second.returncode, 0, second.stdout + second.stderr)
                orphan.wait(timeout=5)
                self.assertEqual(orphan.returncode, -signal.SIGKILL)
                orphan = None
                self.assertFalse(staged_dir.exists(), "staged dir survived retry recovery")
                self.assertFalse(cache_dir.exists(), "bundle cache survived retry recovery")
                self.assertFalse(record_path.exists(), "run record survived retry recovery")
        finally:
            self._cleanup_darwin_orphan(orphan, staged_dir, cache_dir, record_path)

    def _darwin_cold_args(self, bench: Path) -> list[str]:
        return [
            "run-native",
            "--platform",
            "macos-metal",
            "--metal-cache",
            "cold",
            "--binary",
            str(bench),
            "--span-secs",
            "1",
            "--no-compare",
        ]

    def _cleanup_darwin_orphan(
        self,
        orphan: subprocess.Popen[bytes] | None,
        staged_dir: Path | None,
        cache_dir: Path | None,
        record_path: Path | None,
    ) -> None:
        if orphan is not None:
            if orphan.poll() is None:
                orphan.kill()
            orphan.wait(timeout=5)
        for path in (staged_dir, cache_dir):
            if path is not None and path.exists():
                shutil.rmtree(path, ignore_errors=True)
        if record_path is not None and record_path.exists():
            record_path.chmod(0o600)
            record_path.unlink()

    @unittest.skipUnless(sys.platform == "darwin", "Darwin bundle recovery runs on macOS")
    def test_sigkill_recovery_recovers_space_at_byte_16_without_child_pid(self) -> None:
        exe_name = "effect-layers-a launch"
        self.assertEqual(exe_name[15], " ")
        cache_dir: Path | None = None
        staged_dir: Path | None = None
        record_path: Path | None = None
        orphan: subprocess.Popen[bytes] | None = None
        decoy: subprocess.Popen[str] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                cache_root, staged_dir, record_path, _, orphan = (
                    self._launch_manual_darwin_staged_orphan(
                        root, "d1d2d3d4d5", plist_exec=exe_name, exe_name=exe_name
                    )
                )
                cache_dir = cache_root / record_path.stem
                record = json.loads(record_path.read_text(encoding="utf-8"))
                record["child_pid"] = None
                record_path.write_text(json.dumps(record), encoding="utf-8")
                decoy = subprocess.Popen(
                    [sys.executable, "-c", "import time; time.sleep(30)"],
                    text=True,
                )
                env = {**isolated_lock_env(root), "FAKE_DARWIN_CACHE_DIR": str(cache_root)}
                recovery = run_gate(*self._darwin_cold_args(recovery_bench), env=env)
                self.assertEqual(recovery.returncode, 0, recovery.stdout + recovery.stderr)
                orphan.wait(timeout=5)
                self.assertEqual(orphan.returncode, -signal.SIGKILL)
                orphan = None
                self.assertIsNone(decoy.poll(), "unrelated process was killed during user scan")
                os.kill(decoy.pid, 0)
                self.assertFalse(staged_dir.exists(), "staged dir survived byte-16-space recovery")
                self.assertFalse(cache_dir.exists(), "bundle cache survived byte-16-space recovery")
                self.assertFalse(record_path.exists(), "run record survived byte-16-space recovery")
        finally:
            if decoy is not None:
                if decoy.poll() is None:
                    decoy.kill()
                decoy.wait(timeout=5)
            self._cleanup_darwin_orphan(orphan, staged_dir, cache_dir, record_path)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin bundle recovery runs on macOS")
    @unittest.skipIf(os.geteuid() == 0, "root bypasses chmod 0o000 read failure")
    def test_sigkill_recovery_keeps_unreadable_record_and_cache_then_recovers(self) -> None:
        cache_dir: Path | None = None
        staged_dir: Path | None = None
        record_path: Path | None = None
        orphan: subprocess.Popen[bytes] | None = None
        try:
            with tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                recovery_bench = write_fake_bench(root / "effect-layers-launch-ok")
                cache_root, staged_dir, record_path, _, orphan = (
                    self._launch_manual_darwin_staged_orphan(
                        root, "a2b3c4d5e6", plist_exec="effect-layers-launch"
                    )
                )
                cache_dir = cache_root / record_path.stem
                self.assertTrue(cache_dir.is_dir(), "expected staged orphan cache marker")
                record_path.chmod(0o000)
                env = {**isolated_lock_env(root), "FAKE_DARWIN_CACHE_DIR": str(cache_root)}
                cli_args = self._darwin_cold_args(recovery_bench)
                first = run_gate(*cli_args, env=env)
                self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
                self.assertIsNone(orphan.poll(), "orphan exited while record was unreadable")
                self.assertTrue(staged_dir.is_dir(), "staged dir removed with unreadable record")
                self.assertTrue(cache_dir.is_dir(), "bundle cache removed with unreadable record")
                self.assertTrue(record_path.is_file(), "unreadable run record was removed")

                record_path.chmod(0o600)
                second = run_gate(*cli_args, env=env)
                self.assertEqual(second.returncode, 0, second.stdout + second.stderr)
                orphan.wait(timeout=5)
                self.assertEqual(orphan.returncode, -signal.SIGKILL)
                orphan = None
                self.assertFalse(staged_dir.exists(), "staged dir survived retry recovery")
                self.assertFalse(cache_dir.exists(), "bundle cache survived retry recovery")
                self.assertFalse(record_path.exists(), "run record survived retry recovery")
        finally:
            self._cleanup_darwin_orphan(orphan, staged_dir, cache_dir, record_path)

    @unittest.skipUnless(sys.platform == "darwin", "Darwin driver graphics accounting runs on macOS")
    def test_darwin_driver_graphics_accounting_removes_purge_swing_and_catches_leaks(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = write_fake_bench(root / "effect-layers-launch")
            bin_dir = root / "bin"
            bin_dir.mkdir()
            fake_fp = bin_dir / "footprint"
            fake_fp.write_text(
                f"""#!{sys.executable}
import json, os, pathlib, sys
pid = int(sys.argv[sys.argv.index("-p") + 1])
out = pathlib.Path(sys.argv[sys.argv.index("-j") + 1])
spec = json.loads(os.environ["FAKE_FOOTPRINT_SPEC"])
cats = {{
    "Malloc Small": {{"dirty": spec["cpu"], "swapped": 0}},
    "Owned physical footprint (unmapped) (graphics)": {{"dirty": spec["unmapped"], "swapped": 0}},
    "IOAccelerator (graphics)": {{"dirty": spec["ioaccel"], "swapped": 0}},
}}
total = spec["cpu"] + spec["unmapped"] + spec["ioaccel"]
out.write_text(json.dumps({{"processes": [{{"pid": pid, "footprint": total, "categories": cats}}]}}), encoding="utf-8")
""",
                encoding="utf-8",
            )
            fake_fp.chmod(fake_fp.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)

            def measure(name: str, cpu: int, unmapped: int, ioaccel: int, gpu_rest: int) -> dict:
                out_dir = root / name
                env = isolated_lock_env(root)
                env["PATH"] = f"{bin_dir}:{env['PATH']}"
                env["FAKE_EXTERNAL_FP"] = "1"
                env["FAKE_GPU_REST_BYTES"] = str(gpu_rest)
                env["FAKE_FOOTPRINT_SPEC"] = json.dumps(
                    {"cpu": cpu, "unmapped": unmapped, "ioaccel": ioaccel}
                )
                res = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(bench),
                    "--output",
                    str(out_dir),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env=env,
                )
                self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
                return json.loads((out_dir / "report.json").read_text(encoding="utf-8"))["starts"]["first"]

            purged = measure("purged", cpu=25_000_000, unmapped=13_000_000, ioaccel=5_000_000, gpu_rest=14_000_000)
            unpurged = measure("unpurged", cpu=25_000_000, unmapped=113_000_000, ioaccel=47_000_000, gpu_rest=14_000_000)
            cpu_leak = measure("cpu_leak", cpu=35_000_000, unmapped=13_000_000, ioaccel=5_000_000, gpu_rest=14_000_000)
            gpu_leak = measure("gpu_leak", cpu=25_000_000, unmapped=23_000_000, ioaccel=5_000_000, gpu_rest=24_000_000)

            self.assertEqual(purged["footprint_source"], "footprint_excl_driver_gfx")
            self.assertEqual(purged["resting_footprint_bytes"], 39_000_000)
            self.assertEqual(unpurged["resting_footprint_bytes"], 39_000_000)
            self.assertEqual(unpurged["raw_resting_footprint_bytes"], 185_000_000)
            self.assertEqual(unpurged["driver_unowned_graphics_bytes"], 146_000_000)
            self.assertEqual(cpu_leak["resting_footprint_bytes"], 49_000_000)
            self.assertEqual(gpu_leak["resting_footprint_bytes"], 49_000_000)

            for label, extra_env in (
                ("zero_gpu", {"FAKE_GPU_REST_BYTES": "0"}),
                ("non_metal", {"FAKE_GPU_REST_BYTES": "14000000", "FAKE_BACKEND": "Gl"}),
            ):
                bad_env = isolated_lock_env(root)
                bad_env["PATH"] = f"{bin_dir}:{bad_env['PATH']}"
                bad_env["FAKE_EXTERNAL_FP"] = "1"
                bad_env["FAKE_FOOTPRINT_SPEC"] = json.dumps(
                    {"cpu": 25_000_000, "unmapped": 13_000_000, "ioaccel": 5_000_000}
                )
                bad_env.update(extra_env)
                bad = run_gate(
                    "run-native",
                    "--platform",
                    "macos-metal",
                    "--metal-cache",
                    "cold",
                    "--binary",
                    str(bench),
                    "--output",
                    str(root / label),
                    "--span-secs",
                    "1",
                    "--no-compare",
                    env=bad_env,
                )
                self.assertEqual(bad.returncode, 2, f"{label}: {bad.stdout}\n{bad.stderr}")

    def test_anonymous_pages_gate_a_launch_and_its_total_is_reported(self) -> None:
        def with_anon(peak_fp: int, peak_anon: int) -> dict:
            rep = sample_report("linux-vulkan", peak_fp=peak_fp)
            for entry in rep["starts"].values():
                entry["peak_footprint_bytes"] = peak_fp
                entry["peak_anon_bytes"] = peak_anon
                entry["peak_sample_file_bytes"] = peak_fp - peak_anon
                entry["resting_anon_bytes"] = 16 * 1024 * 1024
                entry["resting_file_bytes"] = entry["resting_footprint_bytes"] - 16 * 1024 * 1024
            return rep

        mib = 1024 * 1024
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            base = write_json(root / "base.json", with_anon(110 * mib, 20 * mib))
            bud_res = run_gate("budget", str(base))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            self.assertIn("peak_anon_bytes", bud_res.stdout)
            self.assertNotIn("peak_footprint_bytes", bud_res.stdout)
            bud_path = root / "budget.txt"
            bud_path.write_text(bud_res.stdout, encoding="utf-8")

            # Mapped file pages raise the total alone: reported, not checked.
            more_files = write_json(root / "files.json", with_anon(120 * mib, 20 * mib))
            ok = run_gate("check-report", str(more_files), "--budget", str(bud_path))
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)
            self.assertIn("reported", ok.stdout)

            # 5% slack over 20 MiB allows 21 MiB of anonymous pages, no more.
            more_anon = write_json(root / "anon.json", with_anon(110 * mib, 21 * mib + 1))
            bad = run_gate("check-report", str(more_anon), "--budget", str(bud_path))
            self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
            self.assertIn("ROSE peak_anon_bytes", bad.stdout)

            # A budget that checks the total reports the anonymous pages.
            total_base = write_json(root / "total.json", sample_report("linux-vulkan", peak_fp=110 * mib))
            total_bud = root / "total-budget.txt"
            total_bud.write_text(run_gate("budget", str(total_base)).stdout, encoding="utf-8")
            by_total = run_gate("check-report", str(more_anon), "--budget", str(total_bud))
            self.assertEqual(by_total.returncode, 0, by_total.stdout + by_total.stderr)
            self.assertNotIn("peak_anon_bytes (no budget)", by_total.stdout)

    def test_compare_rejects_missing_and_extra_rows(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rep_path = write_json(root / "report.json", sample_report("ios-sim-metal"))
            bud_path = root / "budget.txt"
            bud_path.write_text(run_gate("budget", str(rep_path)).stdout, encoding="utf-8")
            rows_lines = [
                line
                for line in run_gate("rows", str(rep_path)).stdout.splitlines()
                if "first peak_passes " not in line
            ]
            rows_lines.append("ios-sim-metal first extra_metric 7")
            rows_path = root / "rows.txt"
            rows_path.write_text("\n".join(rows_lines) + "\n", encoding="utf-8")

            res = run_gate("compare", str(rows_path), str(bud_path), "--platform", "ios-sim-metal")
            self.assertEqual(res.returncode, 1, res.stdout + res.stderr)
            self.assertIn("missing from the run", res.stdout)
            self.assertIn("ROSE extra_metric (no budget)", res.stdout)

    def test_validator_rejects_incomplete_or_inconsistent_reports(self) -> None:
        base = sample_report("linux-vulkan")
        cases: list[tuple[str, object, str]] = []

        def add_case(
            name: str,
            mutate,
            needle: str,
            platform: str = "linux-vulkan",
            **report_overrides: int,
        ) -> None:
            rep = copy.deepcopy(sample_report(platform, **report_overrides))
            mutate(rep)
            cases.append((name, rep, needle))

        add_case(
            "empty_first_frame_passes",
            lambda r: r["starts"]["first"].update(
                {"first_frame_passes": [], "frame0_passes": 0, "peak_passes": 0, "resting_passes": 0}
            ),
            "first_frame_passes",
        )
        add_case(
            "zero_total_passes",
            lambda r: r["starts"]["first"].update(
                {
                    "first_frame_passes": [0] * 10,
                    "frame0_passes": 0,
                    "peak_passes": 0,
                    "resting_passes": 0,
                }
            ),
            "zero total passes",
        )
        add_case(
            "zero_colors",
            lambda r: r["starts"]["first"].update({"distinct_sample_colors": 0}),
            "distinct_sample_colors",
        )
        add_case(
            "null_colors",
            lambda r: r["starts"]["first"].update({"distinct_sample_colors": None}),
            "distinct_sample_colors",
        )
        add_case(
            "too_few_colors",
            lambda r: r["starts"]["first"].update({"distinct_sample_colors": 7}),
            "distinct_sample_colors",
        )
        add_case(
            "missing_second_start",
            lambda r: r["starts"].pop("second"),
            "missing start 'second'",
        )
        add_case(
            "missing_first_start",
            lambda r: r["starts"].pop("first"),
            "missing start 'first'",
        )
        add_case(
            "frame0_summary_mismatch",
            lambda r: r["starts"]["first"].update({"frame0_passes": 99}),
            "frame0_passes",
        )
        add_case(
            "peak_summary_mismatch",
            lambda r: r["starts"]["first"].update({"peak_passes": 5}),
            "peak_passes",
        )
        add_case(
            "resting_summary_below_tail",
            lambda r: r["starts"]["first"].update(
                {"first_frame_passes": [4, 8, 2, 1, 2, 2, 2, 2, 2, 2], "resting_passes": 1}
            ),
            "< max(resting trace)",
            platform="web-webgpu",
            resting=1,
        )
        add_case(
            "resting_passes_without_resting_presentations",
            lambda r: r["starts"]["first"].update({"resting_passes": 1}),
            "resting_frame_count is 0",
        )
        add_case(
            "resting_idle_polls_exceed_idle_polls",
            lambda r: r["starts"]["first"].update({"resting_idle_polls": 201}),
            "resting_idle_polls",
        )
        add_case(
            "total_frames_includes_idle_polls",
            lambda r: r["starts"]["first"].update(
                {"fps_by_second": [204, 0, 0, 0], "total_frames": 204}
            ),
            "resting_trace_start",
        )
        add_case(
            "too_few_resting_checks",
            lambda r: r["starts"]["first"].update({"resting_idle_polls": 5}),
            "resting checks",
        )
        add_case(
            "unequal_start_spans",
            lambda r: r["starts"].__setitem__("first", sample_start("first", pid=1001, span_secs=1)),
            "unequal start spans",
        )
        add_case(
            "zero_fps_by_second",
            lambda r: r["starts"]["first"].update({"fps_by_second": [0, 0, 0, 0], "total_frames": 0}),
            "total_frames",
        )
        add_case(
            "empty_fps_by_second",
            lambda r: r["starts"]["first"].update({"fps_by_second": []}),
            "fps_by_second",
        )
        add_case(
            "fps_by_second_wrong_length",
            lambda r: r["starts"]["first"].update({"fps_by_second": [100, 128]}),
            "fps_by_second length",
        )
        add_case(
            "fps_sum_mismatch",
            lambda r: r["starts"]["first"].update({"total_frames": 999}),
            "sum(fps_by_second)",
        )
        add_case(
            "bool_in_fps_by_second",
            lambda r: r["starts"]["first"].update({"fps_by_second": [True, 0, 0, 0]}),
            "fps_by_second[0]",
        )
        add_case(
            "zero_launch_duration",
            lambda r: r["starts"]["first"].update({"first_frame_ms": 0, "launch_duration_ms": 0}),
            "launch_duration_ms",
        )
        add_case(
            "short_span_elapsed_ms",
            lambda r: r["starts"]["first"].update({"span_elapsed_ms": 2500}),
            "span_elapsed_ms",
        )
        add_case(
            "null_footprint",
            lambda r: r["starts"]["first"].update({"peak_footprint_bytes": None}),
            "peak_footprint_bytes",
        )
        add_case(
            "zero_footprint",
            lambda r: r["starts"]["first"].update({"resting_footprint_bytes": 0}),
            "resting_footprint_bytes",
        )
        add_case(
            "peak_below_resting_footprint",
            lambda r: r["starts"]["first"].update(
                {"peak_footprint_bytes": 1024, "resting_footprint_bytes": 2048}
            ),
            "peak_footprint_bytes",
        )
        add_case(
            "web_wasm_only_memory_rejected",
            lambda r: r["starts"]["first"].update({"footprint_source": "wasm_linear_plus_textures"}),
            "chrome_process_tree_rss",
            platform="web-webgpu",
        )
        add_case(
            "web_missing_gpu_process_rss",
            lambda r: r["starts"]["first"].update({"gpu_process_peak_rss_bytes": 0}),
            "gpu_process_peak_rss_bytes",
            platform="web-webgl",
        )
        add_case(
            "web_shared_chrome_pid_rejected",
            lambda r: r["starts"]["second"].update({"pid": r["starts"]["first"]["pid"]}),
            "reused browser pid",
            platform="web-webgpu",
        )

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            valid_linux = write_json(root / "valid-linux.json", base)
            valid_webgpu = write_json(root / "valid-webgpu.json", sample_report("web-webgpu", resting=1))
            valid_webgl = write_json(root / "valid-webgl.json", sample_report("web-webgl", resting=1))
            bud_res = run_gate("budget", str(valid_linux), str(valid_webgpu), str(valid_webgl))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            bud_path = root / "budget.txt"
            bud_path.write_text(bud_res.stdout, encoding="utf-8")
            for name, bad_report, needle in cases:
                with self.subTest(case=name):
                    bad_path = write_json(root / f"{name}.json", bad_report)
                    for cmd in (
                        ("check-report", str(bad_path), "--budget", str(bud_path)),
                        ("check-report", str(bad_path), "--no-compare"),
                        ("rows", str(bad_path)),
                        ("budget", str(bad_path)),
                    ):
                        res = run_gate(*cmd)
                        self.assertEqual(
                            res.returncode,
                            2,
                            f"{name} {cmd} returned {res.returncode}: stdout={res.stdout!r} stderr={res.stderr!r}",
                        )
                        self.assertIn(needle, res.stderr, f"{name} {cmd} stderr={res.stderr!r}")

    def test_web_valid_report_passes_cli(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rep_path = write_json(root / "web.json", sample_report("web-webgpu", resting=1))
            bud_path = root / "budget.txt"
            bud_path.write_text(run_gate("budget", str(rep_path)).stdout, encoding="utf-8")
            res = run_gate("check-report", str(rep_path), "--budget", str(bud_path))
            self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
            self.assertIn("gpu_proc=20.00MiB", res.stdout)

    def test_span_must_match_budget_across_cli_commands(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            rep_10s = write_json(root / "rep10.json", sample_report("linux-vulkan", span_secs=10))
            rep_1s = write_json(root / "rep1.json", sample_report("linux-vulkan", span_secs=1))
            mixed = {
                "platform": "linux-vulkan",
                "starts": {
                    "first": sample_start("first", pid=1001, span_secs=1),
                    "second": sample_start("second", pid=1002, span_secs=10),
                },
            }
            rep_mixed = write_json(root / "mixed.json", mixed)
            bud_10s = root / "budget10.txt"
            bud_res = run_gate("budget", str(rep_10s))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            bud_10s.write_text(bud_res.stdout, encoding="utf-8")

            bad_mixed = run_gate("check-report", str(rep_mixed), "--budget", str(bud_10s))
            self.assertEqual(bad_mixed.returncode, 2, bad_mixed.stdout + bad_mixed.stderr)
            self.assertIn("unequal start spans", bad_mixed.stderr)

            bad_short = run_gate("check-report", str(rep_1s), "--budget", str(bud_10s))
            self.assertEqual(bad_short.returncode, 2, bad_short.stdout + bad_short.stderr)
            self.assertIn("!= budget span_secs (10)", bad_short.stderr)

            rows_1s = root / "rows1.txt"
            rows_1s.write_text(run_gate("rows", str(rep_1s)).stdout, encoding="utf-8")
            bad_cmp = run_gate("compare", str(rows_1s), str(bud_10s), "--platform", "linux-vulkan")
            self.assertEqual(bad_cmp.returncode, 2, bad_cmp.stdout + bad_cmp.stderr)
            self.assertIn("rows span_secs (1) != budget span_secs (10)", bad_cmp.stderr)

            bad_bud = run_gate("budget", str(rep_1s), str(rep_10s))
            self.assertEqual(bad_bud.returncode, 2, bad_bud.stdout + bad_bud.stderr)
            self.assertIn("disagree on span_secs", bad_bud.stderr)

            no_span_bud = root / "no-span-budget.txt"
            no_span_bud.write_text(
                "\n".join(bud_res.stdout.splitlines()[1:]) + "\n", encoding="utf-8"
            )
            bad_missing = run_gate("check-report", str(rep_10s), "--budget", str(no_span_bud))
            self.assertEqual(bad_missing.returncode, 2, bad_missing.stdout + bad_missing.stderr)
            self.assertIn("missing span_secs directive", bad_missing.stderr)

            bad_run = run_gate(
                "run-native",
                "--platform",
                "linux-vulkan",
                "--binary",
                str(root / "unused-bin"),
                "--budget",
                str(bud_10s),
                "--span-secs",
                "1",
            )
            self.assertEqual(bad_run.returncode, 2, bad_run.stdout + bad_run.stderr)
            self.assertIn("requested --span-secs (1) != budget span_secs (10)", bad_run.stderr)


class HostDisturbanceTest(unittest.TestCase):
    def test_disturbed_cpu_burst_excludes_measured_tree_and_markers(self) -> None:
        cfg = host_disturber.DisturbanceConfig(max_other_cores=1.5, max_forks_per_sec=100.0)
        before = host_disturber.HostSnapshot(
            monotonic_s=10.0,
            procs={
                100: host_disturber.ProcEntry(ppid=1, starttime=1, command="bench", cpu_secs=0.0),
                200: host_disturber.ProcEntry(
                    ppid=1, starttime=2, command="helper", cpu_secs=0.0, cmdline="/tmp/profile-a/helper"
                ),
                300: host_disturber.ProcEntry(ppid=1, starttime=3, command="rustc", cpu_secs=1.0),
            },
            machine_busy_secs=50.0,
            total_forks=1000,
        )
        quiet_after = host_disturber.HostSnapshot(
            monotonic_s=20.0,
            procs={
                100: host_disturber.ProcEntry(ppid=1, starttime=1, command="bench", cpu_secs=12.0),
                101: host_disturber.ProcEntry(ppid=100, starttime=4, command="worker", cpu_secs=8.0),
                200: host_disturber.ProcEntry(
                    ppid=1, starttime=2, command="helper", cpu_secs=10.0, cmdline="/tmp/profile-a/helper"
                ),
                300: host_disturber.ProcEntry(ppid=1, starttime=3, command="rustc", cpu_secs=1.5),
            },
            machine_busy_secs=80.5,
            total_forks=1350,
        )
        quiet = host_disturber.evaluate_snapshots(
            [before, quiet_after], {100}, cfg, profile_markers=("/tmp/profile-a",)
        )
        self.assertFalse(quiet["disturbed"], quiet)
        self.assertEqual(quiet["other_cores"], 0.05)

        busy_after = host_disturber.HostSnapshot(
            monotonic_s=20.0,
            procs={
                100: host_disturber.ProcEntry(ppid=1, starttime=1, command="bench", cpu_secs=4.0),
                300: host_disturber.ProcEntry(ppid=1, starttime=3, command="rustc", cpu_secs=26.0),
            },
            machine_busy_secs=79.0,
            total_forks=1300,
        )
        busy = host_disturber.evaluate_snapshots([before, busy_after], {100}, cfg)
        self.assertTrue(busy["disturbed"], busy)
        self.assertEqual(busy["other_cores"], 2.5)
        self.assertEqual(busy["disturbers"], [{"command": "rustc", "cores": 2.5}])
        self.assertTrue(any("other_cores" in reason for reason in busy["disturbance_reasons"]))

    def test_disturbed_fork_burst_detected_from_proc_stat_and_process_table(self) -> None:
        cfg = host_disturber.DisturbanceConfig(max_other_cores=1.5, max_forks_per_sec=100.0)
        s0 = host_disturber.HostSnapshot(monotonic_s=0.0, procs={}, machine_busy_secs=10.0, total_forks=5000)
        s1 = host_disturber.HostSnapshot(monotonic_s=10.0, procs={}, machine_busy_secs=10.5, total_forks=6631)
        linux_burst = host_disturber.evaluate_snapshots([s0, s1], {1}, cfg)
        self.assertTrue(linux_burst["disturbed"], linux_burst)
        self.assertEqual(linux_burst["other_forks"], 1631)
        self.assertEqual(linux_burst["forks_per_sec"], 163.1)

        # Fallback without total_forks counts newly observed external PIDs across snapshots.
        d0 = host_disturber.HostSnapshot(monotonic_s=0.0, procs={10: host_disturber.ProcEntry(1, 0, "app", 0.0)})
        many = {10: host_disturber.ProcEntry(1, 0, "app", 0.2)}
        for pid in range(1000, 1120):
            many[pid] = host_disturber.ProcEntry(1, 0, "cc", 0.0)
        d1 = host_disturber.HostSnapshot(monotonic_s=1.0, procs=many)
        darwin_burst = host_disturber.evaluate_snapshots([d0, d1], {10}, cfg)
        self.assertTrue(darwin_burst["disturbed"], darwin_burst)
        self.assertEqual(darwin_burst["other_forks"], 120)

    def test_proc_root_snapshot_and_parsers(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            proc_root = Path(td)
            (proc_root / "stat").write_text(
                "cpu  1000 100 400 9000 200 50 50 0 0 0\nprocesses 4200\n",
                encoding="utf-8",
            )
            pid_dir = proc_root / "42"
            pid_dir.mkdir()
            fields = ["S", "1", "42", "42", "0", "-1", "0", "0", "0", "0", "0", "150", "50", "20", "10", "20", "0", "1", "0", "999"]
            (pid_dir / "stat").write_text(f"42 (my (app)) {' '.join(fields)}\n", encoding="utf-8")
            (pid_dir / "cmdline").write_bytes(b"/bin/app\0--user-data-dir=/tmp/prof\0")
            snap = host_disturber.snapshot_linux(proc_root, ticks_per_sec=100.0, now=5.0, include_cmdline=True)
            self.assertEqual(snap.machine_busy_secs, 16.0)
            self.assertEqual(snap.total_forks, 4200)
            self.assertEqual(snap.procs[42].command, "my (app)")
            self.assertEqual(snap.procs[42].cpu_secs, 2.0)
            self.assertEqual(snap.procs[42].children_cpu_secs, 0.3)
            self.assertIn("/tmp/prof", snap.procs[42].cmdline)

        self.assertAlmostEqual(host_disturber.parse_ps_duration_secs("1-02:03:04.5"), 93784.5)
        self.assertAlmostEqual(host_disturber.parse_shell_times_secs("0m0.10s 0m0.20s\n0m1.50s 0m0.20s\n"), 2.0)
        pair = host_disturber.evaluate_proc_stat_pair(
            "cpu  100 0 100 1000 0 0 0 0\nprocesses 100\n",
            "cpu  2200 0 500 1000 0 0 0 0\nprocesses 200\n",
            wall_secs=10.0,
            own_cpu_secs=5.0,
            ticks_per_sec=100.0,
        )
        self.assertTrue(pair["disturbed"], pair)
        self.assertEqual(pair["other_cores"], 2.0)

    def test_single_retry_clears_first_cache_and_stops_after_two_attempts(self) -> None:
        cfg = host_disturber.DisturbanceConfig(quiet_wait_secs=0.0)
        cleared = []
        seen = []

        def recover(attempt: int) -> dict:
            seen.append(attempt)
            return {"disturbed": attempt == 1, "disturbance_reasons": ["other_cores 3.00 > 1.5"]}

        recovered = host_disturber.run_with_single_retry(
            "linux-vulkan first", recover, cfg, prepare_retry=lambda: cleared.append(True), quiet_fn=lambda _c: None
        )
        self.assertEqual(seen, [1, 2])
        self.assertEqual(cleared, [True])
        self.assertFalse(recovered["disturbed"])
        self.assertEqual(recovered["attempts"], 2)

        cold_calls = []

        def always_busy_pair() -> dict:
            cold_calls.append(1)
            return {
                "platform": "ios-sim-metal",
                "starts": {
                    "first": {"disturbed": True, "disturbance_reasons": ["other_cores 2.50 > 1.5"]},
                    "second": {"disturbed": False},
                },
            }

        stayed = gate._rerun_cold_first_if_disturbed("ios-sim-metal", "a new device set", always_busy_pair, cfg)
        self.assertEqual(len(cold_calls), 2)
        self.assertTrue(stayed["starts"]["first"]["disturbed"])
        self.assertEqual(stayed["starts"]["first"]["attempts"], 2)

    def test_run_native_reruns_disturbed_legs_once_under_zero_threshold(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            first_json = json.dumps(sample_start("first", platform="linux-vulkan", pid=1, span_secs=4))
            second_json = json.dumps(
                sample_start("second", platform="linux-vulkan", pid=1, span_secs=4, launch_ms=900)
            )
            bench = root / "slow-fake-bench"
            bench.write_text(
                f"#!{sys.executable}\n"
                "import json, os, sys, time\n"
                "args = dict(a[2:].split('=', 1) for a in sys.argv[1:] if a.startswith('--') and '=' in a)\n"
                "time.sleep(0.25)\n"
                f"payload = json.loads({first_json!r} if args['start'] == 'first' else {second_json!r})\n"
                "payload['pid'] = os.getpid()\n"
                "print(json.dumps(payload), flush=True)\n"
                "if '--hold-for-stdin' in sys.argv:\n"
                "    sys.stdin.read()\n",
                encoding="utf-8",
            )
            bench.chmod(0o755)
            out_dir = root / "out"
            env = isolated_lock_env(root)
            baseline = write_json(root / "base.json", sample_report("linux-vulkan", span_secs=4))
            bud = run_gate("budget", str(baseline), env=env)
            self.assertEqual(bud.returncode, 0, bud.stderr)
            budget_path = root / "budget.txt"
            budget_path.write_text(bud.stdout, encoding="utf-8")

            spinner = subprocess.Popen(
                [sys.executable, "-c", "import time\nend = time.monotonic() + 10\nx = 0\nwhile time.monotonic() < end:\n    x += 1\n"],
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            try:
                res = run_gate(
                    "run-native",
                    "--platform",
                    "linux-vulkan",
                    "--binary",
                    str(bench),
                    "--budget",
                    str(budget_path),
                    "--output",
                    str(out_dir),
                    "--span-secs",
                    "4",
                    "--max-other-cores",
                    "0.0",
                    "--quiet-wait-secs",
                    "0",
                    env=env,
                )
            finally:
                spinner.terminate()
                spinner.wait(timeout=5)
            report = json.loads((out_dir / "report.json").read_text(encoding="utf-8"))
            self.assertTrue(report["starts"]["second"]["disturbed"], report["starts"]["second"])
            self.assertEqual(report["starts"]["second"]["attempts"], 2)
            self.assertEqual(res.returncode, gate.DISTURBED_EXIT_CODE, res.stdout + res.stderr)
            self.assertIn("disturbed launch_duration_ms", res.stdout)
            self.assertNotIn("ROSE", res.stdout)

    def test_run_native_measures_a_slow_second_start_again(self) -> None:
        fast = sample_report()["starts"]["second"]
        slow = sample_report(launch_ms=900)["starts"]["second"]
        slow_with_a_pass_more = sample_report(launch_ms=900, peak=7)["starts"]["second"]
        cases = {
            "slow once": ([slow, fast], 0, 2),
            "slow twice": ([slow, slow], 1, 2),
            "a pass more": ([slow_with_a_pass_more, fast], 1, 1),
        }
        for name, (second_starts, exit_code, attempts) in cases.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as td:
                root = Path(td)
                env = isolated_lock_env(root)
                budget = run_gate("budget", str(write_json(root / "base.json", sample_report())), env=env)
                self.assertEqual(budget.returncode, 0, budget.stderr)
                budget_path = root / "budget.txt"
                budget_path.write_text(budget.stdout, encoding="utf-8")
                answers = write_json(root / "answers.json", [sample_start("first"), *second_starts])
                bench = root / "bench"
                bench.write_text(
                    f"#!{sys.executable}\n"
                    "import json, os, pathlib, sys\n"
                    f"answers = pathlib.Path({str(answers)!r})\n"
                    "entry, *rest = json.loads(answers.read_text())\n"
                    "answers.write_text(json.dumps(rest))\n"
                    "print(json.dumps({**entry, 'pid': os.getpid()}), flush=True)\n"
                    "if '--hold-for-stdin' in sys.argv:\n"
                    "    sys.stdin.read()\n",
                    encoding="utf-8",
                )
                bench.chmod(0o755)
                res = run_gate(
                    "run-native",
                    "--platform=linux-vulkan",
                    f"--binary={bench}",
                    f"--budget={budget_path}",
                    f"--output={root / 'out'}",
                    "--span-secs=4",
                    env=env,
                )
                self.assertEqual(res.returncode, exit_code, res.stdout + res.stderr)
                self.assertEqual("ROSE launch_duration_ms" in res.stdout, exit_code == 1, res.stdout)
                report = json.loads((root / "out" / "report.json").read_text(encoding="utf-8"))
                second = report["starts"]["second"]
                self.assertEqual(second["attempts"], attempts)
                if attempts == 2:
                    self.assertEqual(second["first_attempt"]["launch_duration_ms"], 900)
                    self.assertIn("attempt_1_launch_ms=900", res.stdout)

    def test_check_report_and_budget_distinguish_disturbed_from_rose(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            base_path = write_json(root / "base.json", sample_report("web-webgpu", span_secs=4))
            bud_res = run_gate("budget", str(base_path))
            self.assertEqual(bud_res.returncode, 0, bud_res.stderr)
            budget_path = root / "budget.txt"
            budget_path.write_text(bud_res.stdout, encoding="utf-8")

            disturbed_rep = sample_report("web-webgpu", span_secs=4)
            disturbed_rep["starts"]["second"]["launch_duration_ms"] = 1773
            disturbed_rep["starts"]["second"]["disturbed"] = True
            disturbed_rep["starts"]["second"]["attempts"] = 2
            disturbed_rep["starts"]["second"]["other_cores"] = 2.8
            disturbed_rep["starts"]["second"]["forks_per_sec"] = 215.0
            disturbed_rep["starts"]["second"]["other_forks"] = 860
            disturbed_rep["starts"]["second"]["disturbance_reasons"] = ["forks_per_sec 215.0 > 100"]
            disturbed_rep["starts"]["second"]["disturbers"] = [{"command": "rustc", "cores": 2.8}]
            disturbed_path = write_json(root / "disturbed.json", disturbed_rep)

            checked = run_gate("check-report", str(disturbed_path), "--budget", str(budget_path))
            self.assertEqual(checked.returncode, gate.DISTURBED_EXIT_CODE, checked.stdout + checked.stderr)
            self.assertIn("disturbed launch_duration_ms (forks_per_sec 215.0 > 100; top: rustc 2.8c)", checked.stdout)
            self.assertIn("attempts=2", checked.stdout)
            self.assertIn("disturbed=true(", checked.stdout)
            self.assertNotIn("ROSE", checked.stdout)

            # A mixed report with an undisturbed regression keeps exit code 1 and ROSE.
            mixed_rep = copy.deepcopy(disturbed_rep)
            mixed_rep["starts"]["first"]["launch_duration_ms"] = 1800
            mixed_path = write_json(root / "mixed.json", mixed_rep)
            mixed = run_gate("check-report", str(mixed_path), "--budget", str(budget_path))
            self.assertEqual(mixed.returncode, 1, mixed.stdout + mixed.stderr)
            self.assertIn("ROSE launch_duration_ms", mixed.stdout)
            self.assertIn("disturbed launch_duration_ms", mixed.stdout)

            # Disturbed leg that still meets budget stays exit 0 and notes disturbance.
            ok_disturbed = sample_report("web-webgpu", span_secs=4)
            ok_disturbed["starts"]["second"]["disturbed"] = True
            ok_disturbed["starts"]["second"]["other_cores"] = 2.1
            ok_disturbed_path = write_json(root / "ok-disturbed.json", ok_disturbed)
            ok_res = run_gate("check-report", str(ok_disturbed_path), "--budget", str(budget_path))
            self.assertEqual(ok_res.returncode, 0, ok_res.stdout + ok_res.stderr)
            self.assertIn("ok (disturbed)", ok_res.stdout)

            # Budget computation skips disturbed legs and rejects all-disturbed starts.
            filtered = run_gate("budget", str(base_path), str(disturbed_path))
            self.assertEqual(filtered.returncode, 0, filtered.stderr)
            self.assertEqual(filtered.stdout, bud_res.stdout)
            all_bad = run_gate("budget", str(disturbed_path))
            self.assertEqual(all_bad.returncode, 2, all_bad.stdout + all_bad.stderr)
            self.assertIn("were disturbed", all_bad.stderr)

    def test_host_disturber_cli_monitor_protocol(self) -> None:
        with subprocess.Popen(
            [sys.executable, str(DISTURBER_SCRIPT), "monitor", "--sample-interval-s", "0.05"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        ) as proc:
            assert proc.stdin is not None and proc.stdout is not None
            banner = proc.stdout.readline().strip()
            self.assertEqual(banner, "ready")
            proc.stdin.write(f"exclude {os.getpid()}\nstop\n")
            proc.stdin.flush()
            payload = proc.stdout.readline().strip()
            proc.wait(timeout=10)
            self.assertEqual(proc.returncode, 0)
        summary = json.loads(payload)
        for key in ("disturbed", "other_cores", "forks_per_sec", "other_forks", "wall_secs"):
            self.assertIn(key, summary)


if __name__ == "__main__":
    unittest.main()
