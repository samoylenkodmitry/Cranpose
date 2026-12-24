#!/usr/bin/env bash
# Deletes the caches that a newer one of the same kind replaced.
#
# A job restores the newest cache of its kind, and every push to main writes
# one: 2.2 GB for the three checks. GitHub keeps 10 GB for a repository and then
# drops what was read longest ago, which can be a cache that is still in use.
# The cache before the newest stays, because a job may be reading it.
#
#   drop_replaced_caches.sh --repo OWNER/NAME
set -euo pipefail

[[ "${1:-}" == --repo && -n "${2:-}" ]] || { echo "usage: drop_replaced_caches.sh --repo OWNER/NAME" >&2; exit 2; }
repo="$2"
kept=2

caches="$(gh api --paginate "repos/$repo/actions/caches?per_page=100&sort=created_at&direction=desc" \
    --jq '.actions_caches[] | [.id, .size_in_bytes, .ref, .key] | @tsv')"
# A kind is what stands before the versions in a key: `checks-target-clippy`.
replaced="$(awk -F '\t' -v kept="$kept" '
    match($4, /^(checks-(target|machine)|ledger-ab)-[a-z]+-/) && ++seen[$3, substr($4, 1, RLENGTH)] > kept' <<< "$caches")"
[[ -n "$replaced" ]] || { echo "drop_replaced_caches: every cache has a reader"; exit 0; }

# The next push tries again what GitHub refuses now, so a refusal is no failure.
while IFS=$'\t' read -r id size _ key; do
    if gh api -X DELETE "repos/$repo/actions/caches/$id" > /dev/null; then
        echo "dropped $((size / 1000000)) MB: $key"
    else
        echo "::warning::drop_replaced_caches: GitHub kept $key"
    fi
done <<< "$replaced"
