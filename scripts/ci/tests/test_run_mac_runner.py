#!/usr/bin/env python3
"""Runs scripts/ci/run_mac_runner.sh on a runner folder with a stand-in node."""

from __future__ import annotations

import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "run_mac_runner.sh"

# Says who it is, where it runs and what it got, then runs until SIGINT. Bash
# starts it with SIGINT ignored, so it must set a handler, as Node does.
NODE = f"""#!{sys.executable}
import os, signal, sys, time

def end(*_):
    open("ended", "w").write("interrupted")
    os._exit(7)

signal.signal(signal.SIGINT, end)
open("started.new", "w").write("|".join(
    [sys.argv[0], os.getcwd(), sys.argv[1], os.environ["PATH"]]))
os.rename("started.new", "started")
time.sleep(60)
"""


def write_node(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(NODE)
    path.chmod(0o755)


def end_group(service: subprocess.Popen[bytes]) -> None:
    try:
        os.killpg(service.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    service.wait()


class RunMacRunner(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.runner = self.root / "new-runner"
        write_node(self.runner / "externals/node24/bin/node")
        (self.runner / ".path").write_text("/of/the/runner:/usr/bin:/bin\n")
        self.allowed = self.root / "old-runner/externals.1/node24/bin/node"

    def serve(self) -> tuple[list[str], int]:
        """What the node said at its start, and the exit code after SIGTERM."""
        service = subprocess.Popen(
            ["bash", str(SCRIPT), str(self.allowed), str(self.runner / "runsvc.sh")],
            start_new_session=True,
        )
        self.addCleanup(end_group, service)
        started = self.runner / "started"
        deadline = time.monotonic() + 20
        while not started.exists():
            self.assertIsNone(service.poll(), "the service ended before its node")
            self.assertLess(time.monotonic(), deadline, "the node did not start")
            time.sleep(0.02)
        service.send_signal(signal.SIGTERM)
        return started.read_text().split("|"), service.wait(timeout=20)

    def test_the_allowed_node_runs_the_service_of_another_folder(self) -> None:
        write_node(self.allowed)
        said, code = self.serve()
        self.assertEqual(
            said,
            [
                str(self.allowed),
                str(self.runner),
                "./bin/RunnerService.js",
                "/of/the/runner:/usr/bin:/bin",
            ],
        )
        self.assertEqual(code, 7, "the service ends with the code of its node")
        self.assertEqual((self.runner / "ended").read_text(), "interrupted")

    def test_a_node_that_an_update_deleted_comes_back_at_its_path(self) -> None:
        said, _ = self.serve()
        self.assertEqual(said[0], str(self.allowed))
        self.assertEqual(
            [entry.name for entry in self.allowed.parent.iterdir()], ["node"]
        )


if __name__ == "__main__":
    unittest.main()
