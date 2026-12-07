#!/usr/bin/env python3
"""Bounded sccache client pinning, versioned endpoint setup and step draining."""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
import zlib

PORT_BASE = 4300
PORT_SPAN = 10000
MAX_UNIX_PATH_BYTES = 100
POLL_SECS = 0.05
CONNECT_CAP_SECS = 0.5
DOWNLOAD_CAP_SECS = 60.0
PINNED_VERSION = "0.21.0"
PINNED_COMMIT = "3d067ceb5b50bdfdc4a9f3151fea852965d8fe20"
PINNED_CRATE_URL = f"https://static.crates.io/crates/sccache/sccache-{PINNED_VERSION}.crate"
PINNED_CRATE_SHA256 = "f8c8beac42122890043ba20c1ec26cbbf38c59e3bda1734c24aeee3153f4621f"
PATCH_REL = os.path.join("patches", "sccache-no-eof-fallback.patch")
COMPILERS = ("rustc", "rustc.exe", "clippy-driver", "clippy-driver.exe", "rustdoc", "rustdoc.exe")


def sha256_file(path: str) -> str | None:
    digest = hashlib.sha256()
    try:
        with open(path, "rb") as fh:
            for chunk in iter(lambda: fh.read(65536), b""):
                digest.update(chunk)
    except OSError:
        return None
    return digest.hexdigest()


def patch_file_path() -> str:
    return os.path.join(os.path.dirname(os.path.abspath(__file__)), PATCH_REL)


def patch_tag() -> str | None:
    path = patch_file_path()
    if os.path.islink(path):
        sys.stderr.write(f"sccache: refusing symlink patch file {path}\n")
        return None
    digest = sha256_file(path)
    if not digest:
        sys.stderr.write(f"sccache: missing patch file {path}\n")
        return None
    return f"{PINNED_VERSION}-p{digest[:12]}"


def patched_client_path(real_home: str) -> str | None:
    tag = patch_tag()
    if not tag:
        return None
    ext = ".exe" if is_windows() else ""
    return os.path.join(real_home, ".cache", "cranpose", "sccache-clients", tag, f"sccache{ext}")


def verify_regular_owned_exec(path: str) -> bool:
    try:
        st = os.lstat(path)
    except OSError:
        return False
    if not stat.S_ISREG(st.st_mode) or not os.access(path, os.X_OK):
        return False
    if hasattr(os, "geteuid") and st.st_uid != os.geteuid():
        sys.stderr.write(f"sccache: pinned client {path} is not owned by current user\n")
        return False
    if os.name != "nt" and (stat.S_IMODE(st.st_mode) & 0o022):
        sys.stderr.write(f"sccache: refusing group/world-writable client {path}\n")
        return False
    return True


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
    if not verify_regular_owned_exec(dest):
        return None
    return dest


def acquire_lock_file(lock_path: str, deadline: float):
    if os.path.islink(lock_path):
        sys.stderr.write(f"sccache: refusing symlink lock file {lock_path}\n")
        return None
    fd = os.open(lock_path, os.O_CREAT | os.O_RDWR, 0o600)
    fh = os.fdopen(fd, "r+b")
    while True:
        try:
            if os.name == "nt":
                import msvcrt

                fh.seek(0)
                msvcrt.locking(fh.fileno(), msvcrt.LK_NBLCK, 1)
            else:
                import fcntl

                fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
            return fh
        except OSError:
            if time.monotonic() >= deadline:
                fh.close()
                return None
            time.sleep(min(POLL_SECS, max(0.0, deadline - time.monotonic())))


