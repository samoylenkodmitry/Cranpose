#!/usr/bin/env python3
"""Removes the linked git worktrees of one owner's repositories that nobody
has used for a day, then the build output of their checkouts unused as long.

usage: stale_worktrees.py [--apply] [--max-idle-hours H] [--salvage-dir DIR]
                          [--owner NAME] --root DIR [--root DIR ...]

An agent's worktree outlives its task whenever the agent stops before
`just worktree-done`, and a worktree with a build directory holds gigabytes.
This finds every repository up to three levels under each root (a `.git`
directory, or a `.git` file whose common dir names the repository) whose
`origin` belongs to --owner (by default the owner of this script's own
repository), lists its linked worktrees wherever they live, and hands each one
idle for at least --max-idle-hours (default 24) to
`worktree_done.sh --salvage`: uncommitted work and commits on no remote are
saved first (ignored files too, build and cache directories aside), and a
locked worktree or one a live process uses stays.

A checkout's last use is the newest of its index, HEAD, HEAD log and
FETCH_HEAD (git rewrites them on status, checkout, add, commit and fetch), its
list of worktrees, its top directory, and every changed or untracked file in
it, so an agent that edits files without running git still counts as using
it.

Then `target_gc.sh --idle-only` reclaims the cargo and Gradle build output of
every checkout left, primary checkouts included, that nobody used for as long
and no build wrote for as long. An agent's separate clone of a repository
holds as much build output as a worktree and outlives its task the same way.
A new worktree's seeded target keeps the file times of the target it copies,
so the checkout's own use decides. Registrations of vanished worktrees stay.

Skipped: repositories and worktrees inside a GitHub Actions `_work` directory,
whose workflows own them, and the worktree this runs from. The walk never
lists the home folders whose listing waits on a macOS privacy prompt
(Desktop, Documents, Downloads, Movies, Music, Pictures, Public) and never
crosses a mount point below a root, as a network volume can hang a listing
as long. One sweep runs at a time on a host. Without --apply it only
reports. It always exits 0, so a sweep never fails the command it runs in.
"""
import argparse
import fcntl
import os
import re
import subprocess
import sys
import time

SKIPPED_DIRS = {"target", "build", "node_modules", "Library"}
# The home folders whose listing waits on a macOS privacy consent prompt. A
# mounted volume's listing can wait on its server or a prompt there too. Linux
# has neither wait, and its Btrfs subvolumes read as mount points.
PRIVATE_HOME_DIRS = {"Desktop", "Documents", "Downloads", "Movies", "Music", "Pictures", "Public"}
MACOS = sys.platform == "darwin"
HERE = os.path.dirname(os.path.abspath(__file__))
DONE = os.path.join(HERE, "worktree_done.sh")
GC = os.path.join(HERE, "target_gc.sh")
# A git hook exports the variables of its own repository, and a caller's
# GIT_CONFIG_* overrides (an excludes file, say) would change what a status
# reports in every repository below; none may reach these git runs.
ENV = {
    k: v for k, v in os.environ.items()
    if k not in {
        "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX", "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG", "GIT_CONFIG_PARAMETERS", "GIT_CONFIG_COUNT",
    } and not re.match(r"GIT_CONFIG_(KEY|VALUE)_\d+$", k)
}


def git(cwd, *args):
    result = subprocess.run(["git", "-C", cwd, *args], capture_output=True, text=True, env=ENV)
    return result.stdout.strip() if result.returncode == 0 else ""


def owner_of(url):
    parts = [p for p in re.split(r"[/:]", url.rstrip("/").removesuffix(".git")) if p]
    return parts[-2] if len(parts) >= 2 else ""


def in_actions_work(path):
    return "_work" in path.split(os.sep)


def repositories(root, owner, depth=3):
    found = set()
    home = os.path.realpath(os.path.expanduser("~"))
    stack = [(os.path.realpath(os.path.expanduser(root)), 0)]
    while stack:
        path, level = stack.pop()
        try:
            names = os.listdir(path)
        except OSError:
            continue
        if ".git" in names:
            common = git(path, "rev-parse", "--path-format=absolute", "--git-common-dir")
            if os.path.basename(common) == ".git":
                repo = os.path.realpath(os.path.dirname(common))
                if owner_of(git(repo, "remote", "get-url", "origin")) == owner:
                    found.add(repo)
        if level == depth:
            continue
        for name in names:
            child = os.path.join(path, name)
            if (name.startswith(".") or name in SKIPPED_DIRS or os.path.islink(child)
                    or (MACOS and ((path == home and name in PRIVATE_HOME_DIRS)
                                   or os.path.ismount(child)))):
                continue
            if os.path.isdir(child):
                stack.append((child, level + 1))
    return found


