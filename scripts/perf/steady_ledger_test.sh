#!/usr/bin/env bash
# The verdicts of steady_ledger.sh's comparison: the nightly fails only when a
# value rises past its budget plus its spread (and 2% of the budget for
# copied bytes, half a call for a row that presents), or a row and its budget
# do not match up. Also the sums of
# valgrind's allocator trace, which give the bytes that `realloc` copies.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

failures=0
work_dir="$(mktemp -d)"
trap 'chmod -R u+w "$work_dir" 2>/dev/null || true; rm -r -- "$work_dir"' EXIT

cat > "$work_dir/budget.txt" <<'BUDGET'
wall-t20 malloc 2.00 0.00
wall-t20 copied 31556 10
wall-t20-start group:node 4.00 0.02
wall-t20-start held 630 0
wall-t20-start held:node 264 0
dashboard malloc 33.90 0.50
wall-t20 live 0.00 0.00
feed live 8.83 0.00
feed-present malloc 20.00 0.10
feed-present peak_malloc 30.00 0.00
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
wall-t20-start held 629.62
wall-t20-start held:node 264.31
dashboard malloc 33.90
wall-t20 live 0.00
feed live 8.83
feed-present malloc 20.00
feed-present peak_malloc 30.00"

expect "values at their budgets pass" 0 "wall-t20 .* ok" "$at_budget"
expect "a rise inside the spread passes" 0 "dashboard .* ok" "${at_budget/33.90/34.30}"
expect "a rise past the spread fails" 1 "dashboard .* ROSE malloc" "${at_budget/33.90/34.50}"
# Copied bytes have 2% of their budget on top of their spread: 31556 + 10 + 631.
expect "copied bytes inside 2% past the spread pass" 0 "wall-t20 .* ok" "${at_budget/31556/32197}"
expect "copied bytes past 2% beyond the spread fail" 1 "wall-t20 .* ROSE copied" "${at_budget/31556/32198}"
# The GPU times the buffers that a presenting row makes anew: 20 + 0.1 + 0.5
# calls a frame and 30 + 2 in the busiest one.
expect "a few buffers that a presenting row makes anew pass" 0 "feed-present .* ok" \
    "$(sed 's/20.00$/20.60/; s/30.00$/32.00/' <<< "$at_budget")"
expect "a call more in every frame of a presenting row fails" 1 "feed-present .* ROSE malloc$" \
    "$(sed 's/20.00$/21.00/; s/30.00$/31.00/' <<< "$at_budget")"
expect "a burst in one frame of a presenting row fails" 1 "feed-present .* ROSE peak_malloc$" \
    "$(sed 's/30.00$/33.00/' <<< "$at_budget")"
expect "a group that rises fails" 1 "wall-t20-start .* ROSE group:node" "${at_budget/4.00/4.10}"
expect "the start row prints its groups with their targets" 0 "node 4.00 \[1\]" "$at_budget"
expect "a byte more that a node keeps fails" 1 "wall-t20-start .* ROSE held$" "${at_budget/629.62/630.62}"
expect "a byte more of one group fails" 1 "wall-t20-start .* ROSE held:node" "${at_budget/264.31/265.31}"
expect "the start row prints the bytes that a node keeps" 0 \
    "holds 630 bytes a node at its end: node 264" "$at_budget"
expect "a fall passes and names the value" 0 "wall-t20 .* fell malloc" \
    "${at_budget/2.00/1.00}"
# The feed's scene changes in its window, so its live count follows the
# scene's phase; the still wall must leave nothing live.
expect "a phased row's live count stays out of the verdict" 0 "feed .* ok" \
    "${at_budget/8.83/30.00}"
expect "a still row that leaves blocks live fails" 1 "wall-t20 .* ROSE live" \
    "${at_budget/live 0.00/live 0.50}"
expect "a value with no budget fails" 1 "feed .* ROSE malloc (no budget)" "$at_budget
feed malloc 500.00"
expect "a budget with no value fails" 1 "dashboard .*missing from the run: malloc" \
    "$(head -3 <<< "$at_budget")"