def release_lock_file(fh) -> None:
    try:
        if os.name == "nt":
            import msvcrt

            fh.seek(0)
            msvcrt.locking(fh.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl

            fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
    except OSError:
        pass
    finally:
        fh.close()


def fetch_verified_crate(real_home: str, deadline: float, archive_override: str | None) -> str | None:
    if archive_override is not None:
        if not os.path.isfile(archive_override) or os.path.islink(archive_override):
            sys.stderr.write(f"sccache: invalid source archive {archive_override}\n")
            return None
        got = sha256_file(archive_override)
        if got != PINNED_CRATE_SHA256:
            sys.stderr.write(
                f"sccache: archive sha256 mismatch: got {got}, want {PINNED_CRATE_SHA256}\n"
            )
            return None
        return archive_override

    src_dir = os.path.join(real_home, ".cache", "cranpose", "sccache-src")
    if not ensure_owned_dir(src_dir, 0o700):
        return None
    cached = os.path.join(src_dir, f"sccache-{PINNED_VERSION}.crate")
    if os.path.islink(cached):
        sys.stderr.write(f"sccache: refusing symlink cached archive {cached}\n")
        return None
    if os.path.isfile(cached):
        try:
            cst = os.lstat(cached)
        except OSError:
            return None
        if hasattr(os, "geteuid") and cst.st_uid != os.geteuid():
            sys.stderr.write(f"sccache: cached archive {cached} is not owned by current user\n")
            return None
        if sha256_file(cached) == PINNED_CRATE_SHA256:
            return cached
        sys.stderr.write(f"sccache: cached archive {cached} failed sha256 check\n")
        return None

    remaining = deadline - time.monotonic()
    if remaining <= 0:
        return None
    fd, tmp = tempfile.mkstemp(prefix=".crate-", dir=src_dir)
    try:
        digest = hashlib.sha256()
        req = urllib.request.Request(PINNED_CRATE_URL, headers={"User-Agent": "cranpose-sccache-setup"})
        with os.fdopen(fd, "wb") as out_fh, urllib.request.urlopen(
            req, timeout=min(remaining, DOWNLOAD_CAP_SECS)
        ) as resp:
            if not resp.geturl().startswith("https://"):
                sys.stderr.write(f"sccache: refusing non-HTTPS redirect {resp.geturl()}\n")
                return None
            while True:
                chunk = resp.read(65536)
                if not chunk:
                    break
                digest.update(chunk)
                out_fh.write(chunk)
        if digest.hexdigest() != PINNED_CRATE_SHA256:
            sys.stderr.write(
                f"sccache: downloaded archive sha256 mismatch: got {digest.hexdigest()}, want {PINNED_CRATE_SHA256}\n"
            )
            return None
        os.chmod(tmp, 0o444 if os.name != "nt" else 0o644)
        try:
            os.link(tmp, cached) if os.name != "nt" else os.rename(tmp, cached)
        except FileExistsError:
            if sha256_file(cached) != PINNED_CRATE_SHA256:
                return None
        return cached
    except (OSError, urllib.error.URLError) as exc:
        sys.stderr.write(f"sccache: failed to download {PINNED_CRATE_URL}: {exc}\n")
        return None
    finally:
        if os.path.lexists(tmp):
            try:
                os.unlink(tmp)
            except OSError:
                pass


def safe_extract_tar_gz(archive_path: str, dest_dir: str) -> bool:
    root = os.path.realpath(dest_dir)
    try:
        with tarfile.open(archive_path, "r:gz") as tf:
            members = tf.getmembers()
            for member in members:
                if member.issym() or member.islnk() or not (member.isfile() or member.isdir()):
                    sys.stderr.write(f"sccache: refusing unsafe tar entry {member.name}\n")
                    return False
                parts = member.name.replace("\\", "/").split("/")
                if member.name.startswith(("/", "\\")) or ".." in parts:
                    sys.stderr.write(f"sccache: refusing traversal tar entry {member.name}\n")
                    return False
                target = os.path.realpath(os.path.join(root, member.name))
                if os.path.commonpath([root, target]) != root:
                    sys.stderr.write(f"sccache: refusing escaping tar entry {member.name}\n")
                    return False
            for member in members:
                tf.extract(member, path=root)
    except (OSError, tarfile.TarError) as exc:
        sys.stderr.write(f"sccache: failed to extract {archive_path}: {exc}\n")
        return False
    return True


def run_build_cmd(cmd: list[str], cwd: str, env: dict[str, str], deadline: float) -> bool:
    remaining = deadline - time.monotonic()
    if remaining <= 0:
        return False
    kw: dict[str, object] = {
        "cwd": cwd,
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.PIPE,
        "env": env,
        "close_fds": True,
    }
    if os.name != "nt":
        kw["start_new_session"] = True
    try:
        proc = subprocess.Popen(cmd, **kw)
    except OSError as exc:
        sys.stderr.write(f"sccache: failed to launch {cmd[0]}: {exc}\n")
        return False
    try:
        _, err_b = proc.communicate(timeout=remaining)
    except subprocess.TimeoutExpired:
        kill_group(proc)
        sys.stderr.write(f"sccache: timed out running {cmd[0]}\n")
        return False
    if proc.returncode != 0:
        tail = "\n".join(err_b.decode("utf-8", errors="replace").splitlines()[-10:])
        sys.stderr.write(f"sccache: {cmd[0]} failed (rc={proc.returncode}):\n{tail}\n")
        return False
    return True


def cmd_install(real_home: str, wait_raw: str, archive_override: str | None) -> int:
    wait_secs = parse_wait(wait_raw)
    if wait_secs is None:
        sys.stderr.write(f"sccache: invalid build deadline {wait_raw!r}\n")
        return 1
    tag = patch_tag()
    dest = patched_client_path(real_home)
    if not tag or not dest:
        return 1
    deadline = time.monotonic() + wait_secs
    clean_env = dict(os.environ)
    for key in (
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "SCCACHE_SERVER_UDS",
        "SCCACHE_SERVER_PORT",
        "SCCACHE_CLIENT_SIDE",
        "SCCACHE_IGNORE_SERVER_IO_ERROR",
    ):
        clean_env.pop(key, None)
    clean_env["CARGO_INCREMENTAL"] = "0"

    if os.path.lexists(dest):
        if verify_regular_owned_exec(dest):
            ver, timed_out = read_version(dest, clean_env, deadline)
            if not timed_out and ver == PINNED_VERSION:
                sys.stdout.write(f"{dest}\n")
                return 0
        sys.stderr.write(f"sccache: existing pinned client {dest} failed verification\n")
        return 1

    clients_root = os.path.join(real_home, ".cache", "cranpose", "sccache-clients")
    if not ensure_owned_dir(clients_root, 0o700):
        return 1
    lock_path = os.path.join(clients_root, f".install-{tag}.lock")
    lock_fh = acquire_lock_file(lock_path, deadline)
    if lock_fh is None:
        sys.stderr.write(f"sccache: timed out waiting for install lock {lock_path}\n")
        return 1
    try:
        if verify_regular_owned_exec(dest):
            ver, timed_out = read_version(dest, clean_env, deadline)
            if not timed_out and ver == PINNED_VERSION:
                sys.stdout.write(f"{dest}\n")
                return 0
            return 1
        if not shutil.which("git") or not shutil.which("cargo"):
            sys.stderr.write("sccache: git and cargo are required to build pinned patched sccache\n")
            return 1
        archive = fetch_verified_crate(real_home, deadline, archive_override)
        if not archive:
            return 1
        build_dir = tempfile.mkdtemp(prefix=f"sccache-build-{tag}-")
        try:
            if not safe_extract_tar_gz(archive, build_dir):
                return 1
            src_dir = os.path.join(build_dir, f"sccache-{PINNED_VERSION}")
            manifest = os.path.join(src_dir, "Cargo.toml")
            vcs_path = os.path.join(src_dir, ".cargo_vcs_info.json")
            if not os.path.isfile(manifest) or not os.path.isfile(vcs_path):
                sys.stderr.write(f"sccache: missing expected crate metadata under {src_dir}\n")
                return 1
            try:
                with open(vcs_path, encoding="utf-8") as vcs_fh:
                    vcs_sha = json.load(vcs_fh).get("git", {}).get("sha1")
            except (OSError, ValueError, AttributeError):
                vcs_sha = None
            if vcs_sha != PINNED_COMMIT:
                sys.stderr.write(
                    f"sccache: crate commit mismatch: got {vcs_sha!r}, want {PINNED_COMMIT}\n"
                )
                return 1
            patch = patch_file_path()
            if not run_build_cmd(["git", "apply", "--check", patch], src_dir, clean_env, deadline):
                return 1
            if not run_build_cmd(["git", "apply", patch], src_dir, clean_env, deadline):
                return 1
            repo_root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
            target_dir = os.path.join(build_dir, "target")
            cargo_cmd = [
                "cargo",
                "build",
                "--release",
                "--locked",
                "--no-default-features",
                "--bin",
                "sccache",
                "--manifest-path",
                manifest,
                "--target-dir",
                target_dir,
            ]
            if not run_build_cmd(cargo_cmd, repo_root, clean_env, deadline):
                return 1
            ext = ".exe" if is_windows() else ""
            built_bin = os.path.join(target_dir, "release", f"sccache{ext}")
            ver, timed_out = read_version(built_bin, clean_env, deadline)
            if timed_out or ver != PINNED_VERSION:
                sys.stderr.write(f"sccache: built binary reported unexpected version {ver!r}\n")
                return 1
            pinned = pin_immutable_client(built_bin, tag, real_home)
            if not pinned or os.path.realpath(pinned) != os.path.realpath(dest):
                return 1
            sys.stdout.write(f"{pinned}\n")
            return 0
        finally:
            shutil.rmtree(build_dir, ignore_errors=True)
    finally:
        release_lock_file(lock_fh)


def clean_env_for_endpoint(var: str, val: str) -> dict[str, str]:
    env = dict(os.environ)
    env.pop("SCCACHE_SERVER_UDS", None)
    env.pop("SCCACHE_SERVER_PORT", None)
    env.pop("SCCACHE_CLIENT_SIDE", None)
    env.pop("SCCACHE_IGNORE_SERVER_IO_ERROR", None)
    env[var] = val
    return env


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
        proc = subprocess.Popen([bin_path, "--start-server"], **kw)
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
    tag = patch_tag()
    expected = patched_client_path(real_home)
    if not tag or not expected:
        return 1
    if not verify_regular_owned_exec(expected):
        sys.stderr.write(f"sccache: pinned patched client missing or invalid: {expected}\n")
        return 1
    if os.path.islink(src_bin) or os.path.realpath(src_bin) != os.path.realpath(expected):
        sys.stderr.write(
            f"sccache: refusing unpinned binary {src_bin} (expected patched {expected})\n"
        )
        return 1

    deadline = time.monotonic() + wait_secs
    base_env = dict(os.environ)
    base_env.pop("SCCACHE_CLIENT_SIDE", None)
    base_env.pop("SCCACHE_IGNORE_SERVER_IO_ERROR", None)

    client_ver, timed_out = read_version(expected, base_env, deadline)
    if timed_out or client_ver != PINNED_VERSION:
        sys.stderr.write(
            f"sccache: pinned client version {client_ver!r} does not match required {PINNED_VERSION}\n"
        )
        return 1
    pinned = expected

    derived = derive_endpoint(tag, real_home)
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
    if len(argv) == 3 and argv[1] == "path":
        dest = patched_client_path(argv[2])
        if not dest:
            return 1
        sys.stdout.write(f"{dest}\n")
        return 0
    if len(argv) in (4, 5) and argv[1] == "install":
        return cmd_install(argv[2], argv[3], argv[4] if len(argv) == 5 else None)
    if len(argv) == 5 and argv[1] == "ensure":
        return cmd_ensure(argv[2], argv[3], argv[4], allow_start=True)
    if len(argv) == 5 and argv[1] == "alive":
        return cmd_ensure(argv[2], argv[3], argv[4], allow_start=False)
    if len(argv) == 5 and argv[1] == "wait-compilers":
        return cmd_wait_compilers(argv[2], argv[3], argv[4])
    sys.stderr.write("usage: sccache_probe.py <path|install|ensure|alive|wait-compilers> ...\n")
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
