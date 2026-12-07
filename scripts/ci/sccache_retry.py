#!/usr/bin/env python3
"""Single-writer staged compiler retry after sccache daemon loss.

Waits until no orphaned same-UID compiler is still targeting the same output,
compiles into a fresh private staging directory, rewrites staged path prefixes
in emitted dep-info files and compiler stdio, and atomically replaces outputs.
"""

from __future__ import annotations

import errno
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field

DEFAULT_WAIT_SECS = 60.0
POLL_INTERVAL_SECS = 0.05
STAGE_PREFIX = ".cranpose-sccache-retry."


@dataclass
class TargetSpec:
    out_dirs: set[str] = field(default_factory=set)
    out_files: set[str] = field(default_factory=set)
    crate_name: str | None = None
    extra_filename: str | None = None
    metadata: set[str] = field(default_factory=set)
    has_staging_target: bool = False


@dataclass
class RewritePlan:
    argv: list[str]
    stage_dirs: list[str]
    meta_files: list[str]
    primary_stage_dir: str | None
    primary_out_dir: str | None
    explicit_moves: list[tuple[str, str]]
    replacements: list[tuple[str, str]]


def path_variants(path: str, base_cwd: str | None = None) -> set[str]:
    if not path or path == "-":
        return set()
    cleaned = path.rstrip("/\\") or path
    variants = {cleaned}
    joined = path if os.path.isabs(path) or not base_cwd else os.path.join(base_cwd, path)
    abs_path = os.path.abspath(joined).rstrip("/\\") or os.path.abspath(joined)
    variants.add(abs_path)
    real_path = os.path.realpath(joined).rstrip("/\\") or os.path.realpath(joined)
    variants.add(real_path)
    return variants


def expand_response_args(argv: list[str]) -> list[str]:
    expanded: list[str] = []
    stop_flags = False
    for arg in argv:
        if not stop_flags and arg == "--":
            stop_flags = True
            expanded.append(arg)
            continue
        if not stop_flags and arg.startswith("@") and len(arg) > 1:
            resp_path = arg[1:]
            if os.path.isfile(resp_path):
                try:
                    with open(resp_path, "r", encoding="utf-8", errors="surrogateescape") as fh:
                        for line in fh:
                            expanded.append(line.rstrip("\r\n"))
                    continue
                except OSError:
                    pass
        expanded.append(arg)
    return expanded


def parse_codegen_opt(val: str, spec: TargetSpec) -> None:
    if val.startswith("extra-filename="):
        spec.extra_filename = val.split("=", 1)[1]
    elif val.startswith("metadata="):
        spec.metadata.add(val.split("=", 1)[1])


def extract_target_spec(argv: list[str], base_cwd: str | None = None) -> TargetSpec:
    spec = TargetSpec()
    tokens = expand_response_args(argv[1:])
    i = 0
    while i < len(tokens):
        tok = tokens[i]
        if tok == "--":
            break
        if tok == "--out-dir" and i + 1 < len(tokens):
            spec.out_dirs.update(path_variants(tokens[i + 1], base_cwd))
            spec.has_staging_target = True
            i += 2
            continue
        if tok.startswith("--out-dir="):
            spec.out_dirs.update(path_variants(tok.split("=", 1)[1], base_cwd))
            spec.has_staging_target = True
            i += 1
            continue
        if tok == "-o" and i + 1 < len(tokens):
            spec.out_files.update(path_variants(tokens[i + 1], base_cwd))
            spec.has_staging_target = True
            i += 2
            continue
        if tok.startswith("-o="):
            spec.out_files.update(path_variants(tok.split("=", 1)[1], base_cwd))
            spec.has_staging_target = True
            i += 1
            continue
        if tok.startswith("-o") and len(tok) > 2:
            spec.out_files.update(path_variants(tok[2:], base_cwd))
            spec.has_staging_target = True
            i += 1
            continue
        if tok == "--emit" and i + 1 < len(tokens):
            _record_emit_paths(tokens[i + 1], base_cwd, spec)
            i += 2
            continue
        if tok.startswith("--emit="):
            _record_emit_paths(tok.split("=", 1)[1], base_cwd, spec)
            i += 1
            continue
        if tok == "--crate-name" and i + 1 < len(tokens):
            spec.crate_name = tokens[i + 1]
            i += 2
            continue
        if tok.startswith("--crate-name="):
            spec.crate_name = tok.split("=", 1)[1]
            i += 1
            continue
        if tok == "-C" and i + 1 < len(tokens):
            parse_codegen_opt(tokens[i + 1], spec)
            i += 2
            continue
        if tok.startswith("-C") and len(tok) > 2:
            parse_codegen_opt(tok[2:], spec)
            i += 1
            continue
        i += 1
    return spec


