#!/usr/bin/env python3
"""Checks that board_run.build_rust hands back the bootloader of the build it
made, for the esp-idf-sys that copies it into `release/build` (0.38) and the
one that copies it beside the ELF (0.39), whichever stale copy the other left
in the same target directory. A cargo of the test's own stands in for the
real one: it writes the bootloader that CMake would write into esp-idf-sys's
out directory, copies it where its esp-idf-sys release copies it, and reports
the build script's out directory as cargo's JSON messages do."""

import os
import pathlib
import sys
import tempfile
import textwrap
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import board_run  # noqa: E402

TARGET = "xtensa-esp32s3-espidf"
FRESH = b"bootloader of this build"

CARGO = textwrap.dedent("""\
    import json, os, pathlib, sys
    args = sys.argv[1:]
    release = pathlib.Path.cwd() / "target" / args[args.index("--target") + 1] / "release"
    out_dir = release / "build" / "esp-idf-sys-0d3a" / "out"
    version = os.environ["FAKE_ESP_IDF_SYS"]
    if "--message-format=json" in args:
        package = os.environ["FAKE_PACKAGE_ID"].format(version=version)
        for message in ({"reason": "build-script-executed", "package_id": "path+file:///app#app@0.1.0",
                         "out_dir": "/elsewhere"},
                        {"reason": "build-script-executed", "package_id": package, "out_dir": str(out_dir)},
                        {"reason": "build-finished", "success": True}):
            print(json.dumps(message))
        sys.exit(0)
    built = out_dir / "build" / "bootloader" / "bootloader.bin"
    built.parent.mkdir(parents=True, exist_ok=True)
    if os.environ.get("FAKE_BUILDS_BOOTLOADER") != "no":
        built.write_bytes(b"bootloader of this build")
        copy = release / ("bootloader.bin" if version.startswith("0.39") else "build/bootloader.bin")
        copy.write_bytes(built.read_bytes())
    (release / "esp32-demo").write_bytes(b"elf")
""")


class BuildRust(unittest.TestCase):
    def setUp(self):
        root = pathlib.Path(tempfile.mkdtemp())
        bin_dir = root / "bin"
        bin_dir.mkdir()
        cargo = bin_dir / "cargo"
        cargo.write_text(f"#!{sys.executable}\n{CARGO}")
        cargo.chmod(0o755)
        self.app = root / "app"
        self.demo = root / "demo"
        self.demo.mkdir()
        self.log = root / "logs" / "build"
        self.log.parent.mkdir()
        release = self.app / "target" / TARGET / "release"
        (release / "build").mkdir(parents=True)
        # Each esp-idf-sys release left its copy of an older build's bootloader here.
        (release / "bootloader.bin").write_bytes(b"stale copy of 0.39")
        (release / "build" / "bootloader.bin").write_bytes(b"stale copy of 0.38")
        self.env = {"PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
                    "FAKE_PACKAGE_ID": "registry+https://github.com/rust-lang/crates.io-index#esp-idf-sys@{version}"}

    def build(self, version, **env):
        with mock.patch.dict(os.environ, {**self.env, "FAKE_ESP_IDF_SYS": version, **env}):
            elf, bootloader, partitions = board_run.build_rust(
                self.app, "esp32-demo", "es3c35p", [], [], [], self.log, demo=self.demo)
        self.assertEqual(elf.read_bytes(), b"elf")
        self.assertEqual(partitions, self.demo / "partitions.csv")
        return bootloader

    def test_a_revision_on_esp_idf_sys_0_38_flashes_the_bootloader_it_built(self):
        self.assertEqual(self.build("0.38.1").read_bytes(), FRESH)

    def test_a_revision_on_esp_idf_sys_0_39_flashes_the_bootloader_it_built(self):
        self.assertEqual(self.build("0.39.0").read_bytes(), FRESH)

    def test_cargo_s_older_package_id_names_esp_idf_sys_too(self):
        bootloader = self.build("0.38.1", FAKE_PACKAGE_ID=(
            "esp-idf-sys {version} (registry+https://github.com/rust-lang/crates.io-index)"))
        self.assertEqual(bootloader.read_bytes(), FRESH)

    def test_a_build_without_esp_idf_sys_stops(self):
        with self.assertRaises(SystemExit):
            self.build("0.39.0", FAKE_PACKAGE_ID="registry+https://example.invalid#other-sys@{version}")

    def test_a_build_that_made_no_bootloader_stops(self):
        with self.assertRaises(SystemExit):
            self.build("0.39.0", FAKE_BUILDS_BOOTLOADER="no")


if __name__ == "__main__":
    unittest.main()