# A row above its budget is counted again, and the lower count of each value
# stays: another run does not repeat one event in the counted frames.
printf '%s\n' "${at_budget/4.00/4.10}" > "$work_dir/first.txt"
printf '%s\n' "${at_budget/33.90/35.00}" > "$work_dir/again.txt"
printf '%s\n' "$at_budget" > "$work_dir/calm.txt"
risen() {
    python3 "$HERE/steady_ledger.py" risen "$1" "$work_dir/budget.txt" " feed " " wall-t20 "
}
check "a start that rose names its layout" 0 "^wall-t20$" "$(risen "$work_dir/first.txt")" 0
check "rows at their budgets name none" 0 "^$" "$(risen "$work_dir/calm.txt")" 0
expect "the lower count of each value passes" 0 "wall-t20-start .* ok" \
    "$(python3 "$HERE/steady_ledger.py" quietest "$work_dir/first.txt" "$work_dir/again.txt")"
# Only an A/B counts instructions, so the nightly leaves their budget out.
echo "wall-t20 instructions 100.00 0.00" >> "$work_dir/budget.txt"
expect "an instruction budget stays out of the nightly's verdict" 0 "wall-t20 .* ok" "$at_budget"

# A budget goes down to the highest value of the runs, and only when all of
# them fell below it.
cp "$work_dir/budget.txt" "$work_dir/lower.txt"
fell="${at_budget/malloc 2.00/malloc 1.204}"
fell="${fell/31556/20000}"
printf '%s\n' "${fell/8.83/1.00}" > "$work_dir/run-1.txt"
printf '%s\n' "${fell/33.90/20.00}" > "$work_dir/run-2.txt"
actual=0
output=$("$HERE/steady_ledger.sh" --lower "$work_dir/lower.txt" "$work_dir/run-1.txt" "$work_dir/run-2.txt") || actual=$?
check "the values that fell in both runs are lowered" 0 "^2 budgets lowered" "$output" "$actual"
output=$(diff <(sed -e 's/^wall-t20 malloc 2.00 /wall-t20 malloc 1.21 /' -e 's/ 31556 / 20000 /' "$work_dir/budget.txt") \
    <(sed -E 's/ +/ /g' "$work_dir/lower.txt") && echo "the rest stays") || actual=1
check "a lowered budget is the highest value, rounded up" 0 "the rest stays" "$output" "$actual"

# An A/B's instructions: callgrind counts the same code alike, so any change
# marks a row; a row whose budget gives its instructions a spread marks only
# a change past that spread.
echo "feed instructions 3800000.00 6000.00" > "$work_dir/ab-budget.txt"
printf '%s\n' "gauntlet-t12 instructions 36495227.000000" "feed instructions 3799631.000000" \
    > "$work_dir/ab-base.txt"
# ab DESCRIPTION PATTERN HEAD_ROWS...: the A/B of the head's rows with the base
# prints PATTERN.
ab() {
    local description=$1 pattern=$2 output actual=0
    shift 2
    printf '%s\n' "$@" > "$work_dir/ab-head.txt"
    output=$(python3 "$HERE/steady_ledger.py" diff "$work_dir/ab-budget.txt" "$work_dir/groups.txt" \
        "$work_dir/ab-base.txt" "$work_dir/ab-head.txt") || actual=$?
    check "$description" 0 "$pattern" "$output" "$actual"
}
ab "equal instructions are not marked" 'gauntlet-t12 .*%$' \
    "gauntlet-t12 instructions 36495227.000000" "feed instructions 3799631.000000"
ab "one more instruction in 60 frames is marked" 'gauntlet-t12 .*% \*$' \
    "gauntlet-t12 instructions 36495227.016667" "feed instructions 3799631.000000"
ab "instructions inside the row's spread are not marked" 'feed .*%$' \
    "gauntlet-t12 instructions 36495227.000000" "feed instructions 3805631.000000"
ab "instructions past the row's spread are marked" 'feed .*% \*$' \
    "gauntlet-t12 instructions 36495227.000000" "feed instructions 3805632.000000"

