import fcntl
import importlib.util
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch


WRAPPER = Path(__file__).resolve().parents[1] / "with_host_lock.sh"
HOST_FLOCK_SPEC = importlib.util.spec_from_file_location(
    "host_flock", Path(__file__).resolve().parents[1] / "host_flock.py"
)
HOST_FLOCK = importlib.util.module_from_spec(HOST_FLOCK_SPEC)
HOST_FLOCK_SPEC.loader.exec_module(HOST_FLOCK)


class HostLockProcesses(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="cranpose-host-lock-process-")
        self.root = Path(self.scratch.name)
        self.addCleanup(self.scratch.cleanup)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name in ("bash", "dirname", "date", "python3"):
            (self.bin / name).symlink_to(shutil.which(name))
        self.env = dict(os.environ)
        self.env.pop("CRANPOSE_HOST_LOCK_HELD", None)
        self.env.pop("CRANPOSE_HOST_LOCK_HELD_FILE", None)
        self.env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
        self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
        self.env.update(
            PATH=str(self.bin),
            CRANPOSE_USE_SCCACHE="0",
            CRANPOSE_HOST_LOCK_FILE=str(self.root / "capacity.lock"),
            CRANPOSE_HOST_LOCK_TURNSTILE_FILE=str(self.root / "turnstile.lock"),
            CRANPOSE_HOST_LOCK_MAX_WAIT_SECS="2",
        )
        self.children = []
        self.addCleanup(self.stop_children)

    def stop_children(self):
        for child in self.children:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
            child.wait(timeout=5)
            child.stdout.close()

    def start(self, mode, code, *args):
        child = subprocess.Popen(
            [str(WRAPPER), mode, sys.executable, "-c", code, *map(str, args)],
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            start_new_session=True,
        )
        self.children.append(child)
        return child

    def wait_file(self, path):
        deadline = time.monotonic() + 5
        while not path.exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertTrue(path.exists(), f"Command never created {path.name}")

    def holder(self, mode):
        ready = self.root / f"ready-{len(self.children)}"
        release = self.root / f"release-{len(self.children)}"
        child = self.start(
            mode,
            "from pathlib import Path; import sys,time; "
            "Path(sys.argv[1]).touch(); "
            "exec('while not Path(sys.argv[2]).exists(): time.sleep(0.02)')",
            ready,
            release,
        )
        self.wait_file(ready)
        return child, release

    def assert_success(self, child):
        output, _ = child.communicate(timeout=5)
        self.assertEqual(child.returncode, 0, output)

    def test_shared_commands_overlap(self):
        first, release = self.holder("--shared")
        second, other_release = self.holder("--shared")
        self.assertIsNone(first.poll())
        other_release.touch()
        self.assert_success(second)
        release.touch()
        self.assert_success(first)

    def test_exclusive_waits_for_shared_command(self):
        first, release = self.holder("--shared")
        entered = self.root / "exclusive-entered"
        second = self.start("--exclusive", "from pathlib import Path; import sys; Path(sys.argv[1]).touch()", entered)
        time.sleep(0.2)
        self.assertFalse(entered.exists(), "Exclusive command overlapped shared work")
        release.touch()
        self.assert_success(first)
        self.assert_success(second)
        self.assertTrue(entered.exists())

    def test_python_measurement_blocks_wrapper(self):
        entered = self.root / "entered"
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            child = self.start("--shared", "from pathlib import Path; import sys; Path(sys.argv[1]).touch()", entered)
            time.sleep(0.2)
            self.assertFalse(entered.exists(), "Build overlapped a Python measurement")
            fcntl.flock(lock, fcntl.LOCK_UN)
            self.assert_success(child)
        self.assertTrue(entered.exists())

    def test_wrapper_blocks_python_measurement_until_command_exits(self):
        child, release = self.holder("--exclusive")
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            with self.assertRaises(BlockingIOError):
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            release.touch()
            self.assert_success(child)
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_exit_status_and_child_signal_propagate(self):
        for code, expected in [
            ("raise SystemExit(37)", 37),
            ("import os,signal; os.kill(os.getpid(), signal.SIGTERM)", 143),
        ]:
            with self.subTest(code=code):
                child = self.start("--exclusive", code)
                output, _ = child.communicate(timeout=5)
                self.assertEqual(child.returncode, expected, output)
                with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_cancelled_process_group_releases_lock(self):
        child, _ = self.holder("--exclusive")
        os.killpg(child.pid, signal.SIGTERM)
        child.wait(timeout=5)
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_nested_covered_commands_keep_outer_lock(self):
        for outer, inner in [
            ("--shared", "--shared"),
            ("--exclusive", "--shared"),
            ("--exclusive", "--exclusive"),
        ]:
            with self.subTest(outer=outer, inner=inner):
                child = self.start(
                    outer,
                    "import subprocess,sys; raise SystemExit(subprocess.call("
                    "[sys.argv[1],sys.argv[2],sys.executable,'-c','raise SystemExit(37)']))",
                    WRAPPER,
                    inner,
                )
                output, _ = child.communicate(timeout=5)
                self.assertEqual(child.returncode, 37, output)

    def test_nested_override_lock_file_still_acquires_the_override(self):
        other_lock = self.root / "other-capacity.lock"
        other_turnstile = self.root / "other-turnstile.lock"
        child = self.start(
            "--shared",
            "import fcntl, os, subprocess, sys; "
            "env = dict(os.environ, CRANPOSE_HOST_LOCK_FILE=sys.argv[2], "
            "CRANPOSE_HOST_LOCK_TURNSTILE_FILE=sys.argv[3]); "
            "probe = 'import fcntl, os\\n"
            "lock = open(os.environ[\"CRANPOSE_HOST_LOCK_FILE\"], \"a\")\\n"
            "try:\\n fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)\\n"
            "except BlockingIOError:\\n raise SystemExit(0)\\n"
            "raise SystemExit(1)'; "
            "raise SystemExit(subprocess.call("
            "[sys.argv[1], '--shared', sys.executable, '-c', probe], env=env))",
            WRAPPER,
            other_lock,
            other_turnstile,
        )
        output, _ = child.communicate(timeout=5)
        self.assertEqual(child.returncode, 0, output)

    def test_missing_backends_refuse_to_run_command(self):
        (self.bin / "python3").unlink()
        entered = self.root / "unprotected"
        child = self.start("--shared", "from pathlib import Path; import sys; Path(sys.argv[1]).touch()", entered)
        output, _ = child.communicate(timeout=5)
        self.assertNotEqual(child.returncode, 0, output)
        self.assertFalse(entered.exists())

    def test_exclusive_timeout_does_not_run_command(self):
        entered = self.root / "timed-out"
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_SH)
            child = self.start("--exclusive", "from pathlib import Path; import sys; Path(sys.argv[1]).touch()", entered)
            output, _ = child.communicate(timeout=5)
            self.assertNotEqual(child.returncode, 0, output)
        self.assertFalse(entered.exists())

    def faulty_backend(self, fault):
        backend = self.bin / "flock"
        backend.write_text(
            f"#!{sys.executable}\n"
            "import fcntl,os,sys\n"
            "fault=os.environ['LOCK_TEST_FAULT']\n"
            "if fault == 'all' or (fault != 'none' and '-s' in sys.argv):\n"
            "    raise SystemExit(1 if fault == 'wait' and '-n' in sys.argv else 73)\n"
            "fcntl.flock(int(sys.argv[-1]),fcntl.LOCK_SH if '-s' in sys.argv else fcntl.LOCK_EX)\n"
        )
        backend.chmod(0o755)
        self.env["LOCK_TEST_FAULT"] = fault

    def test_backend_errors_do_not_run_unprotected_commands(self):
        for fault in ("all", "shared", "wait"):
            with self.subTest(fault=fault):
                self.faulty_backend(fault)
                entered = self.root / fault
                child = self.start(
                    "--shared",
                    "from pathlib import Path; import sys; Path(sys.argv[1]).touch()",
                    entered,
                )
                output, _ = child.communicate(timeout=5)
                self.assertNotEqual(child.returncode, 0, output)
                self.assertFalse(entered.exists(), output)

    def test_robot_build_stops_when_backend_fails(self):
        fixture = self.root / "robot-fixture"
        (fixture / "scripts").mkdir(parents=True)
        runners = fixture / "apps/desktop-demo/robot-runners"
        runners.mkdir(parents=True)
        (runners / "robot_lock_fixture.rs").write_text("pub(crate) fn main() {}\n")
        repository = WRAPPER.parents[2]
        for relative in ("run_robot_test.sh", "scripts/dev_build_common.sh"):
            shutil.copy2(repository / relative, fixture / relative)
        self.env["PATH"] += os.pathsep + os.environ["PATH"]
        called = self.root / "cargo-called"
        cargo = self.bin / "cargo"
        cargo.write_text(f"#!/bin/sh\n: > '{called}'\nexit 79\n")
        cargo.chmod(0o755)
        # The host's temperature is not under test: a host above the guard's
        # limit would wait out a cooldown and overrun the timeout.
        self.env.update(
            CRANPOSE_ROBOT_PARALLEL="1",
            CRANPOSE_USE_LOCAL_TMPDIR="0",
            CARGO_BUILD_JOBS="1",
            CRANPOSE_HOST_GUARD="0",
        )
        for fault in ("none", "all", "shared"):
            with self.subTest(fault=fault):
                self.faulty_backend(fault)
                called.unlink(missing_ok=True)
                result = subprocess.run(
                    [str(fixture / "run_robot_test.sh"), "--build-only"],
                    cwd=fixture,
                    env=self.env,
                    capture_output=True,
                    text=True,
                    timeout=5,
                )
                self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertEqual(called.exists(), fault == "none", result.stdout + result.stderr)


    def test_python_exclusive_lock_blocks_and_releases_shared_wrapper(self):
        entered = self.root / "entered-via-context"
        with patch.dict(os.environ, self.env, clear=True):
            with HOST_FLOCK.exclusive_lock(max_wait_seconds=2):
                self.assertEqual(os.environ.get("CRANPOSE_HOST_LOCK_HELD"), "exclusive")
                child = self.start(
                    "--shared",
                    "from pathlib import Path; import sys; Path(sys.argv[1]).touch()",
                    entered,
                )
                time.sleep(0.2)
                self.assertFalse(entered.exists(), "Build overlapped Python exclusive_lock")
                with HOST_FLOCK.exclusive_lock(max_wait_seconds=0.1):
                    pass
            self.assertNotIn("CRANPOSE_HOST_LOCK_HELD", os.environ)
            self.assert_success(child)
        self.assertTrue(entered.exists())

    def test_python_exclusive_lock_times_out_and_refuses_upgrade_from_shared(self):
        with patch.dict(os.environ, {**self.env, "CRANPOSE_HOST_LOCK_HELD": "shared"}, clear=True):
            with self.assertRaises(RuntimeError):
                with HOST_FLOCK.exclusive_lock(max_wait_seconds=0.2):
                    pass
        first, release = self.holder("--shared")
        try:
            with patch.dict(os.environ, self.env, clear=True):
                with self.assertRaises(TimeoutError):
                    with HOST_FLOCK.exclusive_lock(max_wait_seconds=0.2):
                        pass
        finally:
            release.touch()
            self.assert_success(first)

    def test_lock_wait_does_not_count_against_work_budget(self):
        self.env["CRANPOSE_HOST_LOCK_MAX_WAIT_SECS"] = "10"
        holder, release = self.holder("--exclusive")
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "1.5"
        self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(self.root / "work-secs")
        try:
            child = self.start("--shared", "import time; time.sleep(0.5)")
            time.sleep(1.8)
            self.assertIsNone(child.poll(), "Shared waiter should still wait for the exclusive lock")
        finally:
            release.touch()
            self.assert_success(holder)
        self.assert_success(child)
        spent = float((self.root / "work-secs").read_text().strip())
        self.assertGreaterEqual(spent, 0.4)
        self.assertLess(spent, 1.5, f"Lock wait leaked into work budget: {spent}s")

    def test_work_budget_kills_runaway_command_and_releases_lock(self):
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "0.6"
        self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(self.root / "work-kill")
        started = time.monotonic()
        child = self.start("--exclusive", "import time; time.sleep(10)")
        output, _ = child.communicate(timeout=5)
        elapsed = time.monotonic() - started
        self.assertEqual(child.returncode, 124, output)
        self.assertLess(elapsed, 4.0, f"Runaway command was not stopped promptly ({elapsed:.2f}s)")
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def test_work_budget_accumulates_across_steps(self):
        runner_temp = self.root / "runner-temp"
        runner_temp.mkdir()
        self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
        self.env["RUNNER_TEMP"] = str(runner_temp)
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "1.2"
        first = self.start("--shared", "import time; time.sleep(0.5)")
        self.assert_success(first)
        self.assertTrue((runner_temp / "cranpose-host-work-secs").exists())
        second = self.start("--shared", "import time; time.sleep(3.0)")
        output, _ = second.communicate(timeout=5)
        self.assertEqual(second.returncode, 124, output)
        third = self.start("--shared", "print('should not run')")
        output, _ = third.communicate(timeout=5)
        self.assertEqual(third.returncode, 124, output)
        self.assertNotIn("should not run", output)

    def test_linux_self_hosted_heavy_steps_take_host_lock(self):
        import re

        workflows = WRAPPER.parents[2] / ".github" / "workflows"
        heavy_markers = (
            "just ",
            "cargo ",
            "provision_toolchain.sh",
            "build_apps.sh",
            "vulkan_sync.sh",
        )
        self_locking_markers = (
            "with_host_lock.sh",
            "run_robot_test.sh",
            "just robot-linux",
            "just robot-accessibility-linux",
            "just perf-linux-measure",
            "just perf-esp32",
        )
        unlocked = []
        for path in sorted(workflows.glob("*.yml")):
            text = path.read_text()
            for match in re.finditer(
                r"^  ([a-zA-Z0-9_-]+):\s*\n((?:^    .*\n|^\s*\n)*)", text, re.M
            ):
                job, body = match.group(1), match.group(2)
                header = body.split("steps:", 1)[0]
                if not any(
                    tag in header
                    for tag in ("samarch1", "cranpose-heavy", "cranpose-linux", "self-hosted, Linux")
                ):
                    continue
                default_locked = "with_host_lock.sh" in header
                for step in re.finditer(
                    r"^      -\s+name:\s*(.+)\n((?:^        .*\n|^\s*\n)*)", body, re.M
                ):
                    step_name, step_body = step.group(1).strip(), step.group(2)
                    if "uses:" in step_body or "run:" not in step_body:
                        continue
                    shell = re.search(r"^\s+shell:\s*(.+)$", step_body, re.M)
                    step_locked = (
                        (default_locked and shell is None)
                        or (shell is not None and "with_host_lock.sh" in shell.group(1))
                        or any(marker in step_body for marker in self_locking_markers)
                    )
                    if not step_locked and any(marker in step_body for marker in heavy_markers):
                        unlocked.append(f"{path.name}:{job}:{step_name}")
        self.assertEqual(unlocked, [], f"Heavy Linux self-hosted steps missing host lock: {unlocked}")


if __name__ == "__main__":
    unittest.main()
