#!/usr/bin/env bash
# Makes a page ask for its <module> while the browser still reads the <document>
# (cranpose-first-screen-code). Give it the document that ships and no source: the
# step writes into the file. A page that may load another module stays as it is.
# <links> is where the build puts the WebGL programs of the first screen, and
# <pipelines> where it puts the WebGPU ones. A page on WebGL then asks for the
# first too, and a first start on WebGPU for the second. A page whose build wrote
# neither file asks for the module alone.
set -euo pipefail

if [ "$#" -lt 3 ] || [ "$#" -gt 5 ]; then
    echo "usage: $0 <repo-root> <document> <module> [<links> [<pipelines>]]" >&2
    exit 2
fi

cargo run -q --release --manifest-path "$1/Cargo.toml" -p cranpose-first-screen-code \
    --bin cranpose-first-screen-code -- early "${@:2}"
