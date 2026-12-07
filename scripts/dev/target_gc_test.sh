#!/usr/bin/env bash
# Safety invariants for target_gc.sh, on a throwaway repository.
#
# The invariants are the point: this script deletes directories, so the tests
# that matter are the ones proving what it refuses to delete. Two of the cases
# below are regressions that actually happened during development -- an empty
# field silently eating a record, and a delete chained onto a counter -- and
# they are here so they cannot come back.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GC="$SCRIPT_DIR/target_gc.sh"

# target_gc.sh resolves the repository it sweeps from its working directory.
# Every invocation here therefore runs with the fixture as CWD, never the
# directory this test happens to be launched from. Running it without that cd
# once, during development, pointed a --min-free-gb 999999 sweep at the real
# checkout and reclaimed ~25GB of live worktrees' build artifacts. It removed
# only cargo caches and lost nothing, but it was not what the test meant to do,
# and "the tool under test defaults to the machine you are standing on" is
# exactly the mistake a test must not make.
gc() { ( cd "$fixture_repo" && "$GC" "$@" ); }

# Same sweep, driven by --repo from outside the fixture. This is the form any
# script should use, so it is the form the tests pin.
gc_repo() { "$GC" --repo "$fixture_repo" "$@"; }

passed=0
failed=0

ok() { printf '  ok    %s\n' "$1"; passed=$((passed + 1)); }
no() { printf '  FAIL  %s\n' "$1"; failed=$((failed + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1 (expected '$3', got '$2')"; fi; }

root="$(mktemp -d "${TMPDIR:-/tmp}/target_gc_test.XXXXXX")"
cleanup() {
    chmod -R u+w "$root" 2>/dev/null || true
    rm -rf "$root"
}
trap cleanup EXIT

# A repository with two linked worktrees, so `git worktree list` has something
# real to report -- the script parses its porcelain output and cannot be tested
# against a directory tree alone.
main_wt="$root/main"
fixture_repo="$main_wt"
mkdir -p "$main_wt"
git -C "$main_wt" init -q
git -C "$main_wt" config user.email t@t
git -C "$main_wt" config user.name t
echo seed > "$main_wt/seed.txt"
git -C "$main_wt" add -A
git -c commit.gpgsign=false -C "$main_wt" commit -qm seed
git -C "$main_wt" worktree add -q -b wt-old "$root/old"
git -C "$main_wt" worktree add -q -b wt-new "$root/new"

# A target dir cargo would recognise: the CACHEDIR.TAG signature is the only
# thing that makes a directory eligible for removal.
make_target() {
    local dir="$1" stamp="$2" mb="${3:-120}"
    mkdir -p "$dir/ci/.fingerprint" "$dir/ci/deps"
    printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$dir/CACHEDIR.TAG"
    dd if=/dev/zero of="$dir/ci/deps/blob" bs=1048576 count="$mb"
    touch -t "$stamp" "$dir/ci/.fingerprint" "$dir/ci" "$dir"
}

make_target "$root/old/target" 202608010000
make_target "$root/new/target" 202608200000

echo "target_gc.sh invariants"

listing="$(gc --min-free-gb 999999 --busy-minutes 0 2>&1 || true)"
check "mtime selection keeps candidates parseable across stat implementations" \
    "$(printf '%s\n' "$listing" | grep -c 'would reclaim')" "2"
listing="$(gc --root "$root" --min-free-gb 999999 --busy-minutes 0 2>&1 || true)"
check "overlapping root discovery reports each target once" \
    "$(printf '%s\n' "$listing" | grep -c 'would reclaim')" "2"

# 1. The core safety invariant. A directory called target with no CACHEDIR.TAG
#    is not a cargo cache and must survive even when everything else is being
#    reclaimed.
mkdir -p "$root/old/nottarget"
echo "precious" > "$root/old/nottarget/source.rs"
untagged="$root/new/target-lookalike"
mkdir -p "$untagged"
echo "precious" > "$untagged/source.rs"
gc --apply --min-free-gb 999999 --busy-minutes 0 >/dev/null 2>&1 || true
check "untagged lookalike dir survives a full sweep" \
    "$([ -f "$untagged/source.rs" ] && echo kept || echo GONE)" "kept"
check "worktree source survives a full sweep" \
    "$([ -f "$root/old/seed.txt" ] && echo kept || echo GONE)" "kept"

# 2. Least-recently-built goes first. Both targets were eligible above, so the
#    older one must have been chosen before the newer one.
check "older target reclaimed" "$([ -d "$root/old/target" ] && echo present || echo gone)" "gone"

# 3. Dry run is the default and removes nothing.
make_target "$root/old/target" 202608010000
gc --min-free-gb 999999 --busy-minutes 0 >/dev/null 2>&1 || true
check "dry run removes nothing" "$([ -d "$root/old/target" ] && echo present || echo gone)" "present"

# 4. A met budget removes nothing, even with --apply.
gc --apply --min-free-gb 0 --busy-minutes 0 >/dev/null 2>&1 || true
check "met budget removes nothing" "$([ -d "$root/old/target" ] && echo present || echo gone)" "present"

# 5. An interrupted sweep leaves target.gc-<pid> behind; nothing else knows that
#    name, so it must be reaped or it grows without bound -- the same unbounded
#    growth the script exists to stop.
mkdir -p "$root/new/target.gc-4242/junk"
gc --apply --min-free-gb 0 >/dev/null 2>&1 || true
check "orphaned staging dir reaped" \
    "$([ -d "$root/new/target.gc-4242" ] && echo present || echo gone)" "gone"

# 6. Records must survive parsing when a field is empty. Emitting "" for the
#    unprotected case made bash collapse the tab run, shifting the path into the
#    wrong variable and dropping every evictable candidate -- which looked
#    exactly like "nothing is reclaimable" rather than like a bug.
make_target "$root/old/target" 202608010000
make_target "$root/new/target" 202608200000
listing="$(gc --min-free-gb 999999 --busy-minutes 0 2>&1 || true)"
check "unprotected candidates appear in the listing" \
    "$(printf '%s\n' "$listing" | grep -c 'would reclaim')" "2"

# 7. A locked worktree is left alone unless asked for.
git -C "$main_wt" worktree lock "$root/new"
listing="$(gc --min-free-gb 999999 --busy-minutes 0 2>&1 || true)"
check "locked worktree is protected" \
    "$(printf '%s\n' "$listing" | grep -c 'git-locked')" "1"
git -C "$main_wt" worktree unlock "$root/new"

# 8. --repo targets the named repository, not the caller's. This is the flag
#    that keeps a scripted sweep off whatever checkout the caller stands in.
make_target "$root/old/target" 202608010000
listing="$(gc_repo --min-free-gb 999999 --busy-minutes 0 2>&1 || true)"
check "--repo sweeps the named repo from outside it" \
    "$(printf '%s\n' "$listing" | grep -c 'would reclaim')" "2"
check "--repo rejects a non-repository" \
    "$("$GC" --repo "$root" >/dev/null 2>&1; echo $?)" "2"

echo
nested="$root/nested/target"
cross="$nested/aarch64-unknown-linux-gnu"
make_target "$nested" 202608010000
make_target "$cross" 202608010000
make_target "$cross/nested-cache" 202608010000
touch -t 202608010000 "$cross" "$nested"
listing="$(gc --root "$cross" --root "$nested" --min-free-gb 999999 --busy-minutes 0 2>&1)"
check "nested target caches are reported once regardless of root order" \
    "$(printf '%s\n' "$listing" | grep -c 'would reclaim')" "3"
check "nested target capacity is counted once" \
    "$(printf '%s\n' "$listing" | grep -c 'Would reclaim 0.6G')" "1"

touch "$cross/nested-cache/ci/.fingerprint"
listing="$(gc --root "$nested" --min-free-gb 999999 --busy-minutes 15 2>&1)"
check "recent nested writes protect their entire parent cache" \
    "$(printf '%s\n' "$listing" | grep '^nested/target ' | grep -c 'protected: live build')" "1"
listing="$(gc --root "$root/nested" --min-free-gb 999999 --busy-minutes 15 2>&1)"
check "activity below candidate discovery depth protects the parent cache" \
    "$(printf '%s\n' "$listing" | grep '^nested/target ' | grep -c 'protected: live build')" "1"

listing="$(gc --root "$nested" --apply --min-free-gb 999999 --busy-minutes 0 2>&1)"
check "reclaiming a parent never retries its removed descendants" \
    "$(printf '%s\n' "$listing" | grep -c 'FAILED to reclaim' || true)" "0"
check "nested target root is reclaimed" \
    "$([ -d "$nested" ] && echo present || echo gone)" "gone"

echo
# Build output beyond `target/`: a second cargo cache, and Gradle's build
# directories -- but only a `build` beside a Gradle script that git ignores.
make_target "$root/new/target-android" 202608050000
mkdir -p "$root/old/android/build/outputs" "$root/old/src/build" "$root/old/lib/build"
touch "$root/old/android/build.gradle.kts" "$root/old/lib/build.gradle"
printf 'android/build/\n' > "$root/old/.gitignore"
for dir in android/build/outputs src/build lib/build; do
    dd if=/dev/zero of="$root/old/$dir/blob" bs=1048576 count=120 2>/dev/null
done
touch -t 202608030000 "$root/old/android/build/outputs" "$root/old/android/build" \
    "$root/old/src/build" "$root/old/lib/build"
listing="$(gc --min-free-gb 999999 --busy-minutes 0 2>&1)"
check "a second cargo cache in a worktree is a candidate" \
    "$(printf '%s\n' "$listing" | grep -c '^new/target-android .*would reclaim')" "1"
check "a gradle build dir beside its script and ignored is a candidate" \
    "$(printf '%s\n' "$listing" | grep -c '^android/build .*would reclaim')" "1"
check "a build dir without a gradle script is no candidate" \
    "$(printf '%s\n' "$listing" | grep -c '^src/build ')" "0"
check "a build dir git does not ignore is no candidate" \
    "$(printf '%s\n' "$listing" | grep -c '^lib/build ')" "0"
gc --apply --min-free-gb 999999 --busy-minutes 0 >/dev/null 2>&1
check "the gradle build dir is reclaimed" \
    "$([ -d "$root/old/android/build" ] && echo present || echo gone)" "gone"
check "the gradle script beside it survives" \
    "$([ -f "$root/old/android/build.gradle.kts" ] && echo present || echo gone)" "present"
check "a build dir without a gradle script survives" \
    "$([ -d "$root/old/src/build" ] && echo present || echo gone)" "present"
check "an unignored build dir survives" \
    "$([ -d "$root/old/lib/build" ] && echo present || echo gone)" "present"

# A sibling repository swept by --root keeps its primary checkout protected,
# as this repository's is.
sibling="$root/sibling"
mkdir -p "$sibling"
git -C "$sibling" init -q
make_target "$sibling/target" 202608010000
listing="$(gc --root "$sibling" --min-free-gb 999999 --busy-minutes 0 2>&1)"
check "a sibling repository's primary checkout is protected" \
    "$(printf '%s\n' "$listing" | grep '^sibling/target ' | grep -c 'protected: primary checkout')" "1"

# A worktree inside the primary checkout, as agents' under .claude/worktrees,
# owns its targets: the primary checkout's protection does not cover them.
git -C "$main_wt" worktree add -q -b wt-inner "$main_wt/.claude/worktrees/inner"
make_target "$main_wt/.claude/worktrees/inner/target" 202608010000
listing="$(gc --min-free-gb 999999 --busy-minutes 0 2>&1)"
check "a worktree inside the primary checkout owns its target" \
    "$(printf '%s\n' "$listing" | grep '^inner/target ' | grep -c 'would reclaim')" "1"

# A worktree whose directory is gone leaves a registration that the sweep
# prunes; a live worktree's registration stays.
git -C "$main_wt" worktree add -q -b wt-gone "$root/gone"
# Git records a worktree by its resolved path (on macOS /var is /private/var).
resolved="$(cd "$root" && pwd -P)"
rm -rf "$root/gone"
listing="$(gc --apply --min-free-gb 0 2>&1)"
check "a vanished worktree's registration is pruned" \
    "$(git -C "$main_wt" worktree list --porcelain | grep -c "^worktree $resolved/gone\$" || true)" "0"
check "a live worktree's registration stays" \
    "$(git -C "$main_wt" worktree list --porcelain | grep -c "^worktree $resolved/new\$" || true)" "1"

# Under the budget, idle incremental state goes before any whole target, even
# in the primary checkout, whose target itself stays. State a build touched
# within the idle window stays, and so does a locked worktree's.
make_incremental() {
    mkdir -p "$1/ci/incremental/$2/s-session"
    echo state > "$1/ci/incremental/$2/s-session/query-cache.bin"
    [ -z "${3:-}" ] || touch -t "$3" "$1/ci/incremental/$2"
}
make_target "$main_wt/target" 202608010000
make_incremental "$main_wt/target" idle_crate-1 202608010000
make_incremental "$main_wt/target" recent_crate-2
make_target "$root/new/target" 202608010000
make_incremental "$root/new/target" locked_crate-3 202608010000
git -C "$main_wt" worktree lock --reason "kept" "$root/new"
gc --min-free-gb 999999 --busy-minutes 0 >/dev/null 2>&1 || true
check "a dry run keeps idle incremental state" \
    "$([ -d "$main_wt/target/ci/incremental/idle_crate-1" ] && echo present || echo gone)" "present"
gc --apply --min-free-gb 999999 --busy-minutes 0 >/dev/null 2>&1 || true
check "idle incremental state is reclaimed" \
    "$([ -d "$main_wt/target/ci/incremental/idle_crate-1" ] && echo present || echo gone)" "gone"
check "recently built incremental state stays" \
    "$([ -d "$main_wt/target/ci/incremental/recent_crate-2" ] && echo present || echo gone)" "present"
check "the primary checkout keeps its target" "$([ -d "$main_wt/target" ] && echo present || echo gone)" "present"
check "a locked worktree keeps its incremental state" \
    "$([ -d "$root/new/target/ci/incremental/locked_crate-3" ] && echo present || echo gone)" "present"
git -C "$main_wt" worktree unlock "$root/new"

echo
# --idle-checkout reclaims the build output of a checkout its caller found
# unused, a primary checkout's too, whatever the budget, once no build wrote it
# for --max-idle-minutes. A checkout not named keeps its output, as a seeded
# worktree's does, and so does a recent build. A locked worktree, the caller's
# own, a checkout a process or the caller's own shell stands in, an Actions
# checkout and a clone nested in the checkout keep theirs. Caches that only carry the cache tag are no
# build output at all. --idle-only reaps and prunes nothing.
new_fixture_repo() {
    mkdir -p "$1"
    git -C "$1" init -q
    git -C "$1" config user.email t@t
    git -C "$1" config user.name t
    echo seed > "$1/seed.txt"
    git -C "$1" add -A
    git -c commit.gpgsign=false -C "$1" commit -qm seed
}
tagged_cache() {
    mkdir -p "$1/$2"
    printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$1/CACHEDIR.TAG"
    echo cache > "$1/$2/file"
}
idle_main="$root/idle-main"
new_fixture_repo "$idle_main"
for name in seeded built kept standing busy parent vanished; do
    git -C "$idle_main" worktree add -q -b "$name" "$root/$name"
done
git -C "$idle_main" worktree add -q -b ci "$root/runner/_work/app"
for tree in "$idle_main" "$root/seeded" "$root/built" "$root/kept" "$root/standing" "$root/busy" \
    "$root/parent" "$root/runner/_work/app"; do
    make_target "$tree/target" 202001010000 1 2>/dev/null
done
touch "$root/built/target/ci/.fingerprint"
new_fixture_repo "$idle_main/vendor/foreign"
make_target "$idle_main/vendor/foreign/target" 202001010000 1 2>/dev/null
tagged_cache "$idle_main/cargo-home/registry" index
tagged_cache "$idle_main/cargo-home/git" db
tagged_cache "$idle_main/esp/.espressif" tools
touch -t 202001010000 "$idle_main/cargo-home/registry/index" "$idle_main/cargo-home/registry" \
    "$idle_main/cargo-home/git/db" "$idle_main/cargo-home/git" "$idle_main/esp/.espressif/tools" \
    "$idle_main/esp/.espressif"
mkdir -p "$idle_main/build.gc-4242"
git -C "$idle_main" worktree lock "$root/kept"
rm -rf "$root/vanished"
# A process standing in the target, its command line naming no path.
( cd "$root/busy/target/ci" && exec sleep 60 ) &
busy_pid=$!
# The caller's shell stands in parent and runs the sweep from standing.
idle_gc() { ( cd "$root/parent" && ( cd "$root/standing" && "$GC" --repo "$idle_main" --idle-only \
    --busy-minutes 0 --min-size-mb 0 --max-idle-minutes 1440 --idle-checkout "$idle_main" \
    --idle-checkout "$root/built" --idle-checkout "$root/kept" --idle-checkout "$root/standing" \
    --idle-checkout "$root/busy" --idle-checkout "$root/parent" \
    --idle-checkout "$root/runner/_work/app" "$@" ); true ); }
listing="$(idle_gc 2>&1)"
check "an unused primary checkout's build output is reported" \
    "$(printf '%s\n' "$listing" | grep -c '^idle-main/target .*would reclaim (unused')" "1"
check "caches with only the cache tag are no build output" \
    "$(printf '%s\n' "$listing" | grep -c 'registry\|/git \|espressif' || true)" "0"
check "a report keeps unused build output" "$([ -d "$idle_main/target" ] && echo present || echo gone)" "present"
check "a report shows a checkout a process stands in as used" \
    "$(printf '%s\n' "$listing" | grep '^busy/target ' | grep -c 'protected: live process' || true)" "1"
idle_gc --apply >/dev/null 2>&1
kill "$busy_pid" 2>/dev/null || true
check "an unused primary checkout loses its build output" \
    "$([ -d "$idle_main/target" ] && echo present || echo gone)" "gone"
check "its source stays" "$([ -f "$idle_main/seed.txt" ] && echo present || echo gone)" "present"
check "a checkout not named idle keeps its build output" \
    "$([ -d "$root/seeded/target" ] && echo present || echo gone)" "present"
check "a recently built target stays" "$([ -d "$root/built/target" ] && echo present || echo gone)" "present"
check "a locked worktree keeps unused build output" \
    "$([ -d "$root/kept/target" ] && echo present || echo gone)" "present"
check "the caller's worktree keeps unused build output" \
    "$([ -d "$root/standing/target" ] && echo present || echo gone)" "present"
check "a checkout a process stands in keeps its build output" \
    "$([ -d "$root/busy/target" ] && echo present || echo gone)" "present"
check "a checkout the caller's own shell stands in keeps its build output" \
    "$([ -d "$root/parent/target" ] && echo present || echo gone)" "present"
check "an Actions checkout keeps unused build output" \
    "$([ -d "$root/runner/_work/app/target" ] && echo present || echo gone)" "present"
check "a clone nested in the checkout keeps its build output" \
    "$([ -d "$idle_main/vendor/foreign/target" ] && echo present || echo gone)" "present"
check "cargo's registry and git caches and the ESP-IDF tools stay" \
    "$(ls -d "$idle_main/cargo-home/registry/index" "$idle_main/cargo-home/git/db" \
        "$idle_main/esp/.espressif/tools" 2>/dev/null | wc -l | tr -d ' ')" "3"
check "--idle-only reaps nothing" "$([ -d "$idle_main/build.gc-4242" ] && echo present || echo gone)" "present"
check "--idle-only keeps a vanished worktree's registration" \
    "$(git -C "$idle_main" worktree list --porcelain | grep -c "^worktree $resolved/vanished\$" || true)" "1"
check "--idle-checkout needs --max-idle-minutes" \
    "$("$GC" --repo "$idle_main" --idle-checkout "$idle_main" >/dev/null 2>&1; echo $?)" "2"
check "--max-idle-minutes rejects zero" \
    "$("$GC" --repo "$idle_main" --max-idle-minutes 0 >/dev/null 2>&1; echo $?)" "2"

# A locked worktree of another repository, found under --root, is protected
# as one of this repository's is.
git -C "$idle_main" worktree add -q -b rooted "$root/elsewhere/rooted"
git -C "$idle_main" worktree lock "$root/elsewhere/rooted"
make_target "$root/elsewhere/rooted/target" 202001010000 1 2>/dev/null
listing="$(gc --root "$root/elsewhere" --min-free-gb 999999 --busy-minutes 0 --min-size-mb 0 2>&1)"
check "a locked worktree found under --root is protected" \
    "$(printf '%s\n' "$listing" | grep '^rooted/target ' | grep -c 'protected: git-locked')" "1"

echo "$passed passed, $failed failed"
[ "$failed" -eq 0 ]
