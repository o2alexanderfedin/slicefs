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
#   observer <name> <mem.rs line>
#   switch <name> <mem.rs line> <file>:<line> <enclosing fn> <test|helper|prod> <via>
#   check <name> found <file>:<line>        (or: check <name> missing)
#   total prod=<n> test=<n> bench=<n> excluded=<n> files=<n> switches=<n> sites=<n>
# Exit code: 0 when complete; 1 when a D8 name is missing or a pub fn of
# impl MemIo is in neither list.

cd "$(dirname "$0")/.." || exit 2
export LC_ALL=C

TAB=$(printf '\t')

# The storage call pattern. awk reads it from the environment (not from -v),
# because BSD awk changes the escapes in a -v value.
PATTERN='std::fs|[^a-z_]fs::|File::(open|create|options)|OpenOptions|sync_all|sync_data|set_len|FileExt|read_at|write_at|fcntl|statvfs|statfs|tempfile|TryLockError|try_lock|flock|libc::(open|fsync|fdatasync|rename|unlink|mkdir|fallocate|ftruncate|pwrite|pread)|memmap2|Mmap|write_all_at|read_exact_at|[.]exists[(][)]|[.]is_dir[(][)]|BufReader'
export PATTERN

# The switches of MemIo, the ones that change its behavior (22 names).
SWITCHES='set_space_left set_fail_reads fail_reads_after fail_read_once_after
  take_fail_read_once_after clear_fail_reads_after set_fail_syncs fail_next_syncs
  fail_sync_after fail_next_write_durable fail_write_durable_after hold_syncs
  hold_creates hold_durable hold_opens hold_pack_reads hold_pack_writes
  set_fail_removes set_fail_punch set_no_punch crash flip'

# The other pub fn of MemIo: they read state or build the value (11 names).
# len is here on purpose: a search for ".len(" would match every Vec.
OBSERVERS='new parked wait_parked reads bytes_read reset_read_counters files_read
  open_handles peak_handles reset_peak_handles len'

# Names that D8 lists as local by contract. Each must be found in crates/*/src.
D8_NAMES=('gc-tmp' 'idx-tmp' 'rehash-tmp' '"ctl"' 'gc.request' 'gc.running'
  'gc.result' 'gc.active' 'mount.lock' 'FORMAT' 'TryLockError' 'struct Flock'
  'extsort' 'probe_punch')

