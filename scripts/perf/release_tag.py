#!/usr/bin/env python3
"""Resolves the latest semver release tag for nightly benchmark comparisons.

Replaces `git describe --tags --abbrev=0 --match 'v*'`, which breaks ties
lexicographically when two tags share a commit (picking `v0.29.2` over
`v0.30.0`) and misses a release tag whose `release: vX.Y.Z [skip ci]` commit
was created off `main` when `main` moved while `publish_forks` ran
(`scripts/ci/release_sync.sh`).

Also detects when `HEAD` already carries the same Cranpose tree as that
release (the exact tagged commit, an identical tree, or only post-release
`apps/isolated-demo/` updates) so nightly comparisons skip comparing a release
against itself.

Usage:
  release_tag.py [--repo DIR] [--head REV]
  release_tag.py --baseline [--repo DIR] [--head REV]
  release_tag.py --same-as-head TAG [--repo DIR] [--head REV]
"""

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SEMVER_TAG = re.compile(r'^v(\d+)\.(\d+)\.(\d+)$')
# Post-release commits that publish.yml lands on main without touching Cranpose
# or any benchmark app.
RELEASE_ONLY_PREFIXES = ('apps/isolated-demo/',)


def git(*args, cwd=None, check=True):
    result = subprocess.run(['git', *args], cwd=REPO if cwd is None else cwd, capture_output=True, text=True)
    if check and result.returncode != 0:
        raise subprocess.CalledProcessError(result.returncode, ['git', *args], result.stdout, result.stderr)
    return result


def parse_semver(tag):
    match = SEMVER_TAG.fullmatch(tag)
    return tuple(int(part) for part in match.groups()) if match else None


def is_ancestor(ancestor, descendant, cwd=REPO):
    return git('merge-base', '--is-ancestor', ancestor, descendant, cwd=cwd, check=False).returncode == 0


def is_release_metadata_commit(commit, tag, cwd=REPO):
    """Whether `commit` is the single-parent `release: TAG [skip ci]` commit
    `release_sync.sh` creates on top of the tagged commit."""
    parents = git('rev-list', '--parents', '-n', '1', commit, cwd=cwd).stdout.strip().split()
    if len(parents) != 2:
        return False
    subject = git('log', '-1', '--format=%s', commit, cwd=cwd).stdout.strip()
    return subject == f'release: {tag} [skip ci]'


def tag_reaches(commit, tag, head, cwd=REPO):
    if is_ancestor(commit, head, cwd=cwd):
        return True
    return is_release_metadata_commit(commit, tag, cwd=cwd) and is_ancestor(f'{commit}^', head, cwd=cwd)


def latest_release(head='HEAD', cwd=REPO):
    """The highest semver `vX.Y.Z` tag reachable from `head` (including a
    detached `release: vX.Y.Z [skip ci]` commit whose parent is an ancestor of
    `head`), or `None` when none exists."""
    tags = git('tag', '--list', 'v*', cwd=cwd).stdout.splitlines()
    candidates = [(version, tag) for tag in tags if (version := parse_semver(tag)) is not None]
    candidates.sort(reverse=True)
    for _, tag in candidates:
        commit = git('rev-list', '-n', '1', tag, cwd=cwd).stdout.strip()
        if commit and tag_reaches(commit, tag, head, cwd=cwd):
            return tag
    return None


def same_as_release(head, tag, cwd=REPO):
    """Whether `head` builds the same Cranpose revision as `tag` (same commit,
    identical tree, or only post-release `apps/isolated-demo/` updates)."""
    head_commit = git('rev-parse', f'{head}^{{commit}}', cwd=cwd).stdout.strip()
    release_commit = git('rev-list', '-n', '1', tag, cwd=cwd).stdout.strip()
    if head_commit == release_commit:
        return True
    changed = [line for line in git('diff', '--name-only', release_commit, head_commit, cwd=cwd).stdout.splitlines()
               if line]
    if not changed:
        return True
    if all(path.startswith(RELEASE_ONLY_PREFIXES) for path in changed):
        return tag_reaches(release_commit, tag, head_commit, cwd=cwd)
    return False


def baseline_release(head='HEAD', cwd=REPO):
    """The latest release tag to compare against `head`, or `None` when no tag
    exists or `head` already matches that release."""
    tag = latest_release(head, cwd=cwd)
    if tag is None or same_as_release(head, tag, cwd=cwd):
        return None
    return tag


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('--repo', type=Path, default=REPO)
    parser.add_argument('--head', default='HEAD')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--baseline', action='store_true',
                      help='print the latest release tag only when HEAD differs from it')
    mode.add_argument('--same-as-head', metavar='TAG',
                      help='exit 0 when HEAD matches TAG, 1 otherwise')
    args = parser.parse_args()
    if args.same_as_head is not None:
        sys.exit(0 if same_as_release(args.head, args.same_as_head, cwd=args.repo) else 1)
    tag = baseline_release(args.head, cwd=args.repo) if args.baseline else latest_release(args.head, cwd=args.repo)
    if tag:
        print(tag)


if __name__ == '__main__':
    main()
