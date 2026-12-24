#!/usr/bin/env bash
# recording_failed.sh MESSAGE: what a page's build does when it could not record
# the page's first screen. A build on CI makes the page that users get or that a
# benchmark measures, so it ends here with an error, and so does a build with
# CRANPOSE_WEB_RECORD_FIRST_SCREEN=required. Any other build goes on with a
# warning: a machine without Chrome builds a page as well.
set -euo pipefail

if [ "${CRANPOSE_WEB_RECORD_FIRST_SCREEN:-${CI:+required}}" = "required" ]; then
    echo "error: $1" >&2
    exit 1
fi
echo "Warning: $1" >&2
