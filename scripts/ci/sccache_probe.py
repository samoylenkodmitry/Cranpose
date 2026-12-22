#!/usr/bin/env python3
"""Bounded sccache client pinning, versioned endpoint setup and step draining."""

from __future__ import annotations

import json
import os
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import time
import zlib

PORT_BASE = 4300
PORT_SPAN = 10000
MAX_UNIX_PATH_BYTES = 100
POLL_SECS = 0.05
CONNECT_CAP_SECS = 0.5
MIN_CLIENT_SIDE_VERSION = (0, 17, 0)
COMPILERS = ("rustc", "rustc.exe", "clippy-driver", "clippy-driver.exe", "rustdoc", "rustdoc.exe")


def parse_semver(version: str) -> tuple[int, int, int] | None:
    m = re.match(r"^(\d+)\.(\d+)\.(\d+)", version.strip())
    if not m:
        return None
    return int(m.group(1)), int(m.group(2)), int(m.group(3))


def is_windows() -> bool:
    if os.name == "nt" or os.environ.get("OS") == "Windows_NT":
        return True
    uname = getattr(os, "uname", None)
    return uname is not None and uname().sysname.upper().startswith(("MINGW", "MSYS", "CYGWIN"))


def sanitize_version(version: str) -> str:
    return re.sub(r"[^A-Za-z0-9._-]", "_", version)


def clean_field(value: object) -> str:
    if not isinstance(value, str):
        return ""
    return value.replace("\t", " ").replace("\r", " ").replace("\n", " ").strip()


def kill_group(proc: subprocess.Popen) -> None:
    if proc.poll() is not None:
        return
    try:
        os.killpg(proc.pid, signal.SIGKILL) if os.name != "nt" else proc.kill()
    except OSError:
        try:
            proc.kill()
        except OSError:
            pass
    try:
        proc.wait(timeout=2.0)
    except subprocess.TimeoutExpired:
        pass


def run_bounded(cmd: list[str], env: dict[str, str], timeout: float) -> tuple[int, str, bool]:
    if timeout <= 0:
        return 124, "", True
    kw: dict[str, object] = {
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.PIPE,
        "stderr": subprocess.DEVNULL,
        "env": env,
        "close_fds": True,
    }
    if os.name != "nt":
        kw["start_new_session"] = True
    try:
        proc = subprocess.Popen(cmd, **kw)
    except OSError:
        return 127, "", False
    try:
        out_b, _ = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        kill_group(proc)
        return 124, "", True
    return proc.returncode, out_b.decode("utf-8", errors="replace"), False


def ensure_owned_dir(path: str, mode: int) -> bool:
    if os.path.islink(path):
        sys.stderr.write(f"sccache: refusing symlink directory {path}\n")
        return False
    try:
        os.makedirs(path, mode=mode, exist_ok=True)
        st = os.lstat(path)
    except OSError as exc:
        sys.stderr.write(f"sccache: failed to prepare {path}: {exc}\n")
        return False
    if not stat.S_ISDIR(st.st_mode) or stat.S_ISLNK(st.st_mode):
        return False
    if hasattr(os, "geteuid") and st.st_uid != os.geteuid():
        sys.stderr.write(f"sccache: directory {path} is not owned by current user\n")
        return False
    if os.name != "nt" and mode == 0o700 and (stat.S_IMODE(st.st_mode) & 0o077):
        try:
            os.chmod(path, 0o700)
        except OSError:
            return False
    return True


def derive_endpoint(version: str, real_home: str) -> tuple[str, str, tuple[str, str | int]] | None:
    safe_ver = sanitize_version(version)
    if not safe_ver:
        return None
    isolated = os.environ.get("CRANPOSE_SCCACHE_HOME", "")
    if is_windows():
        scope = real_home if isolated else (os.environ.get("USERNAME") or os.environ.get("USER") or "user")
        port = PORT_BASE + (zlib.crc32(f"{scope}:{safe_ver}".encode("utf-8")) % PORT_SPAN)
        return "SCCACHE_SERVER_PORT", str(port), ("tcp", port)
    uid = os.geteuid() if hasattr(os, "geteuid") else 0
    suffix = f"-{zlib.crc32(real_home.encode('utf-8')):08x}" if isolated else ""
    sock_dir = f"/tmp/cranpose-sccache-{uid}{suffix}"
    if not ensure_owned_dir(sock_dir, 0o700):
        return None
    sock_path = os.path.join(sock_dir, f"{safe_ver}.sock")
    if len(sock_path.encode("utf-8")) > MAX_UNIX_PATH_BYTES:
        sys.stderr.write(f"sccache: socket path too long: {sock_path}\n")
        return None
    return "SCCACHE_SERVER_UDS", sock_path, ("unix", sock_path)


