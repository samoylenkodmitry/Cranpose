#!/usr/bin/env bash
# What trim_ci_target.sh drops from a lasting CI target: the profile
# directories no build wrote for the days given, the largest of the others while
# they take more than the limit together, and nothing else.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TRIM="$SCRIPT_DIR/trim_ci_target.sh"

passed=0
failed=0
ok() { printf '  ok    %s\n' "$1"; passed=$((passed + 1)); }
no() { printf '  FAIL  %s\n' "$1"; failed=$((failed + 1)); }
gone() { if [ -e "$2" ]; then no "$1 (still there: $2)"; else ok "$1"; fi; }
kept() { if [ -e "$2" ]; then ok "$1"; else no "$1 (removed: $2)"; fi; }

root="$(mktemp -d "${TMPDIR:-/tmp}/trim_ci_target_test.XXXXXX")"
trap 'rm -rf "$root"' EXIT

# A profile directory at DIR whose units were last built at STAMP (touch -t),
# or now: the old layout's deps and fingerprints, or the new layout's build.
make_profile() {
    local dir="$1" stamp="${2:-}" unit
    mkdir -p "$dir/.fingerprint/unit-1" "$dir/deps" "$dir/build/crate/0123abcd"
    : > "$dir/.cargo-lock"
    for unit in "$dir/deps/libcrate.rlib" "$dir/build/crate/0123abcd/output"; do
        printf 'x\n' > "$unit"
    done
    [ -z "$stamp" ] || find "$dir" -exec touch -t "$stamp" {} +
}

old=202608010000
target="$root/targets/runner"
mkdir -p "$target"
printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$target/CACHEDIR.TAG"
make_profile "$target/debug" "$old"
make_profile "$target/release"
make_profile "$target/aarch64-linux-android/debug" "$old"
make_profile "$target/aarch64-linux-android/release" "$old"
# A unit the last job built into an otherwise old profile directory.
printf 'x\n' > "$target/aarch64-linux-android/release/build/crate/0123abcd/fresh"
touch "$target/aarch64-linux-android/release/build/crate/0123abcd"
mkdir -p "$root/plain/debug/deps"
touch -t "$old" "$root/plain/debug/deps" "$root/plain/debug"

echo "trim_ci_target.sh"
"$TRIM" "$target" 3 100 2> "$root/trim.log"
gone "a profile directory no build wrote for three days goes" "$target/debug"
gone "an old triple's profile directory goes" "$target/aarch64-linux-android/debug"
kept "a profile directory built today stays" "$target/release/deps/libcrate.rlib"
kept "a profile directory with one unit built today stays" \
    "$target/aarch64-linux-android/release/deps/libcrate.rlib"
kept "the target's cache tag stays" "$target/CACHEDIR.TAG"
make_profile "$target/debug"
dd if=/dev/zero of="$target/debug/deps/older-units.rlib" bs=1048576 count=3 2> /dev/null
"$TRIM" "$target" 3 4 2>> "$root/trim.log"
kept "a target under the limit keeps all it built today" "$target/debug/deps/libcrate.rlib"
"$TRIM" "$target" 3 2 2>> "$root/trim.log"
gone "over the limit the largest profile directory goes" "$target/debug"
kept "a smaller one stays once the rest is under the limit" "$target/release/deps/libcrate.rlib"
kept "the cache tag stays over the limit too" "$target/CACHEDIR.TAG"
"$TRIM" "$root/plain" 3 0 2>> "$root/trim.log"
kept "a directory without cargo's cache tag stays" "$root/plain/debug/deps"
if "$TRIM" "$root/missing" 3 0 2>> "$root/trim.log"; then
    ok "a target not made yet is no error"
else
    no "a target not made yet is no error"
fi

echo "trim_ci_target_test: $passed passed, $failed failed"
if [ "$failed" -ne 0 ]; then
    sed 's/^/  trim: /' "$root/trim.log"
    exit 1
fi
