#!/usr/bin/env bash
# Tests scripts/ci/release_sync.sh and scripts/ci/git_retry.sh against local
# bare repositories: moved main between tag and sync, non-ancestor tags,
# unverified/red CI commits, manual dispatch, and transient network errors on
# fetch.
set -euo pipefail

# Clear git hook env vars (GIT_DIR, GIT_INDEX_FILE, ...) so temporary test
# repositories work cleanly when this test runs inside a git pre-commit hook.
while IFS= read -r var; do
    unset "$var"
done < <(git rev-parse --local-env-vars)
# Nor may the host's own git configuration reach them: with `core.fsmonitor` on,
# `git add` on a busy machine can miss a file that changed a moment before.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SYNC="$ROOT/scripts/ci/release_sync.sh"
RETRY="$ROOT/scripts/ci/git_retry.sh"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass() { printf 'ok: %s\n' "$1"; }
fail() { printf 'FAIL: %s\n' "$1" >&2; exit 1; }

# Fake bump script: updates [workspace.package] version in Cargo.toml and both
# lock files without compiling xtask.
BUMP="$TMP/fake_bump.sh"
cat > "$BUMP" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
ver="${1#v}"
python3 - "$ver" <<'PY'
import pathlib, re, sys
ver = sys.argv[1]
for name in ("Cargo.toml", "Cargo.lock", "bench/Cargo.lock"):
    p = pathlib.Path(name)
    text = p.read_text()
    text = re.sub(r'version = "[0-9]+\.[0-9]+\.[0-9]+"', f'version = "{ver}"', text)
    p.write_text(text)
PY
EOF
chmod +x "$BUMP"

SEMVER_OK="$TMP/fake_semver_ok.sh"
cat > "$SEMVER_OK" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "semver-checked against $1" >> "${SEMVER_LOG:?}"
# A build may touch a tracked file.
echo "touched by the gate" >> lib.rs
EOF
chmod +x "$SEMVER_OK"

CI_GREEN="$TMP/fake_ci_green.sh"
cat > "$CI_GREEN" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "$1" >> "${CI_CHECK_LOG:?}"
exit 0
EOF
chmod +x "$CI_GREEN"

CI_RED="$TMP/fake_ci_red.sh"
cat > "$CI_RED" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "red CI on $1" >&2
exit 1
EOF
chmod +x "$CI_RED"

make_repo() {
    local dir="$1"
    mkdir -p "$dir/remote.git" "$dir/work"
    git init --bare -b main "$dir/remote.git" >/dev/null 2>&1
    git clone "$dir/remote.git" "$dir/work" >/dev/null 2>&1
    (
        cd "$dir/work"
        git config user.name "Test"
        git config user.email "test@example.com"
        git config commit.gpgsign false
        git config tag.gpgSign false
        git config tag.forceSignAnnotated false
        git config push.followTags false
        git config core.hooksPath /dev/null
        cat > Cargo.toml <<'TOML'
[workspace.package]
version = "0.29.0"
TOML
        cat > Cargo.lock <<'LOCK'
name = "cranpose"
version = "0.29.0"
LOCK
        mkdir bench
        cp Cargo.lock bench/Cargo.lock
        echo "v1" > lib.rs
        git add Cargo.toml Cargo.lock bench/Cargo.lock lib.rs
        git commit -m "initial" >/dev/null
        git push -u origin main >/dev/null 2>&1
    )
}