def listener_alive(endpoint: tuple[str, str | int], timeout: float) -> bool:
    if timeout <= 0:
        return False
    kind, target = endpoint
    cap = min(timeout, CONNECT_CAP_SECS)
    if kind == "unix":
        if not hasattr(socket, "AF_UNIX"):
            return False
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        try:
            sock.settimeout(cap)
            sock.connect(str(target))
            return True
        except OSError:
            return False
        finally:
            sock.close()
    try:
        conn = socket.create_connection(("127.0.0.1", int(target)), timeout=cap)
    except OSError:
        return False
    conn.close()
    return True


def read_version(bin_path: str, env: dict[str, str], deadline: float) -> tuple[str | None, bool]:
    rc, stdout, timed_out = run_bounded([bin_path, "--version"], env, deadline - time.monotonic())
    if timed_out or rc != 0:
        return None, timed_out
    lines = stdout.splitlines()
    parts = lines[0].split() if lines else []
    if len(parts) >= 2 and parts[0] == "sccache":
        ver = clean_field(parts[1])
        return (ver or None), False
    return None, False


def pin_immutable_client(src_bin: str, version: str, real_home: str) -> str | None:
    safe_ver = sanitize_version(version)
    ext = ".exe" if src_bin.lower().endswith(".exe") else ""
    # Put the version in the directory, keeping basename `sccache`: real sccache
    # treats any other argv[0] basename as a masqueraded compiler and recurses.
    clients_dir = os.path.join(real_home, ".cache", "cranpose", "sccache-clients", safe_ver)
    if not ensure_owned_dir(clients_dir, 0o700):
        return None
    dest = os.path.join(clients_dir, f"sccache{ext}")
    if os.path.islink(dest):
        sys.stderr.write(f"sccache: refusing symlink pinned client {dest}\n")
        return None
    if not os.path.exists(dest):
        fd, tmp = tempfile.mkstemp(prefix=".tmp-", dir=clients_dir)
        try:
            with os.fdopen(fd, "wb") as dst_fh, open(src_bin, "rb") as src_fh:
                shutil.copyfileobj(src_fh, dst_fh)
            os.chmod(tmp, 0o755 if os.name == "nt" else 0o555)
            # Single atomic publish that fails when dest exists; never replace in place.
            try:
                os.link(tmp, dest) if os.name != "nt" else os.rename(tmp, dest)
            except FileExistsError:
                pass
        except OSError as exc:
            sys.stderr.write(f"sccache: failed to copy client to {dest}: {exc}\n")
            return None
        finally:
            if os.path.lexists(tmp):
                try:
                    os.unlink(tmp)
                except OSError:
                    pass
    try:
        st = os.lstat(dest)
    except OSError:
        return None
    if not stat.S_ISREG(st.st_mode) or not os.access(dest, os.X_OK):
        return None
    if hasattr(os, "geteuid") and st.st_uid != os.geteuid():
        sys.stderr.write(f"sccache: pinned client {dest} is not owned by current user\n")
        return None
    return dest


def clean_env_for_endpoint(var: str, val: str) -> dict[str, str]:
    env = dict(os.environ)
    env.pop("SCCACHE_SERVER_UDS", None)
    env.pop("SCCACHE_SERVER_PORT", None)
    env.pop("SCCACHE_IGNORE_SERVER_IO_ERROR", None)
    env[var] = val
    return env


def own_scope(env: dict[str, str]) -> list[str]:
    """The words that start the daemon in a CPU group of its own.

    It serves every job of the host, so it must not share the limit of the
    worker whose build comes first (worker_share.sh)."""
    runtime = env.setdefault("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}") if sys.platform == "linux" else ""
    if not shutil.which("systemd-run") or not os.path.exists(f"{runtime}/systemd/private"):
        return []
    return ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--expand-environment=no", "--"]


