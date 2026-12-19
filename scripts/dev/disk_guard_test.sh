#!/usr/bin/env bash
# What the disk guard sweeps in CI under its floor, on throwaway clones in a
# throwaway home: the idle build output of the worktrees of this repository's
# agent clones, and nothing else. A target written within the busy window, a
# worktree holding uncommitted work, the clone itself, a clone in a GitHub
# Actions work directory and another repository's worktree keep theirs.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GUARD="$SCRIPT_DIR/disk_guard.sh"

passed=0
failed=0
ok() { printf '  ok    %s\n' "$1"; passed=$((passed + 1)); }
no() { printf '  FAIL  %s\n' "$1"; failed=$((failed + 1)); }
gone() { if [ -e "$2" ]; then no "$1 (still there: $2)"; else ok "$1"; fi; }
kept() { if [ -e "$2" ]; then ok "$1"; else no "$1 (removed: $2)"; fi; }

root="$(mktemp -d "${TMPDIR:-/tmp}/disk_guard_test.XXXXXX")"
cleanup() {
    chmod -R u+w "$root" 2>/dev/null || true
    rm -rf "$root"
}
trap cleanup EXIT
home="$root/home"
mkdir -p "$home"

# A clone at DIR whose origin is URL, with one commit.
make_clone() {
    local dir="$1" url="$2"
    mkdir -p "$dir"
    git -C "$dir" init -q
    git -C "$dir" config user.email t@t
    git -C "$dir" config user.name t
    printf 'target/\n' > "$dir/.gitignore"
    git -C "$dir" add -A
    git -c commit.gpgsign=false -C "$dir" commit -qm seed
    git -C "$dir" remote add origin "$url"
}

# A cargo target in checkout DIR, last built at STAMP (touch -t), or now.
make_target() {
    local target="$1/target" stamp="${2:-}"
    mkdir -p "$target/ci/.fingerprint" "$target/ci/deps"
    printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$target/CACHEDIR.TAG"
    printf 'x\n' > "$target/ci/deps/blob"
    [ -z "$stamp" ] || touch -t "$stamp" "$target/ci/deps/blob" "$target/ci/deps" \
        "$target/ci/.fingerprint" "$target/ci" "$target/CACHEDIR.TAG" "$target"
}

old=202608010000
make_clone "$home/Cranpose-agent" git@github.com:owner/repo.git
make_target "$home/Cranpose-agent" "$old"
for name in idle dirty busy; do
    git -C "$home/Cranpose-agent" worktree add -q --detach "$home/Cranpose-$name"
done
make_target "$home/Cranpose-idle" "$old"
make_target "$home/Cranpose-dirty" "$old"
printf 'work in progress\n' > "$home/Cranpose-dirty/notes.txt"
make_target "$home/Cranpose-busy"
make_clone "$home/other" https://github.com/owner/other
git -C "$home/other" worktree add -q --detach "$home/other-wt"
make_target "$home/other-wt" "$old"
make_clone "$home/_work/repo" https://github.com/owner/repo
git -C "$home/_work/repo" worktree add -q --detach "$home/runner-wt"
make_target "$home/runner-wt" "$old"
make_clone "$root/checkout" https://github.com/owner/repo
# A clone below Library, where macOS keeps none.
make_clone "$home/Library/Cranpose-lib" git@github.com:owner/repo.git
git -C "$home/Library/Cranpose-lib" worktree add -q --detach "$home/Library/Cranpose-lib-idle"
make_target "$home/Library/Cranpose-lib-idle" "$old"
# An agent clone on another filesystem, when the host has one to write to.
far=""
for mount in /dev/shm /run/user/"$(id -u)"; do
    [ -d "$mount" ] && [ -w "$mount" ] || continue
    [ "$(df -P "$mount" | awk 'NR == 2 { print $NF }')" != "$(df -P "$root" | awk 'NR == 2 { print $NF }')" ] || continue
    far="$(mktemp -d "$mount/disk_guard_far.XXXXXX")"
    break
done
if [ -n "$far" ]; then
    trap 'cleanup; rm -rf "$far"' EXIT
    make_clone "$far/clone" https://github.com/owner/repo
    git -C "$far/clone" worktree add -q --detach "$far/idle"
    make_target "$far/idle" "$old"
    ln -s "$far/clone" "$home/Cranpose-far"
fi

echo "disk_guard.sh in CI under its floor"
# A floor and a sweep target no disk meets, so the sweep takes all it may.
( cd "$root/checkout" && env CI=true GITHUB_ACTIONS=true GITHUB_REPOSITORY=owner/Repo \
    HOME="$home" CRANPOSE_DISK_WARN_GB=999999 CRANPOSE_DISK_SWEEP_TARGET_GB=999999 \
    "$GUARD" "the test build" ) > "$root/guard.log" 2>&1 || no "the guard refuses nothing in CI"

gone "an idle agent worktree's build output goes" "$home/Cranpose-idle/target"
kept "the agent worktree itself stays" "$home/Cranpose-idle/.git"
kept "a worktree holding uncommitted work keeps its build output" "$home/Cranpose-dirty/target"
kept "a target written within the busy window stays" "$home/Cranpose-busy/target"
kept "the agent clone keeps its own build output" "$home/Cranpose-agent/target"
kept "another repository's worktree keeps its build output" "$home/other-wt/target"
kept "a clone in a GitHub Actions work directory keeps its worktrees' output" "$home/runner-wt/target"
kept "a clone below Library keeps its worktrees' output" "$home/Library/Cranpose-lib-idle/target"
if [ -n "$far" ]; then
    kept "an agent clone on another filesystem keeps its worktrees' output" "$far/idle/target"
else
    echo "  skip  no second writable filesystem for the other-filesystem case"
fi

echo "disk_guard_test: $passed passed, $failed failed"
if [ "$failed" -ne 0 ]; then
    sed 's/^/  guard: /' "$root/guard.log"
    exit 1
fi
