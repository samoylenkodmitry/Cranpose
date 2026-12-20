#!/usr/bin/env python3
"""Checks what qemu_run.py reads from a firmware's serial log, with a stand-in
for QEMU that writes the log in parts and answers on the monitor sockets."""

import os
import pathlib
import subprocess
import sys
import tempfile
import textwrap
import unittest

HERE = pathlib.Path(__file__).resolve().parent

FAKE_QEMU = textwrap.dedent("""\
    import os, socket, sys, threading, time

    def serve(path):
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        server.bind(path)
        server.listen()
        while True:
            connection, _ = server.accept()
            with connection:
                connection.sendall(b"(qemu) ")
                for command in connection.makefile("rb"):
                    if command.strip() == b"quit":
                        os._exit(0)
                    connection.sendall(b"(qemu) ")

    arguments = sys.argv[1:]
    serial = next(a[len("file:"):] for a in arguments if a.startswith("file:"))
    for argument in arguments:
        if argument.startswith("unix:"):
            path = argument[len("unix:"):].split(",")[0]
            threading.Thread(target=serve, args=(path,), daemon=True).start()
    with open(serial, "w") as log:
        for part in os.environ["FAKE_SERIAL"].split("\\f"):
            log.write(part)
            log.flush()
            time.sleep(0.5)
    time.sleep(60)
""")

BOOT = "I (1814) main_task: Calling app_main()\n"
PANIC = (
    "Guru Meditation Error: Core  0 panic'ed (LoadProhibited). Exception was unhandled.\n"
    "\f"
    "EXCVADDR: 0x000000ce\n"
    "Backtrace: 0x40088762:0x3ffb2ff0 0x40088f00:0x3ffb3010\n"
    "\f"
    "ELF file SHA256: eab447f06\n"
    "Rebooting...\n"
)


class QemuRun(unittest.TestCase):
    def run_qemu(self, serial, *options):
        with tempfile.TemporaryDirectory() as folder:
            folder = pathlib.Path(folder)
            qemu = folder / "qemu"
            qemu.write_text(f"#!{sys.executable}\n{FAKE_QEMU}")
            qemu.chmod(0o755)
            image = folder / "flash.bin"
            image.write_bytes(b"")
            log = folder / "serial.log"
            done = subprocess.run(
                [sys.executable, str(HERE / "qemu_run.py"), "--chip", "esp32", "--qemu", str(qemu),
                 "--elf", str(folder / "firmware.elf"), "--flash-image", str(image),
                 "--timeout", "30", "--log", str(log), *(options or ("--until", "frames in"))],
                env={**os.environ, "FAKE_SERIAL": serial}, capture_output=True, text=True,
                timeout=60, check=False,
            )
            return done, log.read_text()


class SerialLog(QemuRun):
    def test_a_panic_fails_the_run_with_the_backtrace_printed_after_it(self):
        done, log = self.run_qemu(BOOT + PANIC)
        self.assertEqual(done.returncode, 1, done.stderr)
        self.assertIn("qemu_run: panic", done.stderr)
        self.assertIn("Backtrace: 0x40088762:0x3ffb2ff0", log)
        self.assertIn("Rebooting...", log)

    def test_the_until_text_ends_the_run_as_a_success(self):
        done, log = self.run_qemu(BOOT + "I (9455) cranpose: 15 frames in 5.0 s: update 6.98 ms\n")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("qemu_run: done", done.stderr)
        self.assertIn("frames in", log)


STATS = "I (9455) cranpose: 15 frames in 5.0 s: update 6.98 ms\n"


def stack(unused):
    return f"I (9455) cranpose: stack {unused} bytes never used\n"


class StackFloor(QemuRun):
    def test_a_stack_under_the_floor_fails_the_run(self):
        # 1,408 bytes: what the classic ESP32's busy screen left on 2026-12-17,
        # three days before it overflowed.
        done, _ = self.run_qemu(BOOT + STATS + stack(1408), "--until", "bytes never used",
                                "--stack-floor", "2048")
        self.assertEqual(done.returncode, 1, done.stderr)
        self.assertIn("qemu_run: stack 1408 bytes never used, floor 2048", done.stderr)
        self.assertIn("qemu_run: stack\n", done.stderr)

    def test_a_stack_over_the_floor_passes(self):
        done, _ = self.run_qemu(BOOT + STATS + stack(3600), "--until", "bytes never used",
                                "--stack-floor", "2048")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("qemu_run: done", done.stderr)

    def test_a_run_that_ends_before_the_stack_line_fails_under_a_floor(self):
        done, _ = self.run_qemu(BOOT + STATS, "--until", "frames in", "--stack-floor", "2048")
        self.assertEqual(done.returncode, 1, done.stderr)
        self.assertIn("reported no stack", done.stderr)


if __name__ == "__main__":
    unittest.main()
