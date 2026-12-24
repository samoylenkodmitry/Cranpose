#!/usr/bin/env bash
# Makes a page ask for its <module> while the browser still reads the <document>
# (cranpose-first-screen-code). Give it the document that ships and no source: the
# step writes into the file. A page that may load another module stays as it is.
set -euo pipefail

if [ "$#" -ne 3 ]; then
    echo "usage: $0 <repo-root> <document> <module>" >&2
    exit 2
fi

cargo run -q --release --manifest-path "$1/Cargo.toml" -p cranpose-first-screen-code \
    --bin cranpose-first-screen-code -- early "$2" "$3"
