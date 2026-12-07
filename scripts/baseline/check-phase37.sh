#!/bin/bash
# Checks of Phase 37 (baseline and pre-registration).
#
# usage: check-phase37.sh [--quick] [--self-test] [CHECK...]
#
# CHECK is one of: scripts baseline inventory prereg order freeze product trailer.
#   no argument     every check, strict
#   CHECK...        the named checks, strict
#   --quick         scripts, each document check whose document exists, and
#                   the git checks; a missing document is PENDING, not FAIL
#   --self-test     builds small git repos with good and bad files and proves
#                   that each check can pass and can fail
#
# Output lines: PASS <check>, FAIL <check>: <reason>, PENDING <check>: <reason>.
# The last line is: check-phase37: <n> pass, <m> fail, <k> pending.
# The exit code is 1 when any check prints FAIL.
#
# P37_ROOT is the repository root (default: the repository of this script).
# A document that holds the line <!-- p37:draft --> is a draft between a
# tracer task and its full task: PENDING with --quick, FAIL when it is named.
set -euo pipefail

SELF_DIR=$(cd "$(dirname "$0")" && pwd)
SELF="$SELF_DIR/$(basename "$0")"
ROOT=${P37_ROOT:-$(cd "$SELF_DIR/../.." && pwd)}
PHASE_REL=.planning/phases/37-baseline-and-pre-registration
PHASE="$ROOT/$PHASE_REL"
RUNS="$PHASE/runs"
TOL="$ROOT/scripts/baseline/tolerance.py"
TRAILER='Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>'
DRAFT='<!-- p37:draft -->'
ALL_CHECKS="scripts baseline inventory prereg order freeze product trailer"

SC=$(mktemp -d "${TMPDIR:-/tmp}/p37-check.XXXXXX")
trap 'rm -rf "$SC"' EXIT

BASELINE_HEADINGS=(
  "# Phase 37 baseline" "## Run record" "## Method" "## Host state"
  "## Sync mode and disk" "## A/A noise floor" "## Job: chunk-bench"
  "## Job: index-bench" "## Job: Boost mount run" "## Job: crash_load"
  "## Job: tests" "## Job: coverage" "## Not measured"
)
INVENTORY_HEADINGS=(
  "# Phase 37 storage inventory" "## Storage call sites outside PackIo"
  "## Inside PackIo (excluded)" "## Local by contract (D8)"
  "## MemIo fault switches" "## MemIo model rules"
  "## Storage with no fault switch" "## Other PackIo implementors"
  "## How to find the tests of one switch"
)
PREREG_HEADINGS=(
  "# Phase 37 pre-registration" "## Status" "## Scope and order"
  "## Owner decisions already taken" "## Decisions settled here"
  "### D3" "### D5" "### D6" "### D8" "### D9" "### D10" "### D11"
  "## Criteria and weights" "## Score formulas" "## Hard gates"
  "## Workloads" "## Run counts" "## Host state and void runs"
  "## Noise rule" "## Tolerance rule" "## Which baseline each gate uses"
  "## Tie-break" "## Decision inputs" "## Amendments"
)
PREREG_CONSTANTS="MEDIAN_TOL TAIL_TOL NOISE_FACTOR WARM_RUNS COLD_RUNS HOST_LOAD1_MAX VM_LOAD1_MAX FOREIGN_MAX MAX_RERUNS"
# Amendment heading format: ## Amendment [0-9]+ - YYYY-MM-DD - reason
AMEND_RE='^## Amendment ([0-9]+) - [0-9]{4}-[0-9]{2}-[0-9]{2} - [^[:space:]].*$'

NPASS=0
NFAIL=0
NPEND=0
STRICT=1
BAD=""

pass() { echo "PASS $1${2:+: $2}"; NPASS=$((NPASS + 1)); }
fail() { echo "FAIL $1: $2"; NFAIL=$((NFAIL + 1)); }
pend() { echo "PENDING $1: $2"; NPEND=$((NPEND + 1)); }
bad() { BAD="$BAD${BAD:+; }$1"; }
finish() { if [ -z "$BAD" ]; then pass "$1" "${2:-}"; else fail "$1" "$BAD"; fi; }

g() { git -C "$ROOT" "$@"; }

# A message for a missing or draft document; returns 1 when the check stops.
doc_gate() {
  local check=$1 doc=$2
  if [ ! -f "$doc" ]; then
    if [ "$STRICT" = 1 ]; then
      fail "$check" "${doc#"$ROOT"/} is missing"
    else
      pend "$check" "document is missing"
    fi
    return 1
  fi
  if grep -qxF -- "$DRAFT" "$doc"; then
    if [ "$STRICT" = 1 ]; then
      fail "$check" "draft marker present"
    else
      pend "$check" "draft"
    fi
    return 1
  fi
  return 0
}

# Lines of the files that hold a home or user path (a path of the form
# slash, Users or home, slash).
home_paths() {
  grep -nE '(^|[^A-Za-z0-9_.-])/(Users|home)/' "$@" 2>/dev/null | sed -n 1,3p || true
}

need_headings() {
  local doc=$1 h
  shift
  for h in "$@"; do
    grep -qxF -- "$h" "$doc" || bad "missing heading: $h"
  done
}

