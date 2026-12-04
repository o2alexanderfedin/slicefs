#!/bin/bash
# Checks the fault-switch ledger of INT-03 (scripts/fault-ledger.tsv).
#
# usage: fault-ledger.sh [--strict | --self-test]
#
# For each row that is not retired, every <file>::<fn> item of backend_tests
# and product_tests must name a file that holds `fn <fn>(`. An item that starts
# with `pending:` is not checked and counts as pending.
#
# Output: `LEDGER ok rows=22 kept=20 retired=2 pending=<n>` (n rows with a
# pending item), or `LEDGER FAILED: <row> <reason>` and exit 1.
#   --strict     a pending row is a failure
#   --self-test  proves that a missing fn, a wrong row count and a pending row
#                in strict mode fail
#
# LEDGER_ROWS and LEDGER_RETIRED (default 22 and 2) are the numbers that the
# ledger must have; the self-test lowers them.
set -euo pipefail

SELF_DIR=$(cd "$(dirname "$0")" && pwd)
SELF="$SELF_DIR/$(basename "$0")"
ROOT=$(cd "$SELF_DIR/.." && pwd)
TSV="$SELF_DIR/fault-ledger.tsv"
WANT_ROWS=${LEDGER_ROWS:-22}
WANT_RETIRED=${LEDGER_RETIRED:-2}

fail() {
  echo "LEDGER FAILED: $*"
  exit 1
}

self_test() {
  local t out
  t=$(mktemp -d "${TMPDIR:-/tmp}/fault-ledger.XXXXXX")
  trap 'rm -rf "$t"' RETURN
  mkdir -p "$t/scripts" "$t/tests"
  cp "$SELF" "$t/scripts/fault-ledger.sh"
  printf 'fn real_test() {}\n' >"$t/tests/a.rs"
  local head
  head=$(printf 'row\tswitch\tclass\thome\tbackend_tests\tproduct_tests\tnote\n')
  good() {
    printf '%s\n1\ts1\tdirect\tM::a\ttests/a.rs::real_test\t%s\t-\n2\ts2\tretired\t-\t-\t-\tgone\n' \
      "$head" "$1" >"$t/scripts/fault-ledger.tsv"
  }
  run() { LEDGER_ROWS=${ROWS:-2} LEDGER_RETIRED=1 bash "$t/scripts/fault-ledger.sh" "$@" 2>&1 || true; }
  good tests/a.rs::real_test
  out=$(run)
  [[ $out == "LEDGER ok rows=2 kept=1 retired=1 pending=0" ]] || fail "self-test: good ledger gave: $out"
  good tests/a.rs::real_test
  out=$(ROWS=3 run)
  [[ $out == LEDGER\ FAILED* ]] || fail "self-test: a wrong row count passed: $out"
  good tests/a.rs::no_such_test
  out=$(run)
  [[ $out == LEDGER\ FAILED* ]] || fail "self-test: a missing fn passed: $out"
  good tests/missing.rs::real_test
  out=$(run)
  [[ $out == LEDGER\ FAILED* ]] || fail "self-test: a missing file passed: $out"
  good pending:41-28
  out=$(run)
  [[ $out == "LEDGER ok rows=2 kept=1 retired=1 pending=1" ]] || fail "self-test: pending gave: $out"
  out=$(run --strict)
  [[ $out == LEDGER\ FAILED* ]] || fail "self-test: strict passed a pending row: $out"
  echo "LEDGER self-test ok"
}

case ${1:-} in
--self-test) self_test; exit 0 ;;
--strict | "") ;;
*) fail "usage: fault-ledger.sh [--strict | --self-test]" ;;
esac
STRICT=false
[[ ${1:-} == --strict ]] && STRICT=true

[[ -f $TSV ]] || fail "- $TSV is missing"

# One test item: <file>::<fn>.
check_item() {
  local row=$1 item=$2 file fn
  file=${item%%::*}
  fn=${item#*::}
  [[ $item == *::* && -n $file && -n $fn ]] || fail "$row the item '$item' is not <file>::<fn>"
  [[ -f $ROOT/$file ]] || fail "$row the file of '$item' does not exist"
  grep -Eq "fn $fn\(" "$ROOT/$file" || fail "$row '$fn' is no fn of $file"
}

rows=0 kept=0 retired=0 pending=0
while IFS=$'\t' read -r row switch class home backend product note; do
  [[ $row == \#* || -z $row || $row == row ]] && continue
  rows=$((rows + 1))
  [[ $row == "$rows" ]] || fail "$row the rows must count 1, 2, 3, ... (this is row $rows)"
  [[ -n $switch && -n $home && -n $backend && -n $product && -n $note ]] ||
    fail "$row a cell is empty (use -)"
  case $class in
  retired)
    retired=$((retired + 1))
    [[ $home == - && $backend == - && $product == - ]] ||
      fail "$row a retired row has no home and no tests"
    ;;
  direct | re-targeted)
    kept=$((kept + 1))
    [[ $home != - && $backend != - ]] || fail "$row a kept row needs a home and a backend test"
    for item in ${backend//,/ }; do
      check_item "$row" "$item"
    done
    unsure=false
    for item in ${product//,/ }; do
      case $item in
      pending:*) unsure=true ;;
      -) fail "$row a kept row needs product tests or pending:<plan>" ;;
      *) check_item "$row" "$item" ;;
      esac
    done
    $unsure && pending=$((pending + 1))
    ;;
  *) fail "$row the class '$class' is not direct, re-targeted or retired" ;;
  esac
done <"$TSV"

[[ $rows -eq $WANT_ROWS ]] || fail "- the ledger has $rows rows, not $WANT_ROWS"
[[ $retired -eq $WANT_RETIRED ]] || fail "- the ledger has $retired retired rows, not $WANT_RETIRED"
if $STRICT && [[ $pending -gt 0 ]]; then
  fail "- $pending rows have a pending test (--strict)"
fi
echo "LEDGER ok rows=$rows kept=$kept retired=$retired pending=$pending"
