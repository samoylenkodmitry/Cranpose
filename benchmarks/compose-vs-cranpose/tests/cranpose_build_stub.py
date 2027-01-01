"""Stands in for cranpose-build, which `build_apps.sh` installs with cargo and
which links Cranpose's Linux app."""

# The lines of a stand-in for cargo that answer `cargo install --root DIR` with
# a cranpose-build whose builds write the program where the real one does.
CARGO_INSTALL = r"""if [ "$1" = install ]; then
    while [ $# -gt 0 ]; do [ "$1" = --root ] && tool=$2/bin; shift; done
    mkdir -p "$tool"
    cat > "$tool/cranpose-build" <<'TOOL'
#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = --target-dir ] && release=$2/x86_64-unknown-linux-gnu/release; shift; done
mkdir -p "$release"
echo built > "$release/perf-compare"
TOOL
    chmod +x "$tool/cranpose-build"
    exit 0
fi
"""