kv() { sed -n "s/^$1=//p" "$2" | sed -n 1p; }

# ------------------------------------------------------------------ scripts

check_scripts() {
  BAD=""
  local f last
  for f in "$ROOT"/scripts/baseline/*.sh "$ROOT/scripts/storage-inventory.sh" \
    "$ROOT/scripts/docker-linux-test/boost.sh" \
    "$ROOT/scripts/docker-linux-test/boost-docker.sh"; do
    [ -f "$f" ] || continue
    bash -n "$f" 2>/dev/null || bad "syntax error in ${f#"$ROOT"/}"
  done
  if [ -f "$ROOT/scripts/baseline/maxrss.py" ]; then
    PYTHONPYCACHEPREFIX="$SC/pyc" python3 -m py_compile \
      "$ROOT/scripts/baseline/maxrss.py" </dev/null 2>/dev/null \
      || bad "maxrss.py does not compile"
  fi
  last=$(python3 "$TOL" --self-test </dev/null 2>&1 | tail -n 1 || true)
  [ "$last" = "self-test ok" ] || bad "tolerance.py --self-test: $last"
  if [ -z "${P37_IN_SELFTEST:-}" ]; then
    last=$(bash "$SELF" --self-test </dev/null 2>&1 | tail -n 1 || true)
    [ "$last" = "self-test ok" ] || bad "check-phase37.sh --self-test: $last"
  fi
  finish scripts
}

# ----------------------------------------------------------------- baseline

check_baseline() {
  BAD=""
  local doc="$PHASE/BASELINE.md" c0="$RUNS/c0.txt" pc
  doc_gate baseline "$doc" || return 0
  need_headings "$doc" "${BASELINE_HEADINGS[@]}"
  awk '
    /^## / { if (job != "" && !(w && c)) print job; job = ""; w = 0; c = 0 }
    /^## Job: / { job = $0 }
    /^### Warm$/ { w = 1 }
    /^### Cold$/ { c = 1 }
    END { if (job != "" && !(w && c)) print job }
  ' "$doc" > "$SC/jobs.bad"
  if [ -s "$SC/jobs.bad" ]; then
    bad "job section without ### Warm and ### Cold: $(sed -n 1p "$SC/jobs.bad")"
  fi
  if [ "$(grep -cxF '<!-- aa:begin -->' "$doc" || true)" != 1 ] \
    || [ "$(grep -cxF '<!-- aa:end -->' "$doc" || true)" != 1 ]; then
    bad "need exactly one aa:begin and one aa:end line"
  else
    awk '/^<!-- aa:end -->$/ { f = 0 } f { print } /^<!-- aa:begin -->$/ { f = 1 }' \
      "$doc" > "$SC/aa.doc"
    if python3 "$TOL" spread --markdown --dir "$RUNS" > "$SC/aa.gen" 2> "$SC/aa.err" </dev/null; then
      cmp -s "$SC/aa.doc" "$SC/aa.gen" \
        || bad "A/A block differs from tolerance.py spread --markdown"
    else
      bad "tolerance.py spread failed: $(sed -n 1p "$SC/aa.err")"
    fi
  fi
  pc=$(kv product_code "$c0" 2>/dev/null || true)
  if [ -z "$pc" ]; then
    bad "runs/c0.txt has no product_code"
  elif ! python3 "$TOL" census --dir "$RUNS" --product-code "$pc" > "$SC/census.out" 2>&1 </dev/null; then
    bad "census incomplete: $(grep -E '^census cell=' "$SC/census.out" | grep -vE 'warm=10 cold=5 loaded=[0-9]+ code_ok=1' | sed -n 1p)"
  fi
  set -- "$RUNS"/*.csv
  if [ -f "$1" ]; then
    [ -z "$(home_paths "$doc" "$@")" ] || bad "home or user path in the document or a CSV"
  else
    [ -z "$(home_paths "$doc")" ] || bad "home or user path in the document"
  fi
  finish baseline
}

# ---------------------------------------------------------------- inventory

check_inventory() {
  BAD=""
  local doc="$PHASE/INVENTORY.md" gen="$PHASE/inventory.generated.tsv"
  local name line cell tname path
  doc_gate inventory "$doc" || return 0
  need_headings "$doc" "${INVENTORY_HEADINGS[@]}"
  if [ ! -f "$gen" ]; then
    bad "inventory.generated.tsv is missing"
  elif [ ! -f "$ROOT/scripts/storage-inventory.sh" ]; then
    bad "scripts/storage-inventory.sh is missing"
  else
    if ! (cd "$ROOT" && bash scripts/storage-inventory.sh) > "$SC/inv.out" 2> "$SC/inv.err" </dev/null; then
      bad "storage-inventory.sh failed: $(sed -n 1p "$SC/inv.err")"
    fi
    cmp -s "$SC/inv.out" "$gen" \
      || bad "storage-inventory.sh output differs from inventory.generated.tsv"
    awk -F'\t' '$1 == "switch" { print $2 }' "$gen" | sort -u > "$SC/switches"
    while IFS= read -r name; do
      line=$(awk -v n="$name" 'index($0, "| `" n "`") == 1 { print; exit }' "$doc")
      if [ -z "$line" ]; then
        bad "switch $name has no table line"
        continue
      fi
      cell=$(printf '%s\n' "$line" | awk -F'|' '{ print $5 }' \
        | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
      if [ "$cell" = "no test" ]; then
        continue
      fi
      printf '%s\n' "$cell" | { grep -o '`[^`]*`' || true; } | tr -d '`' > "$SC/tests"
      if [ ! -s "$SC/tests" ]; then
        bad "switch $name: Tests cell has no test name in backticks and is not 'no test'"
        continue
      fi
      while IFS= read -r tname; do
        grep -rqF -- "fn $tname(" "$ROOT/crates" 2>/dev/null \
          || bad "switch $name: no fn $tname( in crates"
      done < "$SC/tests"
    done < "$SC/switches"
    awk -F'\t' '$1 == "file" && $4 > 0 { print $2 }' "$gen" > "$SC/prodfiles"
    while IFS= read -r path; do
      grep -qF -- "$path" "$doc" || bad "prod file $path is not in INVENTORY.md"
    done < "$SC/prodfiles"
    if [ -n "$(awk -F'\t' '$1 == "file" && $4 > 0 && $3 == "unclassified"' "$gen")" ]; then
      bad "a prod file has the role unclassified"
    fi
  fi
  [ -z "$(home_paths "$doc")" ] || bad "home or user path in the document"
  finish inventory
}

# ------------------------------------------------------------------- prereg

check_prereg() {
  BAD=""
  local doc="$PHASE/PREREG.md" line nums const
  doc_gate prereg "$doc" || return 0
  need_headings "$doc" "${PREREG_HEADINGS[@]}"
  line=$(grep -m1 '^Weights:' "$doc" || true)
  if [ -z "$line" ]; then
    bad "no line that starts with Weights:"
  else
    nums=$(printf '%s\n' "$line" | sed -E 's/[0-9]+\.[0-9]+//g' \
      | { grep -oE '[0-9]+' || true; } | tr '\n' ' ')
    [ "$nums" = "35 20 20 15 10 " ] || bad "Weights line holds '$nums', need '35 20 20 15 10'"
  fi
  for const in $PREREG_CONSTANTS; do
    line=$(grep -m1 "^$const = " "$TOL" || true)
    if [ -z "$line" ]; then
      bad "tolerance.py has no $const"
    else
      grep -qxF -- "$line" "$doc" || bad "line '$line' of tolerance.py is not in PREREG.md"
    fi
  done
  [ -z "$(home_paths "$doc")" ] || bad "home or user path in the document"
  finish prereg
}

# -------------------------------------------------------------------- order

# 0 when commit $1 is a proper ancestor of commit $2.
before() {
  [ "$1" != "$2" ] && g merge-base --is-ancestor "$1" "$2" 2>/dev/null
}

check_order() {
  BAD=""
  local doc="$PHASE/PREREG.md" fz="$PHASE/PREREG.freeze"
  local first lab tol_ct fs pc fc
  if [ ! -f "$doc" ]; then
    if [ "$STRICT" = 1 ]; then fail order "PREREG.md is missing"; else pend order "PREREG.md is missing"; fi
    return 0
  fi
  first=$(g log --diff-filter=A --format=%H -- "$PHASE_REL/PREREG.md" | tail -n 1)
  lab=$(g log --reverse --format=%H -- labs/storage-lab | sed -n 1p)
  [ -n "$first" ] || bad "PREREG.md is not committed"
  # (a) the rule is committed before the first run
  set -- "$RUNS"/*.csv
  if [ -f "$1" ]; then
    tol_ct=$(g log --diff-filter=A --format=%ct -- scripts/baseline/tolerance.py | tail -n 1)
    pc=$(kv product_code "$RUNS/c0.txt" 2>/dev/null || true)
    python3 "$TOL" census --dir "$RUNS" --product-code "${pc:-none}" > "$SC/order.census" 2>&1 </dev/null || true
    fs=$(sed -n 's/^first_start=//p' "$SC/order.census" | sed -n 1p)
    if [ -z "$tol_ct" ]; then
      bad "tolerance.py is not committed"
    elif [ -z "$fs" ]; then
      bad "census gave no first_start"
    elif [ "$fs" != none ] && [ "$tol_ct" -ge "$fs" ]; then
      bad "tolerance.py was first committed at $tol_ct, not before the first run at $fs"
    fi
  fi
  # (b) PREREG.md before the first labs/storage-lab commit
  if [ -n "$lab" ] && [ -n "$first" ]; then
    before "$first" "$lab" || bad "PREREG.md was not committed before the first labs/storage-lab commit"
  fi
  # (c) the frozen commit before the first labs/storage-lab commit
  if [ -f "$fz" ] && [ -n "$lab" ]; then
    fc=$(kv prereg_commit "$fz")
    before "$fc" "$lab" || bad "prereg_commit is not before the first labs/storage-lab commit"
  fi
  if [ -z "$lab" ]; then
    finish order "vacuous, no labs/storage-lab commit yet (re-run in Phases 38 and 40)"
  else
    finish order
  fi
}

# ------------------------------------------------------------------- freeze

check_freeze() {
  BAD=""
  local doc="$PHASE/PREREG.md" fz="$PHASE/PREREG.freeze"
  local pcommit pblob tcommit tblob key blob size n h expect cur
  if [ ! -f "$fz" ]; then
    if [ "$STRICT" = 1 ]; then fail freeze "PREREG.freeze is missing"; else pend freeze "not frozen yet"; fi
    return 0
  fi
  if [ ! -f "$doc" ]; then
    fail freeze "PREREG.md is missing"
    return 0
  fi
  for key in frozen prereg_commit prereg_blob tolerance_py_commit tolerance_py_blob; do
    [ -n "$(kv "$key" "$fz")" ] || bad "PREREG.freeze has no $key="
  done
  if [ -n "$BAD" ]; then
    finish freeze
    return 0
  fi
  pcommit=$(kv prereg_commit "$fz")
  pblob=$(kv prereg_blob "$fz")
  tcommit=$(kv tolerance_py_commit "$fz")
  tblob=$(kv tolerance_py_blob "$fz")
  blob=$(g rev-parse "$pcommit:$PHASE_REL/PREREG.md" 2>/dev/null || true)
  [ -n "$blob" ] && [ "$blob" = "$pblob" ] || bad "prereg_blob is not the PREREG.md of prereg_commit"
  blob=$(g rev-parse "$tcommit:scripts/baseline/tolerance.py" 2>/dev/null || true)
  [ -n "$blob" ] && [ "$blob" = "$tblob" ] || bad "tolerance_py_blob is not the tolerance.py of tolerance_py_commit"
  if [ -z "$BAD" ]; then
    size=$(g cat-file -s "$pblob")
    g cat-file blob "$pblob" > "$SC/frozen"
    head -c "$size" "$doc" > "$SC/current.head"
    cmp -s "$SC/frozen" "$SC/current.head" \
      || bad "the frozen text is not a prefix of PREREG.md (an earlier byte changed)"
    tail -c +$((size + 1)) "$doc" > "$SC/added"
    if [ -n "$(awk 'NF { print; exit }' "$SC/added")" ]; then
      h=$(awk 'NF { print; exit }' "$SC/added")
      [[ $h =~ $AMEND_RE ]] || bad "added text starts with '$h', not a dated amendment heading"
      expect=1
      while IFS= read -r h; do
        if [[ $h =~ $AMEND_RE ]]; then
          n=${BASH_REMATCH[1]}
          [ "$n" = "$expect" ] || bad "amendment number $n, expected $expect"
          expect=$((expect + 1))
        else
          bad "added heading '$h' does not match: ## Amendment N - YYYY-MM-DD - reason"
        fi
      done < <(grep '^## ' "$SC/added" || true)
    fi
    cur=$(g hash-object "$TOL")
    if [ "$cur" != "$tblob" ]; then
      grep -qxF -- "tolerance_py_blob=$cur" "$SC/added" \
        || bad "tolerance.py changed after the freeze and no amendment holds tolerance_py_blob=$cur"
    fi
  fi
  finish freeze
}

# ------------------------------------------------------------------ product

check_product() {
  BAD=""
  local c0 pc now
  if [ ! -f "$RUNS/c0.txt" ]; then
    fail product "runs/c0.txt is missing"
    return 0
  fi
  c0=$(kv c0_rev "$RUNS/c0.txt")
  pc=$(kv product_code "$RUNS/c0.txt")
  if [ -z "$c0" ] || [ -z "$pc" ]; then
    fail product "runs/c0.txt needs c0_rev= and product_code="
    return 0
  fi
  # The baseline is of the code at C0. The product may change after C0 (PR #334
  # put the storage engine in place of the old code), so HEAD is not compared.
  now=$(g ls-tree "$c0" crates vendor Cargo.toml Cargo.lock 2>/dev/null | g hash-object --stdin)
  [ "$now" = "$pc" ] || bad "product-code hash of the tree of c0_rev is $now, c0.txt has $pc"
  finish product
}

# ------------------------------------------------------------------ trailer

check_trailer() {
  BAD=""
  local c0 c count=0
  if [ ! -f "$RUNS/c0.txt" ]; then
    fail trailer "runs/c0.txt is missing"
    return 0
  fi
  c0=$(kv c0_rev "$RUNS/c0.txt")
  g rev-list --no-merges "$c0..HEAD" > "$SC/commits" 2>/dev/null || bad "cannot list commits since C0"
  while IFS= read -r c; do
    [ -n "$c" ] || continue
    count=$((count + 1))
    g log -1 --format=%B "$c" > "$SC/msg"
    grep -qxF -- "$TRAILER" "$SC/msg" || bad "commit $(echo "$c" | cut -c1-7) has no trailer line"
  done < "$SC/commits"
  finish trailer "$count commits since C0"
}

# ---------------------------------------------------------------- self-test

ST_ROOT=""
ST_FAILS=0
ST_SEQ=0

mkrepo() {
  mkdir -p "$1"
  git -C "$1" init -q 2>/dev/null
  git -C "$1" config user.name tester
  git -C "$1" config user.email tester@example.invalid
  git -C "$1" config commit.gpgsign false
  git -C "$1" config core.hooksPath /dev/null
  mkdir -p "$1/scripts/baseline" "$1/$PHASE_REL/runs"
  cp "$TOL" "$1/scripts/baseline/tolerance.py"
}

commit_all() {
  git -C "$1" add -A
  git -C "$1" commit -q -m "$2" -m "$TRAILER"
}

# expect WANT CHECK TEXT ARGS...: the output has a line "WANT CHECK" (with a
# reason that holds TEXT when TEXT is not empty).
expect() {
  local want=$1 check=$2 text=$3 out
  shift 3
  ST_SEQ=$((ST_SEQ + 1))
  out=$(P37_ROOT="$ST_ROOT" P37_IN_SELFTEST=1 bash "$SELF" "$@" 2>&1 </dev/null || true)
  if ! printf '%s\n' "$out" | grep -E "^$want $check(:|\$)" | grep -F -- "$text" > /dev/null; then
    echo "self-test FAIL #$ST_SEQ: wanted '$want $check' with '$text', got:" >&2
    printf '%s\n' "$out" | sed 's/^/    /' >&2
    ST_FAILS=$((ST_FAILS + 1))
  fi
}

weights_line() { echo "Weights: bench 35, crash semantics 20, NVMe 2.0 fit 20, backend fit 15, code impact $1"; }

# prereg_text WEIGHT_OF_CODE_IMPACT: a valid PREREG.md
prereg_text() {
  local h c
  for h in "${PREREG_HEADINGS[@]}"; do
    echo "$h"
    echo
    if [ "$h" = "## Criteria and weights" ]; then weights_line "$1"; echo; fi
    if [ "$h" = "## Tolerance rule" ]; then
      for c in $PREREG_CONSTANTS; do grep -m1 "^$c = " "$TOL"; done
      echo
    fi
  done
}

home_text() { printf 'see /%s/%s/work\n' Users someone; }

self_test_freeze_order_prereg() {
  local T="$SC/t1" tc pc blob good quick
  ST_ROOT=$T
  mkrepo "$T"
  commit_all "$T" "add rule"
  tc=$(git -C "$T" rev-parse HEAD)
  # prereg: weights and constants
  prereg_text 9 > "$T/$PHASE_REL/PREREG.md"
  expect FAIL prereg "Weights line holds" prereg
  prereg_text 10 > "$T/$PHASE_REL/PREREG.md"
  expect PASS prereg "" prereg
  grep -v '^HOST_LOAD1_MAX = ' "$T/$PHASE_REL/PREREG.md" > "$SC/p.tmp"
  cp "$SC/p.tmp" "$T/$PHASE_REL/PREREG.md"
  expect FAIL prereg "HOST_LOAD1_MAX" prereg
  prereg_text 10 | grep -v '^## Tie-break$' > "$T/$PHASE_REL/PREREG.md"
  expect FAIL prereg "missing heading: ## Tie-break" prereg
  { prereg_text 10; home_text; } > "$T/$PHASE_REL/PREREG.md"
  expect FAIL prereg "home or user path" prereg
  { prereg_text 10; echo "$DRAFT"; } > "$T/$PHASE_REL/PREREG.md"
  expect PENDING prereg "draft" --quick prereg
  expect FAIL prereg "draft marker present" prereg
  # order and freeze fixtures
  prereg_text 10 > "$T/$PHASE_REL/PREREG.md"
  expect FAIL order "PREREG.md is not committed" order
  commit_all "$T" "add prereg"
  pc=$(git -C "$T" rev-parse HEAD)
  cp "$T/$PHASE_REL/PREREG.md" "$SC/prereg.frozen"
  expect PASS order "vacuous" order
  {
    echo "frozen=2026-12-09"
    echo "prereg_commit=$pc"
    echo "prereg_blob=$(git -C "$T" rev-parse "$pc:$PHASE_REL/PREREG.md")"
    echo "tolerance_py_commit=$tc"
    echo "tolerance_py_blob=$(git -C "$T" rev-parse "$tc:scripts/baseline/tolerance.py")"
  } > "$T/$PHASE_REL/PREREG.freeze"
  commit_all "$T" "freeze"
  expect PASS freeze "" freeze
  expect PASS order "vacuous" order
  # one appended amendment
  cp "$SC/prereg.frozen" "$T/$PHASE_REL/PREREG.md"
  printf '\n## Amendment 1 - 2026-12-10 - first reason\n\nbody\n' >> "$T/$PHASE_REL/PREREG.md"
  expect PASS freeze "" freeze
  printf '\n## Amendment 2 - 2026-12-11 - second reason\n\nbody\n' >> "$T/$PHASE_REL/PREREG.md"
  expect PASS freeze "" freeze
  # one byte of the frozen text changed
  sed 's/Scope and order/Scope and Order/' "$SC/prereg.frozen" > "$T/$PHASE_REL/PREREG.md"
  expect FAIL freeze "not a prefix" freeze
  # the frozen text cut short
  head -c 100 "$SC/prereg.frozen" > "$T/$PHASE_REL/PREREG.md"
  expect FAIL freeze "not a prefix" freeze
  # a heading with no date, a heading with no reason, a wrong number, no heading
  for good in '## Amendment 1 - reason' '## Amendment 1 - 2026-12-10 - ' \
    '## Amendment 2 - 2026-12-10 - skipped one' 'plain text added'; do
    cp "$SC/prereg.frozen" "$T/$PHASE_REL/PREREG.md"
    printf '\n%s\n\nbody\n' "$good" >> "$T/$PHASE_REL/PREREG.md"
    expect FAIL freeze "" freeze
  done
  cp "$SC/prereg.frozen" "$T/$PHASE_REL/PREREG.md"
  printf '\n## Amendment 1 - 2026-12-10 - ok\n\n## Extra heading\n' >> "$T/$PHASE_REL/PREREG.md"
  expect FAIL freeze "does not match" freeze
  # tolerance.py changed after the freeze
  cp "$SC/prereg.frozen" "$T/$PHASE_REL/PREREG.md"
  echo "# a change" >> "$T/scripts/baseline/tolerance.py"
  expect FAIL freeze "tolerance.py changed after the freeze" freeze
  blob=$(git -C "$T" hash-object "$T/scripts/baseline/tolerance.py")
  printf '\n## Amendment 1 - 2026-12-10 - new rule\n\ntolerance_py_blob=%s\n' "$blob" >> "$T/$PHASE_REL/PREREG.md"
  expect PASS freeze "" freeze
  cp "$TOL" "$T/scripts/baseline/tolerance.py"
  cp "$SC/prereg.frozen" "$T/$PHASE_REL/PREREG.md"
  # a wrong blob in the freeze file
  cp "$T/$PHASE_REL/PREREG.freeze" "$SC/freeze.good"
  sed 's/^prereg_blob=.*/prereg_blob=0000000000000000000000000000000000000000/' "$SC/freeze.good" > "$T/$PHASE_REL/PREREG.freeze"
  expect FAIL freeze "prereg_blob" freeze
  grep -v '^frozen=' "$SC/freeze.good" > "$T/$PHASE_REL/PREREG.freeze"
  expect FAIL freeze "no frozen=" freeze
  cp "$SC/freeze.good" "$T/$PHASE_REL/PREREG.freeze"
  expect PASS freeze "" freeze
  rm "$T/$PHASE_REL/PREREG.freeze"
  expect FAIL freeze "missing" freeze
  quick=$(P37_ROOT="$T" P37_IN_SELFTEST=1 bash "$SELF" --quick freeze 2>&1 </dev/null || true)
  printf '%s\n' "$quick" | grep -E '^PENDING freeze' > /dev/null \
    || { echo "self-test FAIL: --quick freeze with no freeze file is not PENDING" >&2; ST_FAILS=$((ST_FAILS + 1)); }
  cp "$SC/freeze.good" "$T/$PHASE_REL/PREREG.freeze"
  # order (a): the first run must start after the rule was committed
  printf '%s\n' "job,place,cache,seq,attempt,started_utc,rev,product_code,bin_sha256,host_load1_before,host_load1_after,vm_load1_before,vm_load1_after,foreign_before,foreign_after,driver_status,rc,log,elapsed_s" > "$SC/head.csv"
  { cat "$SC/head.csv"; echo "chunk,macos,warm,1,1,2020-01-01T00:00:00Z,r,p,b,1,1,1,1,0,0,ok,0,log,5"; } > "$T/$PHASE_REL/runs/chunk-macos.csv"
  expect FAIL order "not before the first run" order
  { cat "$SC/head.csv"; echo "chunk,macos,warm,1,1,2099-01-01T00:00:00Z,r,p,b,1,1,1,1,0,0,ok,0,log,5"; } > "$T/$PHASE_REL/runs/chunk-macos.csv"
  expect PASS order "" order
  rm "$T/$PHASE_REL/runs/chunk-macos.csv"
  # order (b) and (c): a labs commit after the freeze commit
  mkdir -p "$T/labs/storage-lab"
  echo x > "$T/labs/storage-lab/a.txt"
  commit_all "$T" "first lab"
  expect PASS order "" order
}

