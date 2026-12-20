"""Process-group teardown, signal cleanup, and previous-run orphan sweeps
shared by `desktop.py` and `linux.py`."""

import atexit
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

OWNER_LOCK = '.owner.lock'
HARNESS_SCRIPTS = ('desktop.py', 'linux.py')

_LOCK = threading.Lock()
_CLEANUPS = {}
_NEXT_TOKEN = 1
_CLEANING = False


class Terminated(BaseException):
    """Raised when `SIGTERM` or `SIGHUP` interrupts a benchmark run so every
    `finally` and `with` block unwinds and stops its subjects."""

    def __init__(self, signum):
        super().__init__(f'terminated by signal {signum}')
        self.signum = signum


def register(callback):
    """Registers an idempotent teardown `callback` to run on signal or exit."""
    global _NEXT_TOKEN
    with _LOCK:
        token = _NEXT_TOKEN
        _NEXT_TOKEN += 1
        _CLEANUPS[token] = callback
        return token


def unregister(token):
    """Removes a previously registered teardown callback."""
    if token is None:
        return
    with _LOCK:
        _CLEANUPS.pop(token, None)


def run_registered():
    """Runs every registered teardown callback in LIFO order, ignoring
    individual errors so later callbacks still clean up."""
    while True:
        with _LOCK:
            if not _CLEANUPS:
                return
            _, callback = _CLEANUPS.popitem()
        try:
            callback()
        except Exception:
            pass


atexit.register(run_registered)


@contextmanager
def signal_guard():
    """Turns `SIGTERM` (and `SIGHUP` on POSIX) into `Terminated` so every
    subject and temporary directory cleans up on job cancellation, then exits
    with `128 + signum`."""
    global _CLEANING
    handled = [signal.SIGTERM]
    if hasattr(signal, 'SIGHUP'):
        handled.append(signal.SIGHUP)
    previous = {}

    def on_signal(signum, _frame):
        global _CLEANING
        if _CLEANING:
            return
        _CLEANING = True
        for sig in handled:
            signal.signal(sig, signal.SIG_IGN)
        raise Terminated(signum)

    for sig in handled:
        previous[sig] = signal.getsignal(sig)
        signal.signal(sig, on_signal)
    try:
        try:
            yield
        except Terminated as stop:
            run_registered()
            raise SystemExit(128 + stop.signum) from None
        except KeyboardInterrupt:
            _CLEANING = True
            run_registered()
            raise
    finally:
        run_registered()
        _CLEANING = False
        for sig, handler in previous.items():
            signal.signal(sig, handler)


def _ancestor_pids_and_pgids():
    """PIDs and process groups of this process and every ancestor up to PID 1,
    which orphan cleanup must never signal."""
    pids, pgids = set(), set()
    pid = os.getpid()
    seen = set()
    if sys.platform.startswith('linux'):
        while pid > 1 and pid not in seen:
            seen.add(pid)
            pids.add(pid)
            try:
                pgids.add(os.getpgid(pid))
            except OSError:
                pass
            ppid = _linux_ppid(pid)
            if ppid is None or ppid == pid:
                break
            pid = ppid
    else:
        pids.add(pid)
        try:
            pgids.add(os.getpgid(pid))
        except OSError:
            pass
        ppid = os.getppid()
        if ppid > 1:
            pids.add(ppid)
            try:
                pgids.add(os.getpgid(ppid))
            except OSError:
                pass
    return pids, pgids


def _linux_ppid(pid):
    try:
        stat = Path(f'/proc/{pid}/stat').read_text(errors='replace')
    except OSError:
        return None
    end = stat.rfind(')')
    if end < 0:
        return None
    fields = stat[end + 2:].split()
    return int(fields[1]) if len(fields) > 1 and fields[1].isdigit() else None


def _own_processes():
    """Returns `[(pid, pgid, cmdline, environ_text), ...]` for every process
    owned by the current user."""
    if sys.platform.startswith('linux'):
        return _linux_own_processes()
    return _posix_own_processes()