def start_daemon(bin_path: str, env: dict[str, str], deadline: float) -> bool:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        return False
    denv = dict(env)
    denv.pop("RUNNER_TRACKING_ID", None)
    kw: dict[str, object] = {
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.DEVNULL,
        "env": denv,
        "close_fds": True,
    }
    if os.name != "nt":
        kw["start_new_session"] = True
    try:
        proc = subprocess.Popen([*own_scope(denv), bin_path, "--start-server"], **kw)
    except OSError:
        return True
    try:
        proc.wait(timeout=remaining)
    except subprocess.TimeoutExpired:
        kill_group(proc)
        return False
    return True


def query_stats(
    bin_path: str, env: dict[str, str], endpoint: tuple[str, str | int], deadline: float
) -> tuple[str, str, str]:
    rc, stdout, timed_out = run_bounded(
        [bin_path, "--show-stats", "--stats-format=json"], env, deadline - time.monotonic()
    )
    if timed_out:
        return "timeout", "", ""
    if rc != 0 or not stdout.strip():
        return "retry", "", ""
    try:
        data = json.loads(stdout)
    except json.JSONDecodeError:
        return "retry", "", ""
    if not isinstance(data, dict):
        return "retry", "", ""
    # Real sccache exits 0 with synthetic empty stats when no daemon listens.
    if not listener_alive(endpoint, deadline - time.monotonic()):
        return "retry", "", ""
    ver = clean_field(data.get("version"))
    loc = clean_field(data.get("cache_location"))
    return ("ok", ver, loc) if ver else ("empty", "", loc)


def parse_wait(raw: str) -> float | None:
    try:
        val = float(raw)
    except ValueError:
        return None
    return val if val > 0 else None


def cmd_ensure(src_bin: str, real_home: str, wait_raw: str, allow_start: bool) -> int:
    wait_secs = parse_wait(wait_raw)
    if wait_secs is None:
        sys.stderr.write(f"sccache: invalid deadline {wait_raw!r}\n")
        return 1
    deadline = time.monotonic() + wait_secs
    base_env = dict(os.environ)
    base_env.pop("SCCACHE_IGNORE_SERVER_IO_ERROR", None)

    client_ver, timed_out = read_version(src_bin, base_env, deadline)
    if timed_out or not client_ver:
        return 1
    semver = parse_semver(client_ver)
    if semver is None or semver < MIN_CLIENT_SIDE_VERSION:
        sys.stderr.write(
            f"sccache: version {client_ver} does not support SCCACHE_CLIENT_SIDE (requires >= 0.17.0)\n"
        )
        return 1

    pinned = src_bin
    if allow_start:
        pinned = pin_immutable_client(src_bin, client_ver, real_home) or ""
        if not pinned:
            return 1
        if os.path.realpath(pinned) != os.path.realpath(src_bin):
            pinned_ver, p_to = read_version(pinned, base_env, deadline)
            if p_to or pinned_ver != client_ver:
                sys.stderr.write(f"sccache: pinned copy {pinned} version mismatch\n")
                return 1

    derived = derive_endpoint(client_ver, real_home)
    if derived is None:
        return 1
    ep_var, ep_val, endpoint = derived
    env = clean_env_for_endpoint(ep_var, ep_val)

    started = not allow_start
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return 1
        if not listener_alive(endpoint, remaining):
            if not started:
                started = True
                if not start_daemon(pinned, env, deadline):
                    return 1
                continue
            if not allow_start:
                return 1
            time.sleep(min(POLL_SECS, max(0.0, deadline - time.monotonic())))
            continue

        status, server_ver, cache_loc = query_stats(pinned, env, endpoint, deadline)
        if status in ("timeout", "empty"):
            return 1
        if status == "ok":
            if server_ver != client_ver:
                sys.stderr.write(
                    f"sccache: daemon version {server_ver} differs from client {client_ver}\n"
                )
                return 2
            if allow_start:
                sys.stdout.write(f"{pinned}\n{client_ver}\n{ep_var}\n{ep_val}\n{cache_loc}\n")
            return 0
        if not allow_start:
            return 1
        time.sleep(min(POLL_SECS, max(0.0, deadline - time.monotonic())))


