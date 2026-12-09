#!/usr/bin/env bash
# Keep worktree build output -- cargo target directories and Gradle build
# directories -- inside a free-disk budget.
#
# Every agent worktree builds its own complete `target/` for this workspace and
# nothing ever collects them. On 2026-08-29 that filled a 926GB disk to 117MB
# free and hard-stopped a running agent mid-investigation: its Bash tool could
# not create an output-capture file. Roughly 350GB sat in worktree target dirs.
#
# The policy here is cache eviction, because `target/` is a cache: every byte in
# it is reproducible from source and a compiler. So this does not ask whether a
# branch is finished, it asks how much disk is left, and evicts the
# least-recently-built targets until enough is free.
#
# That framing matters, because the two obvious eligibility rules both fail on
# this repo's actual workflow, and both were measured failing before this was
# written:
#
#   * "reclaim merged branches" -- this repo squash-merges, so a branch whose
#     work is in main is not an ancestor of it. docs/frame-cost-attribution
#     shipped as commit 6fca42ed and `git merge-base --is-ancestor` still
#     answers NO. The rule would essentially never fire. Asking `gh` instead
#     would put a network call and a flip-flopping auth account (see AGENTS.md)
#     in the path of reclaiming disk, which is worse than not reclaiming.
#   * "reclaim worktrees idle for N days" -- the 2026-08-29 exhaustion was
#     produced entirely by worktrees created within the previous 48 hours. Any
#     idle window wide enough to be safe is far wider than the hours it takes to
#     fill the disk.
#
# Least-recently-built, evicted only while under the free-space target, has
# neither problem: it always has a candidate, it stops as soon as the disk is
# healthy, and it never consults branch topology.
#
# --idle-checkout adds a second rule on top: the build output of a checkout
# its caller found unused goes whatever the disk holds, a primary checkout's
# too, once no build wrote it for --max-idle-minutes. stale_worktrees.py judges
# which checkouts nobody used and runs it with --idle-only for the checkouts
# of the owner's repositories.
#
# Safety, in order of how much it matters:
#
#   1. The only things this ever removes are build output its tool marked as
#      such. A cargo target directory carries `CACHEDIR.TAG` with a fixed
#      signature written by cargo (bford.info/cachedir/); a directory without
#      it is not touched, no matter what it is called. A Gradle `build/` or
#      `.gradle/` directory counts only when it sits beside the Gradle script
#      that produces it (build.gradle[.kts], settings.gradle[.kts]) and git
#      ignores it. Source, git state, and uncommitted work live outside any
#      such directory and are therefore unreachable from here.
#   2. A target written to in the last few minutes has a build in flight.
#      Deleting under a running cargo produces confusing failures, so recent
#      write activity protects a target absolutely -- it is never evicted, even
#      if that means the budget goes unmet.
#   3. The repository's primary checkout, worktrees git reports as locked, and
#      the worktree this runs from are left alone unless asked for explicitly.
#      Protecting the primary checkout is a policy call rather than a safety
#      one: agent worktrees are interchangeable and cost only a rebuild, but the
#      primary checkout is the durable workspace someone returns to.
#   4. Dry run is the default. Nothing is removed without --apply.
#
# The removal renames before deleting. The rename is atomic and frees the
# `target` name immediately, so a build starting at that moment creates a fresh
# tree instead of racing a half-deleted one.
set -euo pipefail

readonly CACHEDIR_SIGNATURE='Signature: 8a477f597d28d172789f06886806bc55'

apply=0
min_free_gb=150
busy_minutes=15
idle_incremental_minutes=60
include_locked=0
include_self=0
include_main=0
skip_dirty=0
idle_only=0
max_idle_minutes=""
idle_checkouts=""
places=""
min_size_mb=100
repo_arg=""
extra_roots=()
seen_targets=""