# 1. Main moves after tag is created on a green ancestor.
T1="$TMP/t1"
make_repo "$T1"
(
    cd "$T1/work"
    tagged_sha="$(git rev-parse HEAD)"
    git tag v0.29.1 "$tagged_sha"
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1

    # Simulate PRs merging into main before sync_versions runs.
    echo "post-tag-change" > after_tag.txt
    git add after_tag.txt
    git commit -m "feat: landed after tag" >/dev/null
    echo "post-tag-change-2" >> after_tag.txt
    git add after_tag.txt
    git commit -m "feat: second commit after tag" >/dev/null
    git push origin main >/dev/null 2>&1

    out="$T1/github_output"
    SEMVER_LOG="$T1/semver.log" \
    CI_CHECK_LOG="$T1/ci.log" \
    TAG_NAME=v0.29.1 \
    DEFAULT_BRANCH=main \
    IS_TAG_PUSH=true \
    GITHUB_OUTPUT="$out" \
    RELEASE_SYNC_CHECK_CI_CMD="$CI_GREEN" \
    RELEASE_SYNC_BUMP_CMD="$BUMP" \
    RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" \
    GIT_RETRY_DELAY_SECS=0 \
        bash "$SYNC" >"$T1/sync.log" 2>&1 || { cat "$T1/sync.log" >&2; fail "moved main: sync failed"; }

    grep -qx "should_publish=true" "$out" || fail "moved main: should_publish not set"
    grep -qx "$tagged_sha" "$T1/ci.log" || fail "moved main: CI not checked on tagged commit"
    grep -qx "semver-checked against 0.29.0" "$T1/semver.log" || fail "moved main: semver gate did not run"

    # Verify published tag tree is strictly the tagged commit + bumped version
    # (must NOT contain after_tag.txt).
    git fetch origin main --tags >/dev/null 2>&1
    tag_after="$(git --git-dir="$T1/remote.git" rev-list -n 1 v0.29.1)"
    main_after="$(git --git-dir="$T1/remote.git" rev-parse refs/heads/main)"
    [ "$tag_after" != "$main_after" ] || fail "moved main: tag must stay on tagged tree, not main tip"
    for released in "$tag_after" "$main_after"; do
        git --git-dir="$T1/remote.git" show "${released}:bench/Cargo.lock" | grep -q '"0.29.1"' \
            || fail "moved main: the lock file of a nested workspace keeps the old version in $released"
        [ "$(git --git-dir="$T1/remote.git" show "${released}:lib.rs")" = "v1" ] \
            || fail "moved main: $released holds a file that the semver gate touched"
    done
    if git --git-dir="$T1/remote.git" cat-file -e "${tag_after}:after_tag.txt" 2>/dev/null; then
        fail "moved main: tag tree leaked post-tag commit after_tag.txt"
    fi
    git --git-dir="$T1/remote.git" show "${tag_after}:Cargo.toml" | grep -q 'version = "0.29.1"' \
        || fail "moved main: tag Cargo.toml not bumped"
    git --git-dir="$T1/remote.git" show "${main_after}:Cargo.toml" | grep -q 'version = "0.29.1"' \
        || fail "moved main: main Cargo.toml not bumped"
    git --git-dir="$T1/remote.git" cat-file -e "${main_after}:after_tag.txt" 2>/dev/null \
        || fail "moved main: main lost post-tag commit after_tag.txt"
)
pass "tag on green ancestor publishes exact tagged tree while landing metadata on moved main"

# 2. Main does not move: fast-forwards main and points tag to the same commit.
T2="$TMP/t2"
make_repo "$T2"
(
    cd "$T2/work"
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1
    SEMVER_LOG="$T2/semver.log" \
    CI_CHECK_LOG="$T2/ci.log" \
    TAG_NAME=v0.29.1 \
    DEFAULT_BRANCH=main \
    IS_TAG_PUSH=true \
    RELEASE_SYNC_CHECK_CI_CMD="$CI_GREEN" \
    RELEASE_SYNC_BUMP_CMD="$BUMP" \
    RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" \
    GIT_RETRY_DELAY_SECS=0 \
        bash "$SYNC" >"$T2/sync.log" 2>&1 || { cat "$T2/sync.log" >&2; fail "unmoved main: sync failed"; }

    tag_after="$(git --git-dir="$T2/remote.git" rev-list -n 1 v0.29.1)"
    main_after="$(git --git-dir="$T2/remote.git" rev-parse refs/heads/main)"
    [ "$tag_after" = "$main_after" ] || fail "unmoved main: expected fast-forward tag == main"
)
pass "tag on unmoved main fast-forwards main and moves tag to that commit"

# 3. Tag not on main (side branch) is refused.
T3="$TMP/t3"
make_repo "$T3"
(
    cd "$T3/work"
    git checkout -b side >/dev/null 2>&1
    echo "unmerged" > side.txt
    git add side.txt
    git commit -m "side commit" >/dev/null
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1
    if SEMVER_LOG="$T3/semver.log" \
       CI_CHECK_LOG="$T3/ci.log" \
       TAG_NAME=v0.29.1 \
       DEFAULT_BRANCH=main \
       IS_TAG_PUSH=true \
       RELEASE_SYNC_CHECK_CI_CMD="$CI_GREEN" \
       RELEASE_SYNC_BUMP_CMD="$BUMP" \
       RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" \
       GIT_RETRY_DELAY_SECS=0 \
           bash "$SYNC" >/dev/null 2>&1; then
        fail "side branch tag should have been rejected"
    fi
)
pass "tag off main is rejected"

