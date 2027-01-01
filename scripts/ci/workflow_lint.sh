#!/usr/bin/env bash
# Validates GitHub Actions workflow files using a pinned, checksum-verified
# actionlint binary. With no arguments, lints every workflow under
# .github/workflows; with file arguments, lints those files against the
# repository's .github/actionlint.yaml configuration.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="1.7.12"
CONFIG="$REPO_ROOT/.github/actionlint.yaml"

# Sets BIN. A call in `$(...)` would go on after an error: bash drops `set -e` there.
resolve_actionlint() {
    if command -v actionlint >/dev/null 2>&1; then
        local found_version
        found_version="$(actionlint -version 2>/dev/null | head -n 1 || true)"
        if [[ "$found_version" == "$VERSION" ]]; then
            BIN="$(command -v actionlint)"
            return
        fi
    fi

    local cache_dir="${XDG_CACHE_HOME:-$HOME/.cache}/cranpose/actionlint-$VERSION"
    BIN="$cache_dir/actionlint"
    if [[ -x "$BIN" ]]; then
        return
    fi

    local archive sha256
    case "$(uname -sm)" in
        "Linux x86_64")
            archive="actionlint_${VERSION}_linux_amd64.tar.gz"
            sha256="8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8"
            ;;
        "Linux aarch64" | "Linux arm64")
            archive="actionlint_${VERSION}_linux_arm64.tar.gz"
            sha256="325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6"
            ;;
        "Darwin arm64")
            archive="actionlint_${VERSION}_darwin_arm64.tar.gz"
            sha256="aba9ced2dee8d27fecca3dc7feb1a7f9a52caefa1eb46f3271ea66b6e0e6953f"
            ;;
        "Darwin x86_64")
            archive="actionlint_${VERSION}_darwin_amd64.tar.gz"
            sha256="5b44c3bc2255115c9b69e30efc0fecdf498fdb63c5d58e17084fd5f16324c644"
            ;;
        *)
            echo "workflow_lint.sh: unsupported platform $(uname -sm)" >&2
            exit 1
            ;;
    esac

    mkdir -p "$cache_dir"
    tmp="$(mktemp -d "$cache_dir/.download.XXXXXX")"
    trap 'rm -rf "$tmp"' EXIT
    "$REPO_ROOT/scripts/ci/download_checked.sh" "$sha256" \
        "https://github.com/rhysd/actionlint/releases/download/v${VERSION}/${archive}" "$tmp/$archive"
    tar -C "$tmp" -xzf "$tmp/$archive" actionlint
    chmod +x "$tmp/actionlint"
    mv -f "$tmp/actionlint" "$BIN"
}

resolve_actionlint
if [[ $# -eq 0 ]]; then
    (cd "$REPO_ROOT" && "$BIN" -config-file "$CONFIG")
else
    "$BIN" -config-file "$CONFIG" "$@"
fi