def _scope_variants(scope_dir: str) -> list[str]:
    if not scope_dir or scope_dir in ("/", "\\"):
        return []
    cleaned = scope_dir.rstrip("/\\")
    return sorted({cleaned, os.path.abspath(cleaned), os.path.realpath(cleaned)})


def _is_compiler_in_scope(args_line: str, scopes: list[str]) -> bool:
    if not scopes or not any(name in args_line for name in COMPILERS):
        return False
    for scope in scopes:
        esc = re.escape(scope)
        if re.search(rf"(?:^|\s)(?:--out-dir(?:=|\s+)|-o(?:=|\s+)?){esc}(?:[/\\]|\s|$)", args_line):
            return True
    return False


def _ancestors_from_map(my_pid: int, ppid_map: dict[int, int]) -> set[int]:
    out = {my_pid}
    cur = my_pid
    for _ in range(128):
        parent = ppid_map.get(cur, 0)
        if parent <= 1 or parent in out:
            break
        out.add(parent)
        cur = parent
    return out


def scan_step_linux(step_id: str, scopes: list[str]) -> list[int] | None:
    my_uid = os.geteuid()
    needle = f"CRANPOSE_SCCACHE_STEP_ID={step_id}".encode("utf-8")
    try:
        entries = os.listdir("/proc")
    except OSError:
        return None
    ppid_map: dict[int, int] = {}
    alive_pids: list[int] = []
    for entry in entries:
        if not entry.isdigit():
            continue
        pid = int(entry)
        try:
            if os.stat(f"/proc/{pid}").st_uid != my_uid:
                continue
            with open(f"/proc/{pid}/stat", encoding="utf-8", errors="replace") as sfh:
                stat_txt = sfh.read()
        except (FileNotFoundError, ProcessLookupError):
            continue
        except OSError:
            return None
        rp = stat_txt.rfind(")")
        fields = stat_txt[rp + 2 :].split() if rp >= 0 else []
        if len(fields) < 2 or fields[0] in ("Z", "X"):
            continue
        ppid_map[pid] = int(fields[1])
        alive_pids.append(pid)

    excluded = _ancestors_from_map(os.getpid(), ppid_map)
    hits: list[int] = []
    for pid in alive_pids:
        if pid in excluded:
            continue
        try:
            with open(f"/proc/{pid}/environ", "rb") as efh:
                env_raw = efh.read()
        except (FileNotFoundError, ProcessLookupError):
            continue
        except PermissionError:
            try:
                with open(f"/proc/{pid}/comm", encoding="utf-8", errors="replace") as cfh:
                    comm = cfh.read().strip()
            except (FileNotFoundError, ProcessLookupError):
                continue
            except OSError:
                return None
            if comm in COMPILERS:
                return None
            continue
        except OSError:
            return None
        if not env_raw:
            try:
                with open(f"/proc/{pid}/comm", encoding="utf-8", errors="replace") as cfh:
                    if cfh.read().strip() in COMPILERS:
                        return None
            except (FileNotFoundError, ProcessLookupError):
                continue
            except OSError:
                return None
        if needle in env_raw.split(b"\x00"):
            hits.append(pid)
            continue
        if scopes:
            try:
                with open(f"/proc/{pid}/cmdline", "rb") as cmd_fh:
                    cmd_raw = cmd_fh.read()
            except (FileNotFoundError, ProcessLookupError):
                continue
            except OSError:
                return None
            cmd_line = cmd_raw.replace(b"\x00", b" ").decode("utf-8", errors="replace")
            if _is_compiler_in_scope(cmd_line, scopes):
                hits.append(pid)
    return hits