def _linux_own_processes():
    uid = os.getuid()
    rows = []
    for entry in os.listdir('/proc'):
        if not entry.isdigit():
            continue
        pid = int(entry)
        proc = Path('/proc') / entry
        try:
            if proc.stat().st_uid != uid:
                continue
            stat = (proc / 'stat').read_text(errors='replace')
            end = stat.rfind(')')
            if end < 0:
                continue
            fields = stat[end + 2:].split()
            if fields and fields[0] == 'Z':
                continue
            pgid = int(fields[2]) if len(fields) > 2 else pid
            cmdline = (proc / 'cmdline').read_bytes().replace(b'\x00', b' ').decode(errors='replace').strip()
            try:
                environ = (proc / 'environ').read_bytes().replace(b'\x00', b'\n').decode(errors='replace')
            except OSError:
                environ = ''
        except OSError:
            continue
        if cmdline:
            rows.append((pid, pgid, cmdline, environ))
    return rows


def _posix_own_processes():
    ps = shutil.which('ps') or ('/bin/ps' if Path('/bin/ps').exists() else None)
    if not ps:
        return []
    try:
        proc = subprocess.Popen(
            [ps, '-u', str(os.getuid()), '-ww', '-o', 'pid=,pgid=,command='],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )
        output, _ = proc.communicate(timeout=10)
    except (OSError, subprocess.SubprocessError):
        return []
    rows = []
    for line in output.splitlines():
        parts = line.strip().split(None, 2)
        if len(parts) < 3 or not parts[0].isdigit() or not parts[1].isdigit():
            continue
        rows.append((int(parts[0]), int(parts[1]), parts[2], ''))
    return rows


def _matching_processes(patterns):
    if not patterns:
        return []
    protected_pids, protected_pgids = _ancestor_pids_and_pgids()
    found = []
    for pid, pgid, cmdline, environ in _own_processes():
        if pid in protected_pids:
            continue
        if any(pattern in cmdline or (environ and pattern in environ) for pattern in patterns):
            safe_pgid = pgid if pgid not in protected_pgids else None
            found.append((pid, safe_pgid))
    return found


def _signal_pid_and_group(pid, pgid, sent, protected_pgids):
    if pgid is not None and pgid > 1 and pgid not in protected_pgids:
        try:
            os.killpg(pgid, sent)
        except (ProcessLookupError, PermissionError, OSError):
            pass
    if pid is not None and pid > 1:
        try:
            os.kill(pid, sent)
        except (ProcessLookupError, PermissionError, OSError):
            pass


def _is_zombie(pid):
    if sys.platform.startswith('linux'):
        try:
            stat = Path(f'/proc/{pid}/stat').read_text(errors='replace')
        except OSError:
            return False
        end = stat.rfind(')')
        if end >= 0:
            fields = stat[end + 2:].split()
            return bool(fields and fields[0] == 'Z')
        return False
    ps = shutil.which('ps') or ('/bin/ps' if Path('/bin/ps').exists() else None)
    if not ps:
        return False
    try:
        proc = subprocess.Popen(
            [ps, '-o', 'state=', '-p', str(pid)],
            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True,
        )
        out, _ = proc.communicate(timeout=5)
        return out.strip().startswith('Z')
    except (OSError, subprocess.SubprocessError):
        return False


def _pid_alive(pid):
    if pid is None or pid <= 1:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return not _is_zombie(pid)