usage() {
    cat <<'USAGE'
usage: target_gc.sh [options]

  --apply             Actually reclaim. Without it, report only (the default).
  --min-free-gb N     Evict until the disk has N GB free (default: 150).
  --busy-minutes N    A target written within N minutes has a live build and is
                      never evicted (default: 15).
  --min-size-mb N     Ignore target dirs smaller than N MB (default: 100).
  --idle-incremental-minutes N
                      Under the budget, first remove the incremental state of
                      crates no build touched for N minutes (default: 60).
  --idle-checkout DIR Reclaim, whatever the budget, the build output in
                      checkout DIR itself that no build wrote for
                      --max-idle-minutes, a primary checkout's too: the caller
                      found nobody used DIR for as long. Repeatable.
  --max-idle-minutes N
                      The build age --idle-checkout needs.
  --idle-only         Reclaim only what --idle-checkout names: no eviction to
                      the free-space target, no reaping of interrupted sweeps,
                      no pruning of registrations.
  --repo DIR         Sweep this repository's worktrees rather than the one
                      containing the current directory. Always pass this from a
                      script: defaulting to wherever the caller happens to be
                      standing is fine for a human typing `just gc` and a loaded
                      gun for anything automated.
  --root DIR          Also sweep build output found under DIR. Repeatable.
                      Use for sibling checkouts that are not worktrees of this
                      repository; a primary checkout among them is protected
                      as this repository's is.
  --include-locked    Also consider worktrees git reports as locked.
  --include-main      Also consider the repository's primary checkout. It is
                      protected by default: agent worktrees are disposable and
                      cost only a rebuild, but the primary checkout is the
                      durable workspace someone returns to.
  --include-self      Also consider the worktree this script runs from.
  --skip-dirty        Leave alone the build output of a checkout that holds
                      uncommitted work: someone is in the middle of it.
  -h, --help          This text.
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --apply) apply=1 ;;
        --include-locked) include_locked=1 ;;
        --include-main) include_main=1 ;;
        --include-self) include_self=1 ;;
        --skip-dirty) skip_dirty=1 ;;
        --min-free-gb) min_free_gb="${2:?--min-free-gb needs a value}"; shift ;;
        --busy-minutes) busy_minutes="${2:?--busy-minutes needs a value}"; shift ;;
        --min-size-mb) min_size_mb="${2:?--min-size-mb needs a value}"; shift ;;
        --idle-incremental-minutes) idle_incremental_minutes="${2:?--idle-incremental-minutes needs a value}"; shift ;;
        --max-idle-minutes) max_idle_minutes="${2:?--max-idle-minutes needs a value}"; shift ;;
        --idle-checkout)
            idle_dir="${2:?--idle-checkout needs a value}"
            idle_checkouts+="$(cd "$idle_dir" 2>/dev/null && pwd -P || printf '%s' "$idle_dir")"$'\n'
            shift ;;
        --idle-only) idle_only=1 ;;
        --repo) repo_arg="${2:?--repo needs a value}"; shift ;;
        --root) extra_roots+=("${2:?--root needs a value}"); shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "target_gc.sh: unknown argument '$1'" >&2; usage >&2; exit 2 ;;
    esac
    shift
done
if [ -n "$idle_checkouts$max_idle_minutes" ] && ! [[ "$max_idle_minutes" =~ ^[1-9][0-9]*$ ]]; then
    echo "target_gc.sh: --idle-checkout needs --max-idle-minutes, a positive whole number" >&2
    exit 2
fi
[ "$idle_only" -eq 0 ] || min_free_gb=0
# shellcheck source=live_process.sh
. "$(dirname "${BASH_SOURCE[0]}")/live_process.sh"

