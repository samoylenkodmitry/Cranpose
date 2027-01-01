#!/usr/bin/env bash
set -euo pipefail

# A mirror that hangs must cost a job one time limit and no more, and a kept
# download must need no mirror at all.

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/hosted_packages.sh"
work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir" 2>/dev/null || true' EXIT
mkdir "$work_dir/bin"
# A real timer can expire before apt-get starts on a busy runner. Pass
# the deadline to the fake mirror so its reply needs no wall clock.
cat > "$work_dir/bin/timeout" <<'TIMEOUT'
#!/usr/bin/env bash
[[ "$1" == --kill-after=* ]] || exit 2
export FAKE_MIRROR_LIMIT="$2"
shift 2
exec "$@"
TIMEOUT
# The mirrors that hang stand in $FAKE/hanging, one URL a line.
cat > "$work_dir/bin/apt-get" <<'APT'
#!/usr/bin/env bash
echo "$1 $(cat "$CRANPOSE_MIRROR_LIST")" >> "$FAKE/mirror-reads"
if [[ "${FAKE_MIRROR_LIMIT:-}" == "$CRANPOSE_MIRROR_LIMIT_SECS" ]] &&
    grep -qxFf "$FAKE/hanging" "$CRANPOSE_MIRROR_LIST"; then
    exit 124
fi
for argument in "$@"; do
    case "$argument" in Dir::Cache::archives=*) touch "${argument#*=}/tool.deb" ;; esac
done
APT
cat > "$work_dir/bin/dpkg" <<'DPKG'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/installed"
DPKG
printf '#!/usr/bin/env bash\nexec "$@"\n' > "$work_dir/bin/sudo"
chmod +x "$work_dir"/bin/*
export FAKE="$work_dir" PATH="$work_dir/bin:$PATH"
export CRANPOSE_MIRROR_LIST="$work_dir/mirrors" CRANPOSE_MIRROR_LIMIT_SECS=1

near=http://near.example/ubuntu/
public=http://archive.ubuntu.com/ubuntu/
failures=0
# expect DESCRIPTION EXIT READS INSTALLED HANGING...
expect() {
    local description="$1" status="$2" reads="$3" installed="$4" got=0
    shift 4
    printf '%s\n' "$@" > "$work_dir/hanging"
    echo "$near" > "$CRANPOSE_MIRROR_LIST"
    : > "$work_dir/mirror-reads"
    : > "$work_dir/installed"
    bash "$SCRIPT" "$work_dir/kept" tool > /dev/null 2>&1 || got=$?
    if [ "$got" -eq "$status" ] && [ "$(sort -u "$work_dir/mirror-reads")" = "$reads" ] \
        && [ "$(cat "$work_dir/installed")" = "$installed" ]; then
        echo "ok: $description"
    else
        echo "FAIL: $description (exit $got): $(cat "$work_dir/mirror-reads" "$work_dir/installed")" >&2
        failures=$((failures + 1))
    fi
}

deb="$work_dir/kept/tool.deb"
expect "two mirrors that hang end the job red" 1 \
    "$(printf 'update %s\nupdate %s' "$public" "$near")" "" "$near" "$public"
expect "the public archive follows a mirror that hangs" 0 \
    "$(printf 'install %s\nupdate %s\nupdate %s' "$public" "$public" "$near")" "-i $deb" "$near"
expect "kept packages need no mirror" 0 "" "-i $deb" "$near" "$public"
rm -r "$work_dir/kept"
expect "a mirror that answers is the only one" 0 \
    "$(printf 'install %s\nupdate %s' "$near" "$near")" "-i $deb" none

exit "$((failures > 0))"
