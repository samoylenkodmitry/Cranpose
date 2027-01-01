#!/usr/bin/env bash
# Safety invariants for worktree_done.sh, on a throwaway repository with a
# throwaway remote. The script deletes checkouts, so the cases that matter
# most are the ones it must refuse: each leaves the directory in place.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DONE="$SCRIPT_DIR/worktree_done.sh"

passed=0
failed=0
ok() { printf '  ok    %s\n' "$1"; passed=$((passed + 1)); }
no() { printf '  FAIL  %s\n' "$1"; failed=$((failed + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1 (expected '$3', got '$2')"; fi; }
present() { [ -d "$1" ] && echo present || echo gone; }
# The exit status of a run, its output discarded.
status_of() { "$@" >/dev/null 2>&1 && echo 0 || echo $?; }

root="$(mktemp -d "${TMPDIR:-/tmp}/worktree_done_test.XXXXXX")"
root="$(cd "$root" && pwd -P)"
sleeper=""
cleanup() {
    [ -z "$sleeper" ] || kill "$sleeper" 2>/dev/null || true
    rm -rf "$root"
}
trap cleanup EXIT

# The tests run git, which inherits a hook's GIT_DIR/GIT_INDEX_FILE when this
# runs from a pre-commit hook and would then act on the real repository.
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE
# Nor does the host's own git configuration reach it: with `core.fsmonitor` on,
# git on a busy machine can miss a file that changed a moment before.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

origin="$root/origin.git"
git init -q --bare "$origin"
main="$root/main"
git init -q -b main "$main"
git -C "$main" config user.email t@t
git -C "$main" config user.name t
git -C "$main" config commit.gpgsign false
# A commit starts maintenance in the background, which would count as a process
# that uses the worktree.
git -C "$main" config maintenance.auto false
echo seed > "$main/seed.txt"
git -C "$main" add -A
git -C "$main" commit -qm seed
git -C "$main" remote add origin "$origin"
git -C "$main" push -q origin main

# A worktree on a new branch at main's tip, which the remote already holds.
new_worktree() {
    git -C "$main" worktree add -q -b "$1" "$root/$1"
    printf '%s\n' "$root/$1"
}

echo "worktree_done.sh invariants"

check "the primary checkout is refused" "$(status_of "$DONE" "$main")" "1"
check "the primary checkout survives" "$(present "$main/.git")" "present"

wt="$(new_worktree sub)"
mkdir -p "$wt/dir"
check "a directory inside a worktree is refused" "$(status_of "$DONE" "$wt/dir")" "1"

wt="$(new_worktree dirty)"
echo change >> "$wt/seed.txt"
check "a modified file is refused" "$(status_of "$DONE" "$wt")" "1"
check "a worktree with a modified file survives" "$(present "$wt")" "present"

wt="$(new_worktree untracked)"
echo notes > "$wt/notes.txt"
check "an untracked file is refused" "$(status_of "$DONE" "$wt")" "1"

wt="$(new_worktree unpushed)"
echo more > "$wt/more.txt"
git -C "$wt" add more.txt
git -C "$wt" commit -qm "local only"
check "a commit on no remote is refused" "$(status_of "$DONE" "$wt")" "1"
check "a worktree with an unpushed commit survives" "$(present "$wt")" "present"

wt="$(new_worktree locked)"
git -C "$main" worktree lock "$wt"
check "a locked worktree is refused" "$(status_of "$DONE" "$wt")" "1"

wt="$(new_worktree busy)"
# Job control gives the sleeper its own process group, as any other program
# would have; the script ignores only its own group.
set -m
(cd "$wt" && exec sleep 30) &
sleeper=$!
set +m
sleep 1
check "a worktree a live process stands in is refused" "$(status_of "$DONE" "$wt")" "1"
kill "$sleeper" 2>/dev/null || true
wait "$sleeper" 2>/dev/null || true
sleeper=""

wt="$(new_worktree named)"
set -m
(cd "$root" && exec tail -f "$wt/seed.txt") &
sleeper=$!
set +m
sleep 1
check "a worktree a live process names is refused" "$(status_of "$DONE" "$wt")" "1"
kill "$sleeper" 2>/dev/null || true
wait "$sleeper" 2>/dev/null || true
sleeper=""

wt="$(new_worktree short)"
longer="$(new_worktree short-web)"
set -m
(cd "$longer" && exec tail -f "$longer/seed.txt") &
sleeper=$!
set +m
sleep 1
check "a process of a sibling whose name extends the path does not block it" \
    "$(status_of "$DONE" "$wt")" "0"
check "the shorter-named worktree is gone" "$(present "$wt")" "gone"
check "the longer-named sibling survives" "$(present "$longer")" "present"
kill "$sleeper" 2>/dev/null || true
wait "$sleeper" 2>/dev/null || true
sleeper=""

wt="$(new_worktree dry)"
check "a dry run succeeds" "$(status_of "$DONE" --dry-run "$wt")" "0"
check "a dry run removes nothing" "$(present "$wt")" "present"

wt="$(new_worktree pushed)"
echo work > "$wt/work.txt"
git -C "$wt" add work.txt
git -C "$wt" commit -qm work
git -C "$wt" push -q origin pushed
check "a pushed worktree is removed" "$(status_of "$DONE" "$wt")" "0"
check "its directory is gone" "$(present "$wt")" "gone"
check "its registration is gone" \
    "$(git -C "$main" worktree list --porcelain | grep -c "^worktree $wt\$" || true)" "0"
check "its local branch, held by the remote, is deleted" \
    "$(git -C "$main" show-ref --verify --quiet refs/heads/pushed && echo kept || echo deleted)" "deleted"

wt="$(new_worktree cached)"
mkdir -p "$wt/target-extra/debug"
printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$wt/target-extra/CACHEDIR.TAG"
check "an untracked cargo cache does not block removal" "$(status_of "$DONE" "$wt")" "0"
check "the worktree and its cache are gone" "$(present "$wt")" "gone"

wt="$(new_worktree untagged)"
mkdir -p "$wt/target-extra"
echo notes > "$wt/target-extra/notes.txt"
check "an untagged directory named like a cache is refused" "$(status_of "$DONE" "$wt")" "1"

# An old commit is on many remote branches: their names fill more than a pipe
# buffer, under a remote no fetch prunes.
wt="$(new_worktree held-widely)"
held="$(git -C "$wt" rev-parse HEAD)"
for index in $(seq 1 4000); do
    printf 'create refs/remotes/mirror/branch-held-by-many-%05d %s\n' "$index" "$held"
done | git -C "$main" update-ref --stdin
check "a worktree whose commit many remote branches hold is removed" \
    "$(status_of "$DONE" "$wt")" "0"
check "the widely held worktree is gone" "$(present "$wt")" "gone"

echo "worktree_done.sh --salvage"
salvage="$root/salvage"
stashes() { git -C "$main" stash list | grep -c "salvage $1-" || true; }

wt="$(new_worktree left-dirty)"
echo change >> "$wt/seed.txt"
echo notes > "$wt/notes.txt"
mkdir -p "$wt/target-extra/debug"
printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$wt/target-extra/CACHEDIR.TAG"
check "a dry salvage succeeds" "$(status_of "$DONE" --dry-run --salvage "$salvage" "$wt")" "0"
check "a dry salvage removes and stashes nothing" "$(present "$wt")/$(stashes left-dirty)" "present/0"
git -C "$main" config maintenance.auto true
GIT_TRACE="$root/trace" "$DONE" --dry-run --salvage "$salvage" "$wt" >/dev/null
git -C "$main" config maintenance.auto false
check "its fetch starts no maintenance in the worktree" \
    "$(grep -c ' fetch ' "$root/trace" | sed 's/[1-9][0-9]*/some/')/$(grep -c 'maintenance run' "$root/trace")" "some/0"
check "uncommitted work is salvaged" "$(status_of "$DONE" --salvage "$salvage" "$wt")" "0"
check "the salvaged worktree is gone" "$(present "$wt")" "gone"
check "its changes are in one stash entry" "$(stashes left-dirty)" "1"
check "the stash holds the modified and the untracked file, not the cargo cache" \
    "$(git -C "$main" stash show --include-untracked --name-only stash@{0} | sort | tr '\n' ' ')" "notes.txt seed.txt "
check "the patch of tracked changes is saved" \
    "$(grep -c '^+change$' "$salvage"/left-dirty-*/tracked.patch)" "1"

wt="$(new_worktree left-unpushed)"
echo more > "$wt/more.txt"
git -C "$wt" add more.txt
git -C "$wt" commit -qm "local only"
kept="$(git -C "$wt" rev-parse HEAD)"
git -C "$wt" checkout -q --detach
check "a commit on no remote is salvaged" "$(status_of "$DONE" --salvage "$salvage" "$wt")" "0"
check "the worktree with the salvaged commit is gone" "$(present "$wt")" "gone"
check "a salvage ref holds the commit" \
    "$(git -C "$main" for-each-ref --format='%(objectname)' 'refs/salvage/left-unpushed-*')" "$kept"
check "the bundle holds the commit" \
    "$(git -C "$main" bundle list-heads "$salvage"/left-unpushed-*/commits.bundle | cut -d' ' -f1)" "$kept"

mkdir -p "$main/.git/info"
printf 'review.md\nbuild/\n' >> "$main/.git/info/exclude"
wt="$(new_worktree left-ignored)"
echo findings > "$wt/review.md"
mkdir -p "$wt/build"
echo output > "$wt/build/out.bin"
check "a clean worktree with ignored notes is salvaged" "$(status_of "$DONE" --salvage "$salvage" "$wt")" "0"
check "the tarball holds the ignored notes and no build directory" \
    "$(tar -tzf "$salvage"/left-ignored-*/ignored.tar.gz | tr '\n' ' ')" "review.md "

wt="$(new_worktree caller-names)"
# The caller names the path on its command line, as `just worktree-done
# <path>` does from another checkout; the trailing command keeps bash from
# replacing itself with the script.
check "a caller that names the path does not block it" \
    "$(status_of bash -c '"$1" "$2"; exit $?' caller "$DONE" "$wt")" "0"
check "the worktree its caller named is removed" "$(present "$wt")" "gone"

wt="$(new_worktree caller-inside)"
check "a caller standing inside the worktree still blocks it" \
    "$(status_of bash -c 'cd "$2" && "$1" "$2"; exit $?' caller "$DONE" "$wt")" "1"
check "the worktree its caller stands in survives" "$(present "$wt")" "present"

wt="$(new_worktree same-group)"
# No job control: the sleeper shares this shell's process group, as a build an
# agent starts from the shell that later calls the script would.
(cd "$wt" && exec sleep 30) &
sleeper=$!
sleep 1
check "a process of the caller's own group still blocks removal" \
    "$(status_of "$DONE" --salvage "$salvage" "$wt")" "1"
kill "$sleeper" 2>/dev/null || true
wait "$sleeper" 2>/dev/null || true
sleeper=""

mkdir -p "$root/a" "$root/b"
git -C "$main" worktree add -q -b twin-a "$root/a/twin"
git -C "$main" worktree add -q -b twin-b "$root/b/twin"
echo a >> "$root/a/twin/seed.txt"
echo b >> "$root/b/twin/seed.txt"
"$DONE" --salvage "$salvage" "$root/a/twin" >/dev/null 2>&1
"$DONE" --salvage "$salvage" "$root/b/twin" >/dev/null 2>&1
check "same-named worktrees salvaged in one second keep separate patches" \
    "$(cat "$salvage"/twin-*/tracked.patch | grep -c '^+[ab]$')" "2"

sub="$root/sub-origin"
git init -q -b main "$sub"
git -C "$sub" -c user.email=t@t -c user.name=t -c commit.gpgsign=false commit -q --allow-empty -m sub
git -C "$main" -c protocol.file.allow=always submodule add -q "$sub" lib >/dev/null 2>&1
git -C "$main" commit -qm "add lib"
git -C "$main" push -q origin main
wt="$(new_worktree left-submodule)"
git -C "$wt" -c protocol.file.allow=always submodule update -q --init >/dev/null 2>&1
git -C "$wt/lib" -c user.email=t@t -c user.name=t -c commit.gpgsign=false commit -q --allow-empty -m inside
check "salvage refuses a worktree whose submodule changed" \
    "$(status_of "$DONE" --salvage "$salvage" "$wt")" "1"
check "the worktree with the changed submodule survives" "$(present "$wt")" "present"

wt="$(new_worktree left-busy)"
echo change >> "$wt/seed.txt"
set -m
(cd "$wt" && exec sleep 30) &
sleeper=$!
set +m
sleep 1
check "salvage still refuses a worktree a live process uses" \
    "$(status_of "$DONE" --salvage "$salvage" "$wt")" "1"
check "nothing of the busy worktree is stashed" "$(stashes left-busy)" "0"
kill "$sleeper" 2>/dev/null || true
wait "$sleeper" 2>/dev/null || true
sleeper=""

echo "$passed passed, $failed failed"
[ "$failed" -eq 0 ]
