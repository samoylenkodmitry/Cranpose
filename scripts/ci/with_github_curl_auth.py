#!/usr/bin/env python3
"""Run a command with temporary CURL_HOME auth for GitHub API requests.

`mach-dxcompiler-rs` calls `curl --location` against `api.github.com` with no
token and no `--fail`, so shared CI runner IPs hit anonymous rate limits and
misreport the release as mutable. When `GITHUB_TOKEN` is set, this wrapper
writes a private `.curlrc` sending `Authorization: Bearer` in a temporary
directory under `RUNNER_TEMP` (when present) and deletes it once the child
exits. `curl` sends a custom `Authorization` header only to the initial host
and drops it on cross-host redirects.
"""

from __future__ import annotations

import os
import stat
import subprocess
import sys
import tempfile
from pathlib import Path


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
    with tempfile.TemporaryDirectory(
        prefix="cranpose-curl-home-", dir=_temp_base()
    ) as tmpdir:
        tmp_path = Path(tmpdir)
        if os.name != "nt":
            os.chmod(tmp_path, stat.S_IRWXU)
        _write_private_file(tmp_path / ".curlrc", header_line)
        env = os.environ.copy()
        env["CURL_HOME"] = str(tmp_path)
        completed = subprocess.run(cmd, env=env, check=False)
        return _exit_code(completed.returncode)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