def _record_emit_paths(emit_val: str, base_cwd: str | None, spec: TargetSpec) -> None:
    for item in emit_val.split(","):
        if "=" not in item:
            continue
        _, path = item.split("=", 1)
        if path and path != "-":
            spec.out_files.update(path_variants(path, base_cwd))
            spec.has_staging_target = True


def same_crate_or_unspecified(ours: str | None, theirs: str | None) -> bool:
    if ours is None or theirs is None:
        return True
    return ours == theirs


def same_set_or_unspecified(ours: set[str], theirs: set[str]) -> bool:
    if not ours or not theirs:
        return True
    return ours == theirs


def specs_conflict(ours: TargetSpec, theirs: TargetSpec) -> bool:
    if ours.out_files and (ours.out_files & theirs.out_files):
        return True
    if ours.out_dirs and (ours.out_dirs & theirs.out_dirs):
        return (
            same_crate_or_unspecified(ours.crate_name, theirs.crate_name)
            and same_crate_or_unspecified(ours.extra_filename, theirs.extra_filename)
            and same_set_or_unspecified(ours.metadata, theirs.metadata)
        )
    return False


def linux_ancestors(my_pid: int) -> set[int]:
    ancestors = {my_pid}
    cur = my_pid
    for _ in range(128):
        try:
            with open(f"/proc/{cur}/stat", "r", encoding="utf-8", errors="replace") as fh:
                stat_text = fh.read()
        except OSError:
            break
        close_paren = stat_text.rfind(")")
        if close_paren < 0:
            break
        fields = stat_text[close_paren + 2 :].split()
        if len(fields) < 2:
            break
        try:
            ppid = int(fields[1])
        except ValueError:
            break
        if ppid <= 1 or ppid in ancestors:
            break
        ancestors.add(ppid)
        cur = ppid
    return ancestors


def find_conflicts_linux(ours: TargetSpec) -> list[int]:
    my_uid = os.geteuid()
    excluded = linux_ancestors(os.getpid())
    conflicts: list[int] = []
    try:
        entries = os.listdir("/proc")
    except OSError:
        return []
    for entry in entries:
        if not entry.isdigit():
            continue
        pid = int(entry)
        if pid in excluded:
            continue
        proc_dir = f"/proc/{pid}"
        try:
            if os.stat(proc_dir).st_uid != my_uid:
                continue
            with open(f"{proc_dir}/stat", "r", encoding="utf-8", errors="replace") as sfh:
                stat_text = sfh.read()
            rparen = stat_text.rfind(")")
            if rparen >= 0:
                state_fields = stat_text[rparen + 2 :].split()
                if state_fields and state_fields[0] in ("Z", "X"):
                    continue
            with open(f"{proc_dir}/cmdline", "rb") as cfh:
                raw = cfh.read()
        except OSError:
            continue
        if not raw:
            continue
        argv = [part.decode("utf-8", errors="surrogateescape") for part in raw.rstrip(b"\x00").split(b"\x00")]
        if not argv:
            continue
        try:
            cwd = os.readlink(f"{proc_dir}/cwd")
        except OSError:
            cwd = None
        if specs_conflict(ours, extract_target_spec(argv, cwd)):
            conflicts.append(pid)
    return conflicts


