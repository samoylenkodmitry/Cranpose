#!/usr/bin/env bash
# ledger_ab.sh follows the run that it started, among others that start at the
# same time, and prints that run's table.
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
work_dir="$(mktemp -d)"
trap 'rm -r -- "$work_dir"' EXIT
mkdir "$work_dir/bin"
# A GitHub that knows the commits in $FAKE/pushed and whose run ends as
# $FAKE/verdict says, once the watch was started $FAKE/watches times. A watch
# before the last one loses its connection. The lines of $FAKE/at_work say how
# many other runs work, one line for each question.
cat > "$work_dir/bin/gh" <<'GH'
#!/usr/bin/env bash
echo "$*" >> "$FAKE/calls"
case "$1 $2" in
"api --silent") grep -qx "${3##*/}" "$FAKE/pushed" ;;
"run list")
    sed -n 1p "$FAKE/at_work"
    [ "$(wc -l < "$FAKE/at_work")" -eq 1 ] || sed -i.last 1d "$FAKE/at_work"
    ;;
"workflow run") echo "https://github.com/owner/repo/actions/runs/4711" ;;
"run watch")
    left="$(($(cat "$FAKE/watches") - 1))"
    echo "$left" > "$FAKE/watches"
    exit "$((left > 0))"
    ;;
"run view")
    case "$*" in
    *--log-failed*) echo "the build broke" ;;
    *) [ "$(cat "$FAKE/watches")" -gt 0 ] || cat "$FAKE/verdict" ;;
    esac
    ;;
"run download") echo "table of $3" > "$7/table.txt" ;;
esac
GH
chmod +x "$work_dir/bin/gh"
export FAKE="$work_dir" PATH="$work_dir/bin:$PATH" LEDGER_AB_RETRY_SECS=0
head="$(git -C "$HERE" rev-parse HEAD)"

failures=0
# expect DESCRIPTION STATUS PATTERN ARG...
expect() {
    local description=$1 status=$2 pattern=$3 output actual=0
    shift 3
    : > "$work_dir/calls"
    output=$("$HERE/ledger_ab.sh" "$@" 2>&1) || actual=$?
    if [ "$actual" -eq "$status" ] && grep -q -- "$pattern" <<< "$output"; then
        echo "ok: $description"
    else
        echo "FAIL: $description (exit $actual): $output" >&2
        failures=$((failures + 1))
    fi
}

echo 0 > "$work_dir/at_work"
echo "$head" > "$work_dir/pushed"
echo success > "$work_dir/verdict"
echo 1 > "$work_dir/watches"
expect "the table of the started run is printed" 0 "^table of 4711$" HEAD "$head" feed ticker
if ! grep -qx "workflow run ledger-ab.yml --ref main -f base=$head -f head=$head -f rows=feed ticker" "$work_dir/calls"; then
    echo "FAIL: the run gets the commits and the rows: $(cat "$work_dir/calls")" >&2
    failures=$((failures + 1))
fi
echo 1 > "$work_dir/watches"
printf '4\n\n3\n' > "$work_dir/at_work"
expect "a run waits for its turn behind four others" 0 "^table of 4711$" HEAD "$head"
asked="$(grep -oE "^(run list|workflow run)" "$work_dir/calls" | paste -sd , -)"
if [ "$asked" != "run list,run list,run list,workflow run" ]; then
    echo "FAIL: the run starts after the third answer: $asked" >&2
    failures=$((failures + 1))
fi
echo 3 > "$work_dir/watches"
expect "a watch that loses its connection starts again" 0 "^table of 4711$" HEAD "$head"
echo failure > "$work_dir/verdict"
echo 1 > "$work_dir/watches"
expect "a run that fails shows its log" 1 "the build broke" HEAD HEAD
: > "$work_dir/pushed"
expect "a commit that GitHub does not have starts no run" 1 "push it first" HEAD HEAD
if grep -q "workflow run" "$work_dir/calls"; then
    echo "FAIL: a run started for a commit that is not on GitHub" >&2
    failures=$((failures + 1))
fi
expect "a wrong name is refused" 1 "no commit nowhere here" HEAD nowhere

exit "$((failures > 0))"
