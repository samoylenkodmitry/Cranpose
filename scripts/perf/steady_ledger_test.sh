#!/usr/bin/env bash
# The verdicts of steady_ledger.sh's comparison: the nightly fails only when a
# value rises past its budget plus its spread (and 2% of the budget for
# copied bytes), or a row and its budget do not match up. Also the sums of
# valgrind's allocator trace, which give the bytes that `realloc` copies and
# the bytes left live, and the rows of a bench's counts.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

failures=0
work_dir="$(mktemp -d)"
trap 'chmod -R u+w "$work_dir" 2>/dev/null || true; rm -r -- "$work_dir"' EXIT

cat > "$work_dir/budget.txt" <<'BUDGET'
wall-t20 malloc 2.00 0.00
wall-t20 copied 31556 10
wall-t20-start group:node 4.00 0.02
dashboard malloc 33.90 0.50
wall-t20 live 0.00 0.00
feed live 8.83 0.00
feed live_bytes 1000 100
BUDGET
cat > "$work_dir/groups.txt" <<'GROUPS'
node 1.0 new_with_virtual.* @ crates/cranpose-ui/
GROUPS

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

# expect DESCRIPTION STATUS PATTERN ROWS: the comparison of ROWS with the
# budget exits with STATUS and prints PATTERN.
expect() {
    local output actual=0
    printf '%s\n' "$4" > "$work_dir/rows.txt"
    output=$("$HERE/steady_ledger.sh" --compare "$work_dir/rows.txt" "$work_dir/budget.txt" \
        "$work_dir/groups.txt") || actual=$?
    check "$1" "$2" "$3" "$output" "$actual"
}

at_budget="wall-t20 malloc 2.00
wall-t20 copied 31556
wall-t20-start group:node 4.00
dashboard malloc 33.90
wall-t20 live 0.00
feed live 8.83
feed live_bytes 1000"

expect "values at their budgets pass" 0 "wall-t20 .* ok" "$at_budget"
expect "a rise inside the spread passes" 0 "dashboard .* ok" "${at_budget/33.90/34.30}"
expect "a rise past the spread fails" 1 "dashboard .* ROSE malloc" "${at_budget/33.90/34.50}"
# Copied bytes have 2% of their budget on top of their spread: 31556 + 10 + 631.
expect "copied bytes inside 2% past the spread pass" 0 "wall-t20 .* ok" "${at_budget/31556/32197}"
expect "copied bytes past 2% beyond the spread fail" 1 "wall-t20 .* ROSE copied" "${at_budget/31556/32198}"
expect "a group that rises fails" 1 "wall-t20-start .* ROSE group:node" "${at_budget/4.00/4.10}"
expect "the start row prints its groups with their targets" 0 "node 4.00 \[1\]" "$at_budget"
expect "a fall passes and names the value" 0 "wall-t20 .* fell malloc" \
    "${at_budget/2.00/1.00}"
# The feed's scene changes in its window, so its live count follows the
# scene's phase; the still wall must leave nothing live.
expect "a phased row's live count stays out of the verdict" 0 "feed .* ok" \
    "${at_budget/8.83/30.00}"
expect "a still row that leaves blocks live fails" 1 "wall-t20 .* ROSE live" \
    "${at_budget/live 0.00/live 0.50}"
# A phased row's bytes left live stay in the verdict, with no share of the
# budget beyond their spread: 1000 + 100 + 0.5.
expect "a phased row's live bytes inside the spread pass" 0 "feed .* ok" \
    "${at_budget/live_bytes 1000/live_bytes 1100}"
expect "a phased row's live bytes past the spread fail" 1 "feed .* ROSE live_bytes" \
    "${at_budget/live_bytes 1000/live_bytes 1101}"
expect "a value with no budget fails" 1 "feed .* ROSE malloc (no budget)" "$at_budget
feed malloc 500.00"
expect "a budget with no value fails" 1 "dashboard .*missing from the run: malloc" \
    "$(head -3 <<< "$at_budget")"

# valgrind's `--trace-malloc=yes` lines: a `realloc` keeps the smaller of the
# old and the new size, also for a block of an aligned allocation, whose
# address comes on a line of its own, and for a block whose address comes
# after another thread's call; `free(0x0)` frees nothing; a phase line can
# land inside a call's line.
trace=$(python3 "$HERE/steady_ledger.py" trace <<'TRACE'
--7-- malloc(100) = 0x10
steady_frames: phase steady
--7-- posix_memalign(al 128, size 512)
--7--  = 0x80
--7-- realloc(0x10,40) = 0x20
--7-- realloc(0x80,1024) = 0x90
--7-- realloc(0x0,8) = 0xA0
--7-- calloc(4,8) = 0xB0
--7-- free(0x0)
--7-- free(0x20)
--7-- malloc(64)free(0x0)
--7--  = 0xC0
--7-- realloc(0xC0,10) = 0xD0
--7-- malloc(8)steady_frames: phase end
--7--  = 0xE0
==7== Total: 99 bytes in 1 blocks
TRACE
)
check "the trace sums each phase and keeps other lines" 0 \
    "steady_ledger trace steady fresh=4 realloc=4 free=1 realloc_bytes=562 live_bytes=982" "$trace" 0
check "the trace passes valgrind's own lines through" 0 "Total: 99 bytes" "$trace" 0

