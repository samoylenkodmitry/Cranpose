#!/usr/bin/env bash
# What stale_worktrees.py removes and what it leaves, on throwaway
# repositories: a worktree idle past the limit goes (its work salvaged), and
# a fresh, locked or Actions-owned one stays. An unused clone loses its build
# output; another owner's and an Actions checkout's keep theirs.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SWEEP="$SCRIPT_DIR/stale_worktrees.py"

passed=0
failed=0
ok() { printf '  ok    %s\n' "$1"; passed=$((passed + 1)); }
no() { printf '  FAIL  %s\n' "$1"; failed=$((failed + 1)); }
check() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1 (expected '$3', got '$2')"; fi; }
present() { [ -d "$1" ] && echo present || echo gone; }

root="$(mktemp -d "${TMPDIR:-/tmp}/stale_worktrees_test.XXXXXX")"
root="$(cd "$root" && pwd -P)"
trap 'rm -rf "$root"' EXIT
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE
# Before any git command: the hook case starts a sweep of $HOME, which must
# never be the real one.
export HOME="$root/home" XDG_CACHE_HOME="$root/cache"
mkdir -p "$HOME"
# The fixtures' origin is $root/origin.git, so their owner is $root's name.
owner="$(basename "$root")"

origin="$root/origin.git"
git init -q --bare "$origin"
# A repository with a remote that holds its main branch.
new_repo() {
    git init -q -b main "$1"
    git -C "$1" config user.email t@t
    git -C "$1" config user.name t
    git -C "$1" config commit.gpgsign false
    echo seed > "$1/seed.txt"
    git -C "$1" add -A
    git -C "$1" commit -qm seed
    git -C "$1" remote add origin "$origin"
    git -C "$1" push -q -f origin main
}
# A worktree of REPO named NAME, beside the repository, last used two days ago
# unless FRESH is given.
new_worktree() {
    local repo="$1" name="$2" fresh="${3:-}"
    git -C "$repo" worktree add -q -b "$name" "$root/trees/$name"
    if [ -z "$fresh" ]; then
        age "$root/trees/$name"
    fi
    printf '%s\n' "$root/trees/$name"
}
age() {
    local git_dir
    git_dir="$(git -C "$1" rev-parse --path-format=absolute --git-dir)"
    touch -t 202001010000 "$git_dir" "$git_dir/index" "$git_dir/HEAD" "$git_dir/logs/HEAD"
    find "$1" -path "$1/.git" -prune -o -exec touch -t 202001010000 {} +
}
# A cargo target directory, as cargo tags one.
make_target() {
    mkdir -p "$1/debug/.fingerprint"
    printf 'Signature: 8a477f597d28d172789f06886806bc55\n' > "$1/CACHEDIR.TAG"
    echo build > "$1/debug/blob"
}

projects="$root/projects"
repo="$projects/app"
new_repo "$repo"
mkdir -p "$root/trees"

clean="$(new_worktree "$repo" clean)"
git -C "$clean" push -q origin clean
dirty="$(new_worktree "$repo" dirty)"
echo change >> "$dirty/seed.txt"
age "$dirty"
fresh="$(new_worktree "$repo" fresh now)"
locked="$(new_worktree "$repo" locked)"
git -C "$repo" worktree lock "$locked"
edited="$(new_worktree "$repo" edited)"
echo draft > "$edited/draft.txt"
nested="$(new_worktree "$repo" nested)"
mkdir -p "$nested/notes"
echo one > "$nested/notes/plan.md"
age "$nested"
# An edit to a file already there leaves its directory's time alone.
echo two >> "$nested/notes/plan.md"
# Fresh: git's own automatic gc prunes a vanished worktree whose index is
# three months old, and this case is about the sweep alone.
gone="$(new_worktree "$repo" gone now)"
mv "$gone" "$root/moved-away"

runner="$projects/runner/_work/app"
mkdir -p "$(dirname "$runner")"
new_repo "$runner"
ci_tree="$root/trees/ci-tree"
git -C "$runner" worktree add -q --detach "$ci_tree"
age "$ci_tree"

foreign="$projects/foreign"
new_repo "$foreign"
mkdir -p "$root/elsewhere"
git init -q --bare "$root/elsewhere/foreign.git"
git -C "$foreign" remote set-url origin "$root/elsewhere/foreign.git"
foreign_tree="$root/trees/foreign-tree"
git -C "$foreign" worktree add -q --detach "$foreign_tree"
age "$foreign_tree"

# Build output: a separate clone's goes once unused for a day, while another
# owner's, an Actions checkout's and a new worktree's seeded copy stay, and so
# do those of a clone fetched into or with a tracked file edited since.
clone="$projects/clone"
new_repo "$clone"
make_target "$clone/target"
age "$clone"
fetched="$projects/fetched"
new_repo "$fetched"
make_target "$fetched/target"
age "$fetched"
git -C "$fetched" fetch -q origin
touched="$projects/touched"
new_repo "$touched"
make_target "$touched/target"
age "$touched"
echo more >> "$touched/seed.txt"
make_target "$foreign/target"
age "$foreign"
make_target "$runner/target"
age "$runner"
make_target "$fresh/target"
find "$fresh/target" -exec touch -t 202001010000 {} +

salvage="$root/salvage"
echo "stale_worktrees.py"
python3 "$SWEEP" --owner "$owner" --root "$projects" --salvage-dir "$salvage" >/dev/null
check "a report removes nothing" "$(present "$clean")/$(present "$dirty")/$(present "$clone/target")" \
    "present/present/present"

