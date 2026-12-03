#!/bin/bash
# Checks of Phase 37 (baseline and pre-registration).
#
# usage: check-phase37.sh [--quick] [--self-test] [CHECK...]
#
# Output lines: PASS <check>, FAIL <check>: <reason>, PENDING <check>: <reason>.
# The last line is: check-phase37: <n> pass, <m> fail, <k> pending.
# The exit code is 1 when any check prints FAIL.
set -euo pipefail

SELF_DIR=$(cd "$(dirname "$0")" && pwd)
ROOT=${P37_ROOT:-$(cd "$SELF_DIR/../.." && pwd)}
TOL="$ROOT/scripts/baseline/tolerance.py"

NPASS=0
NFAIL=0
NPEND=0

pass() { echo "PASS $1${2:+: $2}"; NPASS=$((NPASS + 1)); }
fail() { echo "FAIL $1: $2"; NFAIL=$((NFAIL + 1)); }
pend() { echo "PENDING $1: $2"; NPEND=$((NPEND + 1)); }

check_scripts() {
  local bad=0 f
  for f in "$ROOT"/scripts/baseline/*.sh "$ROOT/scripts/storage-inventory.sh" \
    "$ROOT/scripts/docker-linux-test/boost.sh" \
    "$ROOT/scripts/docker-linux-test/boost-docker.sh"; do
    [ -f "$f" ] || continue
    if ! bash -n "$f" 2>/dev/null; then
      fail scripts "syntax error in ${f#"$ROOT"/}"
      bad=1
    fi
  done
  local last
  last=$(python3 "$TOL" --self-test </dev/null 2>&1 | tail -n 1 || true)
  if [ "$last" != "self-test ok" ]; then
    fail scripts "tolerance.py --self-test: $last"
    bad=1
  fi
  if [ "$bad" = 0 ]; then
    pass scripts
  fi
}

QUICK=0
CHECKS=""
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    *) CHECKS="$CHECKS $arg" ;;
  esac
done

if [ "$QUICK" = 1 ]; then
  check_scripts
  for name in baseline inventory prereg order freeze; do
    pend "$name" "not written yet"
  done
fi

echo "check-phase37: $NPASS pass, $NFAIL fail, $NPEND pending"
[ "$NFAIL" = 0 ]