# The functions behind a change: each one's own instructions a frame, without
# those of its calls, under one name whatever the build adds to it. A library
# without symbols is one function. The C library works for the function that
# calls it; the GPU driver, what the C library does for it and the caller of
# `main` count in no row.
# profile SIDE SHAPE_COST COPY_COST SUFFIX DRIVER_COST: the feed's 60 frames
# under callgrind.
profile() {
    mkdir -p "$work_dir/runs/$1"
    echo feed > "$work_dir/runs/$1/order"
    local all=$(($2 + $3 + 780 + 3 * $5))
    printf '%s\n' "cmd:  /ledger/app --frames=60" "summary: $((all + 9000 * $5))" \
        "ob=(1) /ledger/app" "fn=(1) app::frame" "10 600" \
        "cfn=(2) text::shape$4" "calls=60 20" "+1 $2" \
        "cob=(2) /usr/lib/libc.so.6" "cfn=(3) 0x000a1230" "calls=60 0" "* $((120 + $3))" "* 60" \
        "cob=(3) /usr/lib/libvulkan_lvp.so" "cfn=(5) lvp_queue_submit" "calls=60 0" "* $((3 * $5))" "" \
        "fn=(2)" "20 $2" "" "ob=(2)" "fn=(3)" "0 120" "cfn=(4) 0x000a2340" "calls=60 0" "* $3" "" \
        "fn=(4)" "0 $3" "" \
        "ob=(3)" "fn=(5)" "0 $5" "cob=(2)" "cfn=(6) memcpy" "calls=60 0" "* $5" \
        "cob=(4) ???" "cfn=(7) 0x00001230" "calls=60 0" "* $5" "" \
        "ob=(2)" "fn=(6)" "0 $5" "" "ob=(4)" "fn=(7)" "0 $5" "" \
        "ob=(1)" "fn=(8) (below main)" "cob=(2)" "cfn=(8)" "calls=1 0" "* $all" \
        "cob=(2)" "cfn=(9) __libc_start_main@@GLIBC_2.34" "calls=1 0" "* $all" "" \
        "totals: $all" > "$work_dir/runs/$1/feed.instr.out"
}
profile base 6000 0 .llvm.123 6000
profile head 6600 60 .llvm.456 90000
instructions=$(python3 "$HERE/steady_ledger.py" instructions "$work_dir/runs/head" 60 wall-t20)
check "the instructions of a row are the program's and those of its C library calls" 0 \
    "^feed instructions 124.000000$" "$instructions" 0
functions=$(python3 "$HERE/steady_ledger.py" functions "$work_dir/runs/base" "$work_dir/runs/head" 60 wall-t20)
check "a change of instructions names its function" 0 "100.0  *110.0  *[+]10.0  text::shape$" "$functions" 0
check "a library without symbols is one function" 0 "2.0  *3.0  *[+]1.0  libc.so.6$" "$functions" 0
check "the GPU driver is behind no change" 0 "^feed [+]11.0$" "$functions" 0
check "a change in a call stays out of its caller" 0 "^0$" "$(grep -c 'app::frame' <<< "$functions" || true)" 0

# valgrind's `--trace-malloc=yes` lines: a `realloc` keeps the smaller of the
# old and the new size, also for a block of an aligned allocation, whose
# address comes on a line of its own, and for a block whose address comes
# after another call; `free(0x0)` frees nothing.
trace=$(python3 "$HERE/steady_ledger.py" trace <<'TRACE'
--7-- malloc(100) = 0x10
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
--7-- malloc(8)
--7--  = 0xE0
==7== Total: 99 bytes in 1 blocks
TRACE
)
check "the trace sums the calls and keeps other lines" 0 \
    "steady_ledger trace fresh=5 realloc=4 free=1 realloc_bytes=562" "$trace" 0
check "the trace passes valgrind's own lines through" 0 "Total: 99 bytes" "$trace" 0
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
touch "$lock_repo/Cargo.toml" "$lock_repo/scripts/dev_build_common.sh" "$lock_repo/scripts/ci/worker_share.sh"
cp "$HERE"/steady_ledger.sh "$HERE"/steady_ledger.py "$lock_repo/scripts/perf/"
cat > "$lock_repo/scripts/ci/with_host_lock.sh" <<'LOCK'
#!/usr/bin/env bash
set -euo pipefail
. "${BASH_SOURCE[0]%/*}/worker_share.sh"
echo "LOCK_ORDER mode=$1 fatlto=${STEADY_LEDGER_FATLTO:-unset} first=${CRANPOSE_WORKER_FIRST:-unset}"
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

if command -v flock > /dev/null; then
    check "the holder of fatlto.lock goes ahead of the other workers' commands" 2 \
        "fatlto=unset first=1" "$output" "$actual"
fi

# Remote --base-tar starts with $lock unset and extracts with_host_lock.sh from
# the archive before taking fatlto.lock.
git -C "$lock_repo" archive HEAD > "$work_dir/lock-base.tar"
actual=0
output=$(STEADY_LEDGER_SHARED="$work_dir/lock-remote-shared" \
    bash "$HERE/steady_ledger.sh" --dir "$work_dir/lock-remote-run" \
    --base-tar "$work_dir/lock-base.tar" deadbeef 2>&1) || actual=$?
check "remote base-tar extracts and acquires host shared lock before fatlto.lock" 2 \
    "LOCK_ORDER mode=--shared fatlto=unset" "$output" "$actual"

