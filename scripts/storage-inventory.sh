#!/bin/bash
# Storage inventory (Phase 37, BASE-02).
#
# Lists every storage call site under crates/ and benchmarks/ with a class
# (prod, test, bench, excluded-packio), a file:line and a role, and every call
# site of the MemIo switches with its enclosing function.
#
# Usage: scripts/storage-inventory.sh        (no argument; prints to stdout)
# The script can run from any directory. It prints repo-relative paths only.
# It needs bash, awk, grep, find and sort. It does not need cargo or rg.
#
# Output records, separated by a tab, in this order:
#   hit <class> <file>:<line> <role> <text>
#   file <file> <role> <prod> <test> <bench> <excluded>
#   switch <name> <mem.rs line> <file>:<line> <enclosing fn> <test|helper|prod> <via>
#   total prod=<n> test=<n> bench=<n> excluded=<n> files=<n> switches=<n> sites=<n>
# Exit code: 0 when complete.

cd "$(dirname "$0")/.." || exit 2
export LC_ALL=C

TAB=$(printf '\t')

# The storage call pattern. awk reads it from the environment (not from -v),
# because BSD awk changes the escapes in a -v value.
PATTERN='std::fs|[^a-z_]fs::|File::(open|create|options)|OpenOptions'
export PATTERN

# The switches of MemIo, the ones that change its behavior.
SWITCHES='hold_syncs'