def linked_worktrees(repo):
    for record in git(repo, "worktree", "list", "--porcelain").split("\n\n"):
        fields = dict(line.partition(" ")[::2] for line in record.splitlines())
        tree = fields.get("worktree", "")
        if tree and os.path.realpath(tree) != repo:
            yield tree, "locked" in fields


def idle_hours(tree, now):
    git_dir = git(tree, "rev-parse", "--path-format=absolute", "--git-dir")
    if not git_dir:
        return None
    names = ("index", "HEAD", os.path.join("logs", "HEAD"), "FETCH_HEAD", "worktrees")
    paths = [os.path.join(git_dir, n) for n in names]
    paths.append(tree)
    status = subprocess.run(
        ["git", "--no-optional-locks", "-C", tree, "status", "--porcelain=v1", "-z",
         "--untracked-files=all", "--ignore-submodules=none"],
        capture_output=True, text=True, env=ENV,
    ).stdout
    entries = status.split("\0")
    index = 0
    while index < len(entries):
        entry = entries[index]
        index += 1
        if len(entry) < 4:
            continue
        paths.append(os.path.join(tree, entry[3:].rstrip("/")))
        if entry[0] in "RC":
            index += 1
    stamps = [os.path.getmtime(p) for p in paths if os.path.exists(p)]
    return (now - max(stamps)) / 3600 if stamps else None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--max-idle-hours", type=float, default=24.0)
    cache = os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache"))
    parser.add_argument("--salvage-dir", default=os.path.join(cache, "cranpose", "worktree-salvage"))
    parser.add_argument("--owner", default=owner_of(git(HERE, "remote", "get-url", "origin")))
    parser.add_argument("--root", action="append", required=True)
    args = parser.parse_args()
    if not args.owner:
        print("stale worktrees: no owner (this repository has no origin); nothing swept")
        return 0

    os.makedirs(os.path.join(cache, "cranpose"), exist_ok=True)
    lock = open(os.path.join(cache, "cranpose", "stale-worktrees.lock"), "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError:
        print("stale worktrees: another sweep runs on this host; nothing swept")
        return 0

    now = time.time()
    here = os.path.realpath(os.getcwd())
    repos = set()
    for root in args.root:
        repos |= repositories(root, args.owner)
    owned = sorted(r for r in repos if not in_actions_work(r))
    stale = 0
    for repo in owned:
        for tree, locked in linked_worktrees(repo):
            real = os.path.realpath(tree)
            if (locked or not os.path.isdir(tree) or in_actions_work(real)
                    or here == real or here.startswith(real + os.sep)):
                continue
            hours = idle_hours(tree, now)
            if hours is None or hours < args.max_idle_hours:
                continue
            stale += 1
            print(f"{tree}: idle {hours:.0f} h")
            command = [DONE, "--salvage", args.salvage_dir, tree]
            if not args.apply:
                command.insert(1, "--dry-run")
            result = subprocess.run(command, capture_output=True, text=True, env=ENV)
            for line in (result.stdout + result.stderr).splitlines():
                print(f"  {line}")
    print(f"stale worktrees: {stale} idle {args.max_idle_hours:g} h or more "
          f"in {len(repos)} repositories of {args.owner}")

    minutes = str(max(1, round(args.max_idle_hours * 60)))
    idle_outputs = 0
    for repo in owned:
        trees = [repo] + [tree for tree, _ in linked_worktrees(repo) if os.path.isdir(tree)]
        idle = [tree for tree in trees
                if (hours := idle_hours(tree, now)) is not None and hours >= args.max_idle_hours]
        if not idle:
            continue
        command = [GC, "--repo", repo, "--idle-only", "--min-size-mb", "0",
                   "--max-idle-minutes", minutes]
        for tree in idle:
            command += ["--idle-checkout", tree]
        if args.apply:
            command.append("--apply")
        result = subprocess.run(command, capture_output=True, text=True, env=ENV)
        lines = [line for line in result.stdout.splitlines()
                 if "(unused " in line or "FAILED" in line]
        lines += result.stderr.splitlines()
        idle_outputs += sum("(unused " in line for line in lines)
        if lines:
            print(f"{repo}:")
        for line in lines:
            print(f"  {line}")
    print(f"idle build output: {idle_outputs} unused {args.max_idle_hours:g} h or more")
    return 0


if __name__ == "__main__":
    sys.exit(main())