self_test_order_negative() {
  local T="$SC/t2" same
  ST_ROOT=$T
  mkrepo "$T"
  commit_all "$T" "add rule"
  mkdir -p "$T/labs/storage-lab"
  echo x > "$T/labs/storage-lab/a.txt"
  commit_all "$T" "lab first"
  prereg_text 10 > "$T/$PHASE_REL/PREREG.md"
  commit_all "$T" "prereg after the lab"
  expect FAIL order "not committed before the first labs/storage-lab commit" order
  # the same commit holds both
  same="$SC/t3"
  ST_ROOT=$same
  mkrepo "$same"
  commit_all "$same" "add rule"
  mkdir -p "$same/labs/storage-lab"
  echo x > "$same/labs/storage-lab/a.txt"
  prereg_text 10 > "$same/$PHASE_REL/PREREG.md"
  commit_all "$same" "both in one commit"
  expect FAIL order "not committed before" order
}

self_test_git_checks() {
  local T="$SC/t4" c0 pc
  ST_ROOT=$T
  mkrepo "$T"
  mkdir -p "$T/crates/x"
  echo a > "$T/crates/x/lib.rs"
  commit_all "$T" "base"
  c0=$(git -C "$T" rev-parse HEAD)
  pc=$(git -C "$T" ls-tree HEAD crates vendor Cargo.toml Cargo.lock | git hash-object --stdin)
  printf 'c0_rev=%s\nproduct_code=%s\n' "$c0" "$pc" > "$T/$PHASE_REL/runs/c0.txt"
  commit_all "$T" "record c0"
  expect PASS product "" product
  expect PASS trailer "1 commits" trailer
  echo b >> "$T/scripts/baseline/tolerance.py"
  commit_all "$T" "docs change"
  expect PASS product "" product
  # a commit with no trailer
  echo c >> "$T/scripts/baseline/tolerance.py"
  git -C "$T" add -A
  git -C "$T" commit -q -m "no trailer here"
  expect FAIL trailer "has no trailer line" trailer
  # a product change after C0 is allowed; a wrong product_code in c0.txt is not
  echo b >> "$T/crates/x/lib.rs"
  commit_all "$T" "product change"
  expect PASS product "" product
  printf 'c0_rev=%s\nproduct_code=%s\n' "$c0" 0000000000000000000000000000000000000000 > "$T/$PHASE_REL/runs/c0.txt"
  expect FAIL product "c0.txt has 0000" product
  rm "$T/$PHASE_REL/runs/c0.txt"
  expect FAIL product "c0.txt is missing" product
}

