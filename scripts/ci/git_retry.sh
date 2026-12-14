#!/usr/bin/env bash
# Runs a git command with bounded retries on transient network errors (such as
# HTTP/2 stream resets on self-hosted runners). Non-network failures exit on
# the first attempt.
#
# Usage: scripts/ci/git_retry.sh <git-args...>
# Env:
#   GIT_BIN              Git executable (default: git)
#   GIT_RETRY_ATTEMPTS   Maximum attempts (default: 4)
#   GIT_RETRY_DELAY_SECS Initial sleep in seconds before retry (default: 5)
set -euo pipefail

git_bin="${GIT_BIN:-git}"
max_attempts="${GIT_RETRY_ATTEMPTS:-4}"
delay="${GIT_RETRY_DELAY_SECS:-5}"

if ! [[ "$max_attempts" =~ ^[1-9][0-9]*$ ]]; then
    echo "git_retry: GIT_RETRY_ATTEMPTS must be a positive integer (got '$max_attempts')" >&2
    exit 2
fi

is_transient_network_error() {
    local err_file="$1"
    grep -Eqi \
        'curl [0-9]+|HTTP/2|RPC failed|early EOF|Connection reset|Connection timed out|Could not resolve host|Failed to connect|TLS|SSL|timed out|unexpected disconnect|The requested URL returned error: 5[0-9][0-9]|unable to access|Send failure|Recv failure|OpenSSL' \
        "$err_file"
}

attempt=1
while true; do
    err_file="$(mktemp)"
    set +e
    "$git_bin" "$@" 2>"$err_file"
    rc=$?
    set -e
    cat "$err_file" >&2
    if [ "$rc" -eq 0 ]; then
        rm -f "$err_file"
        exit 0
    fi
    if [ "$attempt" -lt "$max_attempts" ] && is_transient_network_error "$err_file"; then
        rm -f "$err_file"
        echo "git_retry: transient network error on attempt ${attempt}/${max_attempts}; retrying in ${delay}s..." >&2
        if [ "$delay" -gt 0 ]; then
            sleep "$delay"
            delay=$(( delay * 2 ))
            if [ "$delay" -gt 20 ]; then
                delay=20
            fi
        fi
        attempt=$(( attempt + 1 ))
        continue
    fi
    rm -f "$err_file"
    exit "$rc"
done
