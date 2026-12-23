#!/usr/bin/env bash
# ledger_ab.sh BASE HEAD [ROW...]   the steady-frame ledger of HEAD against BASE
#                                   on GitHub's machines: starts a run of
#                                   .github/workflows/ledger-ab.yml, waits for
#                                   it and prints its table, with the size of the
#                                   code of each binary. ROWs limit the A/B
#                                   to them, as --rows of steady_ledger.sh does.
#
# Both commits must be on GitHub. Runs do not wait for each other. The tools are
# those of main, whose caches all runs share; LEDGER_AB_REF names another branch,
# for a head that adds a row.
set -euo pipefail

die() {
    echo "ledger_ab: $*" >&2
    exit 1
}

[ $# -ge 2 ] || die "usage: ledger_ab.sh BASE HEAD [ROW...]"
cd "$(dirname "${BASH_SOURCE[0]}")"
base="$(git rev-parse --verify --quiet "$1^{commit}")" || die "no commit $1 here"
head="$(git rev-parse --verify --quiet "$2^{commit}")" || die "no commit $2 here"
shift 2
for sha in "$base" "$head"; do
    gh api --silent "repos/{owner}/{repo}/commits/$sha" || die "$sha is not on GitHub; push it first"
done

started="$(gh workflow run ledger-ab.yml --ref "${LEDGER_AB_REF:-main}" \
    -f base="$base" -f head="$head" -f rows="$*")"
run="$(grep -oE 'actions/runs/[0-9]+' <<< "$started" | grep -oE '[0-9]+$')" ||
    die "gh named no run: $started"
echo "ledger_ab: run $run, $base to $head" >&2
# The watch also ends with an error when its connection does, so the run itself
# tells how it ended.
until verdict="$(gh run view "$run" --json conclusion --jq .conclusion)" && [ -n "$verdict" ]; do
    gh run watch "$run" --interval 30 > /dev/null || sleep "${LEDGER_AB_RETRY_SECS:-30}"
done
if [ "$verdict" != success ]; then
    gh run view "$run" --log-failed | tail -40 >&2
    die "run $run ended as $verdict"
fi
out="$(mktemp -d)"
trap 'rm -r -- "$out"' EXIT
gh run download "$run" --name ledger-ab --dir "$out"
cat "$out/table.txt"