self_test_scripts() {
  local T="$SC/t5"
  ST_ROOT=$T
  mkrepo "$T"
  expect PASS scripts "" scripts
  printf 'if then fi (\n' > "$T/scripts/baseline/broken.sh"
  expect FAIL scripts "syntax error in scripts/baseline/broken.sh" scripts
}

self_test_inventory() {
  local T="$SC/t6" row
  ST_ROOT=$T
  mkrepo "$T"
  mkdir -p "$T/scripts" "$T/crates/x/src" "$T/crates/x/tests"
  printf 'fn my_test() {}\n' > "$T/crates/x/src/lib.rs"
  printf 'fn other_test() {}\n' > "$T/crates/x/tests/t.rs"
  cat > "$T/scripts/storage-inventory.sh" <<'STUB'
#!/bin/bash
printf 'file\tcrates/x/src/lib.rs\tcore\t2\t0\t0\t0\n'
printf 'switch\thold_syncs\t10\tcrates/x/src/lib.rs:20\tmy_test\ttest\t-\n'
printf 'total\tprod=2\n'
STUB
  (cd "$T" && bash scripts/storage-inventory.sh) > "$T/$PHASE_REL/inventory.generated.tsv"
  write_inventory() { # TESTS-CELL
    local h
    for h in "${INVENTORY_HEADINGS[@]}"; do echo "$h"; echo; done
    echo '| Switch | Where | Sites | Tests |'
    echo '|---|---|---|---|'
    echo "| \`hold_syncs\` | crates/x/src/lib.rs | 1 | $1 |"
  }
  write_inventory '`my_test`' > "$T/$PHASE_REL/INVENTORY.md"
  expect PASS inventory "" inventory
  write_inventory '`other_test`, `my_test`' > "$T/$PHASE_REL/INVENTORY.md"
  expect PASS inventory "" inventory
  write_inventory 'no test' > "$T/$PHASE_REL/INVENTORY.md"
  expect PASS inventory "" inventory
  write_inventory 'the unit tests of the module' > "$T/$PHASE_REL/INVENTORY.md"
  expect FAIL inventory "no test name in backticks" inventory
  write_inventory '`not_a_test`' > "$T/$PHASE_REL/INVENTORY.md"
  expect FAIL inventory "no fn not_a_test(" inventory
  write_inventory '`my_test`' | grep -v '^| `hold_syncs`' > "$T/$PHASE_REL/INVENTORY.md"
  expect FAIL inventory "switch hold_syncs has no table line" inventory
  write_inventory '`my_test`' | sed 's#crates/x/src/lib.rs#a/b.rs#' > "$T/$PHASE_REL/INVENTORY.md"
  expect FAIL inventory "prod file crates/x/src/lib.rs is not in INVENTORY.md" inventory
  { write_inventory '`my_test`'; home_text; } > "$T/$PHASE_REL/INVENTORY.md"
  expect FAIL inventory "home or user path" inventory
  write_inventory '`my_test`' > "$T/$PHASE_REL/INVENTORY.md"
  # the listing changes: the committed file no longer matches
  cp "$T/$PHASE_REL/inventory.generated.tsv" "$SC/inv.good"
  echo 'check	x	missing' >> "$T/$PHASE_REL/inventory.generated.tsv"
  expect FAIL inventory "differs from inventory.generated.tsv" inventory
  # an unclassified prod file
  sed 's/core/unclassified/' "$T/scripts/storage-inventory.sh" > "$SC/stub.tmp"
  cp "$SC/stub.tmp" "$T/scripts/storage-inventory.sh"
  (cd "$T" && bash scripts/storage-inventory.sh) > "$T/$PHASE_REL/inventory.generated.tsv"
  expect FAIL inventory "unclassified" inventory
  cp "$SC/inv.good" "$T/$PHASE_REL/inventory.generated.tsv"
  { write_inventory '`my_test`'; echo "$DRAFT"; } > "$T/$PHASE_REL/INVENTORY.md"
  expect PENDING inventory "draft" --quick inventory
  expect FAIL inventory "draft marker present" inventory
  rm "$T/$PHASE_REL/INVENTORY.md"
  expect PENDING inventory "missing" --quick inventory
  expect FAIL inventory "missing" inventory
}

