#!/usr/bin/env python3
"""Subprocess CLI integration tests for scripts/ci/with_github_curl_auth.py."""

from __future__ import annotations

import http.server
import json
import os
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent.parent / "with_github_curl_auth.py"


def run_wrapper(
    args: list[str], env_overrides: dict[str, str | None]
) -> subprocess.CompletedProcess[str]:
    env = os.environ.copy()
    for key, value in env_overrides.items():
        if value is None:
            env.pop(key, None)
        else:
            env[key] = value
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        env=env,
        text=True,
        capture_output=True,
        check=False,
    )


class WithGithubCurlAuthCliTests(unittest.TestCase):
    def test_unset_and_empty_token_leave_curl_home_untouched(self) -> None:
        probe = "import os, sys; print(os.environ.get('CURL_HOME', '<unset>'))"
        for token in (None, ""):
            res = run_wrapper(
                ["--", sys.executable, "-c", probe],
                {"GITHUB_TOKEN": token, "CURL_HOME": "/existing/curl-home"},
            )
            self.assertEqual(res.returncode, 0, res.stderr)
            self.assertEqual(res.stdout.strip(), "/existing/curl-home")

    def test_missing_command_exits_with_usage_error(self) -> None:
        for args in ([], ["--"]):
            res = run_wrapper(args, {"GITHUB_TOKEN": "ghs_test"})
            self.assertEqual(res.returncode, 2)
            self.assertIn("missing command", res.stderr)

    def test_rejects_control_characters_without_leaking_token(self) -> None:
        for bad in ("secret_tok\nheader = x", "secret_tok\rheader = x"):
            res = run_wrapper(
                ["--", sys.executable, "-c", "print('should not run')"],
                {"GITHUB_TOKEN": bad},
            )
            self.assertEqual(res.returncode, 2)
            self.assertNotIn("secret_tok", res.stdout)
            self.assertNotIn("secret_tok", res.stderr)

    def test_writes_private_curlrc_under_runner_temp_and_cleans_up(self) -> None:
        token = 'ghs_abc\\def"123'
        probe = (
            "import json, os, stat, pathlib, sys; "
            "home = pathlib.Path(os.environ['CURL_HOME']); "
            "rc = home / '.curlrc'; "
            "print(json.dumps({'home': str(home), 'text': rc.read_text('utf-8'), "
            "'dir_mode': stat.S_IMODE(home.stat().st_mode), "
            "'file_mode': stat.S_IMODE(rc.stat().st_mode)})); "
            "sys.exit(int(sys.argv[1]))"
        )
        with tempfile.TemporaryDirectory() as runner_temp:
            for expected_code in (0, 17):
                res = run_wrapper(
                    ["--", sys.executable, "-c", probe, str(expected_code)],
                    {"GITHUB_TOKEN": token, "RUNNER_TEMP": runner_temp},
                )
                self.assertEqual(res.returncode, expected_code, res.stderr)
                payload = json.loads(res.stdout)
                curl_home = Path(payload["home"])
                self.assertEqual(curl_home.parent.resolve(), Path(runner_temp).resolve())
                self.assertEqual(
                    payload["text"],
                    'header = "Authorization: Bearer ghs_abc\\\\def\\"123"\n',
                )
                if os.name != "nt":
                    self.assertEqual(payload["dir_mode"], 0o700)
                    self.assertEqual(payload["file_mode"], 0o600)
                self.assertFalse(
                    curl_home.exists(),
                    f"temporary CURL_HOME {curl_home} must be deleted on exit",
                )

    @unittest.skipIf(os.name == "nt", "POSIX signal test")
    def test_termination_signals_stop_child_and_remove_token_file(self) -> None:
        child_script = (
            "import json, os, pathlib, sys, time; "
            "print(json.dumps({'pid': os.getpid(), 'home': os.environ['CURL_HOME']}), flush=True); "
            "time.sleep(60)"
        )
        for sig in (signal.SIGTERM, signal.SIGINT):
            with tempfile.TemporaryDirectory() as runner_temp:
                env = os.environ.copy()
                env["GITHUB_TOKEN"] = "ghs_cancel_secret"
                env["RUNNER_TEMP"] = runner_temp
                wrapper = subprocess.Popen(
                    [sys.executable, str(SCRIPT), "--", sys.executable, "-c", child_script],
                    env=env,
                    text=True,
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                )
                try:
                    assert wrapper.stdout is not None
                    line = wrapper.stdout.readline()
                    self.assertTrue(line, f"child did not report readiness for {sig.name}")
                    info = json.loads(line)
                    child_pid = int(info["pid"])
                    curl_home = Path(info["home"])
                    token_file = curl_home / ".curlrc"
                    self.assertTrue(token_file.is_file(), "expected .curlrc while running")

                    wrapper.send_signal(sig)
                    rc = wrapper.wait(timeout=10)
                    self.assertEqual(rc, 128 + int(sig))
                    self.assertFalse(
                        token_file.exists(),
                        f".curlrc must be removed after {sig.name}",
                    )
                    self.assertFalse(
                        curl_home.exists(),
                        f"CURL_HOME {curl_home} must be removed after {sig.name}",
                    )
                    deadline = time.monotonic() + 2.0
                    while time.monotonic() < deadline:
                        try:
                            os.kill(child_pid, 0)
                        except ProcessLookupError:
                            break
                        time.sleep(0.05)
                    else:
                        self.fail(f"child process {child_pid} survived {sig.name}")
                finally:
                    if wrapper.poll() is None:
                        wrapper.kill()
                        wrapper.wait(timeout=5)
                    if wrapper.stdout is not None:
                        wrapper.stdout.close()
                    if wrapper.stderr is not None:
                        wrapper.stderr.close()

    def test_curl_sends_auth_to_first_host_and_drops_on_cross_host_redirect(self) -> None:
        curl = shutil.which("curl")
        if curl is None:
            self.skipTest("curl not available")
        try:
            socket.getaddrinfo("localhost", 80)
        except OSError:
            self.skipTest("localhost does not resolve")

        seen: list[tuple[str, str | None]] = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:  # noqa: N802
                seen.append((self.path, self.headers.get("Authorization")))
                if self.path == "/api":
                    port = self.server.server_address[1]
                    self.send_response(302)
                    self.send_header("Location", f"http://localhost:{port}/asset")
                    self.end_headers()
                    return
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"ok")

            def log_message(self, format: str, *args: object) -> None:  # noqa: A002
                return

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            res = run_wrapper(
                [
                    "--",
                    curl,
                    "--silent",
                    "--show-error",
                    "--fail",
                    "--location",
                    f"http://127.0.0.1:{port}/api",
                ],
                {"GITHUB_TOKEN": "ghs_loopback_token"},
            )
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(res.stdout, "ok")
        self.assertEqual(
            seen,
            [
                ("/api", "Bearer ghs_loopback_token"),
                ("/asset", None),
            ],
        )


if __name__ == "__main__":
    unittest.main()
