"""End-to-end process-group and temp-dir cleanup tests for `desktop.py`,
`linux.py`, and `run_cleanup.py`."""

import json
import os
from pathlib import Path
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))

import run_cleanup


def pid_alive(pid):
    return run_cleanup._pid_alive(pid)


def wait_until(predicate, timeout_s=10.0, interval_s=0.05):
    deadline = time.monotonic() + timeout_s
    while True:
        if predicate():
            return True
        if time.monotonic() >= deadline:
            return False
        time.sleep(interval_s)


def make_executable(path, content):
    path.write_text(content)
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


class HarnessSignalCleanupTest(unittest.TestCase):
    """Starts real child processes that run `desktop.main()` and `linux.main()`
    against a subject that spawns a grandchild, interrupts the harness with
    SIGTERM / SIGINT, and verifies the subject, grandchild, helpers and stage
    directory are all gone."""

    def _write_subject(self, root, marker):
        return make_executable(
            root / 'fake_subject.py',
            f'#!{sys.executable}\n'
            'import json, os, subprocess, sys, time\n'
            'grandchild = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])\n'
            'stage = os.environ.get("PERF_FONTS", "")\n'
            'if stage:\n'
            '    stage = os.path.dirname(stage)\n'
            f'with open({str(marker)!r}, "w") as out:\n'
            '    json.dump({"pid": os.getpid(), "pgid": os.getpgrp(), '
            '"grandchild": grandchild.pid, "stage": stage}, out)\n'
            'print("PERF first_frame", flush=True)\n'
            'time.sleep(60)\n',
        )

    def _run_desktop_and_signal(self, sent_signal):
        with tempfile.TemporaryDirectory(prefix='test-desktop-sig-') as tmp:
            root = Path(tmp)
            marker = root / 'started.json'
            subject = self._write_subject(root, marker)
            driver = root / 'run_desktop.py'
            driver.write_text(
                'import contextlib\n'
                'import sys\n'
                'from pathlib import Path\n'
                'from unittest.mock import patch\n'
                f'sys.path.insert(0, {str(HERE)!r})\n'
                'import desktop\n'
                'import time\n'
                'def wait_forever(pid, out, *arguments):\n'
                '    time.sleep(60)\n'
                f'argv = ["desktop.py", "--output", {str(root / "out")!r}, "--apps", "fyne", '
                '"--rounds", "1", "--run", "60", "--no-host-lock"]\n'
                'with patch.object(sys, "argv", argv), \\\n'
                f'        patch.dict(desktop.APPS, {{"fyne": [{str(subject)!r}]}}), \\\n'
                '        patch.object(desktop, "current_framecount", lambda: None), \\\n'
                '        patch.object(desktop, "wait_for_program_checks", lambda *_: 0.0), \\\n'
                '        patch.object(desktop, "clear_app_state", lambda *_: None), \\\n'
                f'        patch.object(desktop, "fresh_install", lambda _n, _s, _l: {str(subject)!r}), \\\n'
                '        patch.object(desktop, "observe_display", lambda *_: ({}, [])), \\\n'
                '        patch.object(desktop, "covered_display", contextlib.nullcontext), \\\n'
                '        patch.object(desktop, "quiet_idle", lambda *_: (0.1, 0.0)), \\\n'
                '        patch.object(desktop, "processes", lambda: {}), \\\n'
                '        patch.object(desktop, "Clocks", lambda: type("C", (), {"stop": lambda self: ({}, [])})()), \\\n'
                '        patch.object(desktop, "Usage", lambda *_: type("U", (), {"stop": lambda self: []})()), \\\n'
                '        patch.object(desktop, "framecount", wait_forever):\n'
                '    desktop.main()\n'
            )
            env = {**os.environ, 'TMPDIR': str(root)}
            proc = subprocess.Popen([sys.executable, str(driver)], env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                self.assertTrue(wait_until(marker.exists, timeout_s=10.0),
                                f'subject never started; output={proc.stdout.read() if proc.poll() is not None else ""}')
                info = json.loads(marker.read_text())
                stage = Path(info['stage'])
                self.assertTrue(stage.name.startswith('gauntlet-'))
                self.assertTrue(stage.is_dir())
                self.assertEqual(info['pgid'], info['pid'], 'subject must lead its own process group')
                self.assertNotEqual(info['pgid'], proc.pid)
                self.assertTrue(pid_alive(info['pid']))
                self.assertTrue(pid_alive(info['grandchild']))

                proc.send_signal(sent_signal)
                proc.wait(timeout=10)

                self.assertTrue(wait_until(lambda: not pid_alive(info['pid']), timeout_s=5.0),
                                f'subject {info["pid"]} survived {sent_signal.name}')
                self.assertTrue(wait_until(lambda: not pid_alive(info['grandchild']), timeout_s=5.0),
                                f'grandchild {info["grandchild"]} survived {sent_signal.name}')
                self.assertFalse(stage.exists(), f'stage dir {stage} survived {sent_signal.name}')
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)
                if proc.stdout is not None:
                    proc.stdout.close()

    def test_desktop_sigterm_kills_subject_group_and_removes_stage_dir(self):
        self._run_desktop_and_signal(signal.SIGTERM)

    def test_desktop_sigint_kills_subject_group_and_removes_stage_dir(self):
        self._run_desktop_and_signal(signal.SIGINT)

    def test_linux_sigterm_kills_subject_group_presentwatch_and_removes_stage_dir(self):
        with tempfile.TemporaryDirectory(prefix='test-linux-sig-') as tmp:
            root = Path(tmp)
            bin_dir = root / 'bin'
            bin_dir.mkdir()
            make_executable(bin_dir / 'mangohud', '#!/bin/sh\nexec "$@"\n')
            marker = root / 'started.json'
            watch_marker = root / 'watch.json'
            subject = self._write_subject(root, marker)
            watch_prog = make_executable(
                root / 'fake_presentwatch.py',
                f'#!{sys.executable}\n'
                'import json, os, time\n'
                f'with open({str(watch_marker)!r}, "w") as out:\n'
                '    json.dump({"pid": os.getpid(), "pgid": os.getpgrp()}, out)\n'
                'print("ready", flush=True)\n'
                'time.sleep(60)\n',
            )
            driver = root / 'run_linux.py'
            driver.write_text(
                'import sys, threading\n'
                'from unittest.mock import patch\n'
                f'sys.path.insert(0, {str(HERE)!r})\n'
                'import linux\n'
                'class StubCreated:\n'
                '    def __init__(self, _folder): self.at = None\n'
                '    def close(self): pass\n'
                'class StubControl:\n'
                '    def __init__(self, _app):\n'
                '        self.stopped = threading.Event()\n'
                '        self.thread = threading.Thread(target=lambda: None)\n'
                '        self.socket = None\n'
                '    def finish(self): pass\n'
                f'argv = ["linux.py", "--output", {str(root / "out")!r}, "--apps", "fyne", '
                '"--presents", "vsync", "--rounds", "1", "--run", "60", "--no-host-lock"]\n'
                'with patch.object(sys, "argv", argv), \\\n'
                f'        patch.dict(linux.APPS, {{"fyne": [{str(subject)!r}]}}), \\\n'
                '        patch.object(linux, "clear_app_state", lambda: None), \\\n'
                '        patch.object(linux, "wake_display", lambda *_: None), \\\n'
                '        patch.object(linux, "xrandr_query", lambda *_: "DP-1 connected primary 1920x1080+0+0\\n   1920x1080     60.00*+\\n"), \\\n'
                '        patch.object(linux, "x_resources", lambda *_: ""), \\\n'
                '        patch.object(linux, "outputs", lambda: {"card0-DP-1": {"status": "connected", "enabled": "enabled", "dpms": "On"}}), \\\n'
                '        patch.object(linux, "quiet_idle", lambda *_: 0.1), \\\n'
                '        patch.object(linux, "Created", StubCreated), \\\n'
                '        patch.object(linux, "Control", StubControl), \\\n'
                f'        patch.object(linux, "build_presentwatch", lambda _stage: {str(watch_prog)!r}), \\\n'
                '        patch.object(linux, "display_server", lambda *_: None), \\\n'
                '        patch.object(linux, "machine_ticks", lambda: (0, 1)), \\\n'
                '        patch.object(linux, "snapshot_processes", lambda: {}):\n'
                '    linux.main()\n'
            )
            env = {**os.environ, 'TMPDIR': str(root), 'PATH': f'{bin_dir}:{os.environ.get("PATH", "")}'}
            proc = subprocess.Popen([sys.executable, str(driver)], env=env,
                                    stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                self.assertTrue(wait_until(lambda: marker.exists() and watch_marker.exists(), timeout_s=10.0),
                                f'linux subject never started; output={proc.stdout.read() if proc.poll() is not None else ""}')
                info = json.loads(marker.read_text())
                watch_info = json.loads(watch_marker.read_text())
                stage = Path(info['stage'])
                self.assertTrue(stage.name.startswith('gauntlet-linux-'))
                self.assertTrue(stage.is_dir())
                self.assertEqual(info['pgid'], info['pid'], 'linux subject must lead its own process group')
                self.assertTrue(pid_alive(info['pid']))
                self.assertTrue(pid_alive(info['grandchild']))
                self.assertTrue(pid_alive(watch_info['pid']))

                proc.send_signal(signal.SIGTERM)
                proc.wait(timeout=10)

                self.assertTrue(wait_until(lambda: not pid_alive(info['pid']), timeout_s=5.0))
                self.assertTrue(wait_until(lambda: not pid_alive(info['grandchild']), timeout_s=5.0))
                self.assertTrue(wait_until(lambda: not pid_alive(watch_info['pid']), timeout_s=5.0))
                self.assertFalse(stage.exists(), f'stage dir {stage} survived SIGTERM')
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)
                if proc.stdout is not None:
                    proc.stdout.close()


