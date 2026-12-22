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
# A host short of disk builds from nothing, as before.
readonly MIN_FREE_GB="${CRANPOSE_CI_KEEP_TARGET_MIN_FREE_GB:-150}"
# What the targets of all jobs of one runner take together before a build. The
# largest job writes 23 GB in one run. cargo never deletes the units of an
# older Cargo.lock.
readonly MAX_GB="${CRANPOSE_CI_KEEP_TARGET_MAX_GB:-80}"

if [ -e target ] && [ ! -L target ]; then
    echo "keep_target: this checkout has a target of its own; it stays" >&2
    exit 0
fi

readonly TARGETS="${RUNNER_WORKSPACE:?}/targets"
kept="$TARGETS/${GITHUB_JOB:?}"
mkdir -p "$kept"
touch "$kept"
used_gb() { echo "$(( $(du -sk "$TARGETS" | cut -f1) / 1048576 ))"; }

free_gb="$(( $(df -Pk "$TARGETS" | awk 'NR == 2 { print $4 }') / 1048576 ))"
if [ "$free_gb" -lt "$MIN_FREE_GB" ]; then
    echo "keep_target: $free_gb GB free, under $MIN_FREE_GB; this runner keeps no target" >&2
    rm -rf "$TARGETS"
    exit 0
fi
# The target whose job ran longest ago goes first, the one of this job last.
while [ -d "$kept" ] && [ "$(used_gb)" -ge "$MAX_GB" ]; do
    # shellcheck disable=SC2012 # the names are job ids of the workflows
    oldest="$(ls -1t "$TARGETS" | tail -n 1)"
    echo "keep_target: the targets of this runner take $MAX_GB GB or more; $oldest goes" >&2
    rm -rf "${TARGETS:?}/$oldest"
done
mkdir -p "$kept"
"$SCRIPT_DIR/trim_ci_target.sh" "$kept" 3
# Only what cargo wrote lasts: a test, a script or a Python environment must
# not find the files of an earlier run. cargo puts a lock into the directory of
# a profile and a tag into each target, one of a script's own too.
for entry in "$kept"/* "$kept"/.[!.]*; do
    if [ ! -e "$entry/.cargo-lock" ] && [ -z "$(find "$entry" -maxdepth 3 -name CACHEDIR.TAG -print -quit 2>/dev/null)" ]; then
        rm -rf "$entry"
    fi
done
ln -sfn "$kept" target
echo "keep_target: building into $kept; the targets of this runner take $(used_gb) GB" >&2
