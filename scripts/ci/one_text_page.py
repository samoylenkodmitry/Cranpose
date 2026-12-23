#!/usr/bin/env python3
"""Compares what the page of one text downloads with its budget.

    one_text_page.py PKG BUDGET

PKG is the output folder of wasm-pack. BUDGET is
scripts/perf/one_text_page_budget.txt, which says what each line means.
"""

import gzip
import pathlib
import sys


def read_budget(path: pathlib.Path) -> "tuple[dict[str, float], list[str]]":
    numbers, absent = {}, []
    for line in path.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        key, value = line.split(" ", 1)
        if key == "absent":
            absent.append(value)
        else:
            numbers[key] = float(value)
    return numbers, absent


def main() -> int:
    if len(sys.argv) != 3:
        print(__doc__, file=sys.stderr)
        return 2
    page, budget = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
    (wasm_path,) = page.glob("*_bg.wasm")
    wasm = wasm_path.read_bytes()
    measured = {"bytes": len(wasm), "gzip": len(gzip.compress(wasm, 9, mtime=0))}
    limits, absent = read_budget(budget)
    failures = []
    for name, size in measured.items():
        limit = int(limits[name])
        slack = int(limit * limits["slack"] / 100)
        print(f"one-text page: {name} {size}, budget {limit} with a slack of {slack}")
        if size > limit + slack:
            failures.append(
                f"{name} rose by {size - limit}, over the slack of {slack}: every web application "
                "downloads this; link the new code only from what an application calls"
            )
        elif size < limit - slack:
            print(f"  it fell by {limit - size}: lower it in {budget}")
    code = wasm + b"".join(script.read_bytes() for script in page.rglob("*.js"))
    failures += [
        f"the page holds `{text}`, of a part that its application never asks for"
        for text in absent
        if text.encode() in code
    ]
    for failure in failures:
        print(f"one-text page: {failure}", file=sys.stderr)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