# The role of a file, from its path. The first match wins.
role_of() {
  case "$1" in
    crates/metadata/src/wal/*) echo wal ;;
    *) echo unclassified ;;
  esac
}

SCR=$(mktemp -d "${TMPDIR:-/tmp}/p37-inv.XXXXXX") || exit 2
trap 'rm -rf "$SCR"' EXIT
RC=0

# One awk program for each file. It finds the test regions, prints the hits
# and the call sites of the switches. A test region is the item after a
# #[cfg(test)] line (a "mod name {" block, or a single line item).
read -r -d '' AWKPROG <<'AWK_END'
function strip(s) {
  sub(/[ \t]\/\/.*$/, "", s)
  gsub(/"([^"\\]|\\.)*"/, "\"\"", s)
  gsub(/'[^'\\]'/, "''", s)
  gsub(/'\\.'/, "''", s)
  return s
}
{ L[NR] = $0 }
END {
  pat = ENVIRON["PATTERN"]
  nn = split(names, NM, " ")
  depth = 0; armed = 0; intest = 0; tstart = 0; sawopen = 0
  lasttest = 0; curfn = "-"; curfl = 0
  for (i = 1; i <= NR; i++) {
    line = L[i]
    cmt = (line ~ /^[ \t]*\/\//)
    s = strip(line)
    if (!cmt && s ~ /^[ \t]*#\[/) {
      if (s ~ /#\[cfg\(test\)\]/ && !intest) armed = 1
      if (s ~ /#\[([a-z_]+::)*test(\(.*\))?\]/) lasttest = i
    } else if (!cmt && armed && s !~ /^[ \t]*$/) {
      armed = 0; intest = 1; tstart = depth; sawopen = 0
    }
    TI[i] = intest
    if (!cmt) {
      if (match(s, /(^|[^A-Za-z0-9_])fn[ \t]+[A-Za-z_][A-Za-z0-9_]*/)) {
        piece = substr(s, RSTART, RLENGTH)
        sub(/^.*fn[ \t]+/, "", piece)
        curfn = piece; curfl = i
        ISTEST[i] = (lasttest > 0 && i - lasttest <= 3)
      }
      t = s
      o = gsub(/[{]/, "{", t)
      c = gsub(/[}]/, "}", t)
      depth += o - c
      if (intest) {
        if (o > 0) sawopen = 1
        if (sawopen && depth <= tstart) intest = 0
        else if (!sawopen && s ~ /;[ \t]*$/) intest = 0
      }
    }
    FN[i] = curfn; FL[i] = curfl
  }
  if (depth != 0) {
    printf "storage-inventory: unbalanced braces in %s (depth %d at the end)\n", f, depth > "/dev/stderr"
    bad = 1
  }
  np = 0; nt = 0; nb = 0; ne = 0
  for (i = 1; i <= NR; i++) {
    line = L[i]
    if (line ~ /^[ \t]*\/\//) continue
    m = line
    sub(/[ \t]\/\/.*$/, "", m)
    if (m ~ pat) {
      c = cls
      if (TI[i] && cls == "prod") c = "test"
      if (c == "prod") np++
      else if (c == "test") nt++
      else if (c == "bench") nb++
      else ne++
      x = line
      gsub(/\t/, " ", x)
      sub(/^ +/, "", x)
      printf "hit\t%s\t%s:%d\t%s\t%s\n", c, f, i, role, x
    }
  }
  if (np + nt + nb + ne > 0)
    printf "file\t%s\t%s\t%d\t%d\t%d\t%d\n", f, role, np, nt, nb, ne
  for (i = 1; i <= NR; i++) {
    if (L[i] ~ /^[ \t]*\/\//) continue
    m = L[i]
    sub(/[ \t]\/\/.*$/, "", m)
    for (k = 1; k <= nn; k++) {
      if (index(m, "." NM[k] "(") > 0) {
        if (FL[i] > 0 && ISTEST[FL[i]]) kind = "test"
        else if (TI[i] || cls == "test" || cls == "bench") kind = "helper"
        else kind = "prod"
        printf "site\t%s\t%s:%d\t%s\t%s\t-\n", NM[k], f, i, FN[i], kind
      }
    }
  }
  if (bad) exit 1
}
AWK_END

find crates benchmarks \( -name target -o -name node_modules \) -prune -o -name '*.rs' -print \
  | sort > "$SCR/files"

: > "$SCR/all"
while IFS= read -r f; do
  case "$f" in
    crates/chunk-store/src/pack_io.rs) cls=excluded-packio ;;
    benchmarks/*) cls=bench ;;
    */tests/* | */examples/* | */benches/* | *_tests.rs) cls=test ;;
    *) cls=prod ;;
  esac
  role=$(role_of "$f")
  if [ "$role" = unclassified ]; then
    case "$cls" in
      bench) role=bench ;;
      test) role=test-code ;;
    esac
  fi
  awk -v f="$f" -v cls="$cls" -v role="$role" -v names="$SWITCHES" \
    "$AWKPROG" "$f" >> "$SCR/all" || RC=1
done < "$SCR/files"

awk -F"$TAB" '$1 == "hit"' "$SCR/all"
awk -F"$TAB" '$1 == "file"' "$SCR/all"

# The line of each switch in mem.rs.
memline() {
  awk -v n="$1" '$0 ~ ("^    pub fn " n "[(<]") { print NR; exit }' crates/chunk-store/src/mem.rs
}

NSW=0
NSITES=0
for name in $(printf '%s\n' $SWITCHES | sort); do
  NSW=$((NSW + 1))
  dl=$(memline "$name")
  n=$(awk -F"$TAB" -v n="$name" '$1 == "site" && $2 == n' "$SCR/all" | wc -l | tr -d ' ')
  if [ "$n" -eq 0 ]; then
    printf 'switch\t%s\t%s\t-\t-\tnone\t-\n' "$name" "$dl"
  else
    NSITES=$((NSITES + n))
    awk -F"$TAB" -v n="$name" -v dl="$dl" -v t="$TAB" \
      '$1 == "site" && $2 == n { print "switch" t n t dl t $3 t $4 t $5 t $6 }' "$SCR/all"
  fi
done

awk -F"$TAB" -v nsw="$NSW" -v nsites="$NSITES" '
  $1 == "file" { files++; p += $4; t += $5; b += $6; e += $7 }
  END { printf "total\tprod=%d\ttest=%d\tbench=%d\texcluded=%d\tfiles=%d\tswitches=%d\tsites=%d\n", p, t, b, e, files, nsw, nsites }
' "$SCR/all"

exit "$RC"
