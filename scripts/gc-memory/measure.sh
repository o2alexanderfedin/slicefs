#!/bin/bash
# The container side of run.sh: build, then for each N make a store and
# measure each command. Peak RSS is from /usr/bin/time (max resident set).
# anon is the highest RssAnon of a sample every 50 ms: RSS without the
# mapped index file pages, so it is the memory that the process allocates.
# For the real rehash, the anon peak after the "rehash: gc" progress line
# is the full GC of step 6.
# GCMEM_SCRUB_ONLY=1: per N only seed, the snapshots, a clean scrub, then a
# scrub after one byte of the content of file N/2 is changed (it must exit 1
# and name that file under the live root and under each snapshot). Without
# it, the clean scrub runs after the dry run (before the rehash changes the
# hash), and the damaged scrub after the rehash. Both modes print the scrub
# table at the end.
set -uo pipefail
echo "# rev=${GCMEM_REV:--}"
TO=${GCMEM_STEP_TIMEOUT:-900}; SNAPS=${GCMEM_SNAPS:-1}
command -v /usr/bin/time >/dev/null || { apt-get update -qq && apt-get install -y -qq time >/dev/null; } || exit 1
# GCMEM_HEAPTRACK=1: also run gc, gc --full and rehash (with
# GCMEM_SCRUB_ONLY=1: the clean scrub) under heaptrack and print the
# allocation sites at the heap peak (release with line tables).
if [ -n "${GCMEM_HEAPTRACK:-}" ]; then
  apt-get install -y -qq heaptrack >/dev/null || exit 1
  export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only
fi
timeout 1800 cargo build -q --release --locked -p slicefs-cli || exit 1
B=/target/release/slicefs; W=/work; mkdir -p $W
mib() { awk -v k="$1" 'BEGIN { printf "%.1f", k / 1024 }'; }

# heap SUBCOMMAND: run it under heaptrack on $W/store and print the sites
# (crate code lines only), then the totals.
heap() {
  echo "### heaptrack: $1"
  rm -f $W/ht.*
  # shellcheck disable=SC2086 # $1 is the subcommand and its flags
  timeout "$TO" heaptrack -o $W/ht $B $1 $W/store >/dev/null 2>&1 || return 1
  local f; f=$(ls $W/ht.* | head -1)
  heaptrack_print -f "$f" -p 1 -a 0 -T 0 -l 0 -n 15 -s 4 2>&1 \
    | grep -E "peak memory consumed|consumed over|^ +at crates/" | awk '/consumed/ {n = 0} n++ < 4' | head -150
  heaptrack_print -f "$f" -p 0 -a 0 -T 0 -l 0 2>&1 | grep -E "peak heap|peak RSS|total runtime"
}

# meas LABEL CMD...: run CMD under time and timeout; set PEAK (KiB),
# ANON (KiB), ANON_GC (KiB, after "rehash: gc"), WALL (s). An exit status
# other than WANT_RC (default 0) is printed as a failure.
WANT_RC=0
meas() {
  local label=$1; shift
  /usr/bin/time -f "%M %e" -o $W/time.txt timeout "$TO" "$@" >$W/out.txt 2>$W/err.txt &
  local tp=$! tc="" p="" a g=0 m=0
  while kill -0 $tp 2>/dev/null; do
    # time -> timeout -> the command.
    [ -n "$tc" ] || tc=$(awk '{print $1}' /proc/$tp/task/$tp/children 2>/dev/null)
    [ -z "$tc" ] || [ -n "$p" ] || p=$(awk '{print $1}' /proc/$tc/task/$tc/children 2>/dev/null)
    if [ -n "$p" ]; then
      a=$(awk '/^RssAnon/ {print $2}' /proc/$p/status 2>/dev/null)
      if [ -n "$a" ]; then
        [ "$a" -le "$m" ] || m=$a
        if grep -q "rehash: gc" $W/err.txt 2>/dev/null; then [ "$a" -le "$g" ] || g=$a; fi
      fi
    fi
    sleep 0.05
  done
  wait $tp; local rc=$?
  read -r PEAK WALL < <(tail -1 $W/time.txt)
  ANON=$m; ANON_GC=$g
  echo "# $label: rc=$rc peak=$(mib "$PEAK") MiB anon=$(mib "$ANON") MiB anon_gc=$(mib "$ANON_GC") MiB wall=${WALL}s"
  [ $rc -eq "$WANT_RC" ] || { echo "# $label failed:"; tail -5 $W/err.txt $W/out.txt; }
  return $rc
}

