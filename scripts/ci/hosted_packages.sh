#!/usr/bin/env bash
# Installs system packages on one of GitHub's machines and keeps the downloads
# in DIR, from which a later job installs them without a mirror.
#
# A mirror gets a time limit: Ubuntu's own on GitHub's network once sent 20 KB/s
# and held a job for eleven minutes. The second one is Ubuntu's public archive.
set -euo pipefail

kept="${1:?usage: hosted_packages.sh DIR PACKAGE...}"
shift
limit="${CRANPOSE_MIRROR_LIMIT_SECS:-60}"
mirror_list="${CRANPOSE_MIRROR_LIST:-/etc/apt/apt-mirrors.txt}"

download() {
    # shellcheck disable=SC2016
    sudo timeout --kill-after=5 "$limit" bash -c '
        archives="$1"
        shift
        apt-get update -q &&
            apt-get install -y -q --no-install-recommends --download-only -o Dir::Cache::archives="$archives" "$@"
    ' download "$kept" "$@"
}

if ! compgen -G "$kept/*.deb" > /dev/null; then
    mkdir -p "$kept/partial"
    if ! download "$@"; then
        echo "hosted_packages: the mirror of this machine sent no packages within $limit s; trying the public archive" >&2
        echo http://archive.ubuntu.com/ubuntu/ | sudo tee "$mirror_list" > /dev/null
        if ! download "$@"; then
            echo "hosted_packages: the public archive sent no packages within $limit s either" >&2
            exit 1
        fi
    fi
    sudo chown -R "$(id -un)" "$kept"
    rm -rf "$kept/partial" "$kept/lock"
fi
sudo dpkg -i "$kept"/*.deb
