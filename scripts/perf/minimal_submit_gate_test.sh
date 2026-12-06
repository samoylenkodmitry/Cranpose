#!/usr/bin/env bash
# Offline contract tests for scripts/perf/minimal_submit_gate.sh (#2192).
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

failures=0
work_dir="$(mktemp -d)"
trap 'chmod -R u+w "$work_dir" 2>/dev/null || true; rm -r -- "$work_dir"' EXIT

check() {
    local description=$1 status=$2 pattern=$3 output=$4 actual=$5
    if [ "$actual" -eq "$status" ] && grep -q -- "$pattern" <<< "$output"; then
        echo "ok: $description"
    else
        echo "FAIL: $description (exit $actual)" >&2
        echo "$output" >&2
        failures=$((failures + 1))
    fi
}

cat > "$work_dir/budget.txt" <<'BUDGET'
uncached        bin       56906.3      0.0
uncached        crw       17985.0      0.0
cached-layer    bin       45606.8     14.1
cached-layer    crw       19886.5      2.3
retained-chunk  bin       38854.0     24.0
retained-chunk  crw       14853.1     28.0
BUDGET

at_budget="uncached bin 56906.3
uncached crw 17985.0
cached-layer bin 45606.8
cached-layer crw 19886.5
retained-chunk bin 38854.0
retained-chunk crw 14853.1"

expect_compare() {
    local output actual=0
    printf '%s\n' "$4" > "$work_dir/rows.txt"
    output=$("$HERE/minimal_submit_gate.sh" --compare "$work_dir/rows.txt" "$work_dir/budget.txt") || actual=$?
    check "$1" "$2" "$3" "$output" "$actual"
}

expect_compare "values at budget pass" 0 "uncached .* ok" "$at_budget"
expect_compare "rise inside spread passes" 0 "cached-layer .* ok" "${at_budget/45606.8/45620.0}"
expect_compare "regression like #2764 (+24 Ir/f) fails" 1 "uncached .* ROSE bin" "${at_budget/56906.3/56930.3}"
expect_compare "rise past spread fails" 1 "cached-layer .* ROSE crw" "${at_budget/19886.5/19889.0}"
expect_compare "lower value passes and prints fell" 0 "uncached .* fell bin" "${at_budget/56906.3/56800.0}"
expect_compare "missing run row fails" 1 "retained-chunk .* missing from the run" "$(head -4 <<< "$at_budget")"
expect_compare "unexpected extra row fails" 1 "extra .* ROSE bin (no budget)" "$at_budget
extra bin 10.0"

# Synthetic Callgrind profile with compressed ob/fn IDs, inclusive calls= lines,
# and self-cost lines that follow calls inside the same function block.
cat > "$work_dir/sample.out" <<'CG'
events: Ir
ob=(1) /tmp/target/release/deps/wall_full_repaint-abc123
fn=(1) cranpose_render_wgpu::render::GpuRenderer::render
10 400
cfn=(2) libc.so.6::memcpy
calls=1 0
10 9999
12 450
+1 150
fn=(3) desktop_app::bench_helper
20 600
cfn=(2)
calls=2 0
20 7777
* 400
ob=(2) /usr/lib/libc.so.6
fn=(2)
30 5000
ob=(1)
fn=(1)
11 200
summary: 7200
CG

actual=0
parsed=$("$HERE/minimal_submit_gate.sh" --parse-out uncached 20 "$work_dir/sample.out") || actual=$?
check "parse-out sums BIN self Ir including lines after calls= without counting calls= or libc" 0 "^uncached bin 110.0$" "$parsed" "$actual"
check "parse-out sums cranpose_render_wgpu self Ir before and after calls=" 0 "^uncached crw 60.0$" "$parsed" "$actual"

cat > "$work_dir/empty.out" <<'CG'
events: Ir
summary: 0
CG
actual=0
parsed=$("$HERE/minimal_submit_gate.sh" --parse-out uncached 20 "$work_dir/empty.out" 2>&1) || actual=$?
check "zero-instruction toggle miss fails loudly" 2 "collected zero instructions" "$parsed" "$actual"

if [ "$failures" -gt 0 ]; then
    echo "$failures minimal submit gate check(s) failed" >&2
    exit 1
fi
