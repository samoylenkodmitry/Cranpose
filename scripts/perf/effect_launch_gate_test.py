#!/usr/bin/env python3
"""Unit tests for scripts/perf/effect_launch_gate.py."""

from __future__ import annotations

import io
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import effect_launch_gate as gate  # noqa: E402


def sample_start(
    start: str,
    *,
    frame0: int = 4,
    peak: int = 8,
    resting: int = 1,
    peak_fp: int = 64 * 1024 * 1024,
    rest_fp: int = 48 * 1024 * 1024,
    retained: int = 4 * 1024 * 1024,
) -> dict:
    return {
        "benchmark": "effect_layers_launch",
        "platform": "linux-vulkan",
        "start": start,
        "adapter": "TestGPU (DiscreteGpu)",
        "backend": "Vulkan",
        "width": 800,
        "height": 880,
        "density": 2.0,
        "layers": 64,
        "shader_variants": 16,
        "rest_frames": 6,
        "pid": 1234,
        "first_frame_passes": [frame0, peak, 2, resting, resting, resting],
        "frame0_passes": frame0,
        "peak_passes": peak,
        "resting_passes": resting,
        "settled_frame": 2,
        "total_layer_cache_misses": 64,
        "total_layer_cache_hits": 256,
        "pipelines_created": 24,
        "peak_footprint_bytes": peak_fp,
        "resting_footprint_bytes": rest_fp,
        "footprint_source": "proc_status_rss_hwm",
        "gpu_peak_bytes": 12 * 1024 * 1024,
        "gpu_resting_bytes": 8 * 1024 * 1024,
        "wasm_peak_bytes": 0,
        "wasm_resting_bytes": 0,
        "peak_retained_texture_bytes": retained,
        "resting_retained_texture_bytes": retained,
        "peak_transient_texture_bytes": 2 * 1024 * 1024,
        "resting_transient_texture_bytes": 0,
        "layer_cache_bytes": retained,
        "layer_cache_size": 60,
        "offscreen_pool_bytes": 0,
        "distinct_sample_colors": 42,
    }


def sample_report(platform: str = "linux-vulkan", **overrides: int) -> dict:
    first = sample_start("first", **overrides)
    second = sample_start(
        "second",
        frame0=overrides.get("frame0", 4),
        peak=overrides.get("peak", 6),
        resting=overrides.get("resting", 1),
        peak_fp=overrides.get("peak_fp", 56 * 1024 * 1024),
        rest_fp=overrides.get("rest_fp", 44 * 1024 * 1024),
        retained=overrides.get("retained", 4 * 1024 * 1024),
    )
    first["platform"] = platform
    second["platform"] = platform
    return {"platform": platform, "starts": {"first": first, "second": second}}


