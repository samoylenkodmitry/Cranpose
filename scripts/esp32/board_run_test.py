#!/usr/bin/env python3
"""Checks that board_run.build_rust hands back the bootloader of the build it
made, for the esp-idf-sys that copies it into `release/build` (0.38) and the
one that copies it beside the ELF (0.39), whichever stale copy the other left
in the same target directory. A cargo of the test's own stands in for the
real one: it writes the bootloader that CMake would write into esp-idf-sys's
out directory, copies it where its esp-idf-sys release copies it, and reports
the build script's out directory as cargo's JSON messages do.

Also runs board_run.py through its command line, twice at once, with that
cargo and an espflash of the test's own that note what they do in a journal:
each run flashes the firmware it built, and a run flashes a board only once
the other run's measurement of it has ended."""

import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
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
    (release / "esp32-demo").write_bytes(os.environ.get("FAKE_ELF", "elf").encode())
""")

# Notes each build's start and end, built with its features as its ELF, in
# the journal.
JOURNALED_CARGO = textwrap.dedent("""\
    import os, pathlib, sys, time
    args = sys.argv[1:]
    journal = pathlib.Path(os.environ["FAKE_JOURNAL"])
    building = "--message-format=json" not in args
    if building:
        with journal.open("a") as out:
            out.write(f"{time.monotonic()} build-start {os.getpid()}\\n")
        time.sleep(0.4)
    os.environ["FAKE_ELF"] = args[args.index("--features") + 1]
""") + CARGO + textwrap.dedent("""\
    if building:
        with journal.open("a") as out:
            out.write(f"{time.monotonic()} build-end {os.getpid()}\\n")
""")

# `flash` reads its ELF a while after it starts, as a slow upload does, and
# notes what it flashed; `monitor` prints the board's log and notes each line
# until it is stopped. Each note names the run, board_run.py's process.
ESPFLASH = textwrap.dedent("""\
    import os, pathlib, sys, time
    args = sys.argv[1:]
    journal = pathlib.Path(os.environ["FAKE_JOURNAL"])
    def note(event):
        with journal.open("a") as out:
            out.write(f"{time.monotonic()} {event} {os.getppid()}\\n")
    if args[0] == "flash":
        note("flash-start")
        time.sleep(0.6)
        note("flash " + pathlib.Path(args[-1]).read_text())
    elif args[0] == "monitor":
        while True:
            note("monitor")
            print("PERF frame", flush=True)
            time.sleep(0.1)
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
        # A home of its own: a build on this host holds the lock in the user's.
        self.env = {"PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}", "HOME": str(root / "home"),
                    "FAKE_PACKAGE_ID": "registry+https://github.com/rust-lang/crates.io-index#esp-idf-sys@{version}"}

    def build(self, version, **env):
        with mock.patch.dict(os.environ, {**self.env, "FAKE_ESP_IDF_SYS": version, **env}):
            elf, bootloader, partitions = board_run.build_rust(
                self.app, "esp32-demo", "es3c35p", [], [], [], self.log, self.log, demo=self.demo)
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