# scrub_clean: the clean scrub of $W/store (exit 0, status clean). Sets
# SC_SIZE (KiB of the store), SC, SC_A, SC_W, SC_OBJ.
scrub_clean() {
  SC_SIZE=$(du -sk $W/store | awk '{print $1}')
  meas scrub $B scrub $W/store || return 1
  grep -q '^Status           : clean$' $W/out.txt || { echo "# scrub: not clean"; cat $W/out.txt; return 1; }
  SC=$PEAK; SC_A=$ANON; SC_W=$WALL
  SC_OBJ=$(awk -F': *' '/^Objects verified/ {print $2}' $W/out.txt)
}

# scrub_damaged I: change the last digit of the stored content of file I
# (the bytes "file I" and a newline, stored as-is: zstd is used only when
# it makes a payload 1/8 smaller), then scrub: it must exit 1, count a bad
# object, and name the file under the live root and each snapshot. Sets
# SD, SD_A, SD_W, SD_BAD.
scrub_damaged() {
  local i=$1 p ok=1 s rc
  p=$(printf '/d%05d/f%d' $((i / 1000)) "$i")
  python3 -I -c '
import glob, sys
store, i = sys.argv[1], int(sys.argv[2])
pat = b"file %d\n" % i
hits = []
for p in sorted(glob.glob(store + "/**/*.pack", recursive=True)):
    with open(p, "rb") as f:
        data = f.read()
    o = data.find(pat)
    while o >= 0:
        hits.append((p, o))
        o = data.find(pat, o + 1)
if len(hits) != 1:
    print("# plant: %d matches" % len(hits))
    sys.exit(1)
p, o = hits[0]
at = o + len(pat) - 2
with open(p, "r+b") as f:
    f.seek(at)
    d = f.read(1)[0] - 48
    f.seek(at)
    f.write(bytes([48 + (d + 1) % 10]))
print("# damage: %s byte %d (file %d)" % (p[len(store):], at, i))
' $W/store "$i" || return 1
  WANT_RC=1; meas scrub-damaged $B scrub $W/store; rc=$?; WANT_RC=0
  sed -n '/^Damaged objects/,$p' $W/out.txt | head -12
  SD=$PEAK; SD_A=$ANON; SD_W=$WALL
  SD_BAD=$(awk -F': *' '/^Bad objects/ {print $2}' $W/out.txt)
  [ "$rc" -eq 1 ] && [ "${SD_BAD:-0}" -ge 1 ] && grep -qxF "  live: $p" $W/out.txt || ok=0
  for s in $(seq 1 "$SNAPS"); do grep -qxF "  snapshot $s: $p" $W/out.txt || ok=0; done
  [ $ok -eq 1 ] || { echo "# scrub-damaged: want exit 1 and the paths of $p, got $rc"; return 1; }
}

# A row of the scrub table.
scrub_row() {
  local mbs=-
  awk -v w="$SC_W" 'BEGIN { exit !(w > 0) }' && mbs=$(awk -v k="$SC_SIZE" -v w="$SC_W" 'BEGIN { printf "%.1f", k * 1024 / 1e6 / w }')
  SROWS+=("$N|$SNAPS|$(mib "$SC_SIZE")|$SC_OBJ|$(mib "$SC") ($(mib "$SC_A")) / ${SC_W}|$mbs|$(mib "$SD") ($(mib "$SD_A")) / ${SD_W}|$SD_BAD")
}