# The valgrind jobs count, so they share the host with builds: a measurement
# that waits for the exclusive lock stops every worker behind it.
jobs_shared="$work_dir/jobs-shared"
mkdir -p "$jobs_shared/base/cafe/bin" "$jobs_shared/base/tree/src/scripts/ci" "$work_dir/fake-bin"
# The script rebuilds a kept base whose marker names another BUILD.
sed -n 's/^readonly BUILD=//p' "$HERE/steady_ledger.sh" > "$jobs_shared/base/cafe/bin/built"
cat > "$jobs_shared/base/tree/src/scripts/ci/with_host_lock.sh" <<'LOCK'
#!/usr/bin/env bash
if [ "$2" != xargs ]; then
    shift
    exec "$@"
fi
echo "RUN_JOBS mode=$1 held=${CRANPOSE_HOST_LOCK_HELD:-unset}"
awk '$3 == "count" { print "screen", $4 }'
exit 3
LOCK
chmod +x "$jobs_shared/base/tree/src/scripts/ci/with_host_lock.sh"
printf '#!/bin/sh\n' > "$work_dir/fake-bin/valgrind"
chmod +x "$work_dir/fake-bin/valgrind"
# An older app knows labels and sends an unknown scenario to the feed.
app="$jobs_shared/base/cafe/bin/base-steady_frames"
printf '#!/bin/sh\n# present-images labels\n' > "$app"
chmod +x "$app"
actual=0
output=$(env -u CRANPOSE_HOST_LOCK_HELD PATH="$work_dir/fake-bin:$PATH" STEADY_LEDGER_SHARED="$jobs_shared" \
    bash "$HERE/steady_ledger.sh" --dir "$work_dir/jobs-run" --base-tar "$work_dir/none.tar" cafe 2>&1) ||
    actual=$?
check "valgrind jobs take the host shared lock" 3 "RUN_JOBS mode=--shared held=unset" "$output" "$actual"
check "a base counts its labels without mistaking the feed for atlas labels" 3 \
    "^screen labels-dense-present screen labels-present screen labels-pressure-present$" \
    "$(grep -E '^screen (labels.*|atlas-.*)-present$' <<< "$output" | sort | xargs)" "$actual"
printf '# atlas-labels\n' >> "$app"
actual=0
output=$(env CRANPOSE_HOST_LOCK_HELD=shared PATH="$work_dir/fake-bin:$PATH" STEADY_LEDGER_SHARED="$jobs_shared" \
    bash "$HERE/steady_ledger.sh" --dir "$work_dir/jobs-run" --base-tar "$work_dir/none.tar" cafe 2>&1) ||
    actual=$?
check "valgrind jobs run inside a caller's shared hold" 3 "RUN_JOBS mode=--shared held=shared" "$output" "$actual"
check "an app with atlas labels measures every grid size" 3 \
    "^screen atlas-dense-present screen atlas-labels-present screen atlas-pressure-present$" \
    "$(grep '^screen atlas-' <<< "$output" | sort | xargs)" "$actual"

# Two lanes measure one base at the same time: one of them runs its jobs, the
# other takes the rows. A run that dies leaves nothing that the next one reads.
# The base holds the framebuffer bench alone, from before it had a screen beside
# the dashboard, so its one row is the dashboard's four jobs, and valgrind only
# writes down that it ran.
once_tools="$work_dir/once-tools"
once_shared="$work_dir/once-shared"
once_base="$once_shared/base/cafe"
once_log="$work_dir/once.log"
mkdir -p "$once_tools" "$once_base/bin" "$once_base/runs/base.killed" "$once_shared/base/tree/src/scripts/ci"
cp "$HERE/steady_ledger.sh" "$once_tools/"
cat > "$once_tools/steady_ledger.py" <<'LEDGER'
import os, sys
if sys.argv[1] == "trace":
    sys.stdout.write(sys.stdin.read())
elif sys.argv[1] == "rows":
    print("dashboard", sum(".fb-" in name for name in os.listdir(sys.argv[2])))
else:
    print("diff", *sys.argv[4:])
LEDGER
cp "$jobs_shared/base/cafe/bin/built" "$once_base/bin/built"
printf '#!/bin/sh\n# dashboard\n' > "$once_base/bin/base-framebuffer_frame"
printf '#!/bin/sh\necho job "$@" >> "%s"\nsleep 1\ntest ! -e "%s"\n' "$once_log" "$once_log.broken" \
    > "$work_dir/fake-bin/valgrind"