self_test_baseline() {
  local T="$SC/t7" pc
  ST_ROOT=$T
  mkrepo "$T"
  pc=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
  printf 'c0_rev=%s\nproduct_code=%s\n' bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb "$pc" > "$T/$PHASE_REL/runs/c0.txt"
  python3 - "$T/scripts/baseline" "$T/$PHASE_REL/runs" "$pc" <<'PY'
import os, sys
sys.dont_write_bytecode = True
sys.path.insert(0, sys.argv[1])
import tolerance as t
for cell in t.CELLS:
    job, place = cell.rsplit("-", 1)
    t.write_cell(os.path.join(sys.argv[2], cell + ".csv"), job, place,
                 {"syncs_count": ([7.0] * 10, [7.0] * 5),
                  "elapsed_s": ([100.0 + i for i in range(10)], [120.0] * 5)},
                 code=sys.argv[3])
PY
  write_baseline() { # [OMIT-HEADING] [AA-EXTRA]
    local h job
    for h in "${BASELINE_HEADINGS[@]}"; do
      [ "$h" = "${1:-}" ] && continue
      echo "$h"
      echo
      case "$h" in
        "## A/A noise floor")
          echo '<!-- aa:begin -->'
          python3 "$TOL" spread --markdown --dir "$T/$PHASE_REL/runs"
          [ -z "${2:-}" ] || echo "$2"
          echo '<!-- aa:end -->'
          echo ;;
        "## Job: "*)
          echo '### Warm'; echo; echo '### Cold'; echo ;;
      esac
    done
  }
  write_baseline > "$T/$PHASE_REL/BASELINE.md"
  expect PASS baseline "" baseline
  write_baseline "## Not measured" > "$T/$PHASE_REL/BASELINE.md"
  expect FAIL baseline "missing heading: ## Not measured" baseline
  write_baseline "" "| extra |" > "$T/$PHASE_REL/BASELINE.md"
  expect FAIL baseline "A/A block differs" baseline
  write_baseline | grep -v '^### Cold$' > "$T/$PHASE_REL/BASELINE.md"
  expect FAIL baseline "job section without" baseline
  { write_baseline; home_text; } > "$T/$PHASE_REL/BASELINE.md"
  expect FAIL baseline "home or user path" baseline
  { write_baseline; echo "$DRAFT"; } > "$T/$PHASE_REL/BASELINE.md"
  expect PENDING baseline "draft" --quick baseline
  expect FAIL baseline "draft marker present" baseline
  write_baseline > "$T/$PHASE_REL/BASELINE.md"
  # one run missing: the census is incomplete
  head -n 15 "$T/$PHASE_REL/runs/chunk-macos.csv" > "$SC/short.csv"
  cp "$SC/short.csv" "$T/$PHASE_REL/runs/chunk-macos.csv"
  expect FAIL baseline "census incomplete" baseline
  # a run row with another product code
  sed "s/,$pc,/,0000000000000000000000000000000000000000,/" \
    "$T/$PHASE_REL/runs/chunk-linux.csv" > "$SC/code.csv"
  cp "$SC/code.csv" "$T/$PHASE_REL/runs/chunk-linux.csv"
  expect FAIL baseline "census incomplete" baseline
}

