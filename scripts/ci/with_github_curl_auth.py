#!/usr/bin/env python3
"""Run a command with temporary CURL_HOME auth for GitHub API requests.

`mach-dxcompiler-rs` calls `curl --location` against `api.github.com` with no
token and no `--fail`, so shared CI runner IPs hit anonymous rate limits and
misreport the release as mutable. When `GITHUB_TOKEN` is set, this wrapper
writes a private `.curlrc` sending `Authorization: Bearer` in a temporary
directory under `RUNNER_TEMP` (when present), forwards termination signals to
the child, and deletes the temporary directory once the child exits. `curl`
sends a custom `Authorization` header only to the initial host and drops it on
cross-host redirects.
"""

from __future__ import annotations

import os
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

CHILD_STOP_TIMEOUT_SECS = 5.0


def _escape_curl_string(value: str) -> str:
    return value.replace("\\", "\\\\").replace('"', '\\"')


def _parse_command(argv: list[str]) -> list[str]:
    if argv and argv[0] in ("-h", "--help"):
        sys.stdout.write(
            "Usage: with_github_curl_auth.py -- <command> [args...]\n"
        )
        raise SystemExit(0)
    if argv and argv[0] == "--":
        argv = argv[1:]
    if not argv:
        sys.stderr.write(
            "with_github_curl_auth.py: missing command after `--`\n"
        )
        raise SystemExit(2)
    return argv


def _temp_base() -> str | None:
    runner_temp = os.environ.get("RUNNER_TEMP", "")
    if runner_temp and os.path.isdir(runner_temp):
        return runner_temp
    return None


def _write_private_file(path: Path, content: str) -> None:
    flags = os.O_WRONLY | os.O_CREAT | os.O_TRUNC
    fd = os.open(path, flags, 0o600)
    try:
        os.write(fd, content.encode("utf-8"))
    finally:
        os.close(fd)
    if os.name != "nt":
        os.chmod(path, stat.S_IRUSR | stat.S_IWUSR)


def _exit_code(returncode: int) -> int:
    if returncode < 0 and os.name != "nt":
        return 128 + (-returncode)
    return returncode


def _signal_exit(signum: int) -> int:
    if os.name != "nt":
        return 128 + signum
    return 1


def _handled_signals() -> list[int]:
    sigs = [signal.SIGINT, signal.SIGTERM]
    sigbreak = getattr(signal, "SIGBREAK", None)
    if sigbreak is not None:
        sigs.append(sigbreak)
    return sigs


def _send_stop(proc: subprocess.Popen[bytes], signum: int) -> None:
    if proc.poll() is not None:
        return
    try:
        if os.name == "nt":
            proc.terminate()
        else:
            os.kill(proc.pid, signum)
    except ProcessLookupError:
        pass


def _stop_child(proc: subprocess.Popen[bytes], signum: int) -> None:
    _send_stop(proc, signum)
    try:
        proc.wait(timeout=CHILD_STOP_TIMEOUT_SECS)
    except subprocess.TimeoutExpired:
        try:
            proc.kill()
        except ProcessLookupError:
            pass
        proc.wait()


class _CancelSignal(BaseException):
    def __init__(self, signum: int) -> None:
        super().__init__(signum)
        self.signum = signum


def _run_with_cleanup(cmd: list[str], header_line: str) -> int:
    handled = _handled_signals()
    previous_handlers: dict[int, object] = {}
    caught: list[int] = []
    waiting = False
    proc: subprocess.Popen[bytes] | None = None
    tmp_path: Path | None = None

    def _on_signal(signum: int, _frame: object) -> None:
        if not caught:
            caught.append(signum)
        if proc is not None:
            _send_stop(proc, signum)
        if waiting:
            raise _CancelSignal(signum)

    for sig in handled:
        previous_handlers[sig] = signal.signal(sig, _on_signal)

    try:
        if caught:
            return _signal_exit(caught[0])
        tmp_path = Path(
            tempfile.mkdtemp(prefix="cranpose-curl-home-", dir=_temp_base())
        )
        if os.name != "nt":
            os.chmod(tmp_path, stat.S_IRWXU)
        _write_private_file(tmp_path / ".curlrc", header_line)
        if caught:
            return _signal_exit(caught[0])

        env = os.environ.copy()
        env["CURL_HOME"] = str(tmp_path)
        proc = subprocess.Popen(cmd, env=env)
        if caught:
            _stop_child(proc, caught[0])
            return _signal_exit(caught[0])

        try:
            waiting = True
            if caught:
                raise _CancelSignal(caught[0])
            rc = proc.wait()
        except _CancelSignal:
            waiting = False
            _stop_child(proc, caught[0])
            return _signal_exit(caught[0])
        except KeyboardInterrupt:
            waiting = False
            if not caught:
                caught.append(signal.SIGINT)
            _stop_child(proc, caught[0])
            return _signal_exit(caught[0])
        finally:
            waiting = False

        if caught:
            return _signal_exit(caught[0])
        return _exit_code(rc)
    finally:
        # Ignore repeat cancel signals until the child stops and `.curlrc` is unlinked.
        for sig in handled:
            signal.signal(sig, signal.SIG_IGN)
        if proc is not None and proc.poll() is None:
            _stop_child(proc, caught[0] if caught else signal.SIGTERM)
        if tmp_path is not None:
            shutil.rmtree(tmp_path, ignore_errors=True)
        for sig, handler in previous_handlers.items():
            signal.signal(sig, handler)


def main(argv: list[str]) -> int:
    cmd = _parse_command(argv)
    token = os.environ.get("GITHUB_TOKEN", "")
    if not token:
        completed = subprocess.run(cmd, check=False)
        return _exit_code(completed.returncode)
    if any(ch in token for ch in ("\r", "\n", "\x00")):
        sys.stderr.write(
            "with_github_curl_auth.py: GITHUB_TOKEN must not contain control characters\n"
        )
        return 2

    header_line = f'header = "Authorization: Bearer {_escape_curl_string(token)}"\n'
    return _run_with_cleanup(cmd, header_line)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