nproc; grep MemTotal /proc/meminfo; df -h $W | tail -1
ROWS=(); SROWS=()
for N in "$@"; do
  echo "## N=$N snapshots=$SNAPS"
  rm -rf $W/src $W/store
  t0=$SECONDS
  # Unique content per file, 1000 files per directory.
  python3 -I -c '
import os, sys
n, root = int(sys.argv[1]), sys.argv[2]
for i in range(n):
    d = os.path.join(root, "d%05d" % (i // 1000))
    if i % 1000 == 0: os.makedirs(d)
    with open(os.path.join(d, "f%d" % i), "w") as f: f.write("file %d\n" % i)
' "$N" $W/src || exit 1
  echo "# source: $((SECONDS - t0)) s"
  meas seed $B seed $W/store $W/src || exit 1; SEED=$PEAK; SEED_W=$WALL
  rm -rf $W/src
  for s in $(seq 1 "$SNAPS"); do $B snapshot create $W/store --name "s$s" >/dev/null || exit 1; done
  SIZE=$(du -sk $W/store | awk '{print $1}')
  if [ -n "${GCMEM_SCRUB_ONLY:-}" ]; then
    scrub_clean || exit 1
    [ -z "${GCMEM_HEAPTRACK:-}" ] || heap scrub || exit 1
    scrub_damaged $((N / 2)) || exit 1
    scrub_row
    rm -rf $W/store
    continue
  fi
  meas gc $B gc $W/store || exit 1; GC=$PEAK; GC_A=$ANON
  meas gc-full $B gc --full $W/store || exit 1; GCF=$PEAK; GCF_A=$ANON; GCF_W=$WALL
  meas dry-run $B rehash --to sha256 --dry-run $W/store || exit 1; DRY=$PEAK; DRY_A=$ANON; DRY_W=$WALL
  tail -4 $W/out.txt
  scrub_clean || exit 1
  if [ -n "${GCMEM_HEAPTRACK:-}" ]; then
    # The real rehash last: it changes the store (the measured rehash
    # below then runs on a store that has the target hash already).
    for c in "gc" "gc --full" "rehash --to sha256 --dry-run" "rehash --to sha256"; do
      heap "$c" || exit 1
    done
  fi
  meas rehash $B rehash --to sha256 $W/store || exit 1; RH=$PEAK; RH_A=$ANON; RH_G=$ANON_GC; RH_W=$WALL
  tail -12 $W/out.txt
  scrub_damaged $((N / 2)) || exit 1
  scrub_row
  ROWS+=("$N|$SNAPS|$(mib "$SIZE")|$(mib "$SEED") / ${SEED_W}|$(mib "$GC") ($(mib "$GC_A"))|$(mib "$GCF") ($(mib "$GCF_A")) / ${GCF_W}|$(mib "$DRY") ($(mib "$DRY_A")) / ${DRY_W}|$(mib "$RH") ($(mib "$RH_A")) / ${RH_W}|$(mib "$RH_G")")
  rm -rf $W/store
done
if [ ${#ROWS[@]} -gt 0 ]; then
  echo
  echo "| N files | snapshots | store MiB | seed peak MiB / wall s | gc peak (anon) MiB | gc --full peak (anon) MiB / wall s | dry-run peak (anon) MiB / wall s | rehash peak (anon) MiB / wall s | rehash step-6 GC anon MiB |"
  echo "|---|---|---|---|---|---|---|---|---|"
  for r in "${ROWS[@]}"; do echo "| ${r//|/ | } |"; done
fi
echo
echo "| N files | snapshots | store MiB | objects verified | scrub RSS (anon) MiB / wall s | scrub MB/s | damaged scrub RSS (anon) MiB / wall s | bad objects |"
echo "|---|---|---|---|---|---|---|---|"
for r in "${SROWS[@]}"; do echo "| ${r//|/ | } |"; done