# A directory is reclaimable only if cargo says it is a cache. This is the one
# check that stands between this script and somebody's source tree. The tag is
# the generic cache tag: cargo's registry and git caches, ESP-IDF's tools and
# pytest carry it too, so a target must also hold cargo's own records.
is_cargo_target_dir() {
    local dir="$1" profile
    [ -d "$dir" ] || return 1
    [ -f "$dir/CACHEDIR.TAG" ] || return 1
    grep -qF "$CACHEDIR_SIGNATURE" "$dir/CACHEDIR.TAG" 2>/dev/null || return 1
    [ ! -f "$dir/.rustc_info.json" ] || return 0
    for profile in "$dir"/*/.fingerprint; do
        [ ! -d "$profile" ] || return 0
    done
    return 1
}

# A Gradle output directory: `build/` beside a build script or `.gradle/` beside
# a settings script, and ignored by git. Both conditions, because a directory
# merely called `build` may be source in some repository.
is_gradle_output_dir() {
    local dir="$1" parent name
    [ -d "$dir" ] && [ ! -L "$dir" ] || return 1
    parent="$(dirname "$dir")"
    name="$(basename "$dir")"
    case "$name" in
        build) [ -f "$parent/build.gradle" ] || [ -f "$parent/build.gradle.kts" ] || return 1 ;;
        .gradle) [ -f "$parent/settings.gradle" ] || [ -f "$parent/settings.gradle.kts" ] || return 1 ;;
        *) return 1 ;;
    esac
    git -C "$parent" check-ignore -q "$dir" 2>/dev/null
}

# Every build output directory under DIR, to DEPTH levels: cargo caches (by
# their tag) and Gradle output. It does not descend into a directory it has
# already found, nor into .git, node_modules or a staged removal, nor into a
# target's deps, incremental and .fingerprint: they hold nearly all of its
# files and no build output of their own, and walking them took a sweep most
# of an hour.
discover_build_output() {
    local dir="$1" depth="$2" found
    while IFS= read -r found; do
        [ -n "$found" ] || continue
        case "$(basename "$found")" in
            CACHEDIR.TAG) found="$(dirname "$found")"; is_cargo_target_dir "$found" || continue ;;
            *) is_gradle_output_dir "$found" || continue ;;
        esac
        printf '%s\n' "$found"
    done < <(find "$dir" -maxdepth "$depth" \( -name .git -o -name node_modules -o -name '*.gc-[0-9]*' \
        -o -name deps -o -name incremental -o -name .fingerprint \) -prune \
        -o \( -type f -name CACHEDIR.TAG -print \) \
        -o \( -type d \( -name build -o -name .gradle \) -print -prune \) 2>/dev/null)
}

# Whether DIR is the primary checkout of its repository: its git dir is the
# common one.
is_primary_checkout() {
    local dir="$1" git_dir common
    git_dir="$(git -C "$dir" rev-parse --path-format=absolute --git-dir 2>/dev/null)" || return 1
    common="$(git -C "$dir" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || return 1
    [ -n "$git_dir" ] && [ "$git_dir" = "$common" ]
}

mtime_of() {
    local value
    if value="$(stat -f %m "$1" 2>/dev/null)" \
        && [[ "$value" =~ ^[0-9]+$ ]]; then
        printf '%s\n' "$value"
        return 0
    fi
    if value="$(stat -c %Y "$1" 2>/dev/null)" \
        && [[ "$value" =~ ^[0-9]+$ ]]; then
        printf '%s\n' "$value"
        return 0
    fi
    printf '0\n'
}

# The newest of the target root, its profile directories, and their fingerprint
# directories. Those are rewritten whenever cargo produces anything, which makes
# this a good "last built" clock without walking a tree that can hold millions
# of files -- a recursive scan of an 80GB target dir costs more than the
# eviction it is deciding.
target_last_build() {
    local dir="$1" newest candidate entry
    newest="$(mtime_of "$dir")"
    for entry in "$dir"/*; do
        [ -d "$entry" ] || continue
        if [ ! -L "$entry" ] && is_cargo_target_dir "$entry"; then
            candidate="$(target_last_build "$entry")"
        else
            candidate="$(mtime_of "$entry")"
        fi
        [ "$candidate" -gt "$newest" ] 2>/dev/null && newest="$candidate"
        if [ -d "$entry/.fingerprint" ]; then
            candidate="$(mtime_of "$entry/.fingerprint")"
            [ "$candidate" -gt "$newest" ] 2>/dev/null && newest="$candidate"
        fi
    done
    printf '%s\n' "$newest"
}

# Whether the caller named WT with --idle-checkout.
is_idle_checkout() {
    local real
    real="$(cd "$1" 2>/dev/null && pwd -P || printf '%s' "$1")"
    case $'\n'"$idle_checkouts" in *$'\n'"$real"$'\n'*) return 0 ;; esac
    return 1
}

# Whether the idle rule may judge TARGET by the use of checkout WT: TARGET
# lies in WT itself, not in a clone or submodule nested in it, and in no
# GitHub Actions `_work` directory, whose workflows own their checkouts.
idle_rule_applies() {
    local target="$1" wt="$2" own
    case "/$target/" in */_work/*) return 1 ;; esac
    own="$(git -C "$(dirname "$target")" rev-parse --show-toplevel 2>/dev/null)" || return 1
    [ "$(cd "$own" 2>/dev/null && pwd -P)" = "$(cd "$wt" 2>/dev/null && pwd -P)" ]
}

# Whether checkout WT holds changes or untracked files git does not ignore, or
# git cannot tell: its build output is then nobody's to take.
has_uncommitted_work() {
    local status
    status="$(git -C "$1" status --porcelain 2>/dev/null)" || return 0
    [ -n "$status" ]
}

# Whether WT is a linked worktree git reports as locked.
is_locked_worktree() {
    local git_dir
    git_dir="$(git -C "$1" rev-parse --absolute-git-dir 2>/dev/null)" || return 1
    [ -f "$git_dir/locked" ]
}

# `du` exits non-zero when a file disappears under it, which happens constantly
# in a target dir with a live cargo in it. Under `set -o pipefail` that failure
# would propagate and abort the whole sweep partway through, silently hiding
# every candidate after the first busy one -- so swallow it and keep the total
# du still prints.
# Any live process that uses the worktree -- a rustc writing into its target,
# a test binary run out of it, or a shell standing in it (live_process.sh).
#
# mtime alone is not enough, and the gap is not theoretical: `cargo test` writes
# nothing to target/ while it *runs* the binaries it just built, and this
# workspace has single tests that run for two minutes. A suite that compiles for
# twenty minutes and then runs for forty looks, to a timestamp, like forty
# minutes of idleness. Evicting there produces exactly this, which names the
# build as the culprit and the disk not at all:
#
#   error: test failed, to rerun pass `-p desktop-app --test <name>`
#   Caused by:
#     could not execute process `target/ci/deps/<name>-<hash>` (never executed)
#   Caused by:
#     No such file or directory (os error 2)
#
# This script and the processes below it are ignored: the `du` this very sweep
# spawns carries the path it is measuring on its command line. The caller's
# chain above it is ignored in the caller's own worktree only, which has its
# own rule; a shell of that chain standing in another checkout uses it. PLACES
# is a process_places snapshot: a report takes one per pass, and a removal
# takes a fresh one right before it (in_use_now).
worktree_has_live_process() {
    local real chain=""
    real="$(cd "$1" 2>/dev/null && pwd -P || printf '%s' "$1")"
    [ "$real" != "$self_root" ] || chain=ancestors
    live_process_in "$1" $$ "$places" "$chain" >/dev/null
}

# Whether a live process uses the checkout of TARGET right now. A pass takes
# minutes, and a process that started in a checkout after its snapshot names
# no path on its command line.
in_use_now() {
    local wt
    wt="$(git -C "$(dirname "$1")" rev-parse --show-toplevel 2>/dev/null || dirname "$1")"
    places="$(process_places)"
    worktree_has_live_process "$wt"
}

dir_size_mb() {
    local kb
    kb="$( { du -sk "$1" 2>/dev/null || true; } | awk 'NR == 1 { print $1 }')"
    [ -n "$kb" ] || kb=0
    printf '%d\n' "$(( kb / 1024 ))"
}

free_gb() {
    local gb
    gb="$( { df -k "${1:-$PWD}" 2>/dev/null || true; } | awk 'NR == 2 { printf "%d", $4 / 1048576 }')"
    [ -n "$gb" ] || gb=0
    printf '%s\n' "$gb"
}

human_gb() {
    awk -v mb="$1" 'BEGIN { printf "%.1fG", mb / 1024 }'
}

reclaim() {
    local target="$1" staged
    staged="${target}.gc-$$"
    mv "$target" "$staged" || return 1
    rm -rf "$staged"
}

# A sweep killed between the rename and the delete leaves a `target.gc-<pid>`
# behind, and nothing else in the system knows that name -- which would
# reintroduce exactly the unbounded-growth bug this script exists to fix, in
# miniature. Reap them first. The name is only ever produced by reclaim() four
# lines above, and the contents are a target dir that was already judged
# evictable, so this needs no further proof about what it is removing.
reap_orphans() {
    local wt staged reaped=0
    while IFS=$'\t' read -r wt _; do
        [ -n "$wt" ] && [ -d "$wt" ] || continue
        while IFS= read -r staged; do
            [ -d "$staged" ] || continue
            rm -rf "$staged"
            [ -d "$staged" ] || reaped=$((reaped + 1))
        done < <(find "$wt" -maxdepth 6 \( -name .git -o -name node_modules \) -prune \
            -o -type d \( -name 'target*.gc-[0-9]*' -o -name 'build.gc-[0-9]*' -o -name '.gradle.gc-[0-9]*' \
                -o -path '*/incremental/*.gc-[0-9]*' \) \
            -print -prune 2>/dev/null)
    done <<EOF
$(worktree_records)
EOF
    [ "$reaped" -eq 0 ] || echo "Reaped $reaped interrupted sweep(s)."
}

# Which repository to sweep. Defaulting to the caller's directory is the
# behaviour that turned a test run into a 25GB reclaim of live worktrees during
# development: the script was invoked from a real checkout while it was meant to
# act on a fixture, and it did exactly what it was told. Scripted callers should
# name the repository; humans running `just gc` get the convenient default.
if [ -n "$repo_arg" ]; then
    if [ ! -d "$repo_arg" ]; then
        echo "target_gc.sh: --repo '$repo_arg' is not a directory" >&2
        exit 2
    fi
    repo_root="$(git -C "$repo_arg" rev-parse --show-toplevel 2>/dev/null || true)"
    if [ -z "$repo_root" ]; then
        echo "target_gc.sh: --repo '$repo_arg' is not inside a git repository" >&2
        exit 2
    fi
else
    repo_root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
    if [ -z "$repo_root" ]; then
        echo "target_gc.sh: not inside a git repository" >&2
        exit 2
    fi
fi

# The worktree the caller is standing in, which is protected by default. This is
# deliberately the caller's location and not repo_root: with --repo the two are
# different, and it is the directory someone is working in that must not have
# its build state pulled out from under it.
self_root="$(git rev-parse --show-toplevel 2>/dev/null || true)"
[ -n "$self_root" ] && self_root="$(cd "$self_root" && pwd -P)"

# The primary checkout is the parent of the *common* git dir; every linked
# worktree shares that same common dir while having its own gitdir. Protecting
# it is a policy call, not a safety one: least-recently-built is the right
# eviction order among interchangeable scratch worktrees, but the primary
# checkout is not interchangeable with them, and a sweep that reclaims it
# charges a full rebuild to whoever was using the machine directly.
common_dir="$(git -C "$repo_root" rev-parse --git-common-dir 2>/dev/null || echo)"
case "$common_dir" in
    /*) ;;
    *) common_dir="$repo_root/$common_dir" ;;
esac
main_worktree="$(cd "$(dirname "$common_dir")" 2>/dev/null && pwd -P || echo)"

# `git worktree list --porcelain` emits a blank-line-separated record per
# worktree: a `worktree <path>` line, then optional `branch`, `detached`, and
# `locked` lines. Parse the records rather than the human format, whose columns
# shift with path length.
worktree_records() {
    { git -C "$repo_root" worktree list --porcelain 2>/dev/null || true; } | awk '
        /^worktree /  { path = substr($0, 10); locked = 0 }
        /^locked/     { locked = 1 }
        /^$/          { if (path != "") { print path "\t" locked; path = "" } }
        END           { if (path != "") { print path "\t" locked } }
    '
}

# Whether TARGET, found under worktree WT, lies in another worktree inside WT,
# such as an agent's under .claude/worktrees: that worktree's own pass reports
# it, with its own processes and lock. RECORDS are worktree_records' lines.
in_nested_worktree() {
    local target="$1" wt="$2" records="$3" path locked
    while IFS=$'\t' read -r path locked; do
        [ -n "$path" ] && [ "$path" != "$wt" ] || continue
        case "$path" in "$wt"/*) ;; *) continue ;; esac
        case "$target" in "$path" | "$path"/*) return 0 ;; esac
    done <<EOF
$records
EOF
    return 1
}

# One line per candidate: last_build_epoch, size_mb, protected_reason, path.
# Sorted oldest-built first, which is the eviction order.
collect_candidates() {
    local wt locked target root records
    records="$(worktree_records)"
    places=""
    [ "$apply" -eq 1 ] || places="$(process_places)"

    while IFS=$'\t' read -r wt locked; do
        [ -n "$wt" ] && [ -d "$wt" ] || continue
        while IFS= read -r target; do
            [ -n "$target" ] || continue
            in_nested_worktree "$target" "$wt" "$records" && continue
            emit_candidate "$target" "$wt" "$locked"
        done < <(discover_build_output "$wt" 6)
    done <<EOF
$records
EOF

    for root in ${extra_roots+"${extra_roots[@]}"}; do
        [ -d "$root" ] || continue
        while IFS= read -r target; do
            [ -n "$target" ] || continue
            wt="$(git -C "$(dirname "$target")" rev-parse --show-toplevel 2>/dev/null || dirname "$target")"
            locked=0
            if is_locked_worktree "$wt"; then locked=1; fi
            emit_candidate "$target" "$wt" "$locked"
        done < <(discover_build_output "$root" 7)
    done
}

emit_candidate() {
    local target="$1" wt="$2" locked="$3" size_mb last protect="" wt_real now
    local target_real used idle
    target_real="$(cd "$target" 2>/dev/null && pwd -P || echo "$target")"
    case $'\n'"$seen_targets"$'\n' in
        *$'\n'"$target_real"$'\n'*) return 0 ;;
    esac
    seen_targets+="$target_real"$'\n'
    local live=0
    worktree_has_live_process "$wt" && live=1
    # A sweep that removes reads what it freed from df: walking every target
    # with du took most of an hour on 55 targets while a build waited on the
    # disk guard. Only a report measures sizes.
    size_mb=0
    if [ "$apply" -eq 0 ]; then
        size_mb="$(dir_size_mb "$target")"
        [ -n "$size_mb" ] || size_mb=0
    fi

    last="$(target_last_build "$target")"
    now="$(date +%s)"
    used="$now"
    idle=0
    if is_idle_checkout "$wt" && idle_rule_applies "$target_real" "$wt"; then
        used="$last"
        if [ $(( (now - used) / 60 )) -ge "$max_idle_minutes" ]; then idle=1; fi
    fi

    if [ "$live" -eq 1 ]; then
        protect="live process using this worktree"
    elif [ $(( (now - last) / 60 )) -lt "$busy_minutes" ]; then
        protect="live build (written <${busy_minutes}m ago)"
    elif [ "$locked" = "1" ] && [ "$include_locked" -eq 0 ]; then
        protect="git-locked worktree"
    elif [ "$skip_dirty" -eq 1 ] && has_uncommitted_work "$wt"; then
        protect="uncommitted work in the checkout"
    else
        wt_real="$(cd "$wt" 2>/dev/null && pwd -P || echo "$wt")"
        if [ "$include_self" -eq 0 ] && [ "$wt_real" = "$self_root" ]; then
            protect="current worktree"
        elif [ "$include_main" -eq 0 ] && [ "$idle" -eq 0 ] && { { [ -n "$main_worktree" ] \
            && [ "$wt_real" = "$main_worktree" ]; } || is_primary_checkout "$wt_real"; }; then
            protect="primary checkout (--include-main to override)"
        fi
    fi

    # "-" rather than "" for "not protected": the reader splits on tab, and tab
    # is IFS *whitespace*, so bash collapses a run of them into one delimiter.
    # An empty field here silently shifts the path into $protect and leaves
    # $target empty, which the display loop then skips -- every genuine eviction
    # candidate disappears and only protected ones survive, which reads exactly
    # like "nothing is reclaimable".
    printf '%s\t%s\t%s\t%s\t%s\n' "$last" "$used" "$size_mb" "${protect:--}" "$target_real"
}

collapse_candidates() {
    local minimum="$min_size_mb"
    [ "$apply" -eq 0 ] || minimum=0
    awk -F '\t' -v minimum="$minimum" '
        { last[NR] = $1; used[NR] = $2; size[NR] = $3; protect[NR] = $4; path[NR] = $5 }
        END {
            for (i = 1; i <= NR; i++) {
                owner[i] = i
                for (j = 1; j <= NR; j++) {
                    if (index(path[i], path[j] "/") == 1 &&
                        length(path[j]) < length(path[owner[i]])) owner[i] = j
                }
            }
            for (i = 1; i <= NR; i++) {
                root = owner[i]
                if (last[i] > last[root]) last[root] = last[i]
                if (used[i] > used[root]) used[root] = used[i]
                if (protect[i] != "-" && protect[root] == "-") protect[root] = protect[i]
            }
            for (i = 1; i <= NR; i++) {
                if (owner[i] == i && size[i] >= minimum)
                    printf "%s\t%s\t%s\t%s\t%s\n", last[i], used[i], size[i], protect[i], path[i]
            }
        }
    '
}

# A worktree whose directory is gone leaves its registration behind, and
# `git worktree list` keeps reporting it. Pruning removes only those
# registrations: git keeps one whose directory still exists.
prune_dead_worktrees() {
    local before after
    before="$(git -C "$repo_root" worktree list --porcelain 2>/dev/null | grep -c '^prunable' || true)"
    [ "${before:-0}" -gt 0 ] || return 0
    git -C "$repo_root" worktree prune 2>/dev/null || return 0
    after="$(git -C "$repo_root" worktree list --porcelain 2>/dev/null | grep -c '^prunable' || true)"
    echo "Pruned $(( before - ${after:-0} )) registration(s) of worktrees whose directories are gone."
}

if [ "$apply" -eq 1 ] && [ "$idle_only" -eq 0 ]; then
    reap_orphans
    prune_dead_worktrees
fi

candidates="$(collect_candidates | collapse_candidates | sort -n)"
if [ -z "$candidates" ]; then
    echo "No build output above ${min_size_mb}MB found."
    exit 0
fi

start_free="$(free_gb "$self_root")"
echo "Free disk: ${start_free}G. Target: ${min_free_gb}G."

# Incremental compilation state is most of a busy worktree's target -- 27 of
# 43GB in one measured on 2026-10-26, 847 crate directories written within six
# hours by gates that each build their own feature set -- and most of it
# belongs to crate builds the worktree stopped repeating. rustc rebuilds such a
# crate without reuse the next time it changes, which costs far less than the
# whole target, so idle state goes first. rustc renews a crate directory with
# every session, so its mtime is the crate's last build. Targets with a live
# build or process, and locked worktrees keep theirs; the
# primary and current checkouts lose only idle state, never the target.
incremental_dirs() {
    local target="$1" dir
    for dir in "$target"/*/incremental "$target"/*/*/incremental; do
        [ -d "$dir" ] || continue
        find "$dir" -mindepth 1 -maxdepth 1 -type d 2>/dev/null
    done
}

