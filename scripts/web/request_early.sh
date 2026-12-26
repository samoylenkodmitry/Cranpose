#!/usr/bin/env bash
# Makes a page ask for its <module> while the browser still reads the <document>
# (cranpose-first-screen-code). Give it the document that ships and no source: the
# step writes into the file. A page that may load another module stays as it is.
# <links> is where the build puts the WebGL programs of the first screen, and
# <pipelines> where it puts the WebGPU ones. A page on WebGL then asks for the
# first too, and a first start on WebGPU for the second. A page whose build wrote
# neither file asks for the module alone. --cpu names the module of a page that
# has a second one for browsers without a GPU. --per-build is for files whose names
# change with each build: the browser then takes its copy without a question.
set -euo pipefail

if [ "$#" -lt 3 ]; then
    echo "usage: $0 <repo-root> [--per-build] [--cpu <cpu-module>] <document> <module> [<links> [<pipelines>]]" >&2
    exit 2
fi

cargo run -q --release --manifest-path "$1/Cargo.toml" -p cranpose-first-screen-code \
    --bin cranpose-first-screen-code -- early "${@:2}"
