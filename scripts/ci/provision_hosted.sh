#!/usr/bin/env bash
# Puts on one of GitHub's machines what samarch-1 keeps for a check: the system
# packages, the tools and the toolchains.
#
# Packages and tools stay in $HOME/checks-machine. A cache keeps that folder for
# one image and one version of this script, so few jobs read a mirror.
set -euo pipefail

check="${1:?usage: provision_hosted.sh lint|clippy|docs|dylint}"
if [[ "${RUNNER_ENVIRONMENT:-}" != github-hosted ]]; then
    echo "provision_hosted: this machine is not one of GitHub's; it installs with sudo there alone" >&2
    exit 1
fi

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
kept="$HOME/checks-machine"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$kept/bin"

# fetch NAME SHA256 URL
fetch() {
    [[ -x "$kept/bin/$1" ]] && return
    local archive="$scratch/$1.archive"
    "$script_dir/download_checked.sh" "$2" "https://github.com/$3" "$archive"
    mkdir "$scratch/$1"
    case "$3" in
        *.zip) unzip -q "$archive" -d "$scratch/$1" ;;
        *) tar -xzf "$archive" -C "$scratch/$1" ;;
    esac
    install -m 755 "$(find "$scratch/$1" -type f -name "$1" -print -quit)" "$kept/bin/$1"
}

# build NAME VERSION OPTION...
build() {
    [[ -x "$kept/bin/$1" ]] && return
    env -u GITHUB_TOKEN CARGO_TARGET_DIR="$scratch/target" cargo install --locked --root "$kept" "$1" --version "$2" "${@:3}"
}

packages=(
    pkg-config libasound2-dev libegl-dev libfontconfig-dev libgl-dev libgtk-3-dev libsoup-3.0-dev libssl-dev
    libudev-dev libwayland-dev libwebkit2gtk-4.1-dev libx11-dev libx11-xcb-dev libxcursor-dev libxi-dev
    libxkbcommon-dev libxkbcommon-x11-dev libxrandr-dev
)
[[ "$check" != lint ]] || packages+=(ffmpeg python3-pil)
"$script_dir/hosted_packages.sh" "$kept/packages" "${packages[@]}"
"$script_dir/install_toolchains.sh"

fetch just 4a5cc2f53e6f0f8c59092a6cc38291eb729d46a7dd95d3ae582008881b84931d \
    casey/just/releases/download/1.58.0/just-1.58.0-x86_64-unknown-linux-musl.tar.gz
case "$check" in
    clippy | docs) ;;
    dylint)
        fetch cargo-dylint 12d8c0ae11ed901f1d8b80d9a2e1974a3b06be1202823989dbf8dccff94593e7 \
            trailofbits/dylint/releases/download/v6.7.0/cargo-dylint-x86_64-unknown-linux-gnu-v6.7.0.tar.gz
        fetch dylint-link 1f3078e502cb00cfe2a236beaa149a3471c2842a582a1e5c7d219d07d9772cc0 \
            trailofbits/dylint/releases/download/v6.7.0/dylint-link-x86_64-unknown-linux-gnu-v6.7.0.tar.gz
        ;;
    lint)
        fetch actionlint 8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8 \
            rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_amd64.tar.gz
        fetch typos 48bd2d58e02ce713b8c0f1aa239e68ee4f7d8c551013135806e6aed3938d9e10 \
            crate-ci/typos/releases/download/v1.49.0/typos-v1.49.0-x86_64-unknown-linux-musl.tar.gz
        fetch ast-grep a7eead5552d3a8daad70f5d50d935da44bd0c138e946b5b0a96b1d38169fa639 \
            ast-grep/ast-grep/releases/download/0.51.0/app-x86_64-unknown-linux-gnu.zip
        fetch cargo-deny 9f12ed4c49936e09b48bf862b595cde2fe64fcbd9d74dfacac6131ca824c8d5f \
            EmbarkStudios/cargo-deny/releases/download/0.20.2/cargo-deny-0.20.2-x86_64-unknown-linux-musl.tar.gz
        fetch cargo-shear 1d7d860fdbd0d95857ff1f2643cc70d20c5d31236159ad51be7ce436eb3e5bf4 \
            Boshen/cargo-shear/releases/download/v1.14.0/cargo-shear-x86_64-unknown-linux-gnu.tar.gz
        fetch jscpd d08693592e667f11964cd91a2ae72f255a2d3819ae1c17d23aae038d1f7fe775 \
            kucherenko/jscpd/releases/download/v5.0.16/jscpd-linux-x64-gnu.tar.gz
        fetch sccache 67c4a96dd237c1f518f6b36083f270f9976d516f1e57fce891755ea782e50006 \
            mozilla/sccache/releases/download/v0.17.0/sccache-v0.17.0-x86_64-unknown-linux-musl.tar.gz
        # Two of these have no release binary. wasm_feature_floor.sh wants the
        # version text of a cargo build from the third.
        build rust-code-analysis-cli 0.0.25
        build cargo-public-api 0.52.0
        build wasm-tools 1.263.0 --no-default-features --features validate
        # Ubuntu's Chromium finds no usable sandbox here; Google Chrome brings its own.
        echo "CHROME=/usr/bin/google-chrome" >> "$GITHUB_ENV"
        ;;
    *)
        echo "provision_hosted: unknown check \`$check\`; use lint, clippy, docs or dylint" >&2
        exit 2
        ;;
esac
# The gates look for their tools in cargo's own folder.
mkdir -p "$HOME/.cargo/bin"
ln -sf "$kept"/bin/* "$HOME/.cargo/bin/"
echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"