# Judged right before each removal: a rustc session that starts in a crate
# directory creates its working directory there, which renews the crate
# directory's time, and a pass over hundreds of them takes a while.
is_idle_crate_dir() {
    [ -n "$(find "$1" -maxdepth 0 -mmin "+$idle_incremental_minutes" 2>/dev/null)" ]
}

prune_idle_incremental() {
    local last used size_mb protect target label dir dir_mb dirs pruned_mb=0 pruned_dirs=0 any=0
    while IFS=$'\t' read -r last used size_mb protect target; do
        [ -n "$target" ] || continue
        case "$protect" in
            -|"current worktree"|"primary checkout"*) ;;
            *) continue ;;
        esac
        label="$(basename "$(dirname "$target")")/$(basename "$target")"
        if [ "$apply" -eq 1 ] && in_use_now "$target"; then continue; fi
        dir_mb=0
        dirs=0
        while IFS= read -r dir; do
            [ -n "$dir" ] && is_idle_crate_dir "$dir" || continue
            if [ "$apply" -eq 1 ]; then
                reclaim "$dir" || continue
            else
                dir_mb=$(( dir_mb + $(dir_size_mb "$dir") ))
            fi
            dirs=$((dirs + 1))
        done < <(incremental_dirs "$target")
        [ "$dirs" -gt 0 ] || continue
        any=1
        pruned_dirs=$(( pruned_dirs + dirs ))
        pruned_mb=$(( pruned_mb + dir_mb ))
        if [ "$apply" -eq 1 ]; then
            printf '%-38s %8s  idle incremental state RECLAIMED (%s crate dirs)\n' "$label" "-" "$dirs"
        else
            printf '%-38s %8s  idle incremental state: would reclaim\n' "$label" "$(human_gb "$dir_mb")"
        fi
    done <<EOF
