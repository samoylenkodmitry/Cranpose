#!/usr/bin/env bash
# Downloads URL into FILE and checks its SHA-256.
#
# GitHub sometimes answers 403 to its own machines. A failed request runs again
# for about half a minute, and one to github.com carries $GITHUB_TOKEN when the
# job gives it. A failure prints one line.
set -euo pipefail

sha256="${1:?usage: download_checked.sh SHA256 URL FILE}"
url="${2:?usage: download_checked.sh SHA256 URL FILE}"
file="${3:?usage: download_checked.sh SHA256 URL FILE}"
with_token="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/with_github_curl_auth.py"
[[ "$url" == https://github.com/* ]] || unset GITHUB_TOKEN

if ! errors="$(python3 "$with_token" -- curl -fsSL --retry 5 --retry-all-errors --max-time 60 -o "$file" "$url" 2>&1)"; then
    echo "download_checked: no answer with a file from $url: ${errors##*$'\n'}" >&2
    exit 1
fi
if command -v sha256sum > /dev/null; then
    got="$(sha256sum "$file")"
else
    got="$(shasum -a 256 "$file")"
fi
if [[ "${got%% *}" != "$sha256" ]]; then
    echo "download_checked: $url has the SHA-256 ${got%% *}, not $sha256" >&2
    exit 1
fi
