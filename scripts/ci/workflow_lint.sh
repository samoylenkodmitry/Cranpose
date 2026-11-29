#!/usr/bin/env bash
# Validates GitHub Actions workflow files using a pinned, checksum-verified
# actionlint binary. With no arguments, lints every workflow under
# .github/workflows; with file arguments, lints those files against the
# repository's .github/actionlint.yaml configuration.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
VERSION="1.7.12"
CONFIG="$REPO_ROOT/.github/actionlint.yaml"

verify_sha256() {
    local expected="$1" file="$2"
    if command -v sha256sum >/dev/null 2>&1; then
        echo "$expected  $file" | sha256sum --check --quiet
    elif command -v shasum >/dev/null 2>&1; then
        echo "$expected  $file" | shasum -a 256 --check --quiet
    else
        echo "workflow_lint.sh: need sha256sum or shasum to verify actionlint" >&2
        exit 1
    fi
}

resolve_actionlint() {
    if command -v actionlint >/dev/null 2>&1; then
        local found_version
        found_version="$(actionlint -version 2>/dev/null | head -n 1 || true)"
        if [[ "$found_version" == "$VERSION" ]]; then
            command -v actionlint
            return 0
        fi
    fi

    local cache_dir="${XDG_CACHE_HOME:-$HOME/.cache}/cranpose/actionlint-$VERSION"
    local bin="$cache_dir/actionlint"
    if [[ -x "$bin" ]]; then
        echo "$bin"
        return 0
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
    local tmp
    tmp="$(mktemp -d "$cache_dir/.download.XXXXXX")"
    trap 'rm -rf "$tmp"' RETURN

    local url="https://github.com/rhysd/actionlint/releases/download/v${VERSION}/${archive}"
    curl --proto '=https' --tlsv1.2 -fsSL -o "$tmp/$archive" "$url"
    verify_sha256 "$sha256" "$tmp/$archive"
    tar -C "$tmp" -xzf "$tmp/$archive" actionlint
    chmod +x "$tmp/actionlint"
    mv -f "$tmp/actionlint" "$bin"
    echo "$bin"
}

BIN="$(resolve_actionlint)"
if [[ $# -eq 0 ]]; then
    (cd "$REPO_ROOT" && "$BIN" -config-file "$CONFIG")
else
    "$BIN" -config-file "$CONFIG" "$@"
fi
