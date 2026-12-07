#!/usr/bin/env python3
"""Bounded endpoint, listener, start and version verification for sccache."""

from __future__ import annotations

import json
import os
import re
import signal
import socket
import stat
import subprocess
import sys
import time
import zlib

DEFAULT_PORT = 4226
PORT_BASE = 4300
PORT_SPAN = 10000
MAX_UNIX_PATH_BYTES = 100
POLL_INTERVAL_SECS = 0.05
CONNECT_CAP_SECS = 0.5


def is_windows_platform() -> bool:
    if os.name == "nt":
        return True
    if os.environ.get("OS") == "Windows_NT":
        return True
    uname = getattr(os, "uname", None)
    if uname is not None:
        sysname = uname().sysname.upper()
        if sysname.startswith(("MINGW", "MSYS", "CYGWIN")):
            return True
    return False


def sanitize_version(version: str) -> str:
    return re.sub(r"[^A-Za-z0-9._-]", "_", version)


def clean_field(value: object) -> str:
    if not isinstance(value, str):
        return ""
    return value.replace("\t", " ").replace("\r", " ").replace("\n", " ").strip()


def kill_process_group(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    try:
        if os.name != "nt":
            os.killpg(proc.pid, signal.SIGKILL)
        else:
            proc.kill()
    except OSError:
        try:
            proc.kill()
        except OSError:
            pass
    try:
        proc.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        pass


def run_bounded(cmd: list[str], env: dict[str, str], timeout: float) -> tuple[int, str, str, bool]:
    if timeout <= 0:
        return 1, "", "", True
    popen_kwargs: dict[str, object] = {
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.PIPE,
        "stderr": subprocess.PIPE,
        "env": env,
        "close_fds": True,
    }
    if os.name != "nt":
        popen_kwargs["start_new_session"] = True
    try:
        proc = subprocess.Popen(cmd, **popen_kwargs)
    except OSError as exc:
        return 127, "", str(exc), False
    try:
        out_b, err_b = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        kill_process_group(proc)
        return 124, "", "", True
    return (
        proc.returncode,
        out_b.decode("utf-8", errors="replace"),
        err_b.decode("utf-8", errors="replace"),
        False,
    )


def ensure_private_socket_dir(sock_dir: str) -> bool:
    if os.path.islink(sock_dir):
        sys.stderr.write(f"sccache: refusing symlink socket dir {sock_dir}\n")
        return False
    if not os.path.exists(sock_dir):
        try:
            os.makedirs(sock_dir, mode=0o700, exist_ok=True)
        except OSError as exc:
            sys.stderr.write(f"sccache: failed to create socket dir {sock_dir}: {exc}\n")
            return False
    try:
        st = os.lstat(sock_dir)
    except OSError as exc:
        sys.stderr.write(f"sccache: failed to stat socket dir {sock_dir}: {exc}\n")
        return False
    if not stat.S_ISDIR(st.st_mode) or stat.S_ISLNK(st.st_mode):
        sys.stderr.write(f"sccache: socket dir {sock_dir} is not a real directory\n")
        return False
    if hasattr(os, "geteuid") and st.st_uid != os.geteuid():
        sys.stderr.write(f"sccache: socket dir {sock_dir} is not owned by current user\n")
        return False
    if stat.S_IMODE(st.st_mode) & 0o077:
        try:
            os.chmod(sock_dir, 0o700)
        except OSError as exc:
            sys.stderr.write(f"sccache: failed to tighten permissions on {sock_dir}: {exc}\n")
            return False
    return True


def derive_default_endpoint(version: str) -> tuple[str, str] | None:
    safe_ver = sanitize_version(version)
    if not safe_ver:
        return None
    if is_windows_platform():
        user = os.environ.get("USERNAME") or os.environ.get("USER") or "user"
        digest = zlib.crc32(f"{user}:{safe_ver}".encode("utf-8"))
        return "SCCACHE_SERVER_PORT", str(PORT_BASE + (digest % PORT_SPAN))
    uid = os.geteuid() if hasattr(os, "geteuid") else 0
    sock_dir = os.environ.get("CRANPOSE_SCCACHE_SOCKET_DIR") or f"/tmp/cranpose-sccache-{uid}"
    if not ensure_private_socket_dir(sock_dir):
        return None
    sock_path = os.path.join(sock_dir, f"{safe_ver}.sock")
    if len(sock_path.encode("utf-8")) > MAX_UNIX_PATH_BYTES:
        sys.stderr.write(
            f"sccache: socket path exceeds {MAX_UNIX_PATH_BYTES} bytes: {sock_path}\n"
        )
        return None
    return "SCCACHE_SERVER_UDS", sock_path


def resolve_endpoint(env: dict[str, str]) -> tuple[str, str | int] | None:
    uds = env.get("SCCACHE_SERVER_UDS", "")
    if uds:
        return ("unix", uds)
    port_raw = env.get("SCCACHE_SERVER_PORT", "")
    if port_raw:
        try:
            port = int(port_raw)
        except ValueError:
            sys.stderr.write(f"sccache: invalid SCCACHE_SERVER_PORT={port_raw!r}\n")
            return None
        if not (1 <= port <= 65535):
            sys.stderr.write(f"sccache: out-of-range SCCACHE_SERVER_PORT={port}\n")
            return None
        return ("tcp", port)
    return ("tcp", DEFAULT_PORT)


def listener_alive(endpoint: tuple[str, str | int], timeout: float) -> bool:
    if timeout <= 0:
        return False
    kind, target = endpoint
    bounded = min(timeout, CONNECT_CAP_SECS)
    if kind == "unix":
        if not hasattr(socket, "AF_UNIX"):
            return False
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            sock.settimeout(bounded)
            sock.connect(str(target))
            return True
        except OSError:
            return False
        finally:
            sock.close()
    try:
        conn = socket.create_connection(("127.0.0.1", int(target)), timeout=bounded)
    except OSError:
        return False
    conn.close()
    return True


def read_client_version(bin_path: str, env: dict[str, str], deadline: float) -> tuple[str | None, bool]:
    remaining = deadline - time.monotonic()
    rc, stdout, _, timed_out = run_bounded([bin_path, "--version"], env, remaining)
    if timed_out:
        return None, True
    if rc != 0:
        return None, False
    first_line = stdout.splitlines()[0] if stdout.splitlines() else ""
    parts = first_line.split()
    if len(parts) >= 2 and parts[0] == "sccache":
        ver = clean_field(parts[1])
        return (ver if ver else None), False
    return None, False


def daemon_env(base_env: dict[str, str]) -> dict[str, str]:
    env = dict(base_env)
    env.pop("RUNNER_TRACKING_ID", None)
    env.pop("SCCACHE_IGNORE_SERVER_IO_ERROR", None)
    return env


def start_daemon_bounded(bin_path: str, env: dict[str, str], deadline: float) -> bool:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        return False
    popen_kwargs: dict[str, object] = {
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
        "env": daemon_env(env),
        "close_fds": True,
    }
    if os.name != "nt":
        popen_kwargs["start_new_session"] = True
    try:
        proc = subprocess.Popen([bin_path, "--start-server"], **popen_kwargs)
    except OSError:
        return True
    try:
        proc.wait(timeout=remaining)
    except subprocess.TimeoutExpired:
        kill_process_group(proc)
        return False
    return True


def query_stats(
    bin_path: str, env: dict[str, str], endpoint: tuple[str, str | int], deadline: float
) -> tuple[str, str, str]:
    """Returns (status, server_version, cache_location).

    status is one of: 'ok', 'retry', 'timeout', 'empty_version', 'bad_json'.
    """
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        return "timeout", "", ""
    rc, stdout, _, timed_out = run_bounded(
        [bin_path, "--show-stats", "--stats-format=json"], env, remaining
    )
    if timed_out:
        return "timeout", "", ""
    if rc != 0 or not stdout.strip():
        return "retry", "", ""
    try:
        data = json.loads(stdout)
    except json.JSONDecodeError:
        return "bad_json", "", ""
    if not isinstance(data, dict):
        return "bad_json", "", ""
    # Real sccache exits 0 with synthetic empty stats when no daemon answers.
    # Re-verify the listener right after stats return so a crash mid-query
    # cannot slip synthetic client-version JSON past the match check.
    post_remaining = deadline - time.monotonic()
    if post_remaining <= 0:
        return "timeout", "", ""
    if not listener_alive(endpoint, post_remaining):
        return "retry", "", ""
    ver = clean_field(data.get("version"))
    loc = clean_field(data.get("cache_location"))
    if not ver:
        return "empty_version", "", loc
    return "ok", ver, loc


def cmd_ensure(bin_path: str, wait_raw: str) -> int:
    try:
        wait_secs = float(wait_raw)
    except ValueError:
        sys.stderr.write(f"sccache: invalid wait deadline {wait_raw!r}\n")
        return 1
    if wait_secs <= 0:
        sys.stderr.write(f"sccache: wait deadline must be positive (got {wait_raw!r})\n")
        return 1

    deadline = time.monotonic() + wait_secs
    env = dict(os.environ)
    env.pop("SCCACHE_IGNORE_SERVER_IO_ERROR", None)

    client_ver, timed_out = read_client_version(bin_path, env, deadline)
    if timed_out:
        sys.stderr.write(f"sccache: --version timed out after {wait_raw}s\n")
        return 1
    if not client_ver:
        sys.stderr.write(f"sccache: could not read client version from {bin_path}\n")
        return 1

    defaulted_var = ""
    defaulted_val = ""
    if not env.get("SCCACHE_SERVER_UDS") and not env.get("SCCACHE_SERVER_PORT"):
        derived = derive_default_endpoint(client_ver)
        if derived is None:
            return 1
        defaulted_var, defaulted_val = derived
        env[defaulted_var] = defaulted_val

    endpoint = resolve_endpoint(env)
    if endpoint is None:
        return 1

    started = False
    last_reason = "no live sccache daemon on endpoint"
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            sys.stderr.write(
                f"sccache: {last_reason} within {wait_raw}s\n"
            )
            return 1
        if not listener_alive(endpoint, remaining):
            if not started:
                started = True
                if not start_daemon_bounded(bin_path, env, deadline):
                    sys.stderr.write(
                        f"sccache: --start-server timed out after {wait_raw}s\n"
                    )
                    return 1
                continue
            sleep_for = min(POLL_INTERVAL_SECS, deadline - time.monotonic())
            if sleep_for > 0:
                time.sleep(sleep_for)
            continue

        status, server_ver, cache_loc = query_stats(bin_path, env, endpoint, deadline)
        if status == "timeout":
            sys.stderr.write(f"sccache: --show-stats timed out after {wait_raw}s\n")
            return 1
        if status == "empty_version":
            sys.stderr.write("sccache: server answered without a version field\n")
            return 1
        if status == "ok":
            if server_ver != client_ver:
                sys.stderr.write(
                    f"sccache: running server is {server_ver}, client {bin_path} is {client_ver}\n"
                )
                return 2
            sys.stdout.write(
                f"{client_ver}\n{server_ver}\n{defaulted_var}\n{defaulted_val}\n{cache_loc}\n"
            )
            return 0
        last_reason = "server stats probe did not succeed"
        sleep_for = min(POLL_INTERVAL_SECS, deadline - time.monotonic())
        if sleep_for > 0:
            time.sleep(sleep_for)


def cmd_respawn(bin_path: str) -> int:
    env = dict(os.environ)
    endpoint = resolve_endpoint(env)
    if endpoint is None:
        return 0
    if listener_alive(endpoint, 0.2):
        return 0
    popen_kwargs: dict[str, object] = {
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
        "env": daemon_env(env),
        "close_fds": True,
    }
    if os.name != "nt":
        popen_kwargs["start_new_session"] = True
    try:
        subprocess.Popen([bin_path, "--start-server"], **popen_kwargs)
    except OSError:
        pass
    return 0


def main(argv: list[str]) -> int:
    if len(argv) == 4 and argv[1] == "ensure":
        return cmd_ensure(argv[2], argv[3])
    if len(argv) == 3 and argv[1] == "respawn":
        return cmd_respawn(argv[2])
    sys.stderr.write(
        "usage: sccache_probe.py ensure <sccache_bin> <wait_secs> | respawn <sccache_bin>\n"
    )
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
