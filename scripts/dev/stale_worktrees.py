#!/usr/bin/env python3
"""Removes the linked git worktrees nobody has used for a day.

usage: stale_worktrees.py [--apply] [--max-idle-hours H] [--salvage-dir DIR]
                          --root DIR [--root DIR ...]

An agent's worktree outlives its task whenever the agent stops before
`just worktree-done`, and a worktree with a build directory holds gigabytes.
This finds every repository up to three levels under each root (a `.git`
directory, or a `.git` file whose common dir names the repository), lists its
linked worktrees wherever they live, and hands each one idle for at least
--max-idle-hours (default 24) to `worktree_done.sh --salvage`: uncommitted work
and commits on no remote are saved first, and a locked worktree or one a live
process uses stays. A worktree's last use is the newest of its index, HEAD and
HEAD log, which git rewrites on status, checkout, add and commit.

Repositories inside a GitHub Actions `_work` directory are skipped: their
worktrees belong to the workflows that made them. So is the worktree this
runs from. Registrations of worktrees whose directory is gone are pruned.
Without --apply it only reports. It always exits 0, so a sweep never fails
the command it runs in.
"""
import argparse
import os
import subprocess
import sys
import time

SKIPPED_DIRS = {"target", "build", "node_modules", "Library"}
DONE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "worktree_done.sh")
# A git hook exports these for its own repository; left set, every `git -C`
# below would act on that repository instead of the one it names.
REPOSITORY_VARIABLES = {
    "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX", "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
}
ENV = {k: v for k, v in os.environ.items() if k not in REPOSITORY_VARIABLES}


def git(cwd, *args):
    result = subprocess.run(["git", "-C", cwd, *args], capture_output=True, text=True, env=ENV)
    return result.stdout.strip() if result.returncode == 0 else ""


def repositories(root, depth=3):
    found = set()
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
                found.add(os.path.realpath(os.path.dirname(common)))
        if level == depth:
            continue
        for name in names:
            child = os.path.join(path, name)
            if name.startswith(".") or name in SKIPPED_DIRS or os.path.islink(child):
                continue
            if os.path.isdir(child):
                stack.append((child, level + 1))
    return found


def linked_worktrees(repo):
    records = git(repo, "worktree", "list", "--porcelain").split("\n\n")
    for record in records:
        fields = dict(line.partition(" ")[::2] for line in record.splitlines())
        tree = fields.get("worktree", "")
        if tree and os.path.realpath(tree) != repo:
            yield tree, "locked" in fields


def idle_hours(tree, now):
    git_dir = git(tree, "rev-parse", "--path-format=absolute", "--git-dir")
    stamps = [
        os.path.getmtime(p)
        for p in (os.path.join(git_dir, n) for n in ("index", "HEAD", os.path.join("logs", "HEAD")))
        if git_dir and os.path.exists(p)
    ]
    return (now - max(stamps)) / 3600 if stamps else None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--max-idle-hours", type=float, default=24.0)
    parser.add_argument(
        "--salvage-dir",
        default=os.path.join(os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")),
                             "cranpose", "worktree-salvage"),
    )
    parser.add_argument("--root", action="append", required=True)
    args = parser.parse_args()

    now = time.time()
    here = os.path.realpath(os.getcwd())
    repos = set()
    for root in args.root:
        repos |= repositories(root)
    stale = 0
    for repo in sorted(r for r in repos if "_work" not in r.split(os.sep)):
        pruned = False
        for tree, locked in linked_worktrees(repo):
            real = os.path.realpath(tree)
            if not os.path.isdir(tree):
                if not pruned and args.apply:
                    git(repo, "worktree", "prune")
                    pruned = True
                print(f"pruned the registration of {tree}, whose directory is gone"
                      if args.apply else f"would prune the registration of {tree}")
                continue
            if locked or here == real or here.startswith(real + os.sep):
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
    print(f"stale worktrees: {stale} idle {args.max_idle_hours:g} h or more in {len(repos)} repositories")
    return 0


if __name__ == "__main__":
    sys.exit(main())
