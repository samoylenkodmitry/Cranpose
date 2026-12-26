#!/usr/bin/env bash
# Links the checkout's `target` to a directory that lasts from one run of a
# job to the next on the same runner. provision_toolchain.sh calls this for a
# job with CRANPOSE_CI_KEEP_TARGET=1.
#
# actions/checkout deletes what git ignores, so each job built the workspace
# and all its dependencies from nothing. git writes only the files that differ
# between two commits, so in a lasting target cargo builds only what they
# change. Each job has its own directory: jobs build other profiles and other
# features. The nightly keeps none, so a full build still runs every day.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# A host shorter of disk than this keeps no target: disk_guard.sh refuses a
# build under 25 GB, and the build of this job comes on top.
readonly MIN_FREE_GB="${CRANPOSE_CI_KEEP_TARGET_MIN_FREE_GB:-40}"
# What the targets of all jobs of one runner take together before a build. cargo
# never deletes the units of an older Cargo.lock.
readonly MAX_GB="${CRANPOSE_CI_KEEP_TARGET_MAX_GB:-80}"

if [ -e target ] && [ ! -L target ]; then
    echo "keep_target: this checkout has a target of its own; it stays" >&2
    exit 0
fi

readonly TARGETS="${RUNNER_WORKSPACE:?}/targets"
kept="$TARGETS/${GITHUB_JOB:?}"
# A host that lost its power leaves the last files it wrote empty, and cargo
# takes an empty library for a built one. Healthy targets hold empty libraries
# too, so a target from before the last start of the host goes whole.
readonly LAST_START="$kept/.host-start"
host_start="$(cat /proc/sys/kernel/random/boot_id 2>/dev/null || sysctl -n kern.bootsessionuuid)"
if [ -e "$LAST_START" ] && [ "$(cat "$LAST_START")" != "$host_start" ]; then
    echo "keep_target: the host started since the last run of this job, so its build starts from nothing" >&2
    rm -rf "${kept:?}"
fi
mkdir -p "$kept"
touch "$kept"
used_gb() { echo "$(( $(du -sk "$TARGETS" | cut -f1) / 1048576 ))"; }
free_gb() { echo "$(( $(df -Pk "$TARGETS" | awk 'NR == 2 { print $4 }') / 1048576 ))"; }

# The target whose job ran longest ago goes first, the one of this job last.
while [ -d "$kept" ] && { [ "$(free_gb)" -lt "$MIN_FREE_GB" ] || [ "$(used_gb)" -ge "$MAX_GB" ]; }; do
    # shellcheck disable=SC2012 # the names are job ids of the workflows
    oldest="$(ls -1t "$TARGETS" | tail -n 1)"
    echo "keep_target: $(free_gb) GB free, $(used_gb) GB in the targets of this runner; $oldest goes" >&2
    rm -rf "${TARGETS:?}/$oldest"
done
if [ "$(free_gb)" -lt "$MIN_FREE_GB" ]; then
    echo "keep_target: $(free_gb) GB free, under $MIN_FREE_GB; this runner keeps no target" >&2
    rm -rf "$TARGETS"
    exit 0
fi
mkdir -p "$kept"
"$SCRIPT_DIR/trim_ci_target.sh" "$kept" 3 $((MAX_GB * 1024))
# Only what cargo wrote lasts: a test, a script or a Python environment must
# not find the files of an earlier run. cargo puts a lock into the directory of
# a profile and a tag into each target, one of a script's own too. The tag of
# cargo-dylint lies deepest, in dylint/target/<toolchain>.
for entry in "$kept"/* "$kept"/.[!.]*; do
    if [ ! -e "$entry/.cargo-lock" ] && [ -z "$(find "$entry" -maxdepth 4 -name CACHEDIR.TAG -print -quit 2>/dev/null)" ]; then
        rm -rf "$entry"
    fi
done
# The iOS scripts put their bundles beside the build of a profile.
find "$kept" -maxdepth 4 -name .cargo-lock -print | while IFS= read -r lock; do
    find "$(dirname "$lock")" -mindepth 1 -maxdepth 1 -type d ! -name .fingerprint ! -name build \
        ! -name deps ! -name examples ! -name incremental -exec rm -rf {} +
done
echo "$host_start" > "$LAST_START"
ln -sfn "$kept" target
echo "keep_target: building into $kept; the targets of this runner take $(used_gb) GB" >&2
