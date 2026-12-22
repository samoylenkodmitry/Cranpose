#!/usr/bin/env bash
# Builds build/perf-compare-skjar here, as linux.py runs it. Skjár is a toolkit
# for Odin, so the build fetches two pinned sources into CACHE: Odin's compiler
# at odin_tag, built against the newest LLVM it supports, and Skjár at
# skjar_rev. Skjár's own bench/cranpose/build.sh links its Rust adapter of the
# native-canvas scenes against this checkout's scenes into libscenes.a, and
# main.odin is compiled against that library and Skjár's packages.
#
#   build.sh CACHE
#
# Skjár's licence asks whoever uses it by automated means to star its GitHub
# repository from an account of their own.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
mkdir -p "${1:?usage: build.sh CACHE}"
cache=$(cd "$1" && pwd)
odin_tag=dev-2026-12
# main.odin exports the sk_* procedures that bench/cranpose/adapter.rs calls at
# this revision. They cross a C ABI, so an adapter of another revision whose
# calls differ links and draws wrong with no error: a new revision brings
# main.odin in step with its adapter.
skjar_rev=b90ff06e9d24f6809529e678d8676af0720563ee

# The llvm-config of the newest LLVM Odin builds against (17 to 22), or none,
# when build_odin.sh finds it alone. A newer default LLVM can sit beside an
# older full one, as Arch's llvm21 package does.
llvm_config() {
    local version candidate
    for version in 22 21 20 19 18 17; do
        for candidate in "llvm-config-$version" "/usr/lib/llvm$version/bin/llvm-config" \
            "/usr/lib/llvm-$version/bin/llvm-config"; do
            if command -v "$candidate" >/dev/null; then
                echo "$candidate"
                return
            fi
        done
    done
}

compiler=$cache/odin-$odin_tag
if [[ ! -x $compiler/odin ]]; then
    rm -rf "$compiler"
    git clone -q --depth 1 --branch "$odin_tag" https://github.com/odin-lang/Odin.git "$compiler"
    (cd "$compiler" && LLVM_CONFIG=$(llvm_config) ./build_odin.sh release)
fi

packages=$cache/odin-packages
skjar=$packages/skjar
if [[ ! -d $skjar/.git ]]; then
    mkdir -p "$packages"
    git clone -q https://github.com/overyonder/skjar.git "$skjar"
fi
if [[ $(git -C "$skjar" rev-parse HEAD) != "$skjar_rev" ]]; then
    git -C "$skjar" fetch -q origin
    git -C "$skjar" checkout -q --detach "$skjar_rev"
fi

scenes=$cache/skjar-scenes
(cd "$skjar" && PATH="$compiler:$PATH" bash bench/cranpose/build.sh "$repo" "$scenes")

mkdir -p "$here/build"
"$compiler/odin" build "$here" -o:speed -collection:packages="$packages" \
    -out:"$here/build/perf-compare-skjar" -extra-linker-flags:"-L$scenes/skjar-cranpose/release"