def scan_step_ps(step_id: str, scopes: list[str], timeout: float) -> list[int] | None:
    if timeout <= 0:
        return None
    try:
        proc = subprocess.run(
            ["ps", "-U", str(os.geteuid()), "-Eww", "-o", "pid=,ppid=,state=,command="],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=min(timeout, 5.0),
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0 or not proc.stdout.strip():
        return None
    rows: list[tuple[int, str, str]] = []
    ppid_map: dict[int, int] = {}
    for line in proc.stdout.splitlines():
        m = re.match(r"^\s*(\d+)\s+(\d+)\s+(\S+)\s+(.*)$", line)
        if not m:
            continue
        pid, ppid, state, cmd = int(m.group(1)), int(m.group(2)), m.group(3), m.group(4)
        ppid_map[pid] = ppid
        rows.append((pid, state, cmd))
    excluded = _ancestors_from_map(os.getpid(), ppid_map)
    token_re = re.compile(rf"(?:^|\s)CRANPOSE_SCCACHE_STEP_ID={re.escape(step_id)}(?:\s|$)")
    hits: list[int] = []
    for pid, state, cmd in rows:
        if pid in excluded or state.startswith(("Z", "X")):
            continue
        if token_re.search(cmd) or _is_compiler_in_scope(cmd, scopes):
            hits.append(pid)
    return hits


def _norm_win_path(path: str) -> str:
    return re.sub(r"[\\/]+", "/", path.strip()).rstrip("/").lower()


def _parse_windows_scan(stdout: str, scopes: list[str]) -> list[int] | None:
    if not scopes or not stdout.strip():
        return None
    try:
        payload = json.loads(stdout)
    except json.JSONDecodeError:
        return None
    if not isinstance(payload, dict) or payload.get("ok") is not True or "procs" not in payload:
        return None
    procs = payload.get("procs")
    if isinstance(procs, dict):
        procs = [procs]
    elif procs is None:
        procs = []
    if not isinstance(procs, list):
        return None
    norm_scopes = [_norm_win_path(s) for s in scopes if _norm_win_path(s)]
    if not norm_scopes:
        return None
    hits: list[int] = []
    for entry in procs:
        if not isinstance(entry, dict):
            return None
        pid = entry.get("ProcessId")
        cmd = entry.get("CommandLine")
        # Missing or empty CommandLine means incomplete inspection: refuse recovery.
        if not isinstance(pid, int) or isinstance(pid, bool) or not isinstance(cmd, str) or not cmd.strip():
            return None
        norm_cmd = _norm_win_path(cmd)
        if any(s in norm_cmd for s in norm_scopes):
            hits.append(pid)
    return hits


def scan_step_windows(scopes: list[str], timeout: float) -> list[int] | None:
    if timeout <= 0 or not scopes:
        return None
    ps_cmd = (
        "$p = @(Get-CimInstance Win32_Process -ErrorAction Stop | "
        "Where-Object { $_.Name -in @('rustc.exe','clippy-driver.exe','rustdoc.exe') } | "
        "Select-Object ProcessId,Name,CommandLine); "
        "@{ ok = $true; procs = $p } | ConvertTo-Json -Depth 3 -Compress"
    )
    try:
        proc = subprocess.run(
            ["powershell", "-NoProfile", "-Command", ps_cmd],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=min(timeout, 5.0),
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    return _parse_windows_scan(proc.stdout, scopes)


def cmd_wait_compilers(step_id: str, scope_dir: str, wait_raw: str) -> int:
    wait_secs = parse_wait(wait_raw)
    if wait_secs is None:
        return 1
    deadline = time.monotonic() + wait_secs
    scopes = _scope_variants(scope_dir)
    while True:
        remaining = deadline - time.monotonic()
        if os.name == "nt":
            pids = scan_step_windows(scopes, remaining)
        elif os.path.isdir("/proc"):
            pids = scan_step_linux(step_id, scopes)
        else:
            pids = scan_step_ps(step_id, scopes, remaining)
        if pids is None:
            sys.stderr.write("sccache: process scan failed; refusing unwrapped rerun\n")
            return 1
        if not pids:
            return 0
        if time.monotonic() >= deadline:
            sys.stderr.write(
                f"sccache: compilers still running after {wait_raw}s ({pids}); refusing rerun\n"
            )
            return 1
        time.sleep(min(POLL_SECS, max(0.0, deadline - time.monotonic())))


def main(argv: list[str]) -> int:
    if len(argv) == 5 and argv[1] == "ensure":
        return cmd_ensure(argv[2], argv[3], argv[4], allow_start=True)
    if len(argv) == 5 and argv[1] == "alive":
        return cmd_ensure(argv[2], argv[3], argv[4], allow_start=False)
    if len(argv) == 5 and argv[1] == "wait-compilers":
        return cmd_wait_compilers(argv[2], argv[3], argv[4])
    sys.stderr.write("usage: sccache_probe.py <ensure|alive|wait-compilers> ...\n")
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
