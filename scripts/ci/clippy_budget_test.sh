#!/usr/bin/env bash
set -euo pipefail

# clippy_budget.py against a stand-in cargo that prints fixed clippy JSON:
# one float_cmp site reported by two targets, a second float_cmp site, a
# summary line without a span, and optionally a warning outside the budget or a
# third float_cmp site below the others, which it moves by a line.

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
workdir="$(mktemp -d)"
trap 'rm -rf "$workdir"' EXIT
failures=0

mkdir -p "$workdir/repo/scripts/ci" "$workdir/bin"
cp "$script_dir/clippy_budget.py" "$workdir/repo/scripts/ci/"
cat > "$workdir/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
site() {
  printf '{"reason":"compiler-message","message":{"level":"warning","message":"%s","code":{"code":"%s"},"rendered":"warning: %s\\n","spans":[{"is_primary":true,"file_name":"%s","line_start":%s,"column_start":1,"text":[{"text":"    %s"}]}]}}\n' "$1" "$2" "$1" "$3" "$4" "${5:-}"
}
moved=${THIRD_SITE:+1}
site "strict comparison" clippy::float_cmp src/lib.rs $((3 + ${moved:-0})) "a == b"
site "strict comparison" clippy::float_cmp src/lib.rs $((3 + ${moved:-0})) "a == b"
site "strict comparison" clippy::float_cmp src/lib.rs $((9 + ${moved:-0})) "c == d"
if [ -n "${THIRD_SITE:-}" ]; then
  site "strict comparison" clippy::float_cmp src/lib.rs 14 "$THIRD_SITE"
fi
if [ -n "${REF_OPTION_SITE:-}" ]; then
  site "reference to an option" clippy::ref_option src/lib.rs 20
fi
if [ -n "${EXTRA_WARNING:-}" ]; then
  site "unused variable" unused_variables src/lib.rs 12
fi
printf '{"reason":"compiler-message","message":{"level":"warning","message":"3 warnings emitted","code":null,"rendered":"warning: 3 warnings emitted\\n","spans":[]}}\n'
CARGO
chmod +x "$workdir/bin/cargo"

budget_file="$workdir/repo/scripts/ci/clippy_budget.toml"
budget() {
  printf '# budgets\n\n[lints]\n"clippy::float_cmp" = %s\n' "$1" > "$budget_file"
}
run() {
  PATH="$workdir/bin:$PATH" python3 "$workdir/repo/scripts/ci/clippy_budget.py" "$@" > "$workdir/out" 2>&1
}
expect() {
  local name="$1" want="$2"
  shift 2
  local got=0
  run "$@" || got=$?
  if [ "$got" = "$want" ]; then
    echo "ok: $name"
  else
    echo "FAIL: $name (exit $got, wanted $want)"
    cat "$workdir/out"
    failures=$((failures + 1))
  fi
}

budget 2
expect "a site two targets report counts once and matches its budget" 0

names() {
  local name="$1" want="$2" got
  got="$(grep -oE 'src/lib\.rs:[0-9]+:[0-9]+' "$workdir/out" | tr '\n' ' ')"
  if [ "$got" = "$want" ]; then
    echo "ok: $name"
  else
    echo "FAIL: $name (named '$got', wanted '$want')"
    cat "$workdir/out"
    failures=$((failures + 1))
  fi
}
THIRD_SITE="e == f" expect "a third site fails after a run that passed" 1
names "it alone is named, not the ones it moved" "src/lib.rs:14:1 "
THIRD_SITE="a == b" expect "a third site with the text of a known one fails too" 1
names "one site of that text is named" "src/lib.rs:14:1 "
rm -r "$workdir/repo/target"

printf '"clippy::ref_option" = 0\n' >> "$budget_file"
REF_OPTION_SITE=1 expect "a site of another lint fails" 1
THIRD_SITE="e == f" expect "a third site fails after a run that failed for another lint" 1
names "it alone is named again" "src/lib.rs:14:1 "
rm -r "$workdir/repo/target"

budget 1
expect "a count over its budget fails" 1

budget 3
expect "a count under its budget passes" 0

budget 3
expect "--lower writes the lower count" 0 --lower
if grep -q '"clippy::float_cmp" = 2' "$budget_file"; then
  echo "ok: the budget file holds the lowered count"
else
  echo "FAIL: the budget file holds the lowered count"
  cat "$budget_file"
  failures=$((failures + 1))
fi

budget 2
EXTRA_WARNING=1 expect "a warning outside the budget fails" 1

budget_with_offset() {
  printf '# budgets\n\n[lints]\n"clippy::float_cmp" = %s\n\n[linux_offset]\n"clippy::float_cmp" = %s\n' "$1" "$2" > "$budget_file"
}

budget_with_offset 5 -3
expect "linux adds [linux_offset] to [lints]" 0 --platform linux

budget_with_offset 1 1
expect "macos ignores [linux_offset]" 1 --platform macos

budget_with_offset 4 -3
expect "linux fails when over [lints] + [linux_offset]" 1 --platform linux

budget_with_offset 6 -3
expect "linux --lower drops [lints] by the saving" 0 --lower --platform linux
if grep -q '"clippy::float_cmp" = 5' "$budget_file" && grep -q '"clippy::float_cmp" = -3' "$budget_file"; then
  echo "ok: linux --lower keeps [linux_offset] intact"
else
  echo "FAIL: linux --lower altered [linux_offset]"
  cat "$budget_file"
  failures=$((failures + 1))
fi

if [ "$failures" -ne 0 ]; then
  echo "clippy_budget: $failures check(s) failed"
  exit 1
fi
echo "clippy_budget: all checks passed"