$candidates
EOF
    [ "$any" -eq 1 ] || return 0
    if [ "$apply" -eq 1 ]; then
        echo "Reclaimed idle incremental state in $pruned_dirs crate dirs. Free disk: $(free_gb "$self_root")G."
    else
        echo "Would reclaim $(human_gb "$pruned_mb") of idle incremental state in $pruned_dirs crate dirs."
    fi
}

if [ "$start_free" -lt "$min_free_gb" ]; then
    echo
    prune_idle_incremental
    if [ "$apply" -eq 1 ]; then
        # The whole-target pass below sees which targets the pruning emptied.
        seen_targets=""
        candidates="$(collect_candidates | collapse_candidates | sort -n)"
    fi
fi
echo
printf '%-38s %8s  %-14s %s\n' "BUILD OUTPUT" "SIZE" "LAST BUILT" "DECISION"

would_mb=0
now="$(date +%s)"
free_now="$start_free"

while IFS=$'\t' read -r last used size_mb protect target; do
    [ -n "$target" ] || continue
    label="$(basename "$(dirname "$target")")/$(basename "$target")"
    age_h=$(( (now - last) / 3600 ))
    if [ "$age_h" -lt 48 ]; then age="${age_h}h ago"; else age="$(( age_h / 24 ))d ago"; fi

    size_label="$(human_gb "$size_mb")"
    [ "$apply" -eq 0 ] || size_label="-"
    if [ "$protect" != "-" ]; then
        printf '%-38s %8s  %-14s %s\n' "$label" "$size_label" "$age" "protected: $protect"
        continue
    fi

    idle_m=$(( (now - used) / 60 ))
    reason=""
    if [ -n "$max_idle_minutes" ] && [ "$idle_m" -ge "$max_idle_minutes" ]; then
        reason=" (unused $(( idle_m / 60 ))h, $target)"
    elif [ "$free_now" -ge "$min_free_gb" ]; then
        printf '%-38s %8s  %-14s %s\n' "$label" "$size_label" "$age" "keep: budget already met"
        continue
    fi

    if [ "$apply" -eq 1 ] && in_use_now "$target"; then
        printf '%-38s %8s  %-14s %s\n' "$label" "$size_label" "$age" "protected: live process using this worktree"
    elif [ "$apply" -eq 1 ]; then
        before="$free_now"
        if reclaim "$target"; then
            free_now="$(free_gb "$self_root")"
            printf '%-38s %8s  %-14s %s\n' "$label" "$(( free_now - before ))G" "$age" "RECLAIMED${reason} -> ${free_now}G free"
        else
            printf '%-38s %8s  %-14s %s\n' "$label" "$size_label" "$age" "FAILED to reclaim"
        fi
    else
        would_mb=$(( would_mb + size_mb ))
        free_now=$(( free_now + size_mb / 1024 ))
        printf '%-38s %8s  %-14s %s\n' "$label" "$(human_gb "$size_mb")" "$age" "would reclaim${reason} -> ~${free_now}G free"
    fi
done <<EOF
$candidates
EOF

echo
if [ "$apply" -eq 1 ]; then
    echo "Reclaimed $(( $(free_gb "$self_root") - start_free ))G. Free disk: $(free_gb "$self_root")G (was ${start_free}G)."
    if [ "$(free_gb "$self_root")" -lt "$min_free_gb" ]; then
        echo "Still under the ${min_free_gb}G target: everything else is protected." >&2
    fi
else
    echo "Would reclaim $(human_gb "$would_mb"). Re-run with --apply to do it."
fi