# A bench row's bytes left live a frame come from the window's
# `steady_live_bytes`; a binary that prints none, or the process's
# `live_bytes` alone, gives the row no such value.
# row_values NAME COUNTS: the rows of a run of one row with those counts.
row_values() {
    local run="$work_dir/rows-$1"
    mkdir -p "$run"
    echo "$1" > "$run/order"
    echo "steady_frames warmup=60 frames=60 start_malloc=1 start_realloc=0 start_free=0 nodes=0 $2" \
        > "$run/$1.count"
    echo "steady_ledger trace steady fresh=0 realloc=0 free=0 realloc_bytes=0 live_bytes=0" > "$run/$1.copy"
    echo '{"ftbl": [], "pps": []}' > "$run/$1.copy.json"
    echo '{"ftbl": [], "pps": []}' > "$run/$1.empty.json"
    python3 "$HERE/steady_ledger.py" rows "$run" 60 none "$work_dir/groups.txt" "$work_dir"
}
rows_out=$(row_values counted "malloc=120 realloc=6 free=60 steady_live_bytes=3000")
check "a row's live bytes are the window's a frame" 0 "^counted live_bytes 50.000000$" "$rows_out" 0
rows_out=$(row_values held "malloc=120 realloc=6 free=60 live_bytes=3000")
actual=0
grep -q "live_bytes" <<< "$rows_out" && actual=1
check "a row without the window's bytes has no live bytes" 0 "^held live 1.000000$" "$rows_out" "$actual"

# An A/B against a base that has no live bytes prints none for its
# difference and marks no change.
printf '%s\n' "feed malloc 244.17" > "$work_dir/base-rows.txt"
printf '%s\n' "feed malloc 244.17" "feed live_bytes 50" > "$work_dir/head-rows.txt"
diff_out=$(python3 "$HERE/steady_ledger.py" diff "$work_dir/budget.txt" "$work_dir/groups.txt" \
    "$work_dir/base-rows.txt" "$work_dir/head-rows.txt")
check "a value the base lacks has no difference" 0 \
    "^feed  *244.17  *+0.00  *-  *-  *-  *-  *50  *-  *-  *-  *-  *-$" "$diff_out" 0

# An A/B archives the whole repository, from a copy of the script three
# levels down and run from a subdirectory: the archive holds the top's
# Cargo.toml and only then lacks the bench app's example, so the base build
# stops at once.
repo="$work_dir/repo"
mkdir -p "$repo/a/b/c"
touch "$repo/Cargo.toml"
cp "$HERE"/steady_ledger.sh "$HERE"/steady_ledger.py "$repo/a/b/c/"
# The host's git config stays out: a runner can sign every commit or run
# hooks.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
git -C "$repo" init -q
git -C "$repo" add .
git -C "$repo" -c commit.gpgsign=false -c tag.gpgsign=false -c user.name=test \
    -c user.email=test@example.invalid -c core.hooksPath=/dev/null commit -q -m tree
actual=0
output=$(cd "$repo/a/b" && STEADY_LEDGER_SHARED="$work_dir/shared" bash c/steady_ledger.sh \
    --dir "$work_dir/run" --base HEAD 2>&1) || actual=$?
check "an A/B archives the repository's top from a subdirectory" 2 "holds no steady_frames example" \
    "$output" "$actual"

# Lock hierarchy: fatlto must acquire the host shared lock BEFORE fatlto.lock
# (never inside STEADY_LEDGER_FATLTO=held), so standalone A/Bs match CI's
# host-lock -> fatlto.lock order and cannot deadlock beside a queued
# --exclusive turnstile waiter.
lock_repo="$work_dir/lock-repo"
mkdir -p "$lock_repo/scripts/ci" "$lock_repo/scripts/perf"
touch "$lock_repo/Cargo.toml" "$lock_repo/scripts/dev_build_common.sh"
cp "$HERE"/steady_ledger.sh "$HERE"/steady_ledger.py "$lock_repo/scripts/perf/"
cat > "$lock_repo/scripts/ci/with_host_lock.sh" <<'LOCK'
#!/usr/bin/env bash
set -euo pipefail
echo "LOCK_ORDER mode=$1 fatlto=${STEADY_LEDGER_FATLTO:-unset}"
shift
exec "$@"
LOCK
chmod +x "$lock_repo/scripts/ci/with_host_lock.sh"
git -C "$lock_repo" init -q
git -C "$lock_repo" add .
git -C "$lock_repo" -c commit.gpgsign=false -c tag.gpgsign=false -c user.name=test \
    -c user.email=test@example.invalid -c core.hooksPath=/dev/null commit -q -m tree
actual=0
output=$(cd "$lock_repo" && STEADY_LEDGER_SHARED="$work_dir/lock-shared" \
    bash scripts/perf/steady_ledger.sh --dir "$work_dir/lock-run" --base HEAD 2>&1) || actual=$?
check "base build acquires host shared lock before fatlto.lock" 2 \
    "LOCK_ORDER mode=--shared fatlto=unset" "$output" "$actual"

# Remote --base-tar starts with $lock unset and extracts with_host_lock.sh from
# the archive before taking fatlto.lock.
git -C "$lock_repo" archive HEAD > "$work_dir/lock-base.tar"
actual=0
output=$(STEADY_LEDGER_SHARED="$work_dir/lock-remote-shared" \
    bash "$HERE/steady_ledger.sh" --dir "$work_dir/lock-remote-run" \
    --base-tar "$work_dir/lock-base.tar" deadbeef 2>&1) || actual=$?
check "remote base-tar extracts and acquires host shared lock before fatlto.lock" 2 \
    "LOCK_ORDER mode=--shared fatlto=unset" "$output" "$actual"

if [ "$failures" -gt 0 ]; then
    echo "$failures steady ledger check(s) failed" >&2
    exit 1
fi