# 4. Tag on a commit whose CI failed is refused.
T4="$TMP/t4"
make_repo "$T4"
(
    cd "$T4/work"
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1
    if SEMVER_LOG="$T4/semver.log" \
       TAG_NAME=v0.29.1 \
       DEFAULT_BRANCH=main \
       IS_TAG_PUSH=true \
       RELEASE_SYNC_CHECK_CI_CMD="$CI_RED" \
       RELEASE_SYNC_BUMP_CMD="$BUMP" \
       RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" \
       GIT_RETRY_DELAY_SECS=0 \
           bash "$SYNC" >/dev/null 2>&1; then
        fail "red CI commit should have been rejected"
    fi
)
pass "tag on commit with red CI is rejected"

# 5. git_retry recovers after transient curl 92 HTTP/2 network errors.
T5="$TMP/t5"
mkdir -p "$T5"
FAKE_GIT="$T5/fake_git.sh"
cat > "$FAKE_GIT" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
count_file="${FAKE_GIT_COUNT:?}"
n=0
[ -f "$count_file" ] && n="$(cat "$count_file")"
n=$(( n + 1 ))
echo "$n" > "$count_file"
if [ "$n" -le "${FAKE_GIT_FAILS:-2}" ]; then
    echo "${FAKE_GIT_ERR:-error: RPC failed; curl 92 HTTP/2 stream 5 was not closed cleanly: CANCEL (err 8)}" >&2
    exit 128
fi
echo "fetched ok on attempt $n"
EOF
chmod +x "$FAKE_GIT"

FAKE_GIT_COUNT="$T5/c1" FAKE_GIT_FAILS=2 GIT_BIN="$FAKE_GIT" GIT_RETRY_ATTEMPTS=4 GIT_RETRY_DELAY_SECS=0 \
    bash "$RETRY" fetch origin main >/dev/null 2>&1
[ "$(cat "$T5/c1")" = "3" ] || fail "git_retry did not succeed on attempt 3"
pass "git_retry recovers after transient curl 92 HTTP/2 fetch errors"

# 6. git_retry fails cleanly once bounded attempts are exhausted and preserves stderr.
if FAKE_GIT_COUNT="$T5/c2" FAKE_GIT_FAILS=10 GIT_BIN="$FAKE_GIT" GIT_RETRY_ATTEMPTS=3 GIT_RETRY_DELAY_SECS=0 \
    bash "$RETRY" fetch origin main >/dev/null 2>"$T5/c2.err"; then
    fail "git_retry should have failed when retries exhausted"
fi
[ "$(cat "$T5/c2")" = "3" ] || fail "git_retry did not stop at GIT_RETRY_ATTEMPTS=3"
grep -q "curl 92" "$T5/c2.err" || fail "git_retry did not forward git stderr"
pass "git_retry stops and fails after bounded network retries"

# 7. git_retry does not retry non-network errors.
if FAKE_GIT_COUNT="$T5/c3" FAKE_GIT_FAILS=10 FAKE_GIT_ERR="error: failed to push some refs (non-fast-forward)" \
    GIT_BIN="$FAKE_GIT" GIT_RETRY_ATTEMPTS=4 GIT_RETRY_DELAY_SECS=0 \
    bash "$RETRY" push origin main >/dev/null 2>&1; then
    fail "git_retry should have failed on non-fast-forward"
fi
[ "$(cat "$T5/c3")" = "1" ] || fail "git_retry retried a non-network error"
pass "git_retry fails immediately on non-network errors"