printf '#!/bin/sh\nshift\nexec "$@"\n' > "$once_shared/base/tree/src/scripts/ci/with_host_lock.sh"
chmod +x "$once_base/bin/base-framebuffer_frame" "$once_shared/base/tree/src/scripts/ci/with_host_lock.sh"

# once LANE: one lane's run of the base; prints its rows.
once() {
    PATH="$work_dir/fake-bin:$PATH" STEADY_LEDGER_SHARED="$once_shared" bash "$once_tools/steady_ledger.sh" \
        --dir "$work_dir/once-$1" --base-tar - cafe > "$work_dir/once-$1.log" 2>&1 &&
        cat "$once_base"/rows.*.txt
}

if command -v flock > /dev/null; then
    touch "$once_log.broken"
    actual=0
    once broken > /dev/null || actual=$?
    check "a base whose job fails keeps no rows and no runs, nor those of a killed lane" 123 \
        '^bin measure.lock runs runs/\*$' "$(cd "$once_base" && echo * runs/*)" "$actual"
    rm "$once_log.broken" "$once_log"

    once a > "$work_dir/once-a.rows" &
    lane_a=$!
    once b > "$work_dir/once-b.rows" &
    lane_b=$!
    actual=0
    wait "$lane_a" || actual=$?
    wait "$lane_b" || actual=$?
    check "two lanes that measure one base at once run its jobs once" 0 "^4$" \
        "$(grep -c job "$once_log")" "$actual"
    check "both lanes take the rows of that run" 0 "^dashboard 4 dashboard 4$" \
        "$(cat "$work_dir/once-a.rows" "$work_dir/once-b.rows" | xargs)" "$actual"
fi

# These run the counts, which take flock(1) and nproc(1): Linux alone.
if ! command -v flock > /dev/null; then
    echo "not run without flock(1): the checks of an A/B, of --rows and of the ledger's own rows; run this script on Linux"
    exit "$((failures > 0))"
fi

# A tree with two benches, and a cargo that writes down what it builds; each
# binary only succeeds, and so does each count of it.
rm -f -- "$once_log.broken" "$once_log"
ab_tree="$work_dir/ab-tree"
mkdir -p "$ab_tree/scripts/ci" "$ab_tree/crates/cranpose-core" "$ab_tree/crates/cranpose-app-shell/benches" \
    "$ab_tree/benchmarks/compose-vs-cranpose/cranpose-app/examples"
touch "$ab_tree/crates/cranpose-core/Cargo.toml" \
    "$ab_tree/crates/cranpose-app-shell/benches/movable_content.rs" \
    "$ab_tree/crates/cranpose-app-shell/benches/subcompose_chain.rs" \
    "$ab_tree/benchmarks/compose-vs-cranpose/cranpose-app/examples/steady_frames.rs"
cp "$once_shared/base/tree/src/scripts/ci/with_host_lock.sh" "$ab_tree/scripts/ci/"
# tree_of LANE: the archive of LANE's tree.
tree_of() {
    echo "$1" > "$ab_tree/lane"
    tar -c -C "$ab_tree" -f "$work_dir/$1.tar" .
}
ab_log="$work_dir/ab.log"
cat > "$work_dir/fake-bin/cargo" <<CARGO
#!/usr/bin/env bash
[ "\$1" != --version ] || exit 0
while [ "\$1" != --example ] && [ "\$1" != --bench ]; do shift; done
echo "\$(cat lane) \$2" >> "$ab_log"
[ "\$2" != steady_frames ] || sleep 1
if grep -qsx "\$2" "$ab_log.broken"; then echo "\$2 is broken" >&2; exit 101; fi
mkdir -p "\$CARGO_TARGET_DIR"
printf '#!/bin/sh\n# dashboard\n' > "\$CARGO_TARGET_DIR/\$2"
chmod +x "\$CARGO_TARGET_DIR/\$2"
echo "{\"name\":\"\$2\",\"executable\":\"\$CARGO_TARGET_DIR/\$2\"}"
CARGO
chmod +x "$work_dir/fake-bin/cargo"
# ab ARGS...: the script with these stubs.
ab() {
    (cd "$ab_tree" && PATH="$work_dir/fake-bin:$PATH" STEADY_LEDGER_SHARED="$once_shared" \
        bash "$once_tools/steady_ledger.sh" "$@" 2>&1)
}
# Two lanes run an A/B from the measured base at the same time.
tree_of a
tree_of b
ab --dir "$work_dir/ab-a" --ab-tars - "$work_dir/a.tar" cafe > "$work_dir/ab-a.out" &
lane_a=$!
ab --dir "$work_dir/ab-b" --ab-tars - "$work_dir/b.tar" cafe > "$work_dir/ab-b.out" &
lane_b=$!
actual=0
wait "$lane_a" || actual=$?
wait "$lane_b" || actual=$?
check "a lane builds all its binaries before the next lane builds one" 0 "^4 [ab] 4 [ab]$" \
    "$(cut -d' ' -f1 "$ab_log" | uniq -c | xargs)" "$actual"

