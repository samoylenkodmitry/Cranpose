import fcntl
import importlib.util
import os
from pathlib import Path
import select
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch


WRAPPER = Path(__file__).resolve().parents[1] / "with_host_lock.sh"
COMMON = WRAPPER.parents[1] / "dev_build_common.sh"
HOST_FLOCK_SPEC = importlib.util.spec_from_file_location(
    "host_flock", Path(__file__).resolve().parents[1] / "host_flock.py"
)
HOST_FLOCK = importlib.util.module_from_spec(HOST_FLOCK_SPEC)
HOST_FLOCK_SPEC.loader.exec_module(HOST_FLOCK)

# How long a test waits for something that must happen. A loaded host takes
# seconds to start a process; the wait ends as soon as it happens.
PATIENCE_SECS = 60
# A limit that no test reaches: a command that ends by it fails its test first.
NEVER_SECS = 10 * PATIENCE_SECS
# A budget that ends only after the command under it has started its workers.
SHORT_BUDGET_SECS = 4
TOUCH = "from pathlib import Path; import sys; Path(sys.argv[1]).touch()"
NOTE = "import sys; open(sys.argv[1], 'a').write(sys.argv[2])"


class HostLockProcesses(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="cranpose-host-lock-process-")
        self.root = Path(self.scratch.name)
        self.addCleanup(self.scratch.cleanup)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name in ("bash", "dirname", "date", "python3", "nice"):
            (self.bin / name).symlink_to(shutil.which(name))
        # The caller's own settings are not under test: a CI job goes first at
        # the lock and has a budget, a shell of a developer has neither.
        self.env = {key: value for key, value in os.environ.items() if not key.startswith("CRANPOSE_")}
        self.env.update(
            PATH=str(self.bin),
            GITHUB_ACTIONS="true",
            # Without the user's systemd no test changes the CPU share that the
            # workers of this host have now.
            XDG_RUNTIME_DIR=str(self.root),
            CRANPOSE_USE_SCCACHE="0",
            CRANPOSE_HOST_LOCK_FILE=str(self.root / "capacity.lock"),
            CRANPOSE_HOST_LOCK_TURNSTILE_FILE=str(self.root / "turnstile.lock"),
            CRANPOSE_HOST_LOCK_MAX_WAIT_SECS=str(NEVER_SECS),
            CRANPOSE_HOST_STOP_GRACE_SECS=str(NEVER_SECS),
            # The host's load is not under test.
            CRANPOSE_HOST_FULL_SPEED_LOAD_PER_CPU="1000000",
        )
        self.children = []
        self.addCleanup(self.stop_children)

    def stop_children(self):
        for child in self.children:
            if child.poll() is None:
                # The wrapper's command has a process group of its own.
                for pid in self.process_tree(child.pid):
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
            child.wait(timeout=PATIENCE_SECS)
            child.stdout.close()

    @staticmethod
    def process_tree(root):
        rows = subprocess.run(["ps", "-A", "-o", "pid=,ppid="], capture_output=True, text=True, check=True).stdout
        parents = [tuple(map(int, row.split())) for row in rows.splitlines()]
        tree = [root]
        for ancestor in tree:
            tree.extend(pid for pid, parent in parents if parent == ancestor)
        return tree

    def spawn(self, command, env=None, cwd=None):
        """A command that ends with its test, whatever processes it has started."""
        child = subprocess.Popen(
            list(map(str, command)), env=self.env if env is None else env, cwd=cwd,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True,
        )
        self.children.append(child)
        return child

    def start(self, mode, code, *args, env=None):
        return self.spawn([WRAPPER, mode, sys.executable, "-c", code, *args], env=env)

    def test_the_lock_files_are_those_of_the_host_unless_a_test_names_others(self):
        def lock_files(env):
            show = '. "$0"; echo "$HOST_CAPACITY_LOCK_FILE $HOST_CAPACITY_TURNSTILE_FILE"'
            return subprocess.run(["bash", "-c", show, COMMON], env=env, capture_output=True, text=True,
                                  check=True).stdout.split()

        of_the_host = {key: value for key, value in self.env.items() if not key.startswith("CRANPOSE_HOST_LOCK_")}
        expected = ["/tmp/cranpose-host-capacity.lock", "/tmp/cranpose-host-capacity.turnstile.lock"]
        self.assertEqual(lock_files(of_the_host), expected)
        self.assertEqual([HOST_FLOCK.DEFAULT_LOCK_FILE, HOST_FLOCK.DEFAULT_TURNSTILE_FILE], expected)
        named = [self.env["CRANPOSE_HOST_LOCK_FILE"], self.env["CRANPOSE_HOST_LOCK_TURNSTILE_FILE"]]
        self.assertEqual(lock_files(self.env), named)
        output, _ = self.start("--exclusive", "").communicate(timeout=PATIENCE_SECS)
        self.assertIn(f"took the exclusive lock on {named[0]} ", output)

    def wait_until(self, holds, message=None):
        deadline = time.monotonic() + PATIENCE_SECS
        while not holds() and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertTrue(holds(), message)

    def wait_file(self, path):
        self.wait_until(path.exists, f"Command never created {path.name}")

    def wait_line(self, child, text):
        """Reads the output of the child up to that text."""
        seen, deadline = b"", time.monotonic() + PATIENCE_SECS
        while text.encode() not in seen:
            ready, _, _ = select.select([child.stdout], [], [], max(0.0, deadline - time.monotonic()))
            data = os.read(child.stdout.fileno(), 65536) if ready else b""
            self.assertTrue(data, f"The command never printed `{text}`:\n{seen.decode()}")
            seen += data

    def holder(self, mode, env=None):
        ready = self.root / f"ready-{len(self.children)}"
        release = self.root / f"release-{len(self.children)}"
        child = self.start(
            mode,
            "from pathlib import Path; import sys,time; "
            "Path(sys.argv[1]).touch(); "
            "exec('while not Path(sys.argv[2]).exists(): time.sleep(0.02)')",
            ready,
            release,
            env=env,
        )
        self.wait_file(ready)
        return child, release

    def goes_first(self):
        return dict(self.env, CRANPOSE_HOST_LOCK_FIRST="1")

    def robot_fixture(self, body, *examples):
        """The robot runner beside examples whose source says `body`."""
        fixture = self.root / "robot-fixture"
        (fixture / "scripts/ci").mkdir(parents=True)
        runners = fixture / "apps/desktop-demo/robot-runners"
        runners.mkdir(parents=True)
        for example in examples:
            (runners / f"{example}.rs").write_text(f"pub(crate) fn main() {{ {body} }}\n")
        repository = WRAPPER.parents[2]
        for relative in (
            "run_robot_test.sh", "scripts/dev_build_common.sh", "scripts/ci/host_flock.py", "scripts/ci/worker_share.sh",
            "scripts/ci/worker_slot.py",
        ):
            shutil.copy2(repository / relative, fixture / relative)
        self.env["PATH"] += os.pathsep + os.environ["PATH"]
        # The host's temperature is not under test: a host above the guard's
        # limit would wait out a cooldown and overrun the timeout.
        self.env.update(CRANPOSE_USE_LOCAL_TMPDIR="0", CARGO_BUILD_JOBS="1", CRANPOSE_HOST_GUARD="0")
        return fixture

    def assert_success(self, child):
        output, _ = child.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(child.returncode, 0, output)

    def test_shared_command_outside_ci_yields_the_cpu(self):
        base = os.nice(0)
        for mode, actions, expected in [
            ("--shared", None, 19),
            ("--shared", "true", base),
            ("--exclusive", None, base),
        ]:
            with self.subTest(mode=mode, actions=actions):
                env = dict(self.env)
                env.pop("GITHUB_ACTIONS", None)
                if actions is not None:
                    env["GITHUB_ACTIONS"] = actions
                child = self.start(mode, "import os; print(os.nice(0))", env=env)
                output, _ = child.communicate(timeout=PATIENCE_SECS)
                self.assertEqual(child.returncode, 0, output)
                self.assertEqual(int(output.strip().splitlines()[-1]), expected, output)

    def test_a_worker_gets_a_part_of_the_cpu_while_a_job_of_ci_works(self):
        user_services = Path(f"/sys/fs/cgroup/user.slice/user-{os.getuid()}.slice/user@{os.getuid()}.service")
        if not shutil.which("systemd-run") or not Path(f"/run/user/{os.getuid()}/systemd/private").exists():
            self.skipTest("needs the user's systemd")
        real_name = subprocess.run(
            ["bash", "-c", '. "$0"; . "$1"; echo "$WORKER_SLICE"', COMMON, WRAPPER.parent / "worker_share.sh"],
            capture_output=True, text=True, check=True).stdout.strip()
        name = real_name.replace(".slice", f"{os.getpid()}.slice")
        holders = name.replace(".slice", "first.slice")
        # The watch of a holder is slow after it set the limits, as on a busy host.
        slow = self.root / "slow"
        slow.mkdir()
        (slow / "systemctl").write_text(
            "#!/usr/bin/env bash\n"
            f'{shutil.which("systemctl")} "$@"; status=$?\n'
            f'[[ "$*" != *set-property*{holders}* ]] || ! grep -qe --watch "/proc/$PPID/cmdline" || sleep 0.5\n'
            "exit $status\n")
        (slow / "systemctl").chmod(0o755)
        self.env.update(PATH=f'{slow}:{os.environ["PATH"]}', CRANPOSE_WORKER_SLICE=name)
        self.env.pop("XDG_RUNTIME_DIR")
        # A runner that is a system service has no XDG_RUNTIME_DIR.
        user_bus = dict(os.environ, XDG_RUNTIME_DIR=f"/run/user/{os.getuid()}")
        for action in ("revert", "stop"):
            self.addCleanup(
                subprocess.run, ["systemctl", "--user", action, name, holders], env=user_bus, capture_output=True, check=False)
        worker_env = {key: value for key, value in self.env.items() if key != "GITHUB_ACTIONS"}
        ci_env = dict(self.env, GITHUB_ACTIONS="true")

        def limit(slice_name=name):
            return (user_services / slice_name / "cpu.max").read_text().split()[0]

        def works(env, *wrapped):
            tag = len(self.children)
            ready, release = self.root / f"works-{tag}", self.root / f"stop-{tag}"
            child = self.spawn([
                WRAPPER, "--shared", *wrapped, sys.executable, "-c",
                "from pathlib import Path; import sys, time\n"
                "group = Path('/proc/self/cgroup').read_text()\n"
                "Path(sys.argv[1] + '.new').write_text(sys.argv[3] + group)\n"
                "Path(sys.argv[1] + '.new').rename(sys.argv[1])\n"
                "while not Path(sys.argv[2]).exists(): time.sleep(0.02)",
                ready, release, "$HOME ",
            ], env=env)
            self.wait_file(ready)
            return child, release, ready.read_text()

        worker, stop_worker, seen = works(worker_env)
        self.assertTrue(seen.startswith("$HOME "), "the command's words changed on the way")
        self.assertIn(name, seen)
        self.assertEqual(limit(), "max")
        beside_the_runners = int((user_services / "app.slice" / "cpu.weight").read_text())
        self.assertLess(int((user_services / name / "cpu.weight").read_text()), beside_the_runners / 5)

        jobs = [works(ci_env), works(ci_env)]
        for job, stop_job, seen in jobs:
            self.assertNotIn(name, seen)
            self.assertLess(int(limit()), os.cpu_count() * 100_000 / 2)
            stop_job.touch()
            self.assert_success(job)
        self.assertEqual(limit(), "max")

        # A worker that got the lock for which others wait: it and the others
        # together have what the others had alone, until it ends.
        def assert_holder_gets_the_larger_part(share):
            def holds():
                parts = limit(holders), limit()
                return "max" not in parts and int(parts[0]) > int(parts[1]) and sum(map(int, parts)) == share

            self.wait_until(holds)

        for end in ("its command ends", "it is killed"):
            with self.subTest(end=end):
                job, stop_job, _ = works(ci_env)
                share = int(limit())
                holder, stop_holder, seen = works(
                    worker_env, "env", "CRANPOSE_WORKER_FIRST=1", WRAPPER, "--shared")
                self.assertIn(holders, seen)
                assert_holder_gets_the_larger_part(share)
                # A checkout from before the holder's slice gives the others all.
                subprocess.run(["systemctl", "--user", "set-property", "--runtime", name, f"CPUQuota={share // 1000}%"],
                               env=user_bus, check=True)
                assert_holder_gets_the_larger_part(share)
                stop_job.touch()
                self.assert_success(job)
                self.assertEqual((limit(), limit(holders)), ("max", "max"))
                job, stop_job, _ = works(ci_env)
                assert_holder_gets_the_larger_part(share)
                if end == "it is killed":
                    for pid in self.process_tree(holder.pid):
                        os.kill(pid, signal.SIGKILL)
                    holder.wait(timeout=PATIENCE_SECS)
                else:
                    stop_holder.touch()
                    self.assert_success(holder)
                self.wait_until(lambda: int(limit()) == share)
                stop_job.touch()
                self.assert_success(job)
        stop_worker.touch()
        self.assert_success(worker)

    @unittest.skipUnless(shutil.which("taskpolicy"), "needs macOS")
    def test_a_worker_on_macos_leaves_the_cpu_to_a_job_of_ci(self):
        self.env["PATH"] = os.environ["PATH"]
        spin = (
            "import os, subprocess, sys\n"
            "code = 'import resource, sys, time; start = float(sys.argv[1]); time.sleep(max(0, start - time.time()))\\n"
            "while time.time() < start + 2: pass\\n"
            "used = resource.getrusage(0); print(used.ru_utime)'\n"
            "loops = [subprocess.Popen([sys.executable, '-c', code, sys.argv[1]], stdout=subprocess.PIPE) for _ in range(os.cpu_count())]\n"
            "print(sum(float(loop.communicate()[0]) for loop in loops))"
        )
        worker_env = {key: value for key, value in self.env.items() if key != "GITHUB_ACTIONS"}
        # Both spin over the same two seconds.
        together = time.time() + 4
        worker = self.start("--shared", spin, together, env=worker_env)
        job = self.start("--shared", spin, together, env=dict(self.env, GITHUB_ACTIONS="true"))
        used = [float(child.communicate(timeout=PATIENCE_SECS)[0].splitlines()[-1]) for child in (worker, job)]
        self.assertLess(used[0], used[1] / 2)

    def worker_env(self, slots, **more):
        env = {key: value for key, value in self.env.items() if key != "GITHUB_ACTIONS"}
        return dict(env, CRANPOSE_WORKER_SLOTS=str(slots), CRANPOSE_WORKER_SLOT_SAY_SECS="0", **more)

    def holder_of(self, env, mode="--shared", wrapped=(WRAPPER,)):
        """A command under the lock that has not necessarily begun: it, the file it creates, the file that ends it."""
        tag = len(self.children)
        begun, release = self.root / f"begun-{tag}", self.root / f"end-{tag}"
        child = self.spawn([
            *wrapped, mode, sys.executable, "-c",
            "import sys, time; from pathlib import Path; Path(sys.argv[1]).touch()\n"
            "while not Path(sys.argv[2]).exists(): time.sleep(0.02)", begun, release,
        ], env=env)
        return child, begun, release

    def kill_tree(self, child):
        for pid in self.process_tree(child.pid):
            os.kill(pid, signal.SIGKILL)
        child.wait(timeout=PATIENCE_SECS)

    def test_workers_get_a_slot_in_the_order_in_which_they_came(self):
        env = self.worker_env(3)
        working = [self.holder_of(env) for _ in range(3)]
        for _, begun, _ in working:
            self.wait_file(begun)
        waiting = []
        for ahead in range(4):
            waiting.append(self.holder_of(env))
            self.wait_line(waiting[-1][0], f"for one of 3, {ahead} ahead in line; at work: {os.getcwd()}")
        self.assertFalse(any(begun.exists() for _, begun, _ in waiting))

        # Neither a job of CI nor the holder of the lock for which other workers wait stands in the line.
        for passes in (dict(env, GITHUB_ACTIONS="true"), dict(env, CRANPOSE_WORKER_FIRST="1")):
            job, begun, release = self.holder_of(passes)
            self.wait_file(begun)
            release.touch()
            self.assert_success(job)

        # A command gives its slot back when it ends and when it is killed. One that is killed in the line
        # leaves it.
        waiting[1][0].kill()
        self.kill_tree(working[0][0])
        self.wait_file(waiting[0][1])
        self.assertFalse(waiting[2][1].exists())
        working[1][2].touch()
        self.wait_file(waiting[2][1])
        self.assertFalse(waiting[3][1].exists())
        # A measurement passes the worker in the line, which holds no lock.
        measurement, measures, _ = self.holder_of(env, "--exclusive")
        for child, _, release in (working[1], working[2], waiting[0], waiting[2]):
            release.touch()
            self.assert_success(child)
        self.wait_file(measures)
        self.kill_tree(measurement)
        self.wait_file(waiting[3][1])

    def test_a_worker_in_a_slot_runs_locked_commands_and_daemons(self):
        env = self.worker_env(1)
        daemon, up = self.root / "daemon.py", self.root / "daemon-up"
        daemon.write_text(
            "import os, sys, time; from pathlib import Path\n"
            "if os.fork() == 0:\n"
            "    os.setsid()\n"
            f"    Path(sys.argv[1]).write_text(str(os.getpid())); time.sleep({NEVER_SECS})\n")
        outer, begun, release = self.holder_of(env, wrapped=(WRAPPER, "--shared", WRAPPER))
        self.wait_file(begun)
        release.touch()
        self.assert_success(outer)
        starts_daemon = self.spawn([WRAPPER, "--shared", sys.executable, daemon, up], env=env)
        self.wait_until(lambda: up.exists() and up.read_text())
        self.addCleanup(os.kill, int(up.read_text()), signal.SIGKILL)
        starts_daemon.wait(timeout=PATIENCE_SECS)
        after, begun, release = self.holder_of(env)
        self.wait_file(begun)
        release.touch()
        self.assert_success(after)

    def test_a_robot_suite_outside_ci_holds_a_slot_until_it_measures(self):
        fixture = self.robot_fixture("Instant::now()", "robot_lock_a")
        self.env.update(CRANPOSE_HOST_QUIET_GUARD="0", CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS="0")
        for name in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET"):
            self.env.pop(name, None)
        env = self.worker_env(1)
        built, build, measured = self.root / "built", self.root / "build", self.root / "measured"
        robot = fixture / "target/robot/examples/robot"
        robot.parent.mkdir(parents=True)
        robot.write_text(f"#!/bin/sh\nwhile [ ! -e '{measured}' ]; do sleep 0.02; done\n")
        robot.chmod(0o755)
        runner = fixture / "cargo-dev.sh"
        runner.write_text(f"#!/bin/sh\ntouch '{built}'; while [ ! -e '{build}' ]; do sleep 0.02; done\n")
        runner.chmod(0o755)
        first, begun, release = self.holder_of(env)
        self.wait_file(begun)
        suite = self.spawn([fixture / "run_robot_test.sh"], cwd=fixture, env=env)
        self.wait_line(suite, "for one of 1, 0 ahead in line")
        self.assertFalse(built.exists())
        release.touch()
        self.assert_success(first)
        self.wait_file(built)
        second, _, release = self.holder_of(env)
        self.wait_line(second, "for one of 1, 0 ahead in line")
        build.touch()
        self.wait_line(second, "worker slot: took one")
        # Either of them may get the host first.
        measured.touch()
        release.touch()
        self.assert_success(suite)
        self.assert_success(second)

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
        second = self.start("--exclusive", TOUCH, entered)
        self.wait_line(second, "waiting for the exclusive lock")
        self.assertFalse(entered.exists(), "Exclusive command overlapped shared work")
        release.touch()
        self.assert_success(first)
        self.assert_success(second)
        self.assertTrue(entered.exists())

    def test_a_measurement_outside_ci_does_not_wait_behind_a_job_of_ci(self):
        outside = {key: value for key, value in self.env.items() if key != "GITHUB_ACTIONS"}
        for label, real_flock in self.available_backends():
            with self.subTest(backend=label):
                self.select_backend(real_flock)
                entered = self.root / f"entered-{label}"
                job, release = self.holder("--shared")
                refused = self.start("--exclusive", TOUCH, entered, env=dict(outside, PATH=self.env["PATH"]))
                output, _ = refused.communicate(timeout=PATIENCE_SECS)
                self.assertEqual(refused.returncode, 75, output)
                self.assertFalse(entered.exists(), "The measurement ran beside the job")
                self.assert_success(self.start("--shared", ""))
                release.touch()
                self.assert_success(job)
                self.assert_success(self.start("--exclusive", TOUCH, entered, env=dict(outside, PATH=self.env["PATH"])))
                self.assertTrue(entered.exists())

    def test_a_robot_suite_outside_ci_leaves_the_host_to_a_job_of_ci(self):
        fixture = self.robot_fixture("settle()", "robot_lock_a")
        (fixture / "apps/desktop-demo/robot-runners/robot_lock_b.rs").write_text(
            "pub(crate) fn main() { Instant::now() }\n")
        self.env.update(CRANPOSE_HOST_QUIET_GUARD="0", CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS="0")
        for name in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET"):
            self.env.pop(name, None)
        robot, ran = fixture / "target/robot/examples/robot", self.root / "ran"
        robot.parent.mkdir(parents=True)
        robot.write_text(f"#!/bin/sh\necho \"$1\" >> '{ran}'\n")
        robot.chmod(0o755)

        def suite():
            child = self.spawn([fixture / "run_robot_test.sh", "--skip-build"], cwd=fixture, env=self.worker_env(3))
            output, _ = child.communicate(timeout=PATIENCE_SECS)
            robots = ran.read_text().split()
            ran.unlink()
            return child.returncode, robots, output

        job, release = self.holder("--shared")
        status, robots, output = suite()
        self.assertEqual((status, robots), (75, ["robot_lock_a"]), output)
        self.assertIn("Passed: 1", output)
        release.touch()
        self.assert_success(job)
        status, robots, output = suite()
        self.assertEqual((status, robots), (0, ["robot_lock_a", "robot_lock_b"]), output)

    def test_builds_that_arrive_later_do_not_pass_a_waiting_measurement(self):
        for label, real_flock in self.available_backends():
            with self.subTest(backend=label):
                self.select_backend(real_flock)
                order = self.root / f"order-{label}"
                build, release = self.holder("--shared")
                measurement = self.start("--exclusive", NOTE, order, "measurement ")
                self.wait_line(measurement, "waiting for the exclusive lock")
                later = [self.start("--shared", NOTE, order, "build ") for _ in range(3)]
                for child in later:
                    # It waits at the turnstile now, or it has the lock already.
                    self.wait_line(child, "host lock: ")
                release.touch()
                for child in (build, measurement, *later):
                    self.assert_success(child)
                self.assertEqual(order.read_text(), "measurement build build build ")

    def test_a_build_inside_a_build_does_not_wait_for_a_queued_measurement(self):
        order, ready, queued = (self.root / name for name in ("order", "outer-ready", "queued"))
        build = self.start(
            "--shared",
            "import subprocess, sys, time; from pathlib import Path\n"
            "Path(sys.argv[1]).touch()\n"
            "while not Path(sys.argv[2]).exists(): time.sleep(0.02)\n"
            "raise SystemExit(subprocess.call(sys.argv[3:]))",
            ready, queued, WRAPPER, "--shared", sys.executable, "-c", NOTE, order, "nested ",
        )
        self.wait_file(ready)
        measurement = self.start("--exclusive", NOTE, order, "measurement ")
        self.wait_line(measurement, "waiting for the exclusive lock")
        queued.touch()
        self.assert_success(build)
        self.assert_success(measurement)
        self.assertEqual(order.read_text(), "nested measurement ")

    def test_a_measurement_killed_while_it_waits_leaves_the_turnstile_open(self):
        for _, real_flock in self.available_backends():
            self.select_backend(real_flock)
            builder, release = self.holder("--shared")
            measurement = self.start("--exclusive", TOUCH, self.root / "measured")
            self.wait_line(measurement, "waiting for the exclusive lock")
            waiting_child = ["pgrep", "-P", str(measurement.pid)]
            while subprocess.run(waiting_child, capture_output=True, check=False).returncode != 0:
                self.assertIsNone(measurement.poll())
            os.kill(measurement.pid, signal.SIGKILL)
            next_builder, next_release = self.holder("--shared")
            next_release.touch()
            self.assert_success(next_builder)
            release.touch()
            self.assert_success(builder)

    def test_a_job_that_goes_first_passes_a_waiting_measurement(self):
        build, build_release = self.holder("--shared")
        measured = self.root / "measured"
        measurement = self.start("--exclusive", TOUCH, measured)
        self.wait_line(measurement, "waiting for the exclusive lock")
        ordinary = self.start("--shared", TOUCH, self.root / "ordinary")
        self.wait_line(ordinary, "waiting behind another measurement")
        self.assertFalse((self.root / "ordinary").exists(), "A plain build passed a waiting measurement")
        first = self.start("--shared", TOUCH, self.root / "first", env=self.goes_first())
        self.assert_success(first)
        self.assertFalse(measured.exists(), "The measurement ran beside a build")
        build_release.touch()
        self.assert_success(build)
        self.assert_success(measurement)
        self.assert_success(ordinary)

    def test_a_job_that_goes_first_waits_for_a_running_measurement(self):
        measurement, release = self.holder("--exclusive")
        entered = self.root / "first"
        first = self.start("--shared", TOUCH, entered, env=self.goes_first())
        self.wait_line(first, "waiting for the shared lock")
        self.assertFalse(entered.exists(), "A build ran beside a measurement")
        release.touch()
        self.assert_success(measurement)
        self.assert_success(first)

    def measurements(self, order):
        """The two forms in which a measurement takes the host."""
        note = f"import sys; sys.path.insert(0, {str(Path(HOST_FLOCK.__file__).parent)!r}); import host_flock\n"
        note += "with host_flock.exclusive_lock(): open(sys.argv[1], 'a').write(sys.argv[2])"
        for form in ("the wrapper", "host_flock.exclusive_lock"):
            with self.subTest(form=form):
                order.unlink(missing_ok=True)
                if form == "the wrapper":
                    measurement = self.start("--exclusive", NOTE, order, "measurement ")
                    self.wait_line(measurement, "waiting for the exclusive lock")
                else:
                    measurement = self.spawn([sys.executable, "-c", note, order, "measurement "])
                yield measurement

    def turnstile_is_shut(self):
        with open(self.env["CRANPOSE_HOST_LOCK_TURNSTILE_FILE"], "a") as turnstile:
            return not HOST_FLOCK.acquire_fd(turnstile.fileno(), fcntl.LOCK_EX, nonblocking=True)

    def test_builds_pass_a_measurement_while_a_job_that_goes_first_works(self):
        order = self.root / "order"
        first, first_release = self.holder("--shared", env=self.goes_first())
        for measurement in self.measurements(order):
            beside, beside_release = self.holder("--shared")
            first_release.touch()
            self.assert_success(first)
            self.wait_until(self.turnstile_is_shut, "The measurement left the turnstile open to a stream of builds")
            behind = self.start("--shared", NOTE, order, "behind")
            self.wait_line(behind, "waiting behind another measurement")
            self.assertIsNone(measurement.poll(), "The measurement did not wait for the build")
            beside_release.touch()
            for child in (beside, measurement, behind):
                self.assert_success(child)
            self.assertEqual(order.read_text(), "measurement behind")
            first, first_release = self.holder("--shared", env=self.goes_first())
        first_release.touch()
        self.assert_success(first)

    def test_an_overdue_measurement_stops_every_job(self):
        self.env["CRANPOSE_HOST_LOCK_OVERDUE_SECS"] = "1"
        order = self.root / "order"
        for goes_first in (True, False):
            works, release = self.holder("--shared", env=self.goes_first())
            for measurement in self.measurements(order):
                self.wait_line(measurement, "is overdue")
                later = self.start("--shared", NOTE, order, "later", env=self.goes_first() if goes_first else None)
                self.wait_line(later, "waiting behind another measurement")
                release.touch()
                for child in (works, measurement, later):
                    self.assert_success(child)
                self.assertEqual(order.read_text(), "measurement later")
                works, release = self.holder("--shared", env=self.goes_first())
            release.touch()
            self.assert_success(works)

    def test_a_measurement_of_the_nightly_is_overdue_sooner_from_one_to_five(self):
        self.env.update(CRANPOSE_HOST_LOCK_OVERDUE_SECS=str(NEVER_SECS // 2), CRANPOSE_HOST_LOCK_NIGHT_OVERDUE_SECS="1")
        for hour, soon in ((0, False), (1, True), (4, True), (5, False), (14, False)):
            with self.subTest(hour=hour):
                (self.root / "sitecustomize.py").write_text(
                    f"import time; time.gmtime = lambda *_: time.struct_time((2026, 1, 1, {hour}, 0, 0, 0, 1, 0))\n")
                self.env["PYTHONPATH"] = str(self.root)
                build, build_release = self.holder("--shared")
                measurement = self.start("--exclusive", "")
                self.wait_line(measurement, "is overdue" if soon else "waiting for the exclusive lock")
                first = self.start("--shared", "", env=self.goes_first())
                if soon:
                    self.wait_line(first, "waiting behind another measurement")
                else:
                    self.assert_success(first)
                build_release.touch()
                for child in (build, measurement, first)[: 3 if soon else 2]:
                    self.assert_success(child)

    def run_robot_suite(self, body, job_mode="--shared", overlaps=False, gives_back=True):
        """Runs two robots with that body, and a job that arrives during the first one.

        The first robot ends once the job waits for the host, or works beside it
        when the job `overlaps`. A job that does not give the host back works
        until the suite has ended.
        """
        fixture = self.robot_fixture(body, "robot_lock_a", "robot_lock_b")
        log, arrived, ended = self.root / "order", self.root / "arrived", self.root / "suite-ended"
        robot = fixture / "target/robot/examples/robot"
        robot.parent.mkdir(parents=True)
        robot.write_text(
            f"#!/bin/sh\necho \"start $1\" >> '{log}'\n"
            f"while [ ! -e '{arrived}' ]; do sleep 0.02; done\necho \"end $1\" >> '{log}'\n"
        )
        robot.chmod(0o755)
        self.env.update(
            CRANPOSE_HOST_QUIET_GUARD="0", CRANPOSE_ROBOT_MEASURED_BATCH_SECS="0",
            CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS="0",
        )
        self.env.pop("CARGO_TARGET_DIR", None)
        self.env.pop("CARGO_BUILD_TARGET", None)
        suite = self.spawn(
            [fixture / "run_robot_test.sh", "--skip-build", "--classes", "serial"], cwd=fixture,
            env=None if gives_back else dict(self.env, CRANPOSE_HOST_LOCK_MAX_WAIT_SECS="1"),
        )
        self.wait_file(log)
        job = self.start(
            job_mode,
            "import sys, time; from pathlib import Path\n"
            "open(sys.argv[1], 'a').write('job\\n'); print('the job works', flush=True)\n"
            "while not Path(sys.argv[2]).exists(): time.sleep(0.02)",
            log, log if gives_back else ended,
        )
        self.wait_line(job, "the job works" if overlaps else "busy -- waiting")
        arrived.touch()
        output, _ = suite.communicate(timeout=PATIENCE_SECS)
        ended.touch()
        self.assertEqual(suite.returncode, 0 if gives_back else 1, output)
        self.assert_success(job)
        return log.read_text().splitlines(), output

    def test_the_robot_suite_lets_a_job_in_between_two_robots(self):
        between = ["start robot_lock_a", "end robot_lock_a", "job", "start robot_lock_b", "end robot_lock_b"]
        for body, job_mode in (("Instant::now()", "--shared"), ("settle()", "--exclusive")):
            with self.subTest(body=body, job_mode=job_mode):
                order, output = self.run_robot_suite(body, job_mode)
                self.assertEqual(order, between, output)
                shutil.rmtree(self.root / "robot-fixture")
                (self.root / "order").unlink()
                (self.root / "arrived").unlink()

    def test_robots_that_only_wait_run_beside_other_jobs(self):
        order, output = self.run_robot_suite("settle()", overlaps=True)
        self.assertLess(order.index("job"), order.index("end robot_lock_a"), output)
        self.assertLess(order.index("end robot_lock_a"), order.index("start robot_lock_b"), output)

    def test_a_robot_suite_that_waits_for_the_host_does_not_count_as_a_job_that_works(self):
        fixture = self.robot_fixture("Instant::now()", "robot_lock_a")
        robot = fixture / "target/robot/examples/robot"
        robot.parent.mkdir(parents=True)
        started, release = self.root / "robot-started", self.root / "robot-release"
        robot.write_text(f"#!/bin/sh\ntouch '{started}'\nwhile [ ! -e '{release}' ]; do sleep 0.02; done\n")
        robot.chmod(0o755)
        self.env.update(CRANPOSE_HOST_QUIET_GUARD="0", CRANPOSE_ROBOT_KEEP_FAILURE_RESULTS="0")
        for name in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET"):
            self.env.pop(name, None)
        outside = {key: value for key, value in self.env.items() if key != "GITHUB_ACTIONS"}

        def a_job_of_ci_works():
            with open(f"{self.env['CRANPOSE_HOST_LOCK_FILE']}.ci", "w") as mark:
                try:
                    fcntl.flock(mark, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    return True
            return False

        build_release = self.root / "build-release"
        build = self.start("--shared", "import sys, time; from pathlib import Path\nprint('the build works', flush=True)\n"
                           "while not Path(sys.argv[1]).exists(): time.sleep(0.02)", build_release, env=outside)
        self.wait_line(build, "the build works")
        suite = self.spawn([fixture / "run_robot_test.sh", "--skip-build", "--classes", "serial"], cwd=fixture)
        self.wait_line(suite, "waiting for the exclusive")
        self.assertFalse(a_job_of_ci_works(), "The suite slows the build for which it waits")
        # Behind the suite it would hold back the jobs of CI until the suite ends.
        measurement = self.start("--exclusive", "", env=outside)
        self.wait_line(measurement, "waiting behind another measurement")
        build_release.touch()
        self.assert_success(build)
        self.wait_file(started)
        self.assertTrue(a_job_of_ci_works())
        output, _ = measurement.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(measurement.returncode, 75, output)
        release.touch()
        self.assert_success(suite)

    def test_a_robot_suite_that_cannot_take_the_host_back_fails(self):
        order, output = self.run_robot_suite("Instant::now()", gives_back=False)
        self.assertNotIn("start robot_lock_b", order, output)

    def test_python_measurement_blocks_wrapper(self):
        entered = self.root / "entered"
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            child = self.start("--shared", TOUCH, entered)
            self.wait_line(child, "waiting for the shared lock")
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
                output, _ = child.communicate(timeout=PATIENCE_SECS)
                self.assertEqual(child.returncode, expected, output)
                self.assert_lock_free()

    def test_cancelled_process_group_releases_lock(self):
        child, _ = self.holder("--exclusive")
        os.killpg(child.pid, signal.SIGTERM)
        child.wait(timeout=PATIENCE_SECS)
        self.assert_lock_free()

    def test_nested_covered_commands_keep_outer_lock(self):
        for outer, inner in (("--shared", "--shared"), ("--exclusive", "--shared"), ("--exclusive", "--exclusive")):
            with self.subTest(outer=outer, inner=inner):
                child = self.start(
                    outer,
                    "import subprocess,sys; raise SystemExit(subprocess.call("
                    "[sys.argv[1],sys.argv[2],sys.executable,'-c','raise SystemExit(37)']))",
                    WRAPPER, inner,
                )
                output, _ = child.communicate(timeout=PATIENCE_SECS)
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
        output, _ = child.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(child.returncode, 0, output)

    def test_missing_backends_refuse_to_run_command(self):
        (self.bin / "python3").unlink()
        entered = self.root / "unprotected"
        child = self.start("--shared", TOUCH, entered)
        output, _ = child.communicate(timeout=PATIENCE_SECS)
        self.assertNotEqual(child.returncode, 0, output)
        self.assertFalse(entered.exists())

    def test_exclusive_timeout_does_not_run_command(self):
        self.env["CRANPOSE_HOST_LOCK_MAX_WAIT_SECS"] = "1"
        entered = self.root / "timed-out"
        with open(self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_SH)
            child = self.start("--exclusive", TOUCH, entered)
            output, _ = child.communicate(timeout=PATIENCE_SECS)
            self.assertNotEqual(child.returncode, 0, output)
        self.assertFalse(entered.exists())

    def faulty_backend(self, fault):
        backend = self.bin / "flock"
        backend.write_text(
            f"#!{sys.executable}\n"
            "import os,sys\n"
            "fault=os.environ['LOCK_TEST_FAULT']\n"
            "if fault == 'all' or (fault != 'none' and '-s' in sys.argv):\n"
            "    raise SystemExit(1 if fault == 'wait' and '-n' in sys.argv else 73)\n"
            f"os.execv(sys.executable, [sys.executable, {HOST_FLOCK.__file__!r}, *sys.argv[1:]])\n"
        )
        backend.chmod(0o755)
        self.env["LOCK_TEST_FAULT"] = fault

    def test_backend_errors_do_not_run_unprotected_commands(self):
        for fault in ("all", "shared", "wait"):
            with self.subTest(fault=fault):
                self.faulty_backend(fault)
                entered = self.root / fault
                child = self.start("--shared", TOUCH, entered)
                output, _ = child.communicate(timeout=PATIENCE_SECS)
                self.assertNotEqual(child.returncode, 0, output)
                self.assertFalse(entered.exists(), output)

    def test_robot_build_stops_when_backend_fails(self):
        fixture = self.robot_fixture("", "robot_lock_fixture")
        called = self.root / "cargo-called"
        cargo = self.bin / "cargo"
        cargo.write_text(f"#!/bin/sh\n: > '{called}'\nexit 79\n")
        cargo.chmod(0o755)
        self.env["CRANPOSE_ROBOT_PARALLEL"] = "1"
        for fault in ("none", "all", "shared"):
            with self.subTest(fault=fault):
                self.faulty_backend(fault)
                called.unlink(missing_ok=True)
                build = self.spawn([fixture / "run_robot_test.sh", "--build-only"], cwd=fixture)
                output, _ = build.communicate(timeout=PATIENCE_SECS)
                self.assertNotEqual(build.returncode, 0, output)
                self.assertEqual(called.exists(), fault == "none", output)

    def test_python_exclusive_lock_blocks_and_releases_shared_wrapper(self):
        entered = self.root / "entered-via-context"
        with patch.dict(os.environ, self.env, clear=True):
            with HOST_FLOCK.exclusive_lock(max_wait_seconds=2):
                self.assertEqual(os.environ.get("CRANPOSE_HOST_LOCK_HELD"), "exclusive")
                child = self.start("--shared", TOUCH, entered)
                self.wait_line(child, "waiting for the shared lock")
                self.assertFalse(entered.exists(), "Build overlapped Python exclusive_lock")
                with HOST_FLOCK.exclusive_lock(max_wait_seconds=0.1):
                    pass
            self.assertNotIn("CRANPOSE_HOST_LOCK_HELD", os.environ)
            self.assert_success(child)
        self.assertTrue(entered.exists())

    def test_python_shared_lock_runs_beside_builds_and_waits_for_a_measurement(self):
        build, release = self.holder("--shared")
        with patch.dict(os.environ, self.env, clear=True):
            try:
                with HOST_FLOCK.shared_lock(max_wait_seconds=2):
                    self.assertEqual(os.environ.get("CRANPOSE_HOST_LOCK_HELD"), "shared")
                    with HOST_FLOCK.shared_lock(max_wait_seconds=0.1):
                        pass
                self.assertNotIn("CRANPOSE_HOST_LOCK_HELD", os.environ)
            finally:
                release.touch()
                self.assert_success(build)
            measurement, release = self.holder("--exclusive")
            try:
                with self.assertRaises(TimeoutError):
                    with HOST_FLOCK.shared_lock(max_wait_seconds=0.2):
                        pass
            finally:
                release.touch()
                self.assert_success(measurement)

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
        holder, release = self.holder("--exclusive")
        spent_file = self.root / "work-secs"
        self.set_budget_env(NEVER_SECS, spent_file)
        child = self.start("--shared", "import time; time.sleep(0.5)")
        self.wait_line(child, "waiting for the shared lock")
        time.sleep(1)
        released = time.monotonic()
        release.touch()
        self.assert_success(holder)
        self.assert_success(child)
        spent = float(spent_file.read_text())
        self.assertGreaterEqual(spent, 0.4)
        self.assertLess(spent, time.monotonic() - released, "Lock wait leaked into the work budget")

    def test_work_budget_kills_runaway_command_and_releases_lock(self):
        self.set_budget_env(0.6, self.root / "work-kill")
        self.env["CRANPOSE_HOST_STOP_GRACE_SECS"] = "1"
        child = self.start("--exclusive", f"import time; time.sleep({NEVER_SECS})")
        output, _ = child.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(child.returncode, 124, output)
        self.assert_lock_free()

    def test_work_budget_accumulates_across_steps(self):
        runner_temp = self.root / "runner-temp"
        runner_temp.mkdir()
        self.env.update(RUNNER_TEMP=str(runner_temp), CRANPOSE_HOST_WORK_BUDGET_SECS=str(NEVER_SECS))
        for least in (0.5, 1.0):
            self.assert_success(self.start("--shared", "import time; time.sleep(0.5)"))
            self.assertGreaterEqual(float((runner_temp / "cranpose-host-work-secs").read_text()), least)
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "1"
        last = self.start("--shared", "print('should not run')")
        output, _ = last.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(last.returncode, 124, output)
        self.assertNotIn("should not run", output)

    def test_an_overloaded_host_stretches_the_work_budget(self):
        # Any load is over this limit, so a second counts as almost nothing.
        self.env["CRANPOSE_HOST_FULL_SPEED_LOAD_PER_CPU"] = "0.00001"
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "0.5"
        self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(self.root / "work-stretched")
        child = self.start("--shared", "import time; time.sleep(1.5)")
        output, _ = child.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(child.returncode, 0, output)
        self.assertIn("overloaded host", output)
        self.assertLess(float((self.root / "work-stretched").read_text()), 0.3)

    def test_a_job_that_loads_the_host_itself_does_not_stretch_its_work_budget(self):
        self.env["CRANPOSE_HOST_FULL_SPEED_LOAD_PER_CPU"] = "0.00001"
        self.env["CRANPOSE_HOST_STOP_GRACE_SECS"] = "1"
        self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = "0.5"
        child = self.start(
            "--shared",
            "import os, subprocess, sys\n"
            "spin = [sys.executable, '-c', 'while True: pass']\n"
            "jobs = [subprocess.Popen(spin) for _ in range((os.cpu_count() + 1) // 2)]\n"
            "for job in jobs: job.wait()",
        )
        output, _ = child.communicate(timeout=PATIENCE_SECS)
        self.assertEqual(child.returncode, 124, output)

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
            f"deadline = time.monotonic() + {PATIENCE_SECS}\n"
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
            deadline = time.monotonic() + PATIENCE_SECS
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
                mode, launcher_code, daemon_script, ready, stop, pid_file,
                self.env["CRANPOSE_HOST_LOCK_FILE"], self.env["CRANPOSE_HOST_LOCK_TURNSTILE_FILE"], leaked_file,
            )
            output, _ = child.communicate(timeout=PATIENCE_SECS)
            self.assertEqual(child.returncode, 0, output)
            daemon_pid = int(pid_file.read_text().strip())
            os.kill(daemon_pid, 0)
            for key in ("CRANPOSE_HOST_LOCK_FILE", "CRANPOSE_HOST_LOCK_TURNSTILE_FILE"):
                self.assert_lock_free(self.env[key])
            leaked = leaked_file.read_text().strip()
            self.assertEqual(leaked, "", f"detached daemon inherited lock fd(s): {leaked}")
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
            f"    for _ in range({PATIENCE_SECS * 50}):\n"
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

    def grandchild_signal_scripts(self, ignore=False, ignore_launcher=False):
        if ignore:
            worker_code = (
                "import os, signal, sys, time; from pathlib import Path\n"
                "signal.signal(int(sys.argv[5]), signal.SIG_IGN)\n"
                "Path(sys.argv[1]).write_text(f'{os.getpid()} {os.getpgrp()}')\n"
                "Path(sys.argv[4]).touch()\n"
                "while True: time.sleep(0.1)\n"
            )
        else:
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
        action = "SIG_IGN" if ignore_launcher else "SIG_DFL"
        launcher_code = (
            "import signal, subprocess, sys; from pathlib import Path\n"
            "att, wpid, wcode, got, rel, done, rdy, signum = sys.argv[1:9]\n"
            "p = Path(att); p.write_text((p.read_text() if p.exists() else '') + 'x')\n"
            "proc = subprocess.Popen([sys.executable, '-c', wcode, got, rel, done, rdy, signum])\n"
            "Path(wpid).write_text(str(proc.pid))\n"
            f"signal.signal(int(signum), signal.{action})\n"
            "raise SystemExit(proc.wait())\n"
        )
        return worker_code, launcher_code

    def set_budget_env(self, budget_secs, budget_file):
        saved = (
            self.env.pop("CRANPOSE_HOST_WORK_BUDGET_SECS", None),
            self.env.pop("CRANPOSE_HOST_WORK_BUDGET_FILE", None),
        )
        if budget_secs is not None:
            self.env["CRANPOSE_HOST_WORK_BUDGET_SECS"] = str(budget_secs)
            self.env["CRANPOSE_HOST_WORK_BUDGET_FILE"] = str(budget_file)

        def restore():
            for key, val in zip(
                ("CRANPOSE_HOST_WORK_BUDGET_SECS", "CRANPOSE_HOST_WORK_BUDGET_FILE"), saved
            ):
                if val is None:
                    self.env.pop(key, None)
                else:
                    self.env[key] = val

        return restore

    @staticmethod
    def kill_pid_file(pid_file):
        if pid_file.exists():
            try:
                os.kill(int(pid_file.read_text().strip()), signal.SIGKILL)
            except (ProcessLookupError, ValueError):
                pass

    def assert_lock_free(self, lock_path=None):
        with open(lock_path or self.env["CRANPOSE_HOST_LOCK_FILE"], "a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def assert_lock_held(self, lock_path=None):
        with self.assertRaises(BlockingIOError):
            self.assert_lock_free(lock_path)

    def start_queued_exclusive(self, marker):
        """An exclusive command that waits for the lock now."""
        env = dict(self.env, CRANPOSE_USE_SCCACHE="0")
        for key in ("RUSTC_WRAPPER", "CRANPOSE_HOST_WORK_BUDGET_SECS", "CRANPOSE_HOST_WORK_BUDGET_FILE"):
            env.pop(key, None)
        queued = self.start("--exclusive", TOUCH, marker, env=env)
        self.wait_line(queued, "waiting for the exclusive lock")
        return queued

    def assert_cancel_holds_lock_until_work_exits(
        self, label, recovery, sig=signal.SIGTERM, budget_secs=None
    ):
        ready, got_sig, release, cleaned, attempts, worker_pid_file, queued_entered = (
            self.root / f"cancel-{name}-{label}"
            for name in ("ready", "sig", "release", "cleaned", "attempts", "wpid", "queued")
        )
        worker_code, launcher_code = self.grandchild_signal_scripts()
        restore = self.set_budget_env(budget_secs, self.root / f"budget-{label}")
        try:
            wrapper = self.start(
                "--shared", launcher_code, attempts, worker_pid_file,
                worker_code, got_sig, release, cleaned, ready, int(sig),
            )
            self.wait_file(ready)
            if recovery is not None:
                recovery.touch()
                time.sleep(0.1)
            os.kill(wrapper.pid, sig)
            self.wait_file(got_sig)
            self.assertIsNone(wrapper.poll(), "wrapper exited while foreground grandchild was still stopping")
            self.assert_lock_held()
            queued = self.start_queued_exclusive(queued_entered)
            self.assertFalse(queued_entered.exists(), "queued exclusive job started while cancelled work ran")
            release.touch()
            out, _ = wrapper.communicate(timeout=PATIENCE_SECS)
            self.assertEqual(wrapper.returncode, 128 + int(sig), out)
            self.assertTrue(cleaned.exists(), "grandchild did not finish before wrapper released lock")
            self.assertEqual(attempts.read_text(), "x", "cancelled command triggered sccache recovery rerun")
            self.assert_success(queued)
            self.assertTrue(queued_entered.exists())
        finally:
            release.touch()
            self.kill_pid_file(worker_pid_file)
            restore()

    def test_daemon_does_not_keep_lock(self):
        for label, real_flock in self.available_backends():
            self.select_backend(real_flock)
            for mode in ("--shared", "--exclusive"):
                with self.subTest(backend=label, mode=mode, budget=False):
                    self.assert_detached_daemon_does_not_keep_lock(label, mode)
        self.select_backend(None)
        self.set_budget_env(NEVER_SECS, self.root / "daemon-budget")
        with self.subTest(backend="py", mode="--shared", budget=True):
            self.assert_detached_daemon_does_not_keep_lock("py-budget", "--shared")

    def test_sccache_recovery_active_exits_and_leaks_no_lock(self):
        self.enable_fake_sccache()
        for label, real_flock in self.available_backends():
            self.select_backend(real_flock)
            with self.subTest(backend=label):
                self.assert_detached_daemon_does_not_keep_lock(f"scc-{label}", "--shared")
                fail_child = self.start("--shared", "raise SystemExit(19)")
                fail_out, _ = fail_child.communicate(timeout=PATIENCE_SECS)
                self.assertEqual(fail_child.returncode, 19, fail_out)

    def assert_cancels_hold_the_lock(self, backend, recovery):
        for budget in (None, NEVER_SECS):
            for sig in (signal.SIGTERM, signal.SIGINT):
                tag = f"{backend}-{sig.name}-b{budget or 0}"
                self.select_backend(dict(self.available_backends())[backend])
                server_stop = self.enable_fake_sccache(tag) if recovery else None
                with self.subTest(sig=sig.name, budget=budget):
                    self.assert_cancel_holds_lock_until_work_exits(tag, server_stop, sig=sig, budget_secs=budget)

    def test_cancel_forwards_to_process_group_and_holds_lock_until_work_exits(self):
        self.assert_cancels_hold_the_lock("py", recovery=False)

    def test_cancel_holds_the_lock_with_sccache_recovery(self):
        self.assert_cancels_hold_the_lock("py", recovery=True)

    @unittest.skipUnless(shutil.which("flock"), "needs flock(1)")
    def test_cancel_holds_the_lock_of_flock(self):
        self.assert_cancels_hold_the_lock("flock", recovery=False)

    @unittest.skipUnless(shutil.which("flock"), "needs flock(1)")
    def test_cancel_holds_the_lock_of_flock_with_sccache_recovery(self):
        self.assert_cancels_hold_the_lock("flock", recovery=True)

    def test_work_budget_timeout_holds_lock_until_grandchild_exits(self):
        ready, got_term, release, cleaned, attempts, worker_pid_file = (
            self.root / f"to-{name}" for name in ("ready", "term", "release", "cleaned", "attempts", "wpid")
        )
        worker_code, launcher_code = self.grandchild_signal_scripts()
        restore = self.set_budget_env(SHORT_BUDGET_SECS, self.root / "to-budget")
        try:
            wrapper = self.start(
                "--exclusive", launcher_code, attempts, worker_pid_file,
                worker_code, got_term, release, cleaned, ready, int(signal.SIGTERM),
            )
            self.wait_file(ready)
            self.wait_file(got_term)
            self.assertIsNone(wrapper.poll(), "wrapper exited after timeout while grandchild still ran")
            self.assert_lock_held()
            release.touch()
            out, _ = wrapper.communicate(timeout=PATIENCE_SECS)
            self.assertEqual(wrapper.returncode, 124, out)
            self.assertTrue(cleaned.exists())
            self.assert_lock_free()
        finally:
            release.touch()
            self.kill_pid_file(worker_pid_file)
            restore()

    @staticmethod
    def pid_is_live(pid: int) -> bool:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return False
        except PermissionError:
            return True
        ps_bin = "/bin/ps" if os.path.exists("/bin/ps") else "ps"
        stat = subprocess.run([ps_bin, "-p", str(pid), "-o", "stat="], capture_output=True, text=True, check=False).stdout.strip()
        return bool(stat) and not stat.startswith(("Z", "X", "x"))

    def assert_unresponsive_grandchild_escalates(self, tag, sig, budget, grace, at_least, after_timeout=False):
        """Work that ignores `sig`, or the end of the budget without one, dies by SIGKILL.

        It lives for `at_least` seconds. A wrapper that missed the limit under test
        would wait for the other one, which is NEVER_SECS.
        """
        ready, info, unused, attempts, worker_pid_file, queued_entered, budget_file = (
            self.root / f"ign-{name}-{tag}"
            for name in ("ready", "info", "unused", "attempts", "wpid", "queued", "budget")
        )
        worker_code, launcher_code = self.grandchild_signal_scripts(ignore=True, ignore_launcher=budget is None)
        self.env["CRANPOSE_HOST_STOP_GRACE_SECS"] = str(grace)
        restore = self.set_budget_env(budget, budget_file)
        try:
            started = time.monotonic()
            wrapper = self.start(
                "--shared", launcher_code, attempts, worker_pid_file,
                worker_code, info, unused, unused, ready, int(sig or signal.SIGTERM),
            )
            self.wait_file(ready)
            # The worker can be ready before the launcher has written its pid.
            self.wait_until(lambda: worker_pid_file.exists() and worker_pid_file.read_text())
            worker_pid = int(worker_pid_file.read_text().strip())
            self.assert_lock_held()
            queued = self.start_queued_exclusive(queued_entered)
            if after_timeout:
                self.wait_line(wrapper, "terminating step")
            self.assertFalse(queued_entered.exists(), "queued job started before SIGKILL stopped work")
            if sig is not None:
                os.kill(wrapper.pid, sig)
            out, _ = wrapper.communicate(timeout=PATIENCE_SECS)
            self.assertGreaterEqual(time.monotonic() - started, at_least, out)
            self.assertEqual(wrapper.returncode, 128 + int(sig) if sig is not None else 124, out)
            self.assertFalse(self.pid_is_live(worker_pid), "wrapper released lock while grandchild stayed live")
            self.assert_success(queued)
            self.assertTrue(queued_entered.exists())
            if budget is not None:
                self.assertGreaterEqual(float(budget_file.read_text()), at_least - 0.2)
        finally:
            self.kill_pid_file(worker_pid_file)
            restore()

    def test_cancelled_work_that_ignores_the_signal_ends_with_the_budget(self):
        for sig in (signal.SIGTERM, signal.SIGINT):
            with self.subTest(sig=sig.name):
                self.assert_unresponsive_grandchild_escalates(
                    sig.name, sig, SHORT_BUDGET_SECS, NEVER_SECS, at_least=SHORT_BUDGET_SECS
                )

    def test_a_cancel_ends_the_grace_of_a_timeout(self):
        self.assert_unresponsive_grandchild_escalates(
            "timeout", signal.SIGTERM, SHORT_BUDGET_SECS, NEVER_SECS, at_least=SHORT_BUDGET_SECS, after_timeout=True
        )

    def test_cancelled_work_that_ignores_the_signal_ends_with_the_grace(self):
        for budget in (None, NEVER_SECS):
            with self.subTest(budget=budget):
                # The wrapper counts the grace in whole seconds.
                self.assert_unresponsive_grandchild_escalates(
                    f"grace-{budget}", signal.SIGTERM, budget, grace=2, at_least=1
                )

    def test_work_that_ignores_the_end_of_its_budget_gets_the_grace(self):
        self.assert_unresponsive_grandchild_escalates(
            "budget", None, SHORT_BUDGET_SECS, grace=1, at_least=SHORT_BUDGET_SECS + 1
        )

    def test_cancel_before_wait_drains_and_releases_lock(self):
        worker_code, launcher_code = self.grandchild_signal_scripts(ignore=True, ignore_launcher=True)
        self.env["CRANPOSE_HOST_STOP_GRACE_SECS"] = "2"
        runs = []
        try:
            for tag, pattern in (("before-child-pid", "child_pid=\\$!"), ("before-wait", "wait\\ *")):
                stopped, ready, info, unused, attempts, wpid = (
                    self.root / f"race-{tag}-{n}" for n in ("stop", "ready", "info", "u", "att", "wpid")
                )
                hook = self.root / f"hook-{tag}.sh"
                hook.write_text(
                    "unset BASH_ENV\n"
                    f"trap 'if [[ \"$BASH_COMMAND\" == {pattern} ]]; then trap - DEBUG; : > \"{stopped}\"; kill -STOP $$; fi' DEBUG\n"
                )
                wrapper = self.start(
                    "--shared", launcher_code, attempts, wpid,
                    worker_code, info, unused, unused, ready, int(signal.SIGTERM),
                    env=dict(self.env, BASH_ENV=str(hook)),
                )
                runs.append((tag, wrapper, stopped, ready, wpid))
            for _, _, stopped, ready, _ in runs:
                self.wait_file(stopped)
                self.wait_file(ready)
            queued_entered = self.root / "race-queued"
            queued = self.start_queued_exclusive(queued_entered)
            for _, wrapper, _, _, _ in runs:
                os.kill(wrapper.pid, signal.SIGTERM)
                os.kill(wrapper.pid, signal.SIGCONT)
            for tag, wrapper, _, _, wpid in runs:
                with self.subTest(point=tag):
                    out, _ = wrapper.communicate(timeout=PATIENCE_SECS)
                    self.assertEqual(wrapper.returncode, 143, out)
                    self.assertFalse(self.pid_is_live(int(wpid.read_text().strip())), f"{tag} leaked worker")
            self.assert_success(queued)
            self.assertTrue(queued_entered.exists())
        finally:
            for _, wrapper, _, _, wpid in runs:
                if wrapper.poll() is None:
                    try:
                        os.kill(wrapper.pid, signal.SIGCONT)
                    except ProcessLookupError:
                        pass
                self.kill_pid_file(wpid)

    def test_hanging_ps_probe_cannot_stretch_cleanup_bound(self):
        ps_log, fake_ps = self.root / "hanging-ps.log", self.bin / "ps"
        fake_ps.write_text(
            f"#!{sys.executable}\nimport os, signal, time\nsignal.signal(signal.SIGTERM, signal.SIG_IGN)\n"
            f"open({str(ps_log)!r}, 'a').write(f'{{os.getpid()}} {{os.getpgrp()}}\\n')\ntime.sleep({NEVER_SECS})\n"
        )
        fake_ps.chmod(0o755)
        try:
            self.assert_unresponsive_grandchild_escalates(
                "hang-ps", signal.SIGTERM, SHORT_BUDGET_SECS, NEVER_SECS, at_least=SHORT_BUDGET_SECS
            )
            rows = [tuple(map(int, line.split())) for line in ps_log.read_text().splitlines() if line.strip()]
            self.assertTrue(rows, "expected hanging ps probe to run")
            for pid, pgid in rows:
                self.assertEqual(pid, pgid, "probe did not run in its own session")
                end = time.monotonic() + PATIENCE_SECS
                while self.pid_is_live(pid) and time.monotonic() < end:
                    time.sleep(0.02)
                self.assertFalse(self.pid_is_live(pid), "overrunning ps probe was not SIGKILLed")
        finally:
            fake_ps.unlink(missing_ok=True)
            for line in (ps_log.read_text().splitlines() if ps_log.exists() else ()):
                try:
                    os.kill(int(line.split()[0]), signal.SIGKILL)
                except (ProcessLookupError, ValueError, IndexError):
                    pass

    def run_subreaper_cancel(self, tag, fake_ps_body=None):
        if not sys.platform.startswith("linux"):
            self.skipTest("subreaper zombie check requires Linux PR_SET_CHILD_SUBREAPER")
        worker_code, launcher_code = self.grandchild_signal_scripts(ignore=True)
        ready, info, unused, attempts, wpid_file, budget_file = (
            self.root / f"{tag}-{name}" for name in ("ready", "info", "unused", "attempts", "wpid", "budget")
        )
        fake_ps = self.bin / "ps"
        restore = self.set_budget_env(SHORT_BUDGET_SECS, budget_file)
        subreaper_code = (
            "import ctypes, os, signal, subprocess, sys, time; from pathlib import Path\n"
            "assert ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) == 0\n"
            "wrap, lcode, wcode, att, wpid_f, info_f, unused_f, rdy_f = sys.argv[1:9]\n"
            "proc = subprocess.Popen([wrap, '--shared', sys.executable, '-c', lcode, att, wpid_f, "
            "wcode, info_f, unused_f, unused_f, rdy_f, str(int(signal.SIGTERM))], "
            "stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)\n"
            "while not Path(rdy_f).exists(): time.sleep(0.02)\n"
            "wpid, wpgid = map(int, Path(info_f).read_text().split())\n"
            "os.kill(proc.pid, signal.SIGTERM)\n"
            "out, _ = proc.communicate()\n"
            "os.killpg(wpgid, 0); os.waitpid(wpid, 0)\n"
            "assert proc.returncode == 143, (proc.returncode, out)\n"
            "sys.stdout.write(out)\n"
        )
        try:
            if fake_ps_body is not None:
                fake_ps.write_text(fake_ps_body.format(py=sys.executable, info=str(info)))
                fake_ps.chmod(0o755)
            subreaper = self.spawn([
                sys.executable, "-c", subreaper_code, WRAPPER,
                launcher_code, worker_code, attempts, wpid_file, info, unused, ready,
            ])
            output, _ = subreaper.communicate(timeout=PATIENCE_SECS)
            self.assertEqual(subreaper.returncode, 0, output)
            self.assert_lock_free()
            return output, info.read_text().split()
        finally:
            fake_ps.unlink(missing_ok=True)
            restore()

    def test_a_zombie_does_not_keep_the_lock(self):
        out, _ = self.run_subreaper_cancel("zombie")
        self.assertNotIn("survived SIGKILL", out)

    def test_a_process_that_survives_sigkill_is_logged_and_does_not_keep_the_lock(self):
        fake_ps = (
            "#!{py}\nfrom pathlib import Path\n"
            "p = Path({info!r})\n"
            "if p.exists():\n"
            "    wpid, wpgid = p.read_text().split()\n"
            "    print(f'{{wpgid}} {{wpid}} D stuck-io')\n"
        )
        out, (wpid, wpgid) = self.run_subreaper_cancel("survivor", fake_ps_body=fake_ps)
        self.assertIn(f"process group {wpgid} survived SIGKILL after 5s ({wpid}(stuck-io)); releasing lock", out)

    def test_linux_self_hosted_heavy_steps_take_host_lock(self):
        import re

        workflows = WRAPPER.parents[2] / ".github" / "workflows"
        heavy_markers = ("just ", "cargo ", "provision_toolchain.sh", "build_apps.sh", "vulkan_sync.sh")
        self_locking_markers = (
            "with_host_lock.sh", "run_robot_test.sh", "just robot-linux",
            "just robot-accessibility-linux", "just perf-linux-measure", "just perf-esp32",
            "just steady-ledger",
        )
        # They read a built bundle for about a second.
        light = ("just web-size-budget", "just wasm-feature-floor")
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
                    for tag in (
                        "cranpose-heavy", "cranpose-linux", "self-hosted, Linux",
                        "display-samarch1", "device-es3c35p", "device-e32r35t", "cranpose-wasm",
                    )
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
                    work = re.sub("|".join(light), "", step_body)
                    if not step_locked and any(marker in work for marker in heavy_markers):
                        unlocked.append(f"{path.name}:{job}:{step_name}")
        self.assertEqual(unlocked, [], f"Heavy Linux self-hosted steps missing host lock: {unlocked}")


def run_side_by_side():
    """Runs each test in a process of its own: most of a test is a wait."""
    tests = unittest.defaultTestLoader.getTestCaseNames(HostLockProcesses)
    commands = "\n".join(shlex.join([sys.executable, __file__, f"HostLockProcesses.{test}"]) for test in tests)
    return subprocess.run(
        [sys.executable, WRAPPER.parent / "in_parallel.py", "--jobs", "16"], input=commands, text=True, check=False
    ).returncode


if __name__ == "__main__":
    if len(sys.argv) > 1:
        unittest.main()
    sys.exit(run_side_by_side())
