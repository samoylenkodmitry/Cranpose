#!/usr/bin/env bash
# Builds and starts the app of the README's "Write a composable" as a new user
# does: outside the workspace, in release, with the tools that the machine has.
# The commands, the code and the package names come from the README, so a step
# that it forgets fails here. Cranpose comes from this checkout.
#
#   new_user_app.sh packages          # the packages that the README names for Ubuntu
#   new_user_app.sh rust              # its command that installs Rust, without questions
#   new_user_app.sh build <folder>
#   new_user_app.sh run <folder>      # needs a display
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && { pwd -W 2>/dev/null || pwd; })"
readme="$root/README.md"
command="$1"
folder="${2:-}"

# The first block of code in language $1 below the heading.
block() {
    awk -v fence="\`\`\`$1" '
        /^## / { inside = ($0 == "## Write a composable") }
        code && /^```$/ { exit }
        code { print }
        inside && $0 == fence { code = 1 }
    ' "$readme"
}

case "$command" in
packages)
    sed -n 's/.*`sudo apt install \([^`]*\)`.*/\1/p' "$readme" | grep .
    ;;
rust)
    sed -n 's/^ *\(curl .*rustup.* | sh\)$/\1 -s -- -y/p' "$readme" | grep .
    ;;
build)
    mkdir -p "$folder/.cargo"
    cd "$folder"
    # Our forks reach the workspace the same way (Cargo.toml).
    awk -v root="$root" '/^\[/ { inside = /^\[patch\.crates-io\]/ } inside { sub(/path = "/, "&" root "/"); print }' \
        "$root/Cargo.toml" > .cargo/config.toml
    # The block changes into the package that it makes.
    source /dev/stdin <<<"$(block sh | sed "s|cargo add cranpose |&--path \"$root/crates/cranpose\" |")"
    block rust > src/main.rs
    grep -q '^cranpose = .*path = ' Cargo.toml
    cargo build --release
    ;;
run)
    app="$folder/counter/target/release/counter"
    "$app" &
    pid=$!
    sleep 15
    kill -0 "$pid"
    kill "$pid"
    ;;
*)
    echo "unknown command: $command" >&2
    exit 2
    ;;
esac
