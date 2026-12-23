#!/usr/bin/env python3
"""Gives each file of a checkout the time at which RECORD first saw its content.

    content_times.py RECORD

cargo compares the time of a source with the time of its build. A checkout sets
every time to now, so a target that a cache brought back would build again as a
whole. RECORD must come from the same cache entry as that target, and lie outside
of it: cargo marks as its own only a target that it creates. A path whose content
is new to RECORD gets the present time, and so does a folder that gained or lost a
name. The time of a content stays the same when a build fails halfway, so a unit
that never saw the content is stale in the next run too.
"""

import hashlib
import os
import pathlib
import subprocess
import sys
import time


def contents() -> dict[str, str]:
    listing = subprocess.run(["git", "ls-files", "-s", "-z"], capture_output=True, text=True, check=True).stdout
    found = {}
    names = {}
    for entry in listing.split("\0"):
        if not entry:
            continue
        head, path = entry.split("\t", 1)
        found[path] = head.split()[1]
        child = pathlib.PurePosixPath(path)
        for folder in child.parents:
            names.setdefault(str(folder), set()).add(child.name)
            child = folder
    for folder, children in names.items():
        found[folder] = hashlib.sha256("\0".join(sorted(children)).encode()).hexdigest()
    return found


def recorded(record: pathlib.Path) -> dict[tuple[str, str], int]:
    if not record.exists():
        return {}
    rows = (row.split("\t", 2) for row in record.read_text().split("\0") if row)
    return {(path, content): int(seen) for seen, content, path in rows}


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    record = pathlib.Path(argv[1])
    before = recorded(record)
    now = time.time_ns()
    seen = {(path, content): before.get((path, content), now) for path, content in contents().items()}
    # A folder last: the time of a file in it does not touch the folder's own.
    for (path, _), moment in sorted(seen.items(), key=lambda row: len(row[0][0]), reverse=True):
        os.utime(path, ns=(moment, moment), follow_symlinks=False)
    record.parent.mkdir(parents=True, exist_ok=True)
    record.write_text("".join(f"{moment}\t{content}\t{path}\0" for (path, content), moment in seen.items()))
    fresh = sorted(path for path, content in seen if (path, content) not in before)
    print(f"content_times: {len(fresh)} of {len(seen)} paths are new to {record}")
    for path in fresh[:20] if before else []:
        print(f"  {path}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
