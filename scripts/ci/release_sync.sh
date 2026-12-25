#!/usr/bin/env bash
# Prepares release version metadata for a tag without failing when the default
# branch moves between tagging and execution.
#
# For a tag push:
# 1. Requires the tagged commit to be an ancestor of `origin/$DEFAULT_BRANCH`.
# 2. Requires CI (`Rust` and `heavy (self-hosted)`) to be green on that commit.
# 3. Checks out the exact tagged commit, bumps Cargo.toml and every Cargo.lock to
#    the tag version, runs the semver gate on that exact tree, and commits the version
#    bump on top of the tagged commit (`release_commit`).
# 4. Lands the version metadata on `origin/$DEFAULT_BRANCH` (fast-forwarding to
#    `release_commit` when main did not move, or landing a version-only metadata
#    commit on top of current main when main moved, with bounded push retries).
# 5. Moves the release tag to `release_commit` so published crates come strictly
#    from the tagged tree.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
GIT_RETRY="$SCRIPT_DIR/git_retry.sh"

tag="${TAG_NAME:?TAG_NAME is required}"
default_branch="${DEFAULT_BRANCH:-main}"
is_tag_push="${IS_TAG_PUSH:-false}"
push_retries="${RELEASE_SYNC_PUSH_RETRIES:-5}"
api_url="${GITHUB_API_URL:-https://api.github.com}"

tag_shape='^v[0-9]+\.[0-9]+\.[0-9]+$'
if [[ ! "$tag" =~ $tag_shape ]]; then
    echo "Malformed release tag '$tag': expected the shape v<major>.<minor>.<patch>, as in v0.1.132" >&2
    exit 1
fi
target_version="${tag#v}"

# What the bump changes. The commit takes these files alone: the semver gate builds
# in the same tree.
version_files=(Cargo.toml '*Cargo.lock')

workspace_version() {
    sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1
}

semver_ge() {
    local lhs="$1" rhs="$2"
    local l1 l2 l3 r1 r2 r3
    IFS=. read -r l1 l2 l3 <<< "$lhs"
    IFS=. read -r r1 r2 r3 <<< "$rhs"
    if [ "$l1" -ne "$r1" ]; then
        [ "$l1" -gt "$r1" ]
    elif [ "$l2" -ne "$r2" ]; then
        [ "$l2" -gt "$r2" ]
    else
        [ "$l3" -ge "$r3" ]
    fi
}

check_commit_ci() {
    local commit="$1"
    if [ -n "${RELEASE_SYNC_CHECK_CI_CMD:-}" ]; then
        $RELEASE_SYNC_CHECK_CI_CMD "$commit"
        return $?
    fi
    local repo="${GITHUB_REPOSITORY:?GITHUB_REPOSITORY is required to verify CI on $commit}"
    local token="${GITHUB_TOKEN:?GITHUB_TOKEN is required to verify CI on $commit}"
    local url="${api_url}/repos/${repo}/actions/runs?head_sha=${commit}&per_page=100"
    local response=""
    local attempt=1
    local max_attempts="${GIT_RETRY_ATTEMPTS:-4}"
    local delay="${GIT_RETRY_DELAY_SECS:-5}"
    local curl_bin="${CURL_BIN:-curl}"
    while true; do
        if response="$("$curl_bin" -fsSL \
            -H "Accept: application/vnd.github+json" \
            -H "Authorization: Bearer ${token}" \
            "$url")"; then
            break
        fi
        if [ "$attempt" -ge "$max_attempts" ]; then
            echo "Failed to query GitHub Actions runs for commit ${commit}." >&2
            return 1
        fi
        echo "Retrying GitHub Actions CI check for ${commit} (attempt ${attempt}/${max_attempts})..." >&2
        [ "$delay" -gt 0 ] && sleep "$delay"
        attempt=$(( attempt + 1 ))
    done

    # Linux takes 128 KB in one argument, which ten runs of a commit fill, so
    # the answer goes in through standard input.
    python3 /dev/fd/3 "$commit" <<< "$response" 3<<'PY'
import json, sys

commit = sys.argv[1]
payload = json.load(sys.stdin)
runs = payload.get("workflow_runs") or []
required = ("Rust", "heavy (self-hosted)")

latest_by_name = {}
for run in runs:
    name = run.get("name")
    # A pull request's run tests a merge with main, not this commit.
    if name not in required or run.get("event") == "pull_request":
        continue
    prev = latest_by_name.get(name)
    if prev is None or (run.get("created_at") or "") > (prev.get("created_at") or ""):
        latest_by_name[name] = run

problems = []
for name in required:
    run = latest_by_name.get(name)
    if run is None:
        problems.append(f"{name}: no run recorded on {commit}")
        continue
    status = run.get("status")
    conclusion = run.get("conclusion")
    if status != "completed" or conclusion != "success":
        problems.append(f"{name}: status={status} conclusion={conclusion} (run {run.get('id')})")

if problems:
    print(f"Refusing to release untrusted commit {commit}:", file=sys.stderr)
    for line in problems:
        print(f"  - {line}", file=sys.stderr)
    sys.exit(1)

print(f"Verified green CI on {commit}: {', '.join(required)}.")
PY
}