self_test() {
  self_test_freeze_order_prereg
  self_test_order_negative
  self_test_git_checks
  self_test_scripts
  self_test_inventory
  self_test_baseline
  if [ "$ST_FAILS" != 0 ]; then
    echo "self-test failed: $ST_FAILS case(s)" >&2
    return 1
  fi
  echo "self-test ok"
}

# --------------------------------------------------------------------- main

QUICK=0
NAMES=""
SELFTEST=0
for arg in "$@"; do
  case "$arg" in
    --quick) QUICK=1 ;;
    --self-test) SELFTEST=1 ;;
    -*) echo "unknown flag: $arg" >&2; exit 2 ;;
    *)
      case " $ALL_CHECKS " in
        *" $arg "*) NAMES="$NAMES $arg" ;;
        *) echo "unknown check: $arg" >&2; exit 2 ;;
      esac ;;
  esac
done

if [ "$SELFTEST" = 1 ]; then
  self_test
  exit $?
fi

if [ "$QUICK" = 1 ]; then STRICT=0; fi
RUN=${NAMES:-$ALL_CHECKS}

for name in $RUN; do
  case "$name" in
    scripts) check_scripts ;;
    baseline) check_baseline ;;
    inventory) check_inventory ;;
    prereg) check_prereg ;;
    order) check_order ;;
    freeze) check_freeze ;;
    product) check_product ;;
    trailer) check_trailer ;;
  esac
done

echo "check-phase37: $NPASS pass, $NFAIL fail, $NPEND pending"
[ "$NFAIL" = 0 ]