def _ps_flag_matches(args_line: str, flag_names: tuple[str, ...], paths: set[str]) -> bool:
    for path in paths:
        escaped = re.escape(path)
        for flag in flag_names:
            if flag == "-o":
                pat = rf"(?:^|\s)-o(?:=|\s+)?{escaped}(?:$|\s)"
            else:
                pat = rf"(?:^|\s){re.escape(flag)}(?:=|\s+){escaped}/?(?:$|\s)"
            if re.search(pat, args_line):
                return True
    return False


def _ps_emit_matches(args_line: str, paths: set[str]) -> bool:
    for path in paths:
        escaped = re.escape(path)
        pat = rf"(?:^|\s)--emit(?:=|\s+)[^\s]*={escaped}(?:,|$|\s)"
        if re.search(pat, args_line):
            return True
    return False


def _ps_extract_opt(args_line: str, opt: str) -> str | None:
    match = re.search(rf"(?:^|\s){re.escape(opt)}(?:=|\s+)(\S+)", args_line)
    return match.group(1) if match else None


def _ps_extract_codegen(args_line: str, key: str) -> str | None:
    matches = re.findall(rf"(?:^|\s)-C\s*{re.escape(key)}=(\S+)", args_line)
    return matches[-1] if matches else None


def _ps_extract_codegen_set(args_line: str, key: str) -> set[str]:
    return set(re.findall(rf"(?:^|\s)-C\s*{re.escape(key)}=(\S+)", args_line))


