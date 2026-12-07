#!/usr/bin/env python3
"""Checks that board_run.py takes the bootloader of the build it made from
esp-idf-sys's out directory, for the esp-idf-sys that copies it into
`release/build` (0.38) and the one that copies it beside the ELF (0.39),
whichever stale copy the other left in the same target directory."""

import json
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
import board_run  # noqa: E402


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def messages(package_id, out_dir):
    """Cargo's JSON lines for a build with esp-idf-sys's build script."""
    lines = [
        {"reason": "build-script-executed", "package_id": "path+file:///app#esp32-demo@0.1.0",
         "out_dir": "/elsewhere"},
        {"reason": "build-script-executed", "package_id": package_id, "out_dir": str(out_dir)},
        {"reason": "build-finished", "success": True},
    ]
    return "\n".join(json.dumps(line) for line in lines) + "\n"


class Bootloader(unittest.TestCase):
    def setUp(self):
        self.root = pathlib.Path(tempfile.mkdtemp())
        self.release = self.root / "target/xtensa-esp32s3-espidf/release"
        # Both esp-idf-sys versions built in this target: each left its copy.
        write(self.release / "bootloader.bin", "copy of 0.39")
        write(self.release / "build" / "bootloader.bin", "copy of 0.38")

    def built(self, package_id, out_dir):
        write(out_dir / "build" / "bootloader" / "bootloader.bin", f"built in {out_dir.name}")
        return board_run.bootloader_in(messages(package_id, out_dir))

    def test_a_revision_on_esp_idf_sys_0_38_takes_the_bootloader_its_build_made(self):
        out_dir = self.release / "build" / "esp-idf-sys" / "0d38" / "out"
        bootloader = self.built("registry+https://github.com/rust-lang/crates.io-index#esp-idf-sys@0.38.1", out_dir)
        self.assertEqual(bootloader.read_text(), "built in out")
        self.assertTrue(bootloader.is_relative_to(out_dir))

    def test_a_revision_on_esp_idf_sys_0_39_takes_the_bootloader_its_build_made(self):
        out_dir = self.release / "build" / "esp-idf-sys" / "0d39" / "out"
        bootloader = self.built("registry+https://github.com/rust-lang/crates.io-index#esp-idf-sys@0.39.0", out_dir)
        self.assertTrue(bootloader.is_relative_to(out_dir))

    def test_cargo_s_older_package_id_names_esp_idf_sys_too(self):
        out_dir = self.release / "build" / "esp-idf-sys-0d38" / "out"
        bootloader = self.built(
            "esp-idf-sys 0.38.1 (registry+https://github.com/rust-lang/crates.io-index)", out_dir)
        self.assertTrue(bootloader.is_relative_to(out_dir))

    def test_a_build_without_esp_idf_sys_stops(self):
        with self.assertRaises(SystemExit):
            board_run.bootloader_in(json.dumps({"reason": "build-finished", "success": True}) + "\n")

    def test_an_out_directory_without_a_bootloader_stops(self):
        out_dir = self.release / "build" / "esp-idf-sys" / "empty" / "out"
        out_dir.mkdir(parents=True)
        with self.assertRaises(SystemExit):
            board_run.bootloader_in(
                messages("registry+https://github.com/rust-lang/crates.io-index#esp-idf-sys@0.39.0", out_dir))


if __name__ == "__main__":
    unittest.main()