rm -- "$ab_log"
mkdir -p "$ab_tree/scripts/perf"
cp "$HERE/steady_ledger.sh" "$ab_tree/scripts/perf/"
tree_of c
actual=0
output=$(ab --dir "$work_dir/ab-rows" --rows "movable-lazy dashboard" --ab-tars - "$work_dir/c.tar" cafe) || actual=$?
check "--rows builds the binaries of its rows alone" 0 "^c framebuffer_frame c movable_content$" \
    "$(xargs < "$ab_log")" "$actual"
check "--rows names the rows that it leaves out" 0 \
    "^left out by --rows: wall-t20 .* movable-heavy .* wall$" "$output" "$actual"
check "--rows names no row that it measures" 0 "^0$" \
    "$(grep "^left out by" <<< "$output" | tr ' ' '\n' | grep -cx "movable-lazy\|dashboard")" 0
check "a declared case runs when the binary lacks its literal name" 0 \
    ' --case=lazy_movable_scroll$' "$(cat "$once_log")" "$actual"
actual=0
output=$(ab --dir "$work_dir/ab-rows" --rows "movable-lazi" --ab-tars - "$work_dir/c.tar" cafe) || actual=$?
check "--rows refuses a row that does not exist" 2 "no row movable-lazi" "$output" "$actual"

# The two sides of an A/B, each built on a machine of its own, then measured on
# one.
actual=0
output=$(ab --dir "$work_dir/ab-built" --build-one base "$work_dir/c.tar" &&
    ab --dir "$work_dir/ab-built" --build-one head "$work_dir/c.tar") || actual=$?
check "a side built alone has all binaries of its tree" 0 \
    "^base-framebuffer_frame base-movable_content base-steady_frames base-subcompose_chain head-framebuffer_frame .* head-subcompose_chain$" \
    "$(cd "$work_dir/ab-built/bin" && echo base-* head-*)" "$actual"
for broken in steady_frames framebuffer_frame; do
    echo "$broken" > "$ab_log.broken"
    actual=0
    output=$(ab --dir "$work_dir/ab-broken" --build-one base "$work_dir/c.tar") || actual=$?
    check "a side whose $broken does not build fails" 101 "$broken is broken" "$output" "$actual"
done
check "a build that fails lets the build beside it end first" 0 "^base-steady_frames$" \
    "$(cd "$work_dir/ab-broken/bin" && echo *)" 0
git -C "$ab_tree" init -q
rm -f -- "$once_log"
actual=0
output=$(ab --dir "$work_dir/ab-built" --rows dashboard --ab-built) || actual=$?
check "both built sides are counted here" 0 "^8$" "$(grep -c job "$once_log")" "$actual"
check "their rows are compared" 0 "^diff .*/rows-base.txt .*/rows-head.txt$" "$output" "$actual"

# The nightly's check counts the rows that rose again, and those alone. The stub
# calls the dashboard risen until a second run has counted it.
cat > "$once_tools/steady_ledger.py" <<'LEDGER'
import sys
if sys.argv[1] == "trace":
    sys.stdout.write(sys.stdin.read())
elif sys.argv[1] == "risen":
    print("" if "quiet" in open(sys.argv[2]).read() else "dashboard")
elif sys.argv[1] == "quietest":
    print("quiet")
LEDGER
rm -f -- "$once_log" "$ab_log.broken"
actual=0
output=$(ab --dir "$work_dir/check") || actual=$?
check "a row that rose is counted again" 0 "^above their budgets, so counted again: dashboard$" "$output" "$actual"
check "no other row is counted again, nor a third time" 0 "^main.1 main.2 dashboard$" \
    "$(cd "$work_dir/check/runs" && echo main.* "$(cat main.2/order)")" "$actual"

if [ "$failures" -gt 0 ]; then
    echo "$failures steady ledger check(s) failed" >&2
    exit 1
fi