def find_conflicts_ps(ours: TargetSpec) -> list[int]:
    my_uid = os.geteuid()
    my_pid = os.getpid()
    try:
        proc = subprocess.run(
            ["ps", "-u", str(my_uid), "-ww", "-o", "pid=,ppid=,state=,args="],
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=5.0,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return []
    rows: list[tuple[int, int, str, str]] = []
    ppid_map: dict[int, int] = {}
    for line in proc.stdout.splitlines():
        match = re.match(r"^\s*(\d+)\s+(\d+)\s+(\S+)\s+(.*)$", line)
        if not match:
            continue
        pid, ppid, state, args_line = (
            int(match.group(1)),
            int(match.group(2)),
            match.group(3),
            match.group(4),
        )
        rows.append((pid, ppid, state, args_line))
        ppid_map[pid] = ppid

    excluded = {my_pid}
    cur = my_pid
    for _ in range(128):
        parent = ppid_map.get(cur, 0)
        if parent <= 1 or parent in excluded:
            break
        excluded.add(parent)
        cur = parent

    conflicts: list[int] = []
    for pid, _, state, args_line in rows:
        if pid in excluded or state.startswith(("Z", "X")):
            continue
        file_hit = bool(ours.out_files) and (
            _ps_flag_matches(args_line, ("-o",), ours.out_files)
            or _ps_emit_matches(args_line, ours.out_files)
        )
        if file_hit:
            conflicts.append(pid)
            continue
        if ours.out_dirs and _ps_flag_matches(args_line, ("--out-dir",), ours.out_dirs):
            if (
                same_crate_or_unspecified(ours.crate_name, _ps_extract_opt(args_line, "--crate-name"))
                and same_crate_or_unspecified(ours.extra_filename, _ps_extract_codegen(args_line, "extra-filename"))
                and same_set_or_unspecified(ours.metadata, _ps_extract_codegen_set(args_line, "metadata"))
            ):
                conflicts.append(pid)
    return conflicts


def find_conflicting_pids(ours: TargetSpec) -> list[int]:
    if not ours.has_staging_target or os.name == "nt":
        return []
    if os.path.isdir("/proc"):
        return find_conflicts_linux(ours)
    return find_conflicts_ps(ours)


def wait_for_orphans(ours: TargetSpec, deadline: float) -> list[int]:
    while True:
        pids = find_conflicting_pids(ours)
        if not pids:
            return []
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            return pids
        time.sleep(min(POLL_INTERVAL_SECS, remaining))


def make_stage_dir(anchor_dir: str) -> str:
    os.makedirs(anchor_dir, exist_ok=True)
    parent = os.path.dirname(anchor_dir)
    if parent and os.path.isdir(parent) and os.access(parent, os.W_OK):
        try:
            return tempfile.mkdtemp(prefix=STAGE_PREFIX, dir=parent)
        except OSError:
            pass
    return tempfile.mkdtemp(prefix=STAGE_PREFIX, dir=anchor_dir)


def register_replacement(replacements: list[tuple[str, str]], staged: str, orig: str) -> None:
    if not staged or not orig or staged == orig:
        return
    for old_s in {staged, os.path.realpath(staged)}:
        replacements.append((old_s, orig))
        if " " in old_s:
            replacements.append((old_s.replace(" ", "\\ "), orig.replace(" ", "\\ ")))
        if "\\" in old_s:
            replacements.append((old_s.replace("\\", "\\\\"), orig.replace("\\", "\\\\")))


def build_rewrite_plan(argv: list[str]) -> RewritePlan:
    stage_dirs: list[str] = []
    meta_files: list[str] = []
    explicit_moves: list[tuple[str, str]] = []
    replacements: list[tuple[str, str]] = []
    dir_stage_map: dict[str, str] = {}
    used_staged_files: set[str] = set()
    primary_out_dir: str | None = None
    primary_stage_dir: str | None = None
    emit_counter = 0

    def stage_for_dir(dir_path: str) -> str:
        abs_dir = os.path.abspath(dir_path)
        existing = dir_stage_map.get(abs_dir)
        if existing is not None:
            return existing
        created = make_stage_dir(abs_dir)
        dir_stage_map[abs_dir] = created
        stage_dirs.append(created)
        return created

    def stage_for_file(file_path: str) -> str:
        nonlocal emit_counter
        abs_file = os.path.abspath(file_path)
        sdir = stage_for_dir(os.path.dirname(abs_file))
        base = os.path.basename(abs_file)
        candidate = os.path.join(sdir, base)
        if candidate in used_staged_files:
            emit_counter += 1
            sub = os.path.join(sdir, f"e{emit_counter}")
            os.makedirs(sub, exist_ok=True)
            candidate = os.path.join(sub, base)
        used_staged_files.add(candidate)
        explicit_moves.append((candidate, abs_file))
        register_replacement(replacements, candidate, file_path)
        return candidate

    def rewrite_emit(emit_val: str) -> tuple[str, bool]:
        changed = False
        out_items: list[str] = []
        for item in emit_val.split(","):
            if "=" not in item:
                out_items.append(item)
                continue
            kind, path = item.split("=", 1)
            if not path or path == "-":
                out_items.append(item)
                continue
            staged = stage_for_file(path)
            out_items.append(f"{kind}={staged}")
            changed = True
        return ",".join(out_items), changed

    def rewrite_tokens(tokens: list[str]) -> tuple[list[str], bool]:
        nonlocal primary_out_dir, primary_stage_dir
        out: list[str] = []
        changed = False
        i = 0
        while i < len(tokens):
            tok = tokens[i]
            if tok == "--":
                out.extend(tokens[i:])
                break
            if tok == "--out-dir" and i + 1 < len(tokens):
                orig = tokens[i + 1]
                sdir = stage_for_dir(orig)
                primary_out_dir = os.path.abspath(orig)
                primary_stage_dir = sdir
                register_replacement(replacements, sdir, orig.rstrip("/\\") or orig)
                out.extend(["--out-dir", sdir])
                changed = True
                i += 2
                continue
            if tok.startswith("--out-dir="):
                orig = tok.split("=", 1)[1]
                sdir = stage_for_dir(orig)
                primary_out_dir = os.path.abspath(orig)
                primary_stage_dir = sdir
                register_replacement(replacements, sdir, orig.rstrip("/\\") or orig)
                out.append(f"--out-dir={sdir}")
                changed = True
                i += 1
                continue
            if tok == "-o" and i + 1 < len(tokens):
                orig = tokens[i + 1]
                staged = stage_for_file(orig)
                out.extend(["-o", staged])
                changed = True
                i += 2
                continue
            if tok.startswith("-o="):
                orig = tok.split("=", 1)[1]
                staged = stage_for_file(orig)
                out.append(f"-o={staged}")
                changed = True
                i += 1
                continue
            if tok.startswith("-o") and len(tok) > 2:
                orig = tok[2:]
                staged = stage_for_file(orig)
                out.append(f"-o{staged}")
                changed = True
                i += 1
                continue
            if tok == "--emit" and i + 1 < len(tokens):
                new_val, emit_changed = rewrite_emit(tokens[i + 1])
                out.extend(["--emit", new_val])
                changed = changed or emit_changed
                i += 2
                continue
            if tok.startswith("--emit="):
                new_val, emit_changed = rewrite_emit(tok.split("=", 1)[1])
                out.append(f"--emit={new_val}")
                changed = changed or emit_changed
                i += 1
                continue
            if tok.startswith("@") and len(tok) > 1 and os.path.isfile(tok[1:]):
                resp_path = tok[1:]
                try:
                    with open(resp_path, "r", encoding="utf-8", errors="surrogateescape") as fh:
                        lines = [line.rstrip("\r\n") for line in fh]
                except OSError:
                    out.append(tok)
                    i += 1
                    continue
                new_lines, resp_changed = rewrite_tokens(lines)
                if resp_changed:
                    fd, tmp_resp = tempfile.mkstemp(prefix=".cranpose-sccache-resp.")
                    with os.fdopen(fd, "w", encoding="utf-8", errors="surrogateescape") as wfh:
                        wfh.write("\n".join(new_lines) + "\n")
                    meta_files.append(tmp_resp)
                    out.append(f"@{tmp_resp}")
                    changed = True
                else:
                    out.append(tok)
                i += 1
                continue
            out.append(tok)
            i += 1
        return out, changed

    rewritten_tail, _ = rewrite_tokens(argv[1:])
    dedup: dict[str, str] = {}
    for old_s, new_s in replacements:
        dedup.setdefault(old_s, new_s)
    ordered = sorted(dedup.items(), key=lambda pair: len(pair[0]), reverse=True)
    return RewritePlan(
        argv=[argv[0], *rewritten_tail],
        stage_dirs=stage_dirs,
        meta_files=meta_files,
        primary_stage_dir=primary_stage_dir,
        primary_out_dir=primary_out_dir,
        explicit_moves=explicit_moves,
        replacements=ordered,
    )


def apply_replacements_bytes(payload: bytes, replacements: list[tuple[str, str]]) -> bytes:
    if not payload or not replacements:
        return payload
    result = payload
    for old_s, new_s in replacements:
        old_b = old_s.encode("utf-8", errors="surrogateescape")
        new_b = new_s.encode("utf-8", errors="surrogateescape")
        if old_b in result:
            result = result.replace(old_b, new_b)
    return result


def rewrite_dep_files(plan: RewritePlan) -> None:
    if not plan.replacements:
        return
    for sdir in plan.stage_dirs:
        for root, _, files in os.walk(sdir):
            for name in files:
                if not name.endswith(".d"):
                    continue
                full = os.path.join(root, name)
                with open(full, "rb") as fh:
                    data = fh.read()
                updated = apply_replacements_bytes(data, plan.replacements)
                if updated != data:
                    with open(full, "wb") as fh:
                        fh.write(updated)


def replace_entry(src: str, dst: str, deadline: float) -> None:
    dst_parent = os.path.dirname(dst)
    if dst_parent:
        os.makedirs(dst_parent, exist_ok=True)
    if os.path.isdir(src) and not os.path.islink(src):
        if os.path.isdir(dst) and not os.path.islink(dst):
            shutil.rmtree(dst)
        elif os.path.lexists(dst):
            os.unlink(dst)
        try:
            os.replace(src, dst)
        except OSError as exc:
            if exc.errno != errno.EXDEV:
                raise
            shutil.copytree(src, dst, symlinks=True)
            shutil.rmtree(src)
        return

    if os.path.isdir(dst) and not os.path.islink(dst):
        shutil.rmtree(dst)
    while True:
        try:
            os.replace(src, dst)
            return
        except PermissionError:
            if os.name != "nt" or time.monotonic() >= deadline:
                raise
            time.sleep(POLL_INTERVAL_SECS)
        except OSError as exc:
            if exc.errno != errno.EXDEV:
                raise
            fd, tmp_dst = tempfile.mkstemp(prefix=".cranpose-promote.", dir=dst_parent)
            os.close(fd)
            try:
                shutil.copy2(src, tmp_dst)
                os.replace(tmp_dst, dst)
            except BaseException:
                if os.path.lexists(tmp_dst):
                    os.unlink(tmp_dst)
                raise
            os.unlink(src)
            return


def promote_outputs(plan: RewritePlan, deadline: float) -> None:
    for src, dst in plan.explicit_moves:
        if os.path.lexists(src):
            replace_entry(src, dst, deadline)

    if plan.primary_stage_dir and plan.primary_out_dir and os.path.isdir(plan.primary_stage_dir):
        for name in sorted(os.listdir(plan.primary_stage_dir)):
            src = os.path.join(plan.primary_stage_dir, name)
            dst = os.path.join(plan.primary_out_dir, name)
            if os.path.isdir(src) and not os.path.islink(src) and not os.listdir(src):
                os.rmdir(src)
                continue
            replace_entry(src, dst, deadline)

    # Companion outputs emitted next to `-o` (for example `.d`, `.pdb`, `.dSYM`).
    if plan.primary_stage_dir is None and plan.explicit_moves:
        stage_to_dest = {
            os.path.dirname(src): os.path.dirname(dst)
            for src, dst in plan.explicit_moves
            if os.path.dirname(src) in plan.stage_dirs
        }
        for sdir, ddir in stage_to_dest.items():
            if not os.path.isdir(sdir):
                continue
            for name in sorted(os.listdir(sdir)):
                src = os.path.join(sdir, name)
                if os.path.isdir(src) and not os.path.islink(src) and not os.listdir(src):
                    os.rmdir(src)
                    continue
                replace_entry(src, os.path.join(ddir, name), deadline)


def main(argv: list[str]) -> int:
    if len(argv) < 3 or argv[1] != "--":
        sys.stderr.write("usage: sccache_retry.py -- <compiler> [args...]\n")
        return 2
    compiler_argv = argv[2:]

    wait_raw = os.environ.get("CRANPOSE_SCCACHE_RETRY_WAIT_SECS", str(DEFAULT_WAIT_SECS))
    try:
        wait_secs = float(wait_raw)
    except ValueError:
        wait_secs = DEFAULT_WAIT_SECS
    if wait_secs <= 0:
        wait_secs = DEFAULT_WAIT_SECS

    spec = extract_target_spec(compiler_argv, os.getcwd())
    if not spec.has_staging_target:
        proc = subprocess.run(compiler_argv, check=False)
        return proc.returncode

    deadline = time.monotonic() + wait_secs
    stuck = wait_for_orphans(spec, deadline)
    if stuck:
        pid_list = ", ".join(str(p) for p in stuck)
        sys.stderr.write(
            f"sccache_wrapper: refusing retry after {wait_raw}s; compiler still writing target output (pid: {pid_list})\n"
        )
        return 1

    plan = build_rewrite_plan(compiler_argv)
    try:
        proc = subprocess.run(
            plan.argv,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        out_bytes = apply_replacements_bytes(proc.stdout, plan.replacements)
        err_bytes = apply_replacements_bytes(proc.stderr, plan.replacements)

        if proc.returncode == 0:
            stuck = wait_for_orphans(spec, max(deadline, time.monotonic() + 5.0))
            if stuck:
                pid_list = ", ".join(str(p) for p in stuck)
                sys.stderr.write(
                    f"sccache_wrapper: refusing promote; compiler still writing target output (pid: {pid_list})\n"
                )
                return 1
            rewrite_dep_files(plan)
            promote_outputs(plan, max(deadline, time.monotonic() + 5.0))

        if out_bytes:
            sys.stdout.buffer.write(out_bytes)
            sys.stdout.buffer.flush()
        if err_bytes:
            sys.stderr.buffer.write(err_bytes)
            sys.stderr.buffer.flush()
        return proc.returncode
    finally:
        for meta in plan.meta_files:
            try:
                if os.path.lexists(meta):
                    os.unlink(meta)
            except OSError:
                pass
        for sdir in plan.stage_dirs:
            shutil.rmtree(sdir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