class CommandLine(unittest.TestCase):
    """board_run.py from a copy of the repository's layout, with the test's
    cargo and espflash first on the PATH and a home of its own."""

    def setUp(self):
        root = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        scripts = pathlib.Path(__file__).resolve().parent
        (root / "repo/scripts/esp32").mkdir(parents=True)
        for name in ("board_run.py", "sdk_locked.py", "board_locked.py"):
            shutil.copy(scripts / name, root / "repo/scripts/esp32" / name)
        shutil.copy(scripts.parent / "android_robot_device.py", root / "repo/scripts")
        demo = root / "repo/apps/esp32-demo"
        demo.mkdir(parents=True)
        for name in ("sdkconfig.defaults", "sdkconfig.es3c35p", "partitions.csv"):
            (demo / name).write_text("")
        (demo / "target" / TARGET / "release" / "build").mkdir(parents=True)
        bin_dir = root / "bin"
        bin_dir.mkdir()
        for name, text in (("cargo", JOURNALED_CARGO), ("espflash", ESPFLASH)):
            (bin_dir / name).write_text(f"#!{sys.executable}\n{text}")
            (bin_dir / name).chmod(0o755)
        (root / "home").mkdir()
        self.root = root
        self.journal = root / "journal"
        self.env = {**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}", "HOME": str(root / "home"),
                    "FAKE_JOURNAL": str(self.journal), "FAKE_ESP_IDF_SYS": "0.39.0",
                    "FAKE_PACKAGE_ID": "registry+https://github.com/rust-lang/crates.io-index#esp-idf-sys@{version}"}

    def start(self, name, port, log=None):
        """Starts a run of the demo with the feature `name` on `port`, its
        log `log`, or `name`.log."""
        log = log or f"{name}.log"
        return subprocess.Popen(
            [sys.executable, str(self.root / "repo/scripts/esp32/board_run.py"), "--board", "es3c35p",
             "--feature", name, "--port", str(port), "--seconds", "1", "--log", str(self.root / log)],
            env=self.env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)

    def events(self):
        """The journal's notes: time, event, then the event's words."""
        return [line.split(" ") for line in self.journal.read_text().splitlines()]

    def test_two_runs_each_flash_and_keep_the_firmware_they_built(self):
        runs = [self.start("one", self.root / "port-a")]
        time.sleep(0.1)
        runs.append(self.start("two", self.root / "port-b"))
        for run in runs:
            self.assertEqual(run.wait(timeout=60), 0, run.stdout.read())
        kinds = [event[1] for event in self.events() if event[1].startswith("build-")]
        self.assertEqual(kinds, ["build-start", "build-end"] * 2)
        flashed = sorted(event[2] for event in self.events() if event[1] == "flash")
        self.assertEqual(flashed, ["es3c35p,one", "es3c35p,two"])
        for name in ("one", "two"):
            self.assertEqual((self.root / f"{name}.elf").read_text(), f"es3c35p,{name}")

    def test_two_runs_with_one_log_each_flash_the_firmware_they_built(self):
        runs = [self.start("one", self.root / "port-a", "bench.log")]
        time.sleep(0.1)
        runs.append(self.start("two", self.root / "port-b", "bench.log"))
        for run in runs:
            self.assertEqual(run.wait(timeout=60), 0, run.stdout.read())
        flashed = sorted(event[2] for event in self.events() if event[1] == "flash")
        self.assertEqual(flashed, ["es3c35p,one", "es3c35p,two"])

    def flashes_after_the_measurement(self, flash):
        """Whether `flash`, started on a board while a run measures it,
        flashes it only after that measurement."""
        port = self.root / "port"
        runs = [self.start("one", port)]
        while not self.journal.exists() or "monitor" not in self.journal.read_text():
            time.sleep(0.05)
        runs.append(flash(port))
        for run in runs:
            self.assertEqual(run.wait(timeout=60), 0, run.stdout.read())
        events = self.events()
        first = next(event[-1] for event in events if event[1] == "monitor")
        measured = max(float(event[0]) for event in events if event[1] == "monitor" and event[-1] == first)
        flashed = next(float(event[0]) for event in events if event[1] == "flash-start" and event[-1] != first)
        return flashed > measured

    def test_a_run_flashes_a_board_only_after_the_measurement_on_it(self):
        self.assertTrue(self.flashes_after_the_measurement(lambda port: self.start("two", port)))

    def test_a_recipe_s_flash_waits_for_the_measurement_of_its_board(self):
        elf = self.root / "recipe.elf"
        elf.write_text("recipe")
        self.assertTrue(self.flashes_after_the_measurement(lambda port: subprocess.Popen(
            [sys.executable, str(self.root / "repo/scripts/esp32/board_locked.py"), str(port), "espflash", "flash",
             "--port", str(port), str(elf)],
            env=self.env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)))


if __name__ == "__main__":
    unittest.main()
