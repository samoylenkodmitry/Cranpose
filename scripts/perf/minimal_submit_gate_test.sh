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
uncached        rest     309971.00    20.00
uncached        frees        93.40     0.05
cached-layer    rest     191453.20    20.00
cached-layer    frees        71.64     0.05
retained-chunk  rest     186051.40    20.00
retained-chunk  frees        69.95     0.05
BUDGET

at_budget="uncached rest 309971.00
uncached frees 93.40
uncached total 322696.10
uncached alloc 12725.10
uncached bin 54585.10
uncached crw 18527.60
cached-layer rest 191453.20
cached-layer frees 71.64
cached-layer total 199152.50
cached-layer alloc 7699.30
cached-layer bin 43998.90
cached-layer crw 20167.80
retained-chunk rest 186051.40
retained-chunk frees 69.95
retained-chunk total 195537.10
retained-chunk alloc 9485.70
retained-chunk bin 37851.30
retained-chunk crw 15432.00"

expect_compare() {
    local output actual=0
    printf '%s\n' "$4" > "$work_dir/rows.txt"
    output=$("$HERE/minimal_submit_gate.sh" --compare "$work_dir/rows.txt" "$work_dir/budget.txt") || actual=$?
    check "$1" "$2" "$3" "$output" "$actual"
}

expect_compare "values at budget pass" 0 "uncached .*rest .* ok" "$at_budget"
expect_compare "rise inside spread passes" 0 "cached-layer .*rest .* ok" "${at_budget/191453.20/191470.00}"
expect_compare "rise like cached-layer's at 2f806fa3c (+480 Ir/f) fails" 1 "cached-layer .*rest .* ROSE rest" "${at_budget/191453.20/191933.00}"
expect_compare "rise past spread fails" 1 "retained-chunk .*rest .* ROSE rest" "${at_budget/186051.40/186072.00}"
expect_compare "one more free a frame fails" 1 "cached-layer .*frees .* ROSE frees" "${at_budget/71.64/72.64}"
expect_compare "lower value passes and prints fell" 0 "uncached .*rest .* fell rest" "${at_budget/309971.00/309900.00}"
expect_compare "an allocator swing in the total passes" 0 "cached-layer .*total .* diagnostic, not gated" "${at_budget/199152.50/199840.90}"
expect_compare "a bin rise while the rest holds passes" 0 "uncached .*bin .* diagnostic, not gated" "${at_budget/54585.10/56000.00}"
expect_compare "missing run row fails" 1 "retained-chunk .*rest .*missing from the run" "$(head -12 <<< "$at_budget")"
expect_compare "unexpected extra row fails" 1 "extra .*rest .* ROSE rest (no budget)" "$at_budget
extra rest 10.0"

printf 'uncached bin 54545.9 46.0\n' > "$work_dir/bin-budget.txt"
actual=0
output=$("$HERE/minimal_submit_gate.sh" --compare "$work_dir/rows.txt" "$work_dir/bin-budget.txt" 2>&1) || actual=$?
check "a budget of a diagnostic metric is refused" 2 "not gated" "$output" "$actual"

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
cfn=(4) malloc
calls=3 0
21 900
cfn=(5) free
calls=4 0
22 500
ob=(2) /usr/lib/libc.so.6
fn=(2)
30 5000
fn=(4)
40 800
cfn=(5)
calls=1 0
40 60
fn=(5)
50 560
ob=(1)
fn=(1)
11 200
summary: 8620
CG

actual=0
parsed=$("$HERE/minimal_submit_gate.sh" --parse-out uncached 20 "$work_dir/sample.out") || actual=$?
check "parse-out reads the total of every object from the summary" 0 "^uncached total 431.00$" "$parsed" "$actual"
check "parse-out sums the inclusive Ir of calls into the allocator from outside it" 0 "^uncached alloc 70.00$" "$parsed" "$actual"
check "parse-out gates the total less the allocator calls" 0 "^uncached rest 361.00$" "$parsed" "$actual"
check "parse-out counts frees from outside the allocator only" 0 "^uncached frees 0.20$" "$parsed" "$actual"
check "parse-out sums BIN self Ir including lines after calls= without counting calls= or libc" 0 "^uncached bin 110.00$" "$parsed" "$actual"
check "parse-out sums cranpose_render_wgpu self Ir before and after calls=" 0 "^uncached crw 60.00$" "$parsed" "$actual"

cat > "$work_dir/empty.out" <<'CG'
events: Ir
summary: 0
CG
actual=0
parsed=$("$HERE/minimal_submit_gate.sh" --parse-out uncached 20 "$work_dir/empty.out" 2>&1) || actual=$?
check "zero-instruction toggle miss fails loudly" 2 "collected zero instructions" "$parsed" "$actual"

# A shared lock held by the caller deadlocks the exclusive callgrind pass, so
# the gate refuses at once and says why on its own stderr.
mkdir -p "$work_dir/stub"
printf '#!/bin/sh\nexit 0\n' > "$work_dir/stub/valgrind"
chmod +x "$work_dir/stub/valgrind"
actual=0
output=$(PATH="$work_dir/stub:$PATH" CRANPOSE_HOST_LOCK_HELD=shared \
    "$HERE/minimal_submit_gate.sh" --binary "$work_dir/stub/valgrind" --skip-assert --dir "$work_dir/gate" 2>&1) || actual=$?
check "the callgrind pass under a shared host lock names the lock" 2 "needs the exclusive host lock" "$output" "$actual"

if [ "$failures" -gt 0 ]; then
    echo "$failures minimal submit gate check(s) failed" >&2
    exit 1
fi
