#!/usr/bin/env bash
# What a job finds in its `target` after keep_target.sh: the build of its last
# run on this runner, and nothing on a host short of disk.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(mktemp -d "${TMPDIR:-/tmp}/keep_target_test.XXXXXX")"
trap 'rm -rf "$root"' EXIT

failed=0
check() {
    local description="$1"
    shift
    if "$@"; then echo "ok: $description"; else echo "FAIL: $description" >&2; failed=1; fi
}

# A run of job $1 in a clean checkout, as actions/checkout leaves it.
job() {
    rm -rf "$root/checkout"
    mkdir "$root/checkout"
    (
        cd "$root/checkout"
        RUNNER_WORKSPACE="$root" GITHUB_JOB="$1" \
            CRANPOSE_CI_KEEP_TARGET_MIN_FREE_GB="${2:-0}" CRANPOSE_CI_KEEP_TARGET_MAX_GB="${3:-50}" \
            "$SCRIPT_DIR/keep_target.sh" 2>> "$root/log"
    )
}
build() {
    local target="$root/checkout/target"
    local lints="$target/lints/dylint/target/nightly"
    mkdir -p "$target/ci/build" "$target/forks/debug/build" "$target/tmp" "$target/test-output" "$target/ci/Demo.app" \
        "$lints/debug/build"
    printf 'Signature: 8a477f597d28d172789f06886806bc55\n' | tee "$target/CACHEDIR.TAG" "$lints/CACHEDIR.TAG" > "$target/forks/CACHEDIR.TAG"
    touch "$target/ci/.cargo-lock" "$target/ci/build/unit" "$target/forks/debug/build/unit" "$lints/debug/build/unit"
    touch "$target/tmp/old" "$target/test-output/old" "$target/ci/Demo.app/old" "$target/report.json"
}

job tests
build
job tests
check "the next run of a job finds its build" test -e "$root/checkout/target/ci/build/unit"
check "and that of a recipe with a target of its own" test -e "$root/checkout/target/forks/debug/build/unit"
check "and that of cargo-dylint" test -e "$root/checkout/target/lints/dylint/target/nightly/debug/build/unit"
check "and nothing that another program wrote" \
    test "$(find "$root/checkout/target/" -name old -o -name report.json)" = ""
job clippy
check "another job has a target of its own" test ! -e "$root/checkout/target/ci"
build
job clippy
job clippy
check "a build stays while the host runs" test -e "$root/checkout/target/ci/build/unit"
echo "an earlier start" > "$root/targets/clippy/.host-start"
job clippy
check "a build from before the last start of the host goes" \
    test -d "$root/checkout/target/" -a ! -e "$root/checkout/target/ci"
check "and that of another job waits for its own run" test -e "$root/targets/tests/ci/build/unit"
job tests
build
job clippy
build
dd if=/dev/zero of="$root/targets/tests/ci/build/large" bs=1048576 count=1100 2> /dev/null
touch -t 202601010000 "$root/targets/tests"
job clippy 0 1
check "past the limit of a runner the job that ran longest ago loses its target" test ! -e "$root/targets/tests"
check "and this job finds its build" test -e "$root/checkout/target/ci/build/unit"
job clippy 0 0
check "a target that passes the limit alone starts again" \
    test -L "$root/checkout/target" -a -d "$root/checkout/target/" -a ! -e "$root/checkout/target/ci"
build
job tests
build
touch -t 202601010000 "$root/targets/tests"
mkdir "$root/bin"
cat > "$root/bin/df" <<DF
#!/usr/bin/env bash
if [ -e "$root/targets/tests" ]; then free=10; else free=60; fi
printf 'Filesystem 1024-blocks Used Available Capacity Mounted\\n/dev/disk 0 0 %s 0%% /\\n' "\$((free * 1048576))"
DF
chmod +x "$root/bin/df"
PATH="$root/bin:$PATH" job clippy 50
check "a host short of disk drops the target whose job ran longest ago" test ! -e "$root/targets/tests"
check "and keeps the build of this job once that is enough" test -e "$root/checkout/target/ci/build/unit"
job clippy 100000000
check "a host still short of disk keeps no target" test ! -e "$root/checkout/target" -a ! -e "$root/targets"
exit "$failed"