run_bump() {
    if [ -n "${RELEASE_SYNC_BUMP_CMD:-}" ]; then
        $RELEASE_SYNC_BUMP_CMD "$1"
    else
        cargo xtask bump-release-version "$1"
    fi
}

run_semver_gate() {
    local previous="$1"
    if [ -n "${RELEASE_SYNC_SEMVER_CMD:-}" ]; then
        $RELEASE_SYNC_SEMVER_CMD "$previous"
    else
        cargo semver-checks --version 2>/dev/null | grep -qx "cargo-semver-checks 0.51.0" \
            || cargo install --locked cargo-semver-checks --version 0.51.0
        "$SCRIPT_DIR/semver_gate.sh" "$previous"
    fi
}

configure_bot_git() {
    git config user.name "github-actions[bot]"
    git config user.email "github-actions[bot]@users.noreply.github.com"
    # A self-hosted runner's ~/.gitconfig may enable commit/tag GPG signing,
    # repo hooksPath, or followTags; the release bot has no signing key and
    # pushes only the explicit refspecs below.
    git config commit.gpgsign false
    git config tag.gpgSign false
    git config tag.forceSignAnnotated false
    git config push.followTags false
    git config core.hooksPath /dev/null
}

"$GIT_RETRY" fetch origin "$default_branch"
"$GIT_RETRY" fetch origin "refs/tags/${tag}:refs/tags/${tag}"

tag_commit="$(git rev-list -n 1 "$tag")"
branch_commit="$(git rev-parse "origin/$default_branch")"

if [[ "$is_tag_push" == "true" ]]; then
    if ! git merge-base --is-ancestor "$tag_commit" "origin/$default_branch"; then
        echo "Tag $tag ($tag_commit) must be on $default_branch (ancestor of $branch_commit)." >&2
        exit 1
    fi
    check_commit_ci "$tag_commit"
fi

# Always inspect, bump and semver-check the exact tagged commit's tree so
# published crates never pick up commits that landed on main after tagging.
git checkout --detach "$tag_commit"

previous="$(workspace_version)"
run_bump "$tag"

if [[ "$previous" != "$target_version" ]]; then
    run_semver_gate "$previous"
fi

if git diff --quiet -- "${version_files[@]}"; then
    echo "No version changes needed for ${tag}."
    release_commit="$tag_commit"
elif [[ "$is_tag_push" == "true" ]]; then
    git diff --stat -- "${version_files[@]}"
    configure_bot_git
    git add --update -- "${version_files[@]}"
    git commit -m "release: ${tag} [skip ci]"
    release_commit="$(git rev-parse HEAD)"

    # Land the version metadata on the default branch. When main did not move,
    # fast-forward it to `release_commit`; when main moved, land a version-only
    # metadata commit on top of current main while keeping `tag` on
    # `release_commit` (the exact tagged tree).
    attempt=1
    landed=false
    while [ "$attempt" -le "$push_retries" ]; do
        "$GIT_RETRY" fetch origin "$default_branch"
        current_main="$(git rev-parse "origin/$default_branch")"
        if [[ "$current_main" == "$tag_commit" ]]; then
            push_target="$release_commit"
        else
            git checkout --detach "$current_main"
            main_version="$(workspace_version)"
            if semver_ge "$main_version" "$target_version"; then
                echo "$default_branch is already at ${main_version} (>= ${target_version}); leaving $default_branch unchanged."
                landed=true
                break
            fi
            run_bump "$tag"
            if git diff --quiet -- "${version_files[@]}"; then
                echo "$default_branch already carries ${tag} metadata."
                landed=true
                break
            fi
            configure_bot_git
            git add --update -- "${version_files[@]}"
            git commit -m "release: ${tag} [skip ci]"
            push_target="$(git rev-parse HEAD)"
        fi

        err_file="$(mktemp)"
        set +e
        "$GIT_RETRY" push origin "${push_target}:refs/heads/${default_branch}" 2> >(tee "$err_file" >&2)
        rc=$?
        set -e
        if [ "$rc" -eq 0 ]; then
            rm -f "$err_file"
            landed=true
            break
        fi
        if grep -Eqi 'non-fast-forward|fetch first|\[rejected\]' "$err_file"; then
            rm -f "$err_file"
            echo "$default_branch moved while pushing ${tag} metadata (attempt ${attempt}/${push_retries}); retrying..." >&2
            attempt=$(( attempt + 1 ))
            continue
        fi
        rm -f "$err_file"
        exit "$rc"
    done

    if [[ "$landed" != "true" ]]; then
        echo "Failed to land release metadata for ${tag} on $default_branch after ${push_retries} attempts." >&2
        exit 1
    fi

    git tag -f "$tag" "$release_commit"
    "$GIT_RETRY" push origin -f "refs/tags/$tag"
    echo "Landed release metadata for ${tag} on $default_branch and moved $tag to ${release_commit} (exact tagged tree)."
else
    git diff -- "${version_files[@]}"
    echo "$default_branch must already contain the release metadata for ${tag} for a manual dispatch." >&2
    exit 1
fi

if [ -n "${GITHUB_OUTPUT:-}" ]; then
    echo "should_publish=true" >> "$GITHUB_OUTPUT"
fi
