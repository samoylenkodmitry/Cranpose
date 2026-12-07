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

    def write_daemon_script(self, name):
        script = self.root / name
        script.write_text(
            "import os, sys, time\n"
            "from pathlib import Path\n"
            "ready, stop, lock_path, turnstile_path, leaked_file = sys.argv[1:6]\n"
            "targets = set()\n"
            "for path in (lock_path, turnstile_path):\n"
            "    try:\n"
            "        st = os.stat(path)\n"
            "        targets.add((st.st_dev, st.st_ino))\n"
            "    except OSError:\n"
            "        pass\n"
            "leaked = []\n"
            "for fd in range(3, 64):\n"
            "    try:\n"
            "        st = os.fstat(fd)\n"
            "    except OSError:\n"
            "        continue\n"
            "    if (st.st_dev, st.st_ino) in targets:\n"
            "        leaked.append(str(fd))\n"
            "Path(leaked_file).write_text(','.join(leaked))\n"
            "Path(ready).touch()\n"
            "while not Path(stop).exists():\n"
            "    time.sleep(0.02)\n"
        )
        return script

    def assert_detached_daemon_does_not_keep_lock(self, label, mode):
        ready = self.root / f"daemon-ready-{label}-{mode.strip('-')}"
        stop = self.root / f"daemon-stop-{label}-{mode.strip('-')}"
        pid_file = self.root / f"daemon-pid-{label}-{mode.strip('-')}"
        leaked_file = self.root / f"daemon-leaked-{label}-{mode.strip('-')}"
        daemon_script = self.write_daemon_script(f"daemon-{label}-{mode.strip('-')}.py")
        launcher_code = (
            "import fcntl, subprocess, sys, time\n"
            "from pathlib import Path\n"
            "script, ready, stop, pid_file, lock_path, turnstile_path, leaked_file = sys.argv[1:8]\n"
            "proc = subprocess.Popen(\n"
            "    [sys.executable, script, ready, stop, lock_path, turnstile_path, leaked_file],\n"
            "    stdin=subprocess.DEVNULL,\n"
            "    stdout=subprocess.DEVNULL,\n"
            "    stderr=subprocess.DEVNULL,\n"
            "    start_new_session=True,\n"
            "    close_fds=False,\n"
            ")\n"
            "Path(pid_file).write_text(str(proc.pid))\n"
            "deadline = time.monotonic() + 5\n"
            "while not Path(ready).exists() and time.monotonic() < deadline:\n"
            "    assert proc.poll() is None, f'daemon exited early with {proc.returncode}'\n"
            "    time.sleep(0.02)\n"
            "assert Path(ready).exists(), 'daemon did not start'\n"
            "with open(turnstile_path, 'a') as turnstile:\n"
            "    fcntl.flock(turnstile, fcntl.LOCK_EX | fcntl.LOCK_NB)\n"
            "with open(lock_path, 'a') as lock:\n"
            "    try:\n"
            "        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)\n"
            "    except BlockingIOError:\n"
            "        pass\n"
            "    else:\n"
            "        raise AssertionError('lock was not held while command ran')\n"
        )
        daemon_pid = None

        def cleanup_daemon():
            stop.touch()
            if daemon_pid is None:
                return
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline:
                try:
                    os.kill(daemon_pid, 0)
                except ProcessLookupError:
                    return
                time.sleep(0.02)
            try:
                os.kill(daemon_pid, signal.SIGKILL)
            except ProcessLookupError:
                pass

        try:
            child = self.start(
                mode,
                launcher_code,
                daemon_script,
                ready,
                stop,
                pid_file,
                self.env["CRANPOSE_HOST_LOCK_FILE"],
                self.env["CRANPOSE_HOST_LOCK_TURNSTILE_FILE"],
                leaked_file,
            )
            output, _ = child.communicate(timeout=5)
            self.assertEqual(child.returncode, 0, output)
            daemon_pid = int(pid_file.read_text().strip())
            os.kill(daemon_pid, 0)
            for key in ("CRANPOSE_HOST_LOCK_FILE", "CRANPOSE_HOST_LOCK_TURNSTILE_FILE"):
                with open(self.env[key], "a") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            self.assertEqual(
                leaked_file.read_text().strip(),
                "",
                f"detached daemon inherited lock fd(s): {leaked_file.read_text().strip()}",
            )
            followup = self.start("--exclusive", "raise SystemExit(0)")
            self.assert_success(followup)
        finally:
            cleanup_daemon()

    def available_backends(self):
        backends = [("py", None)]
        real_flock = shutil.which("flock")
        if real_flock is not None:
            backends.append(("flock", real_flock))
        return backends

    def select_backend(self, real_flock):
        link = self.bin / "flock"
        if link.exists() or link.is_symlink():
            link.unlink()
        if real_flock is not None:
            link.symlink_to(real_flock)

    def enable_fake_sccache(self, tag="default"):
        for name in ("basename", "id", "uname", "env"):
            path = shutil.which(name)
            if path and not (self.bin / name).exists():
                (self.bin / name).symlink_to(path)
        fake_home = self.root / f"sccache-home-{tag}"
        fake_home.mkdir(exist_ok=True)
        server_stop = self.root / f"fake-sccache-stop-{tag}"
        server_pid_file = self.root / f"fake-sccache-pid-{tag}"
        server_uds_file = self.root / f"fake-sccache-uds-{tag}"
        fake_sccache_dir = self.root / f"sccache-bin-{tag}"
        fake_sccache_dir.mkdir(exist_ok=True)
        fake_sccache = fake_sccache_dir / "sccache"
        fake_sccache.write_text(
            f"#!{sys.executable}\n"
            "import json, os, socket, subprocess, sys, time\n"
            "from pathlib import Path\n"
            "arg = sys.argv[1] if len(sys.argv) > 1 else ''\n"
            "if arg == '--version':\n"
            "    print('sccache 0.17.0')\n"
            "elif arg == '--start-server':\n"
            "    uds = os.environ['SCCACHE_SERVER_UDS']\n"
            "    Path(uds).parent.mkdir(parents=True, exist_ok=True)\n"
            f"    Path({str(server_uds_file)!r}).write_text(uds)\n"
            "    serve = (\n"
            "        'import socket, sys, time; from pathlib import Path\\n'\n"
            "        's = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)\\n'\n"
            "        's.bind(sys.argv[1]); s.listen(8); s.settimeout(0.05)\\n'\n"
            "        'while not Path(sys.argv[2]).exists():\\n'\n"
            "        '    try: s.accept()[0].close()\\n'\n"
            "        '    except TimeoutError: pass\\n'\n"
            "        's.close()\\n'\n"
            "    )\n"
            "    p = subprocess.Popen([sys.executable, '-c', serve, uds, "
            f"{str(server_stop)!r}], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, "
            "stderr=subprocess.DEVNULL, start_new_session=True, close_fds=True)\n"
            f"    Path({str(server_pid_file)!r}).write_text(str(p.pid))\n"
            "    for _ in range(50):\n"
            "        if os.path.exists(uds): break\n"
            "        time.sleep(0.02)\n"
            "elif arg == '--show-stats':\n"
            "    print(json.dumps({'version': '0.17.0', 'cache_location': 'Local disk'}))\n"
        )
        fake_sccache.chmod(0o755)

        def cleanup():
            server_stop.touch()
            if server_pid_file.exists():
                try:
                    os.kill(int(server_pid_file.read_text().strip()), signal.SIGTERM)
                except ProcessLookupError:
                    pass
            if server_uds_file.exists():
                uds = Path(server_uds_file.read_text().strip())
                if uds.parent.name.startswith("cranpose-sccache-") and uds.parent.name.count("-") >= 3:
                    shutil.rmtree(uds.parent, ignore_errors=True)
                else:
                    uds.unlink(missing_ok=True)

        self.addCleanup(cleanup)
        self.env.update(
            CRANPOSE_USE_SCCACHE="1",
            CRANPOSE_SCCACHE_HOME=str(fake_home),
            RUSTC_WRAPPER=str(fake_sccache),
        )
        self.env.pop("CRANPOSE_SCCACHE_RECOVERY_ACTIVE", None)
        return server_stop

    def grandchild_signal_scripts(self):
        worker_code = (
            "import signal, sys, time; from pathlib import Path\n"
            "got, rel, done = map(Path, sys.argv[1:4])\n"
            "def on_sig(_s, _f):\n"
            "    got.touch()\n"
            "    while not rel.exists(): time.sleep(0.02)\n"
            "    done.touch()\n"
            "    raise SystemExit(1)\n"
            "signal.signal(int(sys.argv[5]), on_sig)\n"
            "Path(sys.argv[4]).touch()\n"
            "while True: time.sleep(0.05)\n"
        )
        launcher_code = (
            "import signal, subprocess, sys; from pathlib import Path\n"
            "att, wpid, wcode, got, rel, done, rdy, signum = sys.argv[1:9]\n"
            "p = Path(att); p.write_text((p.read_text() if p.exists() else '') + 'x')\n"
            "proc = subprocess.Popen([sys.executable, '-c', wcode, got, rel, done, rdy, signum])\n"
            "Path(wpid).write_text(str(proc.pid))\n"
            "signal.signal(int(signum), signal.SIG_DFL)\n"
            "raise SystemExit(proc.wait())\n"
        )
        return worker_code, launcher_code

    def assert_cancel_holds_lock_until_work_exits(
        self, label, recovery, sig=signal.SIGTERM, budget_secs=None
    ):
        ready = self.root / f"cancel-ready-{label}"
        got_sig = self.root / f"cancel-sig-{label}"
        release = self.root / f"cancel-release-{label}"
        cleaned = self.root / f"cancel-cleaned-{label}"
        attempts = self.root / f"cancel-attempts-{label}"
        worker_pid_file = self.root / f"cancel-worker-pid-{label}"
        queued_entered = self.root / f"cancel-queued-{label}"
        worker_code, launcher_code = self.grandchild_signal_scripts()
        old_budget = self.env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
        old_budget_file = self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
        if budget_secs is not None:
            self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = str(budget_secs)
            self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(self.root / f"budget-{label}")

        def cleanup_worker():
            release.touch()
            if worker_pid_file.exists():
                try:
                    os.kill(int(worker_pid_file.read_text().strip()), signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if old_budget is None:
                self.env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
            else:
                self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = old_budget
            if old_budget_file is None:
                self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
            else:
                self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = old_budget_file

        try:
            wrapper = self.start(
                "--shared",
                launcher_code,
                attempts,
                worker_pid_file,
                worker_code,
                got_sig,
                release,
                cleaned,
                ready,
                int(sig),
            )
            self.wait_file(ready)
            if recovery is not None:
                # Kill fake sccache daemon so an uncancelled rc=1 would trigger a rerun.
                recovery.touch()
                time.sleep(0.1)
            if sig is not None:
                os.kill(wrapper.pid, sig)
            self.wait_file(got_sig)
            time.sleep(0.1)
            self.assertIsNone(wrapper.poll(), "wrapper exited while foreground grandchild was still stopping")
            with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
                with self.assertRaises(BlockingIOError):
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            queued_env = dict(self.env, CRANPOSE_USE_SCCACHE="0")
            queued_env.pop("RUSTC_WRAPPER", None)
            queued_env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
            queued_env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
            queued = subprocess.Popen(
                [
                    str(WRAPPER),
                    "--exclusive",
                    sys.executable,
                    "-c",
                    "from pathlib import Path; import sys; Path(sys.argv[1]).touch()",
                    str(queued_entered),
                ],
                env=queued_env,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                start_new_session=True,
            )
            self.children.append(queued)
            time.sleep(0.15)
            self.assertFalse(queued_entered.exists(), "queued exclusive job started while cancelled work ran")
            release.touch()
            out, _ = wrapper.communicate(timeout=5)
            self.assertEqual(wrapper.returncode, 128 + int(sig), out)
            self.assertTrue(cleaned.exists(), "grandchild did not finish before wrapper released lock")
            self.assertEqual(attempts.read_text(), "x", "cancelled command triggered sccache recovery rerun")
            self.assert_success(queued)
            self.assertTrue(queued_entered.exists())
        finally:
            cleanup_worker()

    def test_daemon_does_not_keep_lock(self):
        for label, real_flock in self.available_backends():
            self.select_backend(real_flock)
            for mode in ("--shared", "--exclusive"):
                with self.subTest(backend=label, mode=mode, budget=False):
                    self.assert_detached_daemon_does_not_keep_lock(label, mode)
        self.select_backend(None)
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "5"
        self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(self.root / "daemon-budget")
        with self.subTest(backend="py", mode="--shared", budget=True):
            self.assert_detached_daemon_does_not_keep_lock("py-budget", "--shared")

    def test_sccache_recovery_active_exits_and_leaks_no_lock(self):
        self.enable_fake_sccache()
        for label, real_flock in self.available_backends():
            self.select_backend(real_flock)
            with self.subTest(backend=label):
                self.assert_detached_daemon_does_not_keep_lock(f"scc-{label}", "--shared")
                fail_child = self.start("--shared", "raise SystemExit(19)")
                fail_out, _ = fail_child.communicate(timeout=5)
                self.assertEqual(fail_child.returncode, 19, fail_out)

    def test_cancel_forwards_to_process_group_and_holds_lock_until_work_exits(self):
        cases = [
            (signal.SIGTERM, None),
            (signal.SIGINT, None),
            (signal.SIGTERM, "30"),
            (signal.SIGINT, "30"),
        ]
        for label, real_flock in self.available_backends():
            self.select_backend(real_flock)
            for sig, budget in cases:
                tag = f"{label}-plain-{sig.name}-b{budget or '0'}"
                with self.subTest(backend=label, recovery=False, sig=sig.name, budget=budget):
                    self.assert_cancel_holds_lock_until_work_exits(tag, None, sig=sig, budget_secs=budget)
        for label, real_flock in self.available_backends():
            self.select_backend(real_flock)
            for sig, budget in cases:
                tag = f"{label}-scc-{sig.name}-b{budget or '0'}"
                server_stop = self.enable_fake_sccache(tag)
                with self.subTest(backend=label, recovery=True, sig=sig.name, budget=budget):
                    self.assert_cancel_holds_lock_until_work_exits(
                        tag, server_stop, sig=sig, budget_secs=budget
                    )

    def test_work_budget_timeout_holds_lock_until_grandchild_exits(self):
        ready = self.root / "to-ready"
        got_term = self.root / "to-term"
        release = self.root / "to-release"
        cleaned = self.root / "to-cleaned"
        attempts = self.root / "to-attempts"
        worker_pid_file = self.root / "to-wpid"
        worker_code, launcher_code = self.grandchild_signal_scripts()
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "0.4"
        self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(self.root / "to-budget")
        try:
            wrapper = self.start(
                "--exclusive",
                launcher_code,
                attempts,
                worker_pid_file,
                worker_code,
                got_term,
                release,
                cleaned,
                ready,
                int(signal.SIGTERM),
            )
            self.wait_file(ready)
            self.wait_file(got_term)
            time.sleep(0.15)
            self.assertIsNone(wrapper.poll(), "wrapper exited after timeout while grandchild still ran")
            with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
                with self.assertRaises(BlockingIOError):
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            release.touch()
            out, _ = wrapper.communicate(timeout=5)
            self.assertEqual(wrapper.returncode, 124, out)
            self.assertTrue(cleaned.exists())
            with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        finally:
            release.touch()
            if worker_pid_file.exists():
                try:
                    os.kill(int(worker_pid_file.read_text().strip()), signal.SIGKILL)
                except ProcessLookupError:
                    pass

    @staticmethod
    def pid_is_live(pid: int) -> bool:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        except PermissionError:
            return True
        proc_stat = Path(f"/proc/{pid}/stat")
        if proc_stat.exists():
            try:
                text = proc_stat.read_text(encoding="ascii", errors="replace")
            except OSError:
                return False
            rparen = text.rfind(")")
            if rparen != -1:
                fields = text[rparen + 2 :].split()
                if fields and fields[0] in ("Z", "X", "x"):
                    return False
            return True
        ps_bin = "/bin/ps" if os.path.exists("/bin/ps") else "ps"
        res = subprocess.run(
            [ps_bin, "-p", str(pid), "-o", "stat="],
            capture_output=True,
            text=True,
            check=False,
        )
        stat = res.stdout.strip()
        return bool(stat) and not stat.startswith(("Z", "X"))

    def assert_unresponsive_grandchild_escalates(
        self, tag: str, budget_secs: str, sig: signal.Signals | None, max_elapsed: float
    ):
        ready = self.root / f"ign-ready-{tag}"
        worker_pid_file = self.root / f"ign-wpid-{tag}"
        queued_entered = self.root / f"ign-queued-{tag}"
        budget_file = self.root / f"ign-budget-{tag}"
        ignored_sig = int(sig if sig is not None else signal.SIGTERM)
        worker_code = (
            "import signal, sys, time; from pathlib import Path\n"
            "signal.signal(int(sys.argv[2]), signal.SIG_IGN)\n"
            "Path(sys.argv[1]).touch()\n"
            "while True: time.sleep(0.1)\n"
        )
        launcher_code = (
            "import signal, subprocess, sys; from pathlib import Path\n"
            "wpid, wcode, rdy, signum = sys.argv[1:5]\n"
            "proc = subprocess.Popen([sys.executable, '-c', wcode, rdy, signum])\n"
            "Path(wpid).write_text(str(proc.pid))\n"
            "signal.signal(int(signum), signal.SIG_DFL)\n"
            "raise SystemExit(proc.wait())\n"
        )
        old_budget = self.env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
        old_budget_file = self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = budget_secs
        self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(budget_file)
        try:
            started = time.monotonic()
            wrapper = self.start(
                "--shared",
                launcher_code,
                worker_pid_file,
                worker_code,
                ready,
                ignored_sig,
            )
            self.wait_file(ready)
            worker_pid = int(worker_pid_file.read_text().strip())
            if sig is not None:
                os.kill(wrapper.pid, sig)
                time.sleep(0.15)
            else:
                time.sleep(float(budget_secs) + 0.15)
            self.assertIsNone(wrapper.poll(), "wrapper exited while unresponsive grandchild ran")
            self.assertTrue(self.pid_is_live(worker_pid), "grandchild died before grace expired")
            with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
                with self.assertRaises(BlockingIOError):
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            queued_env = dict(
                self.env,
                CRANPOSE_USE_SCCACHE="0",
                CRANPOSE_HOST_LOCK_MAX_WAIT_SECS=str(int(max_elapsed) + 2),
            )
            queued_env.pop("RUSTC_WRAPPER", None)
            queued_env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
            queued_env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
            queued = subprocess.Popen(
                [
                    str(WRAPPER),
                    "--exclusive",
                    sys.executable,
                    "-c",
                    "from pathlib import Path; import sys; Path(sys.argv[1]).touch()",
                    str(queued_entered),
                ],
                env=queued_env,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                start_new_session=True,
            )
            self.children.append(queued)
            time.sleep(0.1)
            self.assertFalse(queued_entered.exists(), "queued job started before SIGKILL stopped work")
            out, _ = wrapper.communicate(timeout=max_elapsed)
            elapsed = time.monotonic() - started
            self.assertLess(elapsed, max_elapsed, out)
            expected_rc = 128 + int(sig) if sig is not None else 124
            self.assertEqual(wrapper.returncode, expected_rc, out)
            self.assertFalse(
                self.pid_is_live(worker_pid),
                "wrapper released lock while unresponsive grandchild was still live",
            )
            self.assert_success(queued)
            self.assertTrue(queued_entered.exists())
            return float(budget_file.read_text().strip())
        finally:
            if worker_pid_file.exists():
                try:
                    os.kill(int(worker_pid_file.read_text().strip()), signal.SIGKILL)
                except ProcessLookupError:
                    pass
            if old_budget is None:
                self.env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None)
            else:
                self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = old_budget
            if old_budget_file is None:
                self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None)
            else:
                self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = old_budget_file

    def test_cancel_and_timeout_escalate_to_sigkill_for_signal_ignoring_grandchild(self):
        with self.subTest(case="cancel-term-budget-cap"):
            spent = self.assert_unresponsive_grandchild_escalates(
                "term-cap", "1.0", signal.SIGTERM, max_elapsed=3.5
            )
            self.assertGreaterEqual(spent, 0.8)
        with self.subTest(case="cancel-int-budget-cap"):
            spent = self.assert_unresponsive_grandchild_escalates(
                "int-cap", "1.0", signal.SIGINT, max_elapsed=3.5
            )
            self.assertGreaterEqual(spent, 0.8)
        with self.subTest(case="cancel-term-grace-cap"):
            self.assert_unresponsive_grandchild_escalates(
                "term-grace", "30", signal.SIGTERM, max_elapsed=9.0
            )
        with self.subTest(case="timeout-term-grace-cap"):
            self.assert_unresponsive_grandchild_escalates(
                "timeout-grace", "0.3", None, max_elapsed=9.0
            )

    def test_work_timeout_ignores_unreaped_zombie_grandchild(self):
        if not os.path.isdir("/proc"):
            self.skipTest("subreaper zombie check uses Linux /proc and PR_SET_CHILD_SUBREAPER")
        work_timeout = WRAPPER.with_name("work_timeout.py")
        ready = self.root / "zombie-ready"
        info = self.root / "zombie-info"
        subreaper_code = (
            "import ctypes, os, signal, subprocess, sys, time\n"
            "from pathlib import Path\n"
            "PR_SET_CHILD_SUBREAPER = 36\n"
            "libc = ctypes.CDLL(None, use_errno=True)\n"
            "assert libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0\n"
            "wt_path, ready_path, info_path = sys.argv[1:4]\n"
            "wcode = (\n"
            "    'import os, signal, sys, time; from pathlib import Path\\n'\n"
            "    'signal.signal(signal.SIGTERM, signal.SIG_IGN)\\n'\n"
            "    'Path(sys.argv[2]).write_text(f\"{os.getpid()} {os.getpgrp()}\")\\n'\n"
            "    'Path(sys.argv[1]).touch()\\n'\n"
            "    'while True: time.sleep(0.1)\\n'\n"
            ")\n"
            "lcode = (\n"
            "    'import signal, subprocess, sys\\n'\n"
            "    'p = subprocess.Popen([sys.executable, \"-c\", sys.argv[1], sys.argv[2], sys.argv[3]])\\n'\n"
            "    'signal.signal(signal.SIGTERM, signal.SIG_DFL)\\n'\n"
            "    'raise SystemExit(p.wait())\\n'\n"
            ")\n"
            "t0 = time.monotonic()\n"
            "wt = subprocess.Popen([\n"
            "    sys.executable, wt_path, '0.8', '', '--',\n"
            "    sys.executable, '-c', lcode, wcode, ready_path, info_path,\n"
            "])\n"
            "while not Path(ready_path).exists():\n"
            "    time.sleep(0.02)\n"
            "wpid, wpgid = map(int, Path(info_path).read_text().split())\n"
            "os.kill(wt.pid, signal.SIGTERM)\n"
            "rc = wt.wait(timeout=3.0)\n"
            "elapsed = time.monotonic() - t0\n"
            "stat = Path(f'/proc/{wpid}/stat').read_text(encoding='ascii', errors='replace')\n"
            "state = stat[stat.rfind(')') + 2:].split()[0]\n"
            "os.killpg(wpgid, 0)\n"
            "os.waitpid(wpid, 0)\n"
            "assert rc == 143, f'expected 143, got {rc}'\n"
            "assert state == 'Z', f'expected unreaped zombie Z, got {state}'\n"
            "assert elapsed < 3.0, f'waited too long on zombie: {elapsed:.2f}s'\n"
        )
        res = subprocess.run(
            [sys.executable, "-c", subreaper_code, str(work_timeout), str(ready), str(info)],
            capture_output=True,
            text=True,
            timeout=10,
            check=False,
        )
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)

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
