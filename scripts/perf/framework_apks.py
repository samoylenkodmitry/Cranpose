#!/usr/bin/env python3
"""Add Cranpose main and release to the shared Android benchmark APKs."""

import argparse
import shutil
from pathlib import Path

from nightly import ANDROID, BENCH, REPO, build, release_has, release_tree_at
from release_tag import baseline_release, latest_release


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--apks', required=True, type=Path)
    parser.add_argument('--release-tree', type=Path, default=Path.home() / 'perf-nightly' / 'release-tree')
    args = parser.parse_args()
    release_apk = args.apks / 'cranpose-release.apk'
    release_apk.unlink(missing_ok=True)
    shutil.copy(build(REPO), args.apks / 'cranpose.apk')
    release = baseline_release()
    if release is None:
        tag = latest_release()
        reason = f'HEAD matches {tag}' if tag else 'no reachable release tag'
        print(f'{reason}: no cranpose-release', flush=True)
        return
    if (release_has(release, BENCH / 'measure.py', "'gauntlet': '")
            and release_has(release, ANDROID / 'app/build.gradle.kts', 'perfCompareSuffix')):
        shutil.copy(build(release_tree_at(args.release_tree, release), '.release'), release_apk)
    else:
        print(f'{release} draws no gauntlet: no cranpose-release', flush=True)


if __name__ == '__main__':
    main()