# The role of a file, from its path. The first match wins, so a longer path
# comes before a shorter one. The roles of the files with prod hits come from
# a read of the matched lines:
#   packio-user     calls through a PackIo handle (read_at, write_at, set_len)
#   packio-wrapper  forwards PackIo calls (RetryingIo)
#   memio           the PackIo implementation of MemIo
#   statfs-space    reads the free space of the store directory
#   not-storage     lock try_lock, FUSE statfs callback names, fd flags, library lookup
role_of() {
  case "$1" in
    crates/metadata/src/wal/*) echo wal ;;
    crates/metadata/src/segment/*) echo segment ;;
    crates/metadata/src/mount_lock.rs) echo mount-lock ;;
    crates/metadata/src/rehash/*) echo rehash ;;
    crates/metadata/src/store.rs) echo not-storage ;;
    crates/chunk-store/src/extsort.rs) echo extsort ;;
    crates/chunk-store/src/pack_io.rs) echo packio ;;
    crates/chunk-store/src/mem.rs) echo memio ;;
    crates/chunk-store/src/retry.rs) echo packio-wrapper ;;
    crates/chunk-store/src/lib.rs | crates/chunk-store/src/run.rs) echo packio-user ;;
    crates/chunk-store/src/lock_stats.rs | crates/chunk-store/src/sync.rs) echo not-storage ;;
    crates/slicefs-cli/src/header.rs) echo header-format ;;
    crates/slicefs-cli/src/roots.rs) echo roots-lock ;;
    crates/slicefs-cli/src/ctl.rs) echo ctl ;;
    crates/slicefs-cli/src/online_gc.rs) echo gc-spool ;;
    crates/slicefs-cli/src/gc.rs) echo gc ;;
    crates/slicefs-cli/src/gc_pacing.rs | crates/slicefs-cli/src/filesystem.rs) echo statfs-space ;;
    crates/slicefs-cli/src/content.rs) echo scratch ;;
    crates/slicefs-cli/src/rehash.rs) echo rehash ;;
    crates/slicefs-cli/src/mount.rs | crates/slicefs-cli/src/unmount.rs) echo mount ;;
    crates/slicefs-cli/src/seed.rs) echo seed ;;
    crates/slicefs-cli/src/stats.rs | crates/slicefs-cli/src/scrub.rs) echo stats ;;
    crates/slicefs-cli/src/fuset_watch.rs | crates/slicefs-cli/src/backend.rs | \
      crates/slicefs-cli/src/alloc_tune.rs | crates/slicefs-cli/src/signals.rs | \
      crates/slicefs-cli/src/fuse_callbacks.rs | crates/slicefs-cli/src/handlers.rs) echo not-storage ;;
    crates/cas-local/*) echo dead-crate ;;
    benchmarks/*) echo bench ;;
    *) echo unclassified ;;
  esac
}

SCR=$(mktemp -d "${TMPDIR:-/tmp}/p37-inv.XXXXXX") || exit 2
trap 'rm -rf "$SCR"' EXIT
RC=0

# One awk program for each file. It finds the test regions, prints the hits
# and the call sites of the switches. A test region is the item after a
# #[cfg(test)] or #[cfg(all(test, ...))] line (a "mod name {" block, or a
# single line item). cfg(any(test, ...)) and cfg(not(test)) are not test-only.
read -r -d '' AWKPROG <<'AWK_END'
function strip(s) {
  sub(/[ \t]\/\/.*$/, "", s)
  gsub(/"([^"\\]|\\.)*"/, "\"\"", s)
  gsub(/'[^'\\]'/, "''", s)
  gsub(/'\\.'/, "''", s)
  return s
}
# The test fns of the same file that call the helper hn (one level).
function resolve(hn, hl,   re, j, mj, tn, v) {
  re = "(^|[^A-Za-z0-9_])" hn "[ \t]*[(]"
  v = ""
  for (j = 1; j <= NR; j++) {
    if (j == hl || L[j] ~ /^[ \t]*\/\//) continue
    mj = L[j]
    sub(/[ \t]\/\/.*$/, "", mj)
    if (mj ~ re && FL[j] > 0 && FL[j] != hl && ISTEST[FL[j]]) {
      tn = FN[j]
      if (index("," v ",", "," tn ",") == 0) v = (v == "" ? tn : v "," tn)
    }
  }
  return (v == "" ? "unresolved" : v)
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
      if (s ~ /#\[cfg\((all\()?test[,)]/ && !intest) armed = 1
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
        via = "-"
        if (kind == "helper" && FL[i] > 0) {
          if (!(FL[i] in VIA)) VIA[FL[i]] = resolve(FN[i], FL[i])
          via = VIA[FL[i]]
        }
        printf "site\t%s\t%s:%d\t%s\t%s\t%s\n", NM[k], f, i, FN[i], kind, via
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
  awk -v f="$f" -v cls="$cls" -v role="$role" -v names="$(echo $SWITCHES)" \
    "$AWKPROG" "$f" >> "$SCR/all" || RC=1
done < "$SCR/files"

awk -F"$TAB" '$1 == "hit"' "$SCR/all"
awk -F"$TAB" '$1 == "file"' "$SCR/all"

# The pub fn of impl MemIo, with their lines. Each one must be a switch or an
# observer. A new pub fn in neither list is an error, so that a new switch
# cannot escape the inventory.
awk '
  /^impl MemIo \{/ { on = 1; next }
  on && /^\}/ { on = 0 }
  on && /^    pub fn [a-z_0-9]+/ { n = $3; sub(/[(<].*$/, "", n); print n "\t" NR }
' crates/chunk-store/src/mem.rs > "$SCR/memio"
if [ ! -s "$SCR/memio" ]; then
  echo "storage-inventory: no pub fn found in impl MemIo of crates/chunk-store/src/mem.rs" >&2
  RC=1
fi
while IFS="$TAB" read -r name ln; do
  case " $(echo $SWITCHES $OBSERVERS) " in
    *" $name "*) ;;
    *)
      echo "new MemIo pub fn not classified: $name" >&2
      RC=1
      ;;
  esac
done < "$SCR/memio"
for name in $SWITCHES $OBSERVERS; do
  if ! awk -F"$TAB" -v n="$name" '$1 == n { f = 1 } END { exit !f }' "$SCR/memio"; then
    echo "listed MemIo name not in impl MemIo: $name" >&2
    RC=1
  fi
done

# The line of a MemIo pub fn in mem.rs.
memline() {
  awk -F"$TAB" -v n="$1" '$1 == n { print $2; exit }' "$SCR/memio"
}

for name in $(printf '%s\n' $OBSERVERS | sort); do
  printf 'observer\t%s\t%s\n' "$name" "$(memline "$name")"
done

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

# D8 cross-check: each name must be found in crates/*/src. The first hit in
# sorted order is printed. A hit in a comment does not count, and a name that
# starts or ends with a letter, digit or _ must not touch another such
# character (so FORMAT does not match FORMAT_VERSION).
CODE_HIT='{
  t = $0; sub(/^[^:]*:[^:]*:/, "", t)
  if (t ~ /^[ \t]*\/\//) next
  sub(/[ \t]\/\/.*$/, "", t)
  n = ENVIRON["D8_NAME"]; len = length(n); st = 1
  while ((p = index(substr(t, st), n)) > 0) {
    at = st + p - 1
    b = (at > 1) ? substr(t, at - 1, 1) : ""
    a = substr(t, at + len, 1)
    if (!(b ~ /[A-Za-z0-9_]/ && n ~ /^[A-Za-z0-9_]/) && !(a ~ /[A-Za-z0-9_]/ && n ~ /[A-Za-z0-9_]$/)) { print; next }
    st = at + 1
  }
}'
for name in "${D8_NAMES[@]}"; do
  hit=$(grep -rnF --include='*.rs' -- "$name" crates/*/src 2> /dev/null \
    | sort -t: -k1,1 -k2,2n | D8_NAME="$name" awk "$CODE_HIT" | sed -n 1p | cut -d: -f1,2)
  if [ -n "$hit" ]; then
    printf 'check\t%s\tfound\t%s\n' "$name" "$hit"
  else
    printf 'check\t%s\tmissing\n' "$name"
    RC=1
  fi
done

awk -F"$TAB" -v nsw="$NSW" -v nsites="$NSITES" '
  $1 == "file" { files++; p += $4; t += $5; b += $6; e += $7 }
  END { printf "total\tprod=%d\ttest=%d\tbench=%d\texcluded=%d\tfiles=%d\tswitches=%d\tsites=%d\n", p, t, b, e, files, nsw, nsites }
' "$SCR/all"

exit "$RC"
