#!/usr/bin/env bash
set -euo pipefail

# A cache goes when two newer ones of its kind exist, and no other cache goes.

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/drop_replaced_caches.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export CACHES_TEST_DIR="$work"
mkdir "$work/bin"
cat > "$work/bin/gh" <<'GH'
#!/usr/bin/env bash
case "$*" in
    "api -X DELETE "*) echo "${4##*/}" >> "$CACHES_TEST_DIR/deleted"; exit "$(cat "$CACHES_TEST_DIR/status")" ;;
    *"actions/caches?"*"direction=desc"*) cat "$CACHES_TEST_DIR/caches" ;;
    *) exit 1 ;;
esac
GH
chmod +x "$work/bin/gh"
failures=0

# expect DESCRIPTION IDS STATUS < the caches, newest first: ID REF KEY
expect() {
    awk -v OFS='\t' '{ print $1, 1000000, $2, $3 }' > "$work/caches"
    : > "$work/deleted"
    echo "$3" > "$work/status"
    local status=0 got
    PATH="$work/bin:$PATH" "$SCRIPT" --repo owner/name > "$work/out" 2>&1 || status=$?
    got="$(paste -sd ' ' "$work/deleted")"
    if [[ "$got" == "$2" && "$status" == 0 ]]; then
        echo "ok: $1"
    else
        echo "FAIL: $1: deleted '$got' and not '$2', exit $status" >&2
        cat "$work/out" >&2
        failures=$((failures + 1))
    fi
}

many="9 refs/heads/main checks-target-clippy-abc-30-1
8 refs/heads/main checks-target-lint-abc-30-1
7 refs/heads/main checks-target-clippy-abc-20-1
6 refs/heads/main ledger-ab-units-1a
5 refs/heads/main checks-target-clippy-abc-10-1
4 refs/heads/main checks-target-clippy-old-9-1
3 refs/heads/main another-tool-1
2 refs/heads/main another-tool-0
1 refs/heads/main another-tool"
expect "the caches before the two newest of a kind go" "5 4" 0 <<< "$many"
expect "a refusal does not fail the push" "5 4" 1 <<< "$many"
expect "two caches of a kind stay" "" 0 <<'CACHES'
4 refs/heads/main checks-machine-lint-20261214-a
3 refs/heads/main checks-machine-lint-20261207-a
2 refs/heads/main checks-machine-clippy-20261207-a
1 refs/heads/trial checks-machine-lint-20261207-a
CACHES
expect "a repository without caches is fine" "" 0 < /dev/null

[ "$failures" -eq 0 ] || exit 1