# 8. Moved main where main already carries a higher version is not downgraded.
T6="$TMP/t6"
make_repo "$T6"
(
    cd "$T6/work"
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1
    "$BUMP" v0.30.0
    git add Cargo.toml Cargo.lock bench/Cargo.lock
    git commit -m "release: v0.30.0 [skip ci]" >/dev/null
    git push origin main >/dev/null 2>&1

    SEMVER_LOG="$T6/semver.log" \
    CI_CHECK_LOG="$T6/ci.log" \
    TAG_NAME=v0.29.1 \
    DEFAULT_BRANCH=main \
    IS_TAG_PUSH=true \
    RELEASE_SYNC_CHECK_CI_CMD="$CI_GREEN" \
    RELEASE_SYNC_BUMP_CMD="$BUMP" \
    RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" \
    GIT_RETRY_DELAY_SECS=0 \
        bash "$SYNC" >"$T6/sync.log" 2>&1 || { cat "$T6/sync.log" >&2; fail "newer main: sync failed"; }

    main_after="$(git --git-dir="$T6/remote.git" rev-parse refs/heads/main)"
    git --git-dir="$T6/remote.git" show "${main_after}:Cargo.toml" | grep -q 'version = "0.30.0"' \
        || fail "main was downgraded below 0.30.0"
    tag_after="$(git --git-dir="$T6/remote.git" rev-list -n 1 v0.29.1)"
    git --git-dir="$T6/remote.git" show "${tag_after}:Cargo.toml" | grep -q 'version = "0.29.1"' \
        || fail "tag v0.29.1 did not get its own 0.29.1 version commit"
)
pass "main already at a newer version is never downgraded when publishing an older green ancestor"

# 9. Built-in check_commit_ci verifies both Rust and heavy (self-hosted),
#    retries transient curl failures, and accepts a green rerun after a failed run.
T7="$TMP/t7"
make_repo "$T7"
(
    cd "$T7/work"
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1

    FAKE_CURL="$T7/fake_curl.sh"
    cat > "$FAKE_CURL" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
count_file="${FAKE_CURL_COUNT:?}"
n=0
[ -f "$count_file" ] && n="$(cat "$count_file")"
n=$(( n + 1 ))
echo "$n" > "$count_file"
if [ "$n" -le "${FAKE_CURL_FAILS:-0}" ]; then
    echo "curl: (92) HTTP/2 stream 1 was not closed cleanly: CANCEL" >&2
    exit 92
fi
cat "${FAKE_CURL_BODY:?}"
EOF
    chmod +x "$FAKE_CURL"

    # A missing heavy (self-hosted) run must fail; a pull request's is none.
    cat > "$T7/missing.json" <<'JSON'
{"workflow_runs":[
  {"id":1,"name":"Rust","event":"push","status":"completed","conclusion":"success","created_at":"2026-11-30T01:00:00Z"},
  {"id":2,"name":"heavy (self-hosted)","event":"pull_request","status":"completed","conclusion":"success","created_at":"2026-11-30T01:00:00Z"}
]}
JSON
    if FAKE_CURL_COUNT="$T7/cc1" FAKE_CURL_BODY="$T7/missing.json" CURL_BIN="$FAKE_CURL" \
       GITHUB_REPOSITORY=example/Cranpose GITHUB_TOKEN=fake \
       SEMVER_LOG="$T7/semver.log" TAG_NAME=v0.29.1 DEFAULT_BRANCH=main IS_TAG_PUSH=true \
       RELEASE_SYNC_BUMP_CMD="$BUMP" RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" GIT_RETRY_DELAY_SECS=0 \
           bash "$SYNC" >/dev/null 2>&1; then
        fail "missing heavy (self-hosted) run should have failed CI check"
    fi

    # Both workflows green (with an earlier failed Rust run superseded by a green one)
    # after 1 transient curl 92 failure must succeed, in an answer longer than
    # the arguments of a command may be on Linux and on macOS.
    {
        printf '{"workflow_runs":[{"id":4,"name":"'
        head -c 1200000 /dev/zero | tr '\0' 'x'
        printf '"},'
    } > "$T7/green.json"
    cat >> "$T7/green.json" <<'JSON'
  {"id":1,"name":"Rust","event":"push","status":"completed","conclusion":"failure","created_at":"2026-11-30T01:00:00Z"},
  {"id":2,"name":"Rust","event":"push","status":"completed","conclusion":"success","created_at":"2026-11-30T02:00:00Z"},
  {"id":3,"name":"heavy (self-hosted)","event":"workflow_dispatch","status":"completed","conclusion":"success","created_at":"2026-11-30T02:05:00Z"}
]}
JSON
    FAKE_CURL_COUNT="$T7/cc2" FAKE_CURL_FAILS=1 FAKE_CURL_BODY="$T7/green.json" CURL_BIN="$FAKE_CURL" \
    GITHUB_REPOSITORY=example/Cranpose GITHUB_TOKEN=fake \
    SEMVER_LOG="$T7/semver.log" TAG_NAME=v0.29.1 DEFAULT_BRANCH=main IS_TAG_PUSH=true \
    RELEASE_SYNC_BUMP_CMD="$BUMP" RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" GIT_RETRY_DELAY_SECS=0 \
        bash "$SYNC" >"$T7/sync.log" 2>&1 || { cat "$T7/sync.log" >&2; fail "built-in CI check: sync failed"; }
    [ "$(cat "$T7/cc2")" = "2" ] || fail "check_commit_ci did not retry transient curl failure"
)
pass "built-in CI check enforces both workflows, honors latest green run, and retries transient curl errors"

