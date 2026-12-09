#!/usr/bin/env python3
"""Command-line integration tests for scripts/perf/effect_launch_gate.py."""

from __future__ import annotations

import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

GATE_SCRIPT = Path(__file__).resolve().parent.parent / "effect_launch_gate.py"


def run_gate(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(GATE_SCRIPT), *args],
        text=True,
        capture_output=True,
        check=False,
    )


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
            self.assertEqual(len(rows_lines), 15)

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
            self.assertEqual(len(verdict_lines), 14)
            self.assertTrue(all(line.endswith("ok") for line in verdict_lines))

    def test_budget_tracks_max_and_spread_across_repeats(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            r1 = write_json(root / "r1.json", sample_report("android-emu", peak=6, launch_ms=300, peak_fp=50_000_000, rest_fp=40_000_000))
            r2 = write_json(root / "r2.json", sample_report("android-emu", peak=8, launch_ms=420, peak_fp=55_000_000, rest_fp=40_000_000))
            r3 = write_json(root / "r3.json", sample_report("android-emu", peak=7, launch_ms=350, peak_fp=52_000_000, rest_fp=40_000_000))
            res = run_gate("budget", str(r1), str(r2), str(r3))
            self.assertEqual(res.returncode, 0, res.stderr)
            bud_lines = res.stdout.strip().splitlines()
            self.assertEqual(bud_lines[0], "span_secs 4")
            by_key = {
                (p.split()[0], p.split()[1], p.split()[2]): (int(p.split()[3]), int(p.split()[4]))
                for p in bud_lines[1:]
            }
            self.assertEqual(by_key[("android-emu", "first", "peak_passes")], (8, 2))
            self.assertEqual(by_key[("android-emu", "first", "launch_duration_ms")], (420, 120))
            self.assertEqual(by_key[("android-emu", "first", "peak_footprint_bytes")], (55_000_000, 5_000_000))

    def test_check_report_rejects_over_budget_and_allows_slack_and_improvement(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            # Shared runner keeps 25% share and 100 ms minimum floor.
            base_a = write_json(
                root / "a.json",
                sample_report("windows-dx12", peak=8, launch_ms=400, peak_fp=100_000_000, retained=4_000_000),
            )
            base_b = write_json(
                root / "b.json",
                sample_report("windows-dx12", peak=8, launch_ms=380, peak_fp=99_000_000, retained=3_000_000),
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
                sample_report("windows-dx12", peak=8, launch_ms=520, peak_fp=106_000_000, retained=5_000_000),
            )
            ok = run_gate("check-report", str(within), "--budget", str(bud_path))
            self.assertEqual(ok.returncode, 0, ok.stdout + ok.stderr)

            regressed = write_json(
                root / "regressed.json",
                sample_report("windows-dx12", peak=9, launch_ms=521, peak_fp=106_000_001, retained=5_000_001),
            )
            bad = run_gate("check-report", str(regressed), "--budget", str(bud_path))
            self.assertEqual(bad.returncode, 1, bad.stdout + bad.stderr)
            self.assertIn("ROSE peak_passes", bad.stdout)
            self.assertIn("ROSE launch_duration_ms", bad.stdout)
            self.assertIn("ROSE peak_footprint_bytes", bad.stdout)
            self.assertIn("ROSE resting_retained_bytes", bad.stdout)

            improved = write_json(
                root / "improved.json",
                sample_report("windows-dx12", rest_fp=35_000_000),
            )
            imp = run_gate("check-report", str(improved), "--budget", str(bud_path))
            self.assertEqual(imp.returncode, 0, imp.stdout + imp.stderr)
            self.assertIn("fell resting_footprint_bytes", imp.stdout)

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

    def test_metal_cache_flag_rejects_simulator_runs(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            fake_bin = root / "bench"
            fake_bin.write_text("", encoding="utf-8")
            res = run_gate(
                "run-native",
                "--platform",
                "ios-sim-metal",
                "--binary",
                str(fake_bin),
                "--sim-device",
                "fake-udid",
                "--metal-cache",
                "cold",
                "--no-compare",
            )
            self.assertEqual(res.returncode, 2, res.stdout + res.stderr)
            self.assertIn("applies only to native macOS runs", res.stderr)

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


if __name__ == "__main__":
    unittest.main()
