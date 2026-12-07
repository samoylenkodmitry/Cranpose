#!/usr/bin/env bash
# The tool lookup of dev_build_common.sh, which apps/desktop-demo/build-web.sh
# uses to find wasm-pack: a tool on PATH, a tool only in ~/.cargo/bin, and a
# missing tool.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
passed=0
failed=0
check() {
    if [ "$2" = "$3" ]; then
        printf '  ok    %s\n' "$1"
        passed=$((passed + 1))
    else
        printf '  FAIL  %s (expected %s, got %s)\n' "$1" "$3" "$2"
        failed=$((failed + 1))
    fi
}

root="$(mktemp -d "${TMPDIR:-/tmp}/dev_build_common_test.XXXXXX")"
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/home/.cargo/bin" "$root/path"
printf '#!/bin/sh\n' > "$root/home/.cargo/bin/wasm-pack"
printf '#!/bin/sh\n' > "$root/path/on-path-tool"
chmod +x "$root/home/.cargo/bin/wasm-pack" "$root/path/on-path-tool"

lookup() {
    HOME="$root/home" PATH="$root/path:/usr/bin:/bin" bash -c \
        '. "$1/dev_build_common.sh" && find_local_tool "$2"' _ "$SCRIPT_DIR" "$1"
}

echo "dev_build_common.sh find_local_tool"
check "a tool on PATH is found there" "$(lookup on-path-tool)" "$root/path/on-path-tool"
check "a tool only in ~/.cargo/bin is found there" "$(lookup wasm-pack)" "$root/home/.cargo/bin/wasm-pack"
check "a missing tool fails" "$(lookup no-such-tool >/dev/null 2>&1; echo $?)" "1"

echo "$passed passed, $failed failed"
[ "$failed" -eq 0 ]
