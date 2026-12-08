#!/usr/bin/env bash
# Runs apps/xr-demo against Monado's simulated headset and its null compositor, and prints the
# frames it ran. Needs the OpenXR loader (`libopenxr_loader.so.1`) and Monado.
#
# Monado comes from `XR_MONADO_PREFIX` (the directory that holds `bin/monado-service`,
# `lib/libopenxr_monado.so` and `share/openxr/1/openxr_monado.json`), or else from the
# `monado-service` on PATH, whose prefix is the parent of its `bin` directory.
# scripts/dev/build_monado.sh builds and installs one.
#
# Usage: [XR_MONADO_PREFIX=<dir>] scripts/dev/xr_monado_smoke.sh [seconds] [features]
# `features` are cargo features the demo builds with, such as cranpose-xr/linux-gles.
set -euo pipefail

seconds="${1:-8}"
features="${2:-}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if [[ -n "${XR_MONADO_PREFIX:-}" ]]; then
  export PATH="$XR_MONADO_PREFIX/bin:$PATH"
fi
if ! service_path="$(command -v monado-service)"; then
  echo "xr-smoke: monado-service is not on PATH; set XR_MONADO_PREFIX or install Monado" >&2
  exit 2
fi
prefix="$(cd "$(dirname "$service_path")/.." && pwd)"
runtime_json="$prefix/share/openxr/1/openxr_monado.json"
if [[ -z "${XR_RUNTIME_JSON:-}" && -f "$runtime_json" ]]; then
  export XR_RUNTIME_JSON="$runtime_json"
fi
if [[ -d "$prefix/lib" ]]; then
  export LD_LIBRARY_PATH="$prefix/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi

workdir="$(mktemp -d)"
service=""
cleanup() {
  if [[ -n "$service" ]]; then
    kill "$service" 2>/dev/null || true
    wait "$service" 2>/dev/null || true
  fi
  rm -rf "$workdir"
}
trap cleanup EXIT

# The names are Monado's own: SIMULATED_ENABLE turns on the simulated headset builder,
# XRT_COMPOSITOR_NULL picks the compositor that shows nothing, and its FPS option paces it.
export SIMULATED_ENABLE=true
export XRT_COMPOSITOR_NULL=true
export XRT_COMPOSITOR_NULL_FPS=60

# Monado watches its standard input with epoll, which a file such as /dev/null refuses, so the
# service reads a pipe that never carries data.
mkfifo "$workdir/stdin"
exec 3<>"$workdir/stdin"
# The service and the demo find each other through the pidfile and the socket in
# XDG_RUNTIME_DIR. Without that variable Monado takes the literal path "~/.cache", which
# a CI runner with no login session cannot create. The run's own directory also keeps a
# service that an earlier, killed run left from refusing this one as already running.
export XDG_RUNTIME_DIR="$workdir/runtime"
mkdir -m 700 "$XDG_RUNTIME_DIR"
monado-service <&3 >"$workdir/monado.log" 2>&1 &
service=$!
socket="$XDG_RUNTIME_DIR/monado_comp_ipc"
for _ in $(seq 1 50); do
  [[ -S "$socket" ]] && break
  kill -0 "$service" 2>/dev/null || { cat "$workdir/monado.log" >&2; exit 1; }
  sleep 0.2
done

cd "$root"
cargo build -q -p xr-demo ${features:+--features "$features"}
set +e
RUST_LOG=info,cranpose_xr=debug timeout "$seconds" "${CARGO_TARGET_DIR:-target}/debug/xr-demo" >"$workdir/demo.log" 2>&1
set -e
cat "$workdir/demo.log"

frames="$(awk '/cranpose xr: [0-9]+ frames/ {for (i = 1; i < NF; i++) if ($i == "xr:") sum += $(i + 1)} END {print sum + 0}' "$workdir/demo.log")"
echo "xr-smoke: $frames frames in about $seconds s"
if grep -q 'panicked at' "$workdir/demo.log"; then
  echo "xr-smoke: a thread of the demo panicked" >&2
  exit 1
fi
if [[ "$frames" -eq 0 ]]; then
  echo "xr-smoke: the demo drew no frame" >&2
  echo "xr-smoke: monado log:" >&2
  tail -20 "$workdir/monado.log" >&2
  exit 1
fi