def kill_process_group(process, *, extra_pids=(), match_patterns=(), timeout_s=5.0, pattern_wait_s=10.0):
    """Stops `process`'s process group, any `extra_pids` (and their own
    process groups), and any own-user processes matching `match_patterns`.
    Sends `SIGTERM`, then escalates to `SIGKILL`, and waits until matching
    processes have exited."""
    protected_pids, protected_pgids = _ancestor_pids_and_pgids()
    proc_pid = getattr(process, 'pid', None) if process is not None else None
    patterns = [p for p in match_patterns if p]
    for sent in (signal.SIGTERM, signal.SIGKILL):
        if proc_pid is not None and proc_pid not in protected_pids:
            try:
                pgid = os.getpgid(proc_pid)
            except OSError:
                pgid = proc_pid
            _signal_pid_and_group(proc_pid, pgid, sent, protected_pgids)
        for pid in extra_pids:
            if pid is None or pid in protected_pids:
                continue
            try:
                pgid = os.getpgid(pid)
            except OSError:
                pgid = None
            _signal_pid_and_group(pid, pgid, sent, protected_pgids)
        for pid, pgid in _matching_processes(patterns):
            _signal_pid_and_group(pid, pgid, sent, protected_pgids)
        reaped = True
        if process is not None:
            try:
                process.wait(timeout=timeout_s)
            except subprocess.TimeoutExpired:
                reaped = False
        extras_gone = _wait_until(
            lambda: not any(_pid_alive(pid) for pid in extra_pids if pid not in protected_pids)
            and not _matching_processes(patterns),
            timeout_s if sent == signal.SIGTERM else pattern_wait_s,
        )
        if reaped and extras_gone:
            break
    if process is not None and process.poll() is None:
        try:
            process.kill()
            process.wait(timeout=timeout_s)
        except (OSError, subprocess.SubprocessError):
            pass


def _wait_until(predicate, timeout_s, interval_s=0.05):
    deadline = time.monotonic() + timeout_s
    while True:
        if predicate():
            return True
        if time.monotonic() >= deadline:
            return False
        time.sleep(interval_s)


def _remove_tree(path, retries=10, delay_s=0.1):
    for attempt in range(retries):
        if not path.exists():
            return True
        try:
            shutil.rmtree(path)
            return True
        except FileNotFoundError:
            return True
        except OSError:
            if attempt + 1 == retries:
                shutil.rmtree(path, ignore_errors=True)
                return not path.exists()
            time.sleep(delay_s)
    return not path.exists()