python3 "$SWEEP" --apply --owner "$owner" --root "$projects" --salvage-dir "$salvage" > "$root/sweep.log"
check "an idle pushed worktree is removed" "$(present "$clean")" "gone"
check "an idle worktree with uncommitted work is removed" "$(present "$dirty")" "gone"
check "its work is in the stash" "$(git -C "$repo" stash list | grep -c 'salvage dirty-' || true)" "1"
check "a fresh worktree stays" "$(present "$fresh")" "present"
check "a locked worktree stays" "$(present "$locked")" "present"
check "a worktree with a file edited without git stays" "$(present "$edited")" "present"
check "a worktree with a nested untracked file edited stays" "$(present "$nested")" "present"
check "a vanished worktree keeps its registration" \
    "$(git -C "$repo" worktree list --porcelain | grep -c "^worktree $gone\$" || true)" "1"
check "a worktree of an Actions runner checkout stays" "$(present "$ci_tree")" "present"
check "a worktree of another owner's repository stays" "$(present "$foreign_tree")" "present"
check "an unused clone loses its build output" "$(present "$clone/target")" "gone"
check "the clone itself stays" "$([ -f "$clone/seed.txt" ] && echo present || echo gone)" "present"
check "another owner's build output stays" "$(present "$foreign/target")" "present"
check "an Actions checkout's build output stays" "$(present "$runner/target")" "present"
check "a fresh worktree keeps its seeded target" "$(present "$fresh/target")" "present"
check "a clone fetched into keeps its build output" "$(present "$fetched/target")" "present"
check "a clone with an edited file keeps its build output" "$(present "$touched/target")" "present"

# On macOS the walk of the home never lists a home folder whose listing waits
# on a privacy prompt; a folder of that name deeper down it lists. Linux has no
# such prompt, so there the walk lists every one.
private="$HOME/Documents/private"
new_repo "$private"
private_tree="$(new_worktree "$private" private-tree)"
git -C "$private_tree" push -q origin private-tree
beside="$HOME/beside"
new_repo "$beside"
beside_tree="$(new_worktree "$beside" beside-tree)"
git -C "$beside_tree" push -q origin beside-tree
deeper="$HOME/work/Documents/deeper"
new_repo "$deeper"
deeper_tree="$(new_worktree "$deeper" deeper-tree)"
git -C "$deeper_tree" push -q origin deeper-tree
python3 "$SWEEP" --apply --owner "$owner" --root "$HOME" --salvage-dir "$salvage" >/dev/null
if [ "$(uname -s)" = Darwin ]; then
    check "a repository in the home's Documents is never walked into on macOS" \
        "$(present "$private_tree")" "present"
else
    check "a repository in the home's Documents is swept off macOS" "$(present "$private_tree")" "gone"
fi
check "a repository beside it is swept" "$(present "$beside_tree")" "gone"
check "a Documents folder below the home level is walked" "$(present "$deeper_tree")" "gone"

lock="$XDG_CACHE_HOME/cranpose/stale-worktrees.lock"
waiting="$(new_worktree "$repo" waiting)"
python3 -c 'import fcntl, sys, time; f = open(sys.argv[1], "w"); fcntl.flock(f, fcntl.LOCK_EX); time.sleep(5)' "$lock" &
holder=$!
sleep 1
python3 "$SWEEP" --apply --owner "$owner" --root "$projects" --salvage-dir "$salvage" >/dev/null
check "a second sweep while one runs removes nothing" "$(present "$waiting")" "present"
wait "$holder"

echo "post-checkout hook"
# A repository that carries the sweep, as Cranpose does, with the hook on. The
# hook runs from `git worktree add`, whose environment names the repository;
# the sweep must still find and judge every repository by its own path.
hooked="$projects/hooked"
new_repo "$hooked"
mkdir -p "$hooked/scripts/dev"
cp "$SWEEP" "$SCRIPT_DIR/worktree_done.sh" "$SCRIPT_DIR/target_gc.sh" "$SCRIPT_DIR/live_process.sh" \
    "$hooked/scripts/dev/"
git -C "$hooked" add -A
git -C "$hooked" commit -qm "carry the sweep"
git -C "$hooked" push -q origin main:hooked-main
git -C "$hooked" config core.hooksPath "$SCRIPT_DIR/../../.githooks"
log="$XDG_CACHE_HOME/cranpose/stale-worktrees.log"
idle="$(new_worktree "$hooked" idle)"
# Creating it ran the hook once; let that sweep end before the measured one.
for _ in $(seq 1 30); do
    grep -q '^idle build output:' "$log" 2>/dev/null && break
    sleep 1
done
git -C "$idle" push -q origin idle
age "$idle"
rm -f "$XDG_CACHE_HOME/cranpose/stale-worktrees.stamp" "$log"
git -C "$hooked" worktree add -q -b next "$projects/hooked-next"
for _ in $(seq 1 30); do
    [ -d "$idle" ] || break
    sleep 1
done
check "a new worktree sweeps an idle one in the background" "$(present "$idle")" "gone"
check "the new worktree stays" "$(present "$projects/hooked-next")" "present"
for _ in $(seq 1 30); do
    grep -q '^idle build output:' "$log" 2>/dev/null && break
    sleep 1
done
sleep 1
touch "$root/after-first-sweep"
git -C "$hooked" worktree add -q -b later "$projects/hooked-later"
sleep 2
check "a second new worktree within the hour starts no sweep" \
    "$(find "$log" -newer "$root/after-first-sweep" | wc -l | tr -d ' ')" "0"

[ "$failed" -eq 0 ] || sed 's/^/    sweep: /' "$root/sweep.log" "$XDG_CACHE_HOME/cranpose/stale-worktrees.log" 2>/dev/null || true
echo "$passed passed, $failed failed"
[ "$failed" -eq 0 ]
