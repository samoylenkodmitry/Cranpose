#!/usr/bin/env bash
# Builds Monado, the OpenXR runtime that `just xr-smoke` and `just xr-smoke-gles` run against,
# and installs it into PREFIX, where XR_MONADO_PREFIX names it. The build leaves OpenCV out:
# only Monado's camera tracking uses it, the simulated headset does not, and a build linked to
# OpenCV stops starting once the system's OpenCV moves to another version.
#
# Usage: scripts/dev/build_monado.sh [prefix] [work dir]
set -euo pipefail

prefix="${1:-$HOME/opt/monado-nocv}"
work="${2:-$HOME/.cache/monado}"
src="$work/src"
build="$work/build"

if [[ ! -d "$src/.git" ]]; then
  git clone --depth 1 https://gitlab.freedesktop.org/monado/monado.git "$src"
fi
cmake -S "$src" -B "$build" -G Ninja \
  -DCMAKE_BUILD_TYPE=RelWithDebInfo \
  -DCMAKE_INSTALL_PREFIX="$prefix" \
  -DXRT_FEATURE_SERVICE=ON -DXRT_HAVE_OPENCV=OFF \
  -DBUILD_TESTING=OFF -DBUILD_DOC=OFF
ninja -C "$build"
ninja -C "$build" install
if ldd "$prefix/bin/monado-service" | grep "not found"; then
  echo "build_monado: monado-service misses the libraries above" >&2
  exit 1
fi
echo "build_monado: installed into $prefix"