class StageDir:
    """A temporary stage directory guarded by an `flock` owner lock so a
    concurrent run never touches it and `signal_guard` / `atexit` remove it on
    every exit."""

    def __init__(self, prefix, *, base_dir=None):
        self.prefix = prefix
        self.base_dir = str(base_dir) if base_dir is not None else None
        self.path = None
        self._lock_file = None
        self._token = None
        self._closed = False

    def __enter__(self):
        self.path = Path(tempfile.mkdtemp(prefix=self.prefix, dir=self.base_dir))
        lock_path = self.path / OWNER_LOCK
        self._lock_file = lock_path.open('a+')
        fcntl.flock(self._lock_file.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        self._lock_file.seek(0)
        self._lock_file.truncate()
        self._lock_file.write(f'{os.getpid()}\n')
        self._lock_file.flush()
        self._token = register(self.close)
        return self.path

    def close(self):
        if self._closed:
            return
        self._closed = True
        unregister(self._token)
        self._token = None
        if self.path is not None:
            _remove_tree(self.path)
        if self._lock_file is not None:
            try:
                fcntl.flock(self._lock_file.fileno(), fcntl.LOCK_UN)
            except OSError:
                pass
            try:
                self._lock_file.close()
            except OSError:
                pass
            self._lock_file = None

    def __exit__(self, *_exc):
        self.close()
        return False


def _try_claim_dead_stage(candidate):
    """Returns `(is_dead, lock_file)` for a previous stage directory.
    Returns `(False, None)` if another live run holds its owner lock, or
    `(None, None)` for a legacy directory created without an owner lock."""
    lock_path = candidate / OWNER_LOCK
    if not lock_path.exists():
        return None, None
    try:
        handle = lock_path.open('a+')
    except OSError:
        return False, None
    try:
        fcntl.flock(handle.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
    except (BlockingIOError, OSError):
        handle.close()
        return False, None
    return True, handle


def _other_harness_running(rows, protected_pids):
    for pid, _pgid, cmdline, _environ in rows:
        if pid in protected_pids:
            continue
        tokens = cmdline.split()
        if any(Path(token).name in HARNESS_SCRIPTS for token in tokens):
            return True
    return False


def clean_previous_runs(prefixes, *, app_executables=(), base_dir=None, active_stage=None):
    """Kills orphaned subject processes and removes leftover `gauntlet-*` /
    `gauntlet-linux-*` directories from earlier runs, without touching any
    concurrent run whose owner lock is held or unrelated user browsers."""
    root = Path(base_dir) if base_dir is not None else Path(tempfile.gettempdir())
    if not root.is_dir():
        return [], []
    active_resolved = active_stage.resolve() if active_stage is not None else None
    protected_pids, protected_pgids = _ancestor_pids_and_pgids()
    rows = _own_processes()

    dead_dirs = []
    legacy_dirs = []
    held_locks = []
    other_live_run = False
    try:
        try:
            entries = sorted(root.iterdir())
        except OSError:
            entries = []
        for candidate in entries:
            if not candidate.is_dir() or candidate.is_symlink():
                continue
            if not any(candidate.name.startswith(prefix) for prefix in prefixes):
                continue
            try:
                if active_resolved is not None and candidate.resolve() == active_resolved:
                    continue
            except OSError:
                continue
            claimed, lock_handle = _try_claim_dead_stage(candidate)
            if claimed is False:
                other_live_run = True
            elif claimed is True:
                dead_dirs.append(candidate)
                held_locks.append(lock_handle)
            else:
                legacy_dirs.append(candidate)

        if not other_live_run and _other_harness_running(rows, protected_pids):
            other_live_run = True
        if legacy_dirs and not other_live_run:
            dead_dirs.extend(legacy_dirs)

        dead_tokens = set()
        for folder in dead_dirs:
            dead_tokens.add(str(folder))
            try:
                dead_tokens.add(str(folder.resolve()))
            except OSError:
                pass

        profile_prefixes = []
        if not other_live_run:
            roots = {str(root)}
            try:
                roots.add(str(root.resolve()))
            except OSError:
                pass
            for root_str in roots:
                for prefix in prefixes:
                    profile_prefixes.append(f'--user-data-dir={root_str}/{prefix}')

        exe_tokens = [] if other_live_run else sorted({str(exe) for exe in app_executables if exe})
        active_tokens = set()
        if active_stage is not None:
            active_tokens.add(str(active_stage))
            if active_resolved is not None:
                active_tokens.add(str(active_resolved))

        orphans = []
        for pid, pgid, cmdline, environ in rows:
            if pid in protected_pids:
                continue
            if active_tokens and any(tok in cmdline or (environ and tok in environ) for tok in active_tokens):
                continue
            matched = any(tok in cmdline or (environ and tok in environ) for tok in dead_tokens)
            if not matched and profile_prefixes:
                matched = any(prefix in cmdline for prefix in profile_prefixes)
            if not matched and exe_tokens:
                matched = any(exe in cmdline for exe in exe_tokens)
            if matched:
                safe_pgid = pgid if pgid not in protected_pgids else None
                orphans.append((pid, safe_pgid))

        killed_pids = [pid for pid, _ in orphans]
        if orphans:
            for sent, wait_s in ((signal.SIGTERM, 3.0), (signal.SIGKILL, 5.0)):
                for pid, pgid in orphans:
                    _signal_pid_and_group(pid, pgid, sent, protected_pgids)
                if _wait_until(lambda: not any(_pid_alive(pid) for pid in killed_pids), wait_s):
                    break

        removed_dirs = []
        for folder in dead_dirs:
            if _remove_tree(folder):
                removed_dirs.append(folder)
        return killed_pids, removed_dirs
    finally:
        for handle in held_locks:
            try:
                fcntl.flock(handle.fileno(), fcntl.LOCK_UN)
            except OSError:
                pass
            try:
                handle.close()
            except OSError:
                pass