# 10. Manual workflow_dispatch succeeds on already-bumped tag and refuses unbumped metadata.
T8="$TMP/t8"
make_repo "$T8"
(
    cd "$T8/work"
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1
    if SEMVER_LOG="$T8/semver.log" TAG_NAME=v0.29.1 DEFAULT_BRANCH=main IS_TAG_PUSH=false \
       RELEASE_SYNC_BUMP_CMD="$BUMP" RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" GIT_RETRY_DELAY_SECS=0 \
           bash "$SYNC" >/dev/null 2>&1; then
        fail "manual dispatch should reject unbumped tag"
    fi
    git checkout -- Cargo.toml Cargo.lock bench/Cargo.lock
    "$BUMP" v0.29.1
    git add Cargo.toml Cargo.lock bench/Cargo.lock
    git commit -m "release: v0.29.1 [skip ci]" >/dev/null
    git push origin HEAD:main >/dev/null 2>&1
    git tag -f v0.29.1 HEAD >/dev/null
    git push origin -f refs/tags/v0.29.1 >/dev/null 2>&1

    out="$T8/out"
    SEMVER_LOG="$T8/semver.log" TAG_NAME=v0.29.1 DEFAULT_BRANCH=main IS_TAG_PUSH=false \
    GITHUB_OUTPUT="$out" \
    RELEASE_SYNC_BUMP_CMD="$BUMP" RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" GIT_RETRY_DELAY_SECS=0 \
        bash "$SYNC" >"$T8/sync.log" 2>&1 || { cat "$T8/sync.log" >&2; fail "manual dispatch: sync failed"; }
    grep -qx "should_publish=true" "$out" || fail "manual dispatch on bumped tag did not set should_publish"
)
pass "manual dispatch refuses unbumped metadata and accepts already-bumped tags"

# 11. Runner global gitconfig with commit/tag GPG signing and dumb terminal does
#     not block release_sync.sh from committing or moving the lightweight tag.
T9="$TMP/t9"
make_repo "$T9"
cat > "$T9/global.gitconfig" <<'CFG'
[commit]
	gpgsign = true
[tag]
	gpgSign = true
	forceSignAnnotated = true
[push]
	followTags = true
CFG
(
    cd "$T9/work"
    git tag v0.29.1 HEAD
    git push origin refs/tags/v0.29.1 >/dev/null 2>&1
    git config --unset commit.gpgsign
    git config --unset tag.gpgSign
    git config --unset tag.forceSignAnnotated
    git config --unset push.followTags
    git config --unset core.hooksPath

    out="$T9/out"
    env -u EDITOR -u VISUAL \
        TERM=dumb \
        GIT_CONFIG_GLOBAL="$T9/global.gitconfig" \
        GIT_CONFIG_NOSYSTEM=1 \
        SEMVER_LOG="$T9/semver.log" \
        CI_CHECK_LOG="$T9/ci.log" \
        TAG_NAME=v0.29.1 \
        DEFAULT_BRANCH=main \
        IS_TAG_PUSH=true \
        GITHUB_OUTPUT="$out" \
        RELEASE_SYNC_CHECK_CI_CMD="$CI_GREEN" \
        RELEASE_SYNC_BUMP_CMD="$BUMP" \
        RELEASE_SYNC_SEMVER_CMD="$SEMVER_OK" \
        GIT_RETRY_DELAY_SECS=0 \
        bash "$SYNC" >"$T9/sync.log" 2>&1 || { cat "$T9/sync.log" >&2; fail "global gpgsign: sync failed"; }
    grep -qx "should_publish=true" "$out" || fail "global gpgsign: should_publish not set"
)
pass "release_sync ignores global commit/tag GPG signing on headless runners"

echo "release_sync: all checks passed"