class EffectLaunchGateTests(unittest.TestCase):
    def test_rows_and_compare_pass_and_isolation(self) -> None:
        report = sample_report("linux-vulkan")
        rows = gate.rows_from_report(report)
        self.assertEqual(len(rows), 12)
        with tempfile.TemporaryDirectory() as tmp:
            budget_path = Path(tmp) / "budget.txt"
            lines = gate.compute_budget_lines([report])
            lines.append("macos-metal first frame0_passes 1 0")
            budget_path.write_text("# comment\n" + "\n".join(lines) + "\n", encoding="utf-8")
            budgets = gate.load_budget(budget_path, "linux-vulkan")
            ok, verdict = gate.compare_rows(rows, budgets, "linux-vulkan")
            self.assertTrue(ok, "\n".join(verdict))
            self.assertEqual(len(verdict), 12)
            self.assertTrue(all(line.endswith("ok") for line in verdict))

    def test_compare_rejects_regression_past_spread(self) -> None:
        base = sample_report("macos-metal", peak=8, peak_fp=100_000_000, retained=4_000_000)
        budgets = {k: (v, 1_000_000 if k[2] in gate.BYTE_METRICS else 0)
                   for k, v in gate.rows_from_report(base).items()}
        within = sample_report("macos-metal", peak=8, peak_fp=106_000_000, retained=5_000_000)
        ok_within, verdict_within = gate.compare_rows(
            gate.rows_from_report(within), budgets, "macos-metal"
        )
        self.assertTrue(ok_within, "\n".join(verdict_within))
        regressed = sample_report("macos-metal", peak=9, peak_fp=106_000_001, retained=5_000_001)
        ok, verdict = gate.compare_rows(gate.rows_from_report(regressed), budgets, "macos-metal")
        self.assertFalse(ok)
        joined = "\n".join(verdict)
        self.assertIn("ROSE peak_passes", joined)
        self.assertIn("ROSE peak_footprint_bytes", joined)
        self.assertIn("ROSE resting_retained_bytes", joined)

    def test_compare_reports_fell_below_spread(self) -> None:
        base = sample_report("web-webgpu", rest_fp=40_000_000)
        budgets = {k: (v, 1_000_000 if k[2] in gate.BYTE_METRICS else 0)
                   for k, v in gate.rows_from_report(base).items()}
        improved = sample_report("web-webgpu", rest_fp=35_000_000)
        ok, verdict = gate.compare_rows(gate.rows_from_report(improved), budgets, "web-webgpu")
        self.assertTrue(ok)
        self.assertIn("fell resting_footprint_bytes", "\n".join(verdict))

    def test_compare_rejects_missing_and_extra_rows(self) -> None:
        base = sample_report("ios-sim-metal")
        rows = gate.rows_from_report(base)
        budgets = {k: (v, 0) for k, v in rows.items()}
        del rows[("ios-sim-metal", "first", "peak_passes")]
        rows[("ios-sim-metal", "first", "extra_metric")] = 7
        ok, verdict = gate.compare_rows(rows, budgets, "ios-sim-metal")
        self.assertFalse(ok)
        joined = "\n".join(verdict)
        self.assertIn("missing from the run", joined)
        self.assertIn("ROSE extra_metric (no budget)", joined)

    def test_compute_budget_tracks_max_and_spread(self) -> None:
        r1 = sample_report("android-emu", peak=6, peak_fp=50_000_000)
        r2 = sample_report("android-emu", peak=8, peak_fp=55_000_000)
        r3 = sample_report("android-emu", peak=7, peak_fp=52_000_000)
        lines = gate.compute_budget_lines([r1, r2, r3])
        by_key = {(p.split()[0], p.split()[1], p.split()[2]): (int(p.split()[3]), int(p.split()[4]))
                  for p in lines}
        self.assertEqual(by_key[("android-emu", "first", "peak_passes")], (8, 2))
        self.assertEqual(
            by_key[("android-emu", "first", "peak_footprint_bytes")],
            (55_000_000, 5_000_000),
        )

    def test_rejects_null_or_zero_footprint(self) -> None:
        bad = sample_report("windows-dx12")
        bad["starts"]["first"]["peak_footprint_bytes"] = None
        with self.assertRaises(RuntimeError):
            gate.rows_from_report(bad)
        bad["starts"]["first"]["peak_footprint_bytes"] = 0
        with self.assertRaises(RuntimeError):
            gate.rows_from_report(bad)

    def test_extract_json_line_ignores_driver_noise(self) -> None:
        entry = sample_start("first")
        noisy = "MESA: warning: something\n" + json.dumps(entry) + "\ndone\n"
        self.assertEqual(gate.extract_json_line(noisy)["frame0_passes"], 4)

    def test_cli_check_report_roundtrip(self) -> None:
        report = sample_report("watchos-sim-pixels", retained=0)
        with tempfile.TemporaryDirectory() as tmp:
            rep_path = Path(tmp) / "report.json"
            bud_path = Path(tmp) / "budget.txt"
            rows_path = Path(tmp) / "rows.txt"
            rep_path.write_text(json.dumps(report), encoding="utf-8")
            bud_path.write_text(
                "\n".join(gate.compute_budget_lines([report])) + "\n", encoding="utf-8"
            )
            buf = io.StringIO()
            old = sys.stdout
            sys.stdout = buf
            try:
                rc = gate.main([
                    "check-report",
                    str(rep_path),
                    "--budget",
                    str(bud_path),
                    "--rows-out",
                    str(rows_path),
                ])
            finally:
                sys.stdout = old
            self.assertEqual(rc, 0, buf.getvalue())
            self.assertTrue(rows_path.is_file())


if __name__ == "__main__":
    unittest.main()
