#!/usr/bin/env bash
set -euo pipefail

# tree_memo.sh lets a job skip its work, so every way it could say "passed"
# wrongly is pinned here: another tree, another job, an expired marker.

# A git hook exports these for the repository it runs in; left set, they
# would point every git command below at that repository, not the fixture.
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE GIT_PREFIX GIT_OBJECT_DIRECTORY
# Nor may the host's own git configuration reach the fixture: a runner that
# signs every commit would make each fixture commit wait for a passphrase.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
subject="$script_dir/tree_memo.sh"
workdir="$(mktemp -d)"
trap 'rm -rf "$workdir"' EXIT
export CRANPOSE_CI_MEMO_DIR="$workdir/memo"
failures=0

repo="$workdir/repo"
git init -q "$repo"
git -C "$repo" -c user.email=t@t -c user.name=t commit -q --allow-empty -m first
echo one > "$repo/file"
git -C "$repo" add file
git -C "$repo" -c user.email=t@t -c user.name=t commit -q -m one

check() {
    local label="$1" want="$2"
    shift 2
    local got
    got="$(cd "$repo" && GITHUB_OUTPUT="$workdir/out" bash "$subject" check "$@" >/dev/null; tail -1 "$workdir/out")"
    if [[ "$got" == "passed=$want" ]]; then
        echo "ok    $label"
    else
        echo "FAIL  $label: got $got, want passed=$want"
        failures=$((failures + 1))
    fi
}

check "a tree nothing recorded has not passed" false "Rust/tests"
(cd "$repo" && bash "$subject" record "Rust/tests" >/dev/null)
check "the recorded tree has passed that job" true "Rust/tests"
check "the same tree has not passed another job" false "Rust/clippy"
check "a job that feeds an unpassed consumer has work left" false "Rust/tests" "Rust/clippy"
(cd "$repo" && bash "$subject" record "Rust/clippy" >/dev/null)
check "a job and its consumer that both passed skip" true "Rust/tests" "Rust/clippy"

git -C "$repo" -c user.email=t@t -c user.name=t commit -q --allow-empty -m "same tree, new commit"
check "a new commit with the same tree has passed" true "Rust/tests"

echo two > "$repo/file"
git -C "$repo" add file
git -C "$repo" -c user.email=t@t -c user.name=t commit -q -m two
check "a changed tree has not passed" false "Rust/tests"

git -C "$repo" checkout -q HEAD~1
check "going back to the recorded tree has passed again" true "Rust/tests"

touch -t 202001010000 "$CRANPOSE_CI_MEMO_DIR"/Rust_tests/*
check "an expired marker does not count" false "Rust/tests"

if (cd "$repo" && bash "$subject" bogus "Rust/tests" >/dev/null 2>&1); then
    echo "FAIL  an unknown mode must fail"
    failures=$((failures + 1))
else
    echo "ok    an unknown mode fails"
fi

# The workflows' default shell queues behind the host lock. A measurement holds
# that lock for half an hour, longer than a 20-minute job (run 44660281125). A
# memo step only reads or writes a marker, so each one runs under plain bash.
bad="$(awk '/run: scripts\/ci\/tree_memo.sh/ && prev !~ /shell: bash --noprofile --norc -eo pipefail \{0\}/ { print FILENAME ":" FNR } { prev = $0 }' "$script_dir"/../../.github/workflows/*.yml)"
if [[ -z "$bad" ]]; then
    echo "ok    every memo step runs outside the host lock"
else
    echo "FAIL  memo steps under the host lock: $bad"
    failures=$((failures + 1))
fi

# A job that skips steps for docs-only PRs must never record a skipped tree as passed.
bad_docs_memo="$(awk '
    /^  [a-zA-Z0-9_-]+:$/ { has_docs = 0 }
    /scripts\/ci\/docs_only_change\.sh/ { has_docs = 1 }
    /if:/ { last_if = $0 }
    /run: scripts\/ci\/tree_memo\.sh record/ {
        if (has_docs && last_if !~ /steps\.changes\.outputs\.docs_only != '\''true'\''/) {
            print FILENAME ":" FNR
        }
    }
' "$script_dir"/../../.github/workflows/*.yml)"
if [[ -z "$bad_docs_memo" ]]; then
    echo "ok    no docs-only-skipped job records a tree memo"
else
    echo "FAIL  docs-only jobs recording tree memo without guard: $bad_docs_memo"
    failures=$((failures + 1))
fi

if [[ "$failures" -ne 0 ]]; then
    echo "$failures tree memo check(s) failed" >&2
    exit 1
fi
echo "tree memo: all checks passed"