class PreviousRunSweepTest(unittest.TestCase):
    """Verifies startup sweeping removes dead locked and legacy `gauntlet-*`
    directories and kills their orphaned process trees while sparing active
    locked runs and unrelated browsers."""

    def test_clean_previous_runs_spares_live_runs_and_unrelated_browsers(self):
        with tempfile.TemporaryDirectory(prefix='test-sweep-') as tmp:
            base = Path(tmp)
            # 1. Dead locked stage dir (owner exited after SIGKILL) + detached orphan referencing it.
            dead_stage = base / 'gauntlet-dead01'
            dead_stage.mkdir()
            (dead_stage / run_cleanup.OWNER_LOCK).write_text('99999999\n')
            (dead_stage / 'blob.bin').write_bytes(b'x' * 128)
            orphan_script = make_executable(
                base / 'orphan_holder.py',
                f'#!{sys.executable}\n'
                'import json, os, subprocess, sys, time\n'
                'child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])\n'
                'with open(sys.argv[1], "w") as out:\n'
                '    json.dump({"pid": os.getpid(), "child": child.pid}, out)\n'
                'time.sleep(60)\n',
            )
            orphan_marker = base / 'orphan.json'
            orphan = subprocess.Popen(
                [sys.executable, str(orphan_script), str(orphan_marker), f'--user-data-dir={dead_stage}/profile'],
                start_new_session=True,
            )
            # 2. Legacy stage dir (no .owner.lock) + orphaned chrome whose dir is already gone.
            legacy_stage = base / 'gauntlet-legacy01'
            legacy_stage.mkdir()
            gone_profile_orphan = subprocess.Popen(
                [sys.executable, '-c', 'import time; time.sleep(60)',
                 f'--user-data-dir={base}/gauntlet-gone99/chrome-profile-web'],
                start_new_session=True,
            )
            # 3. Unrelated browser (must never be killed!).
            unrelated = subprocess.Popen(
                [sys.executable, '-c', 'import time; time.sleep(60)', '--user-data-dir=/tmp/unrelated-user-chrome'],
                start_new_session=True,
            )
            # 4. Concurrent live run holding its StageDir lock + its own child referencing that live stage.
            live_marker = base / 'live.json'
            live_runner = subprocess.Popen(
                [
                    sys.executable, '-c',
                    f'import json, os, subprocess, sys, time; sys.path.insert(0, {str(HERE)!r}); '
                    'import run_cleanup\n'
                    f'with run_cleanup.StageDir("gauntlet-", base_dir={str(base)!r}) as stage:\n'
                    '    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)", str(stage)], '
                    'start_new_session=True)\n'
                    f'    open({str(live_marker)!r}, "w").write(json.dumps({{"stage": str(stage), "child": child.pid}}))\n'
                    '    try:\n'
                    '        time.sleep(60)\n'
                    '    finally:\n'
                    '        run_cleanup.kill_process_group(child)\n',
                ],
                start_new_session=True,
            )
            try:
                self.assertTrue(wait_until(lambda: orphan_marker.exists() and live_marker.exists(), timeout_s=10.0))
                orphan_info = json.loads(orphan_marker.read_text())
                live_info = json.loads(live_marker.read_text())
                live_stage = Path(live_info['stage'])

                # Pass 1: while live run holds its lock, dead_stage and its orphan tree are cleaned,
                # while live_stage, live child, and unrelated browser survive.
                killed, removed = run_cleanup.clean_previous_runs(('gauntlet-',), base_dir=base)
                self.assertIn(orphan.pid, killed)
                self.assertIn(dead_stage, removed)
                self.assertFalse(dead_stage.exists())
                self.assertTrue(wait_until(lambda: not pid_alive(orphan_info['pid']), timeout_s=5.0))
                self.assertTrue(wait_until(lambda: not pid_alive(orphan_info['child']), timeout_s=5.0))
                self.assertTrue(live_stage.exists(), 'live locked stage dir must not be removed')
                self.assertTrue(pid_alive(live_info['child']), 'live run child must not be killed')
                self.assertTrue(pid_alive(unrelated.pid), 'unrelated browser must never be killed')

                # Stop live run cleanly, then Pass 2 cleans legacy_stage and gone_profile_orphan.
                run_cleanup.kill_process_group(live_runner)
                run_cleanup.kill_process_group(None, extra_pids=(live_info['child'],))
                if live_stage.exists():
                    run_cleanup._remove_tree(live_stage)

                # When another harness is running (e.g. a live nightly on the same host),
                # legacy dirs without an owner lock are spared.
                with patch.object(run_cleanup, '_other_harness_running', return_value=True):
                    killed_busy, removed_busy = run_cleanup.clean_previous_runs(('gauntlet-',), base_dir=base)
                self.assertNotIn(gone_profile_orphan.pid, killed_busy)
                self.assertNotIn(legacy_stage, removed_busy)
                self.assertTrue(legacy_stage.exists())

                # Once no other harness is running, legacy_stage and gone_profile_orphan are cleaned.
                with patch.object(run_cleanup, '_other_harness_running', return_value=False):
                    killed2, removed2 = run_cleanup.clean_previous_runs(('gauntlet-',), base_dir=base)
                self.assertIn(gone_profile_orphan.pid, killed2)
                self.assertIn(legacy_stage, removed2)
                self.assertFalse(legacy_stage.exists())
                self.assertTrue(wait_until(lambda: not pid_alive(gone_profile_orphan.pid), timeout_s=5.0))
                self.assertTrue(pid_alive(unrelated.pid), 'unrelated browser must still be alive')
            finally:
                for proc in (orphan, gone_profile_orphan, unrelated, live_runner):
                    run_cleanup.kill_process_group(proc, timeout_s=2.0)


if __name__ == '__main__':
    unittest.main()
