#!/usr/bin/env bash
set -euo pipefail

# Provisioning runs at the start of every CI job: a toolchain it already holds
# must cost no download, and a failed download must be tried again.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO_ROOT/scripts/ci/install_toolchains.sh"

failures=0
expect() {
    local description="$1" want="$2" got="$3"
    if [ "$got" = "$want" ]; then
        echo "ok: $description"
    else
        echo "FAIL: $description: want '$want', got '$got'" >&2
        failures=$((failures + 1))
    fi
}

work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT
mkdir -p "$work_dir/bin"

# A fake rustup: `component list` prints $FAKE_INSTALLED; `toolchain install`
# logs the call and fails while $FAKE_FAILS counts down.
cat > "$work_dir/bin/rustup" <<'RUSTUP'
#!/usr/bin/env bash
case "$1 $2" in
    "component list") printf '%b' "${FAKE_INSTALLED:-}" ;;
    "toolchain install")
        echo install >> "$FAKE_LOG"
        left=$(cat "$FAKE_FAILS")
        if [ "$left" -gt 0 ]; then
            echo $((left - 1)) > "$FAKE_FAILS"
            exit 1
        fi ;;
esac
RUSTUP
chmod +x "$work_dir/bin/rustup"
export FAKE_LOG="$work_dir/log" FAKE_FAILS="$work_dir/fails"

run() {
    : > "$FAKE_LOG"
    echo "$1" > "$FAKE_FAILS"
    shift
    local status=0
    PATH="$work_dir/bin:$PATH" CRANPOSE_TOOLCHAIN_INSTALL_ATTEMPTS=3 CRANPOSE_TOOLCHAIN_RETRY_SECS=0 bash "$SCRIPT" "$@" > /dev/null 2>&1 || status=$?
    echo "$(wc -l < "$FAKE_LOG" | tr -d ' ') installs, exit $status"
}

export FAKE_INSTALLED='clippy-aarch64-apple-darwin\nrustfmt-aarch64-apple-darwin\nrust-src\n'
expect "toolchains that hold every component install nothing" "0 installs, exit 0" "$(run 0)"
expect "a component that only the caller asks for goes into the nightly" "1 installs, exit 0" "$(run 0 rustc-dev)"
export FAKE_INSTALLED='rustfmt-aarch64-apple-darwin\nrust-src\n'
expect "a missing component installs the stable toolchain only" "1 installs, exit 0" "$(run 0)"
export FAKE_INSTALLED=''
expect "a failed download is tried again" "4 installs, exit 0" "$(run 2)"
expect "three failed downloads fail the job" "3 installs, exit 1" "$(run 9)"

[ "$failures" -eq 0 ] || exit 1
