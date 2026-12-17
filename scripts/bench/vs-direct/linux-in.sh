#!/bin/bash
# linux-in.sh: SliceFS against direct disk on Linux FUSE, inside the test
# container. Do not run it by hand: run-linux.sh starts it through
#   OUT=<work dir> scripts/docker-linux-test/run.sh cold-read scripts/bench/vs-direct/linux-in.sh /out [options]
# The cold-read mode of run.sh is privileged (drop_caches, perf, strace need
# it), builds the release binary and waits until the container is 45 s old.
#
# usage: linux-in.sh <out dir> [--quick] [--rounds N] [--mib N] [--seed S] [--part all|timing|profile]
#   --quick     1 round, 32 MiB files, a tree of 300 files (a fast check of the scripts)
#   --rounds N  rounds of timing rows (default 4: each order runs twice)
#   --mib N     file size in MiB (default 256)
#   --seed S    seed of the random data set (default slicefs-bench-1)
#   --part P    timing rows, profile runs, both (all, the default), or data (only the data sets)
# Output in <out dir>: linux-raw.txt (timing rows), linux-prof.txt (strace
# tables and perf summaries), prof/*.folded (perf stacks, one line a stack),
# data/ (the data sets; reused when the sha256 file matches).
#
# Definitions (the same for direct and SliceFS):
#   cold write  = new data; a fresh store and a freshly started daemon for
#                 SliceFS; page cache dropped before; dd bs=1M conv=fsync
#   warm write  = the same content again to a new file name, at once (for
#                 SliceFS duplicate data in the same daemon)
#   overwrite   = the same content over the same file, conv=notrunc,fsync
#   cold read   = page cache dropped; for SliceFS also a freshly started daemon
#   warm read   = the same file read again at once
#   tree copy   = cp -R of a tree of small files, then sync (global)
#   snapshot    = SliceFS: root commit --snapshot; direct: cp -R --reflink=never, then sync
#   tree read   = find | xargs cat of the copied tree, cold then warm
# The two sides of each row run one after the other; the order alternates in
# each round (odd: direct first, even: SliceFS first).
# Every wait has a bound. A process is stopped only through the pid that this
# script started. No host path is written.
set -u
usage() { sed -n '2,32p' "$0"; }
OUTD=; QUICK=0; ROUNDS=4; MIB=256; SEED=slicefs-bench-1; PART=all
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --quick) QUICK=1 ;;
    --rounds) ROUNDS=${2:?}; shift ;;
    --mib) MIB=${2:?}; shift ;;
    --seed) SEED=${2:?}; shift ;;
    --part) PART=${2:?}; shift ;;
    -*) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
    *) OUTD=$1 ;;
  esac
  shift
done
[ -n "$OUTD" ] || { usage >&2; exit 2; }
if [ "$QUICK" = 1 ]; then ROUNDS=1; MIB=32; fi
B=${B:-/target/release/slicefs}
R=/work; DATA=$OUTD/data; RAW=$OUTD/linux-raw.txt; PROF=$OUTD/linux-prof.txt
mkdir -p "$DATA" "$OUTD/prof" $R

P=; M=
cleanup() {
  local m
  for m in /tmp/bm /tmp/bm2; do
    mountpoint -q $m 2>/dev/null && { timeout 30 $B unmount $m >/dev/null 2>&1 || fusermount -u $m 2>/dev/null; }
  done
  [ -n "$P" ] && kill -0 "$P" 2>/dev/null && kill -9 "$P" 2>/dev/null
  rm -rf $R/d $R/s $R/dt
}
trap cleanup EXIT

drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
ticks() { awk '{print $14+$15}' /proc/$1/stat; }
load1() { cut -d' ' -f1 /proc/loadavg; }
hwm() { awk '/^VmHWM/{print int($2/1024)}' /proc/$1/status 2>/dev/null || echo -; }
reset_hwm() { echo 5 > /proc/$1/clear_refs 2>/dev/null; }
kib() { du -sk "$1" | cut -f1; }

# mount_at <mnt> [extra mount args]: a fresh daemon, pid in P (60 s bound).
mount_at() {
  M=$1; shift; mkdir -p "$M"
  $B --branch bench mount "$@" --store $R/s/store "$M" </dev/null >/tmp/mount.log 2>&1 & P=$!
  for _ in $(seq 120); do mountpoint -q "$M" && return 0; kill -0 $P 2>/dev/null || break; sleep 0.5; done
  mountpoint -q "$M" || { tail -3 /tmp/mount.log; return 1; }
}
# unmount_at: unmount M, wait at most 60 s for P; else kill -9 P. Sets USEC.
unmount_at() {
  local a=$SECONDS t
  t=$( { TIMEFORMAT='%3R'; time { timeout 60 $B unmount "$M" >/dev/null 2>&1 || fusermount -u "$M" 2>/dev/null; }; } 2>&1 )
  for _ in $(seq 120); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
  USEC=$t
  if kill -0 $P 2>/dev/null; then kill -9 $P 2>/dev/null; wait $P 2>/dev/null; P=; return 1; fi
  wait $P 2>/dev/null; P=; : $a; return 0
}

# timed <cmd ...>: run under the time keyword; sets SEC and CCPU (client
# user + sys seconds, children included).
timed() {
  local t
  t=$( { TIMEFORMAT='%3R %3U %3S'; time "$@" >/dev/null 2>/tmp/timed.err; } 2>&1 ) || { cat /tmp/timed.err; return 1; }
  set -- $t
  SEC=$1; CCPU=$(awk -v u=$2 -v s=$3 'BEGIN{printf "%.3f", u+s}')
}
ddw() { dd if="$1" of="$2" bs=1M conv=fsync status=none; }
ddo() { dd if="$1" of="$2" bs=1M conv=notrunc,fsync status=none; }
ddr() { dd if="$1" of=/dev/null bs=1M status=none; }
treecp() { cp -R "$1/." "$2/" && sync; }
treerd() { find "$1" -type f -print0 | xargs -0 cat > /dev/null; }

# row <set> <op> <side> <units> [daemon-ticks]: one ROW line from SEC, CCPU.
# units = MiB of the op, or files for the tree ops (then also MIB= the tree MiB).
row() {
  local set=$1 op=$2 side=$3 units=$4 dt=${5:-} dcpu=- h=${6:--}
  [ -n "$dt" ] && dcpu=$(awk -v t="$dt" 'BEGIN{printf "%.3f", t/100}')
  echo "ROW plat=linux r=$RND set=$set op=$op side=$side units=$units sec=$SEC ccpu=$CCPU dcpu=$dcpu hwm=$h load=$(load1)"
}

# ---- data sets -------------------------------------------------------------
make_data() {
  local want=$MIB nfiles=4000 tree
  [ "$QUICK" = 1 ] && nfiles=300
  tree=usr/include:$nfiles
  if [ -f "$DATA/sha256.txt" ] && grep -q "^params mib=$want seed=$SEED tree=$tree\$" "$DATA/sha256.txt" \
     && (cd "$DATA" && sha256sum --quiet -c <(grep -v '^params' sha256.txt)) 2>/dev/null; then
    echo "DATA reused"
  else
    rm -f "$DATA"/*
    # Random: AES-128-CTR of zeros, key = first 32 hex digits of sha256(seed).
    local key; key=$(printf %s "$SEED" | sha256sum | cut -c1-32)
    head -c $((want * 1048576)) /dev/zero | openssl enc -aes-128-ctr -nosalt -K "$key" -iv 00000000000000000000000000000000 > "$DATA/rand.bin"
    # Text: a sorted tar of /usr of the pinned image, cut to the size.
    tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf - -C / usr/lib usr/share usr/include 2>/dev/null \
      | head -c $((want * 1048576)) > "$DATA/text.bin"
    # Tree of small files: the first nfiles regular files of /usr/include in
    # byte order of names (4000; quick: 300), as a sorted tar.
    (cd / && find usr/include -type f | LC_ALL=C sort | head -n "$nfiles") > /tmp/tree.list
    tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf "$DATA/tree.tar" -C / -T /tmp/tree.list
    (cd "$DATA" && { echo "params mib=$want seed=$SEED tree=$tree"; sha256sum rand.bin text.bin tree.tar; } > sha256.txt)
    echo "DATA made"
  fi
  local c
  for c in rand text; do
    [ "$(stat -c %s "$DATA/$c.bin")" = $((want * 1048576)) ] || { echo "FAIL=data_size $c"; return 1; }
  done
  sed 's/^/DATA /' "$DATA/sha256.txt"
  # Copy to the container file system, the same one that holds the stores.
  rm -rf $R/rand.bin $R/text.bin $R/tree-src; mkdir -p $R/tree-src
  cp "$DATA/rand.bin" "$DATA/text.bin" $R/ && tar -xf "$DATA/tree.tar" -C $R/tree-src || return 1
  TREE_FILES=$(find $R/tree-src -type f | wc -l)
  TREE_KIB=$(du -sk --apparent-size $R/tree-src | cut -f1)
  echo "DATA tree files=$TREE_FILES apparent_kib=$TREE_KIB dirs=$(find $R/tree-src -type d | wc -l)"
}

# ---- timing rows: one file set ----------------------------------------------
direct_file() { # $1 set
  local s=$1 src=$R/$1.bin
  rm -rf $R/d; mkdir -p $R/d
  drop; timed ddw "$src" $R/d/f || return 1; row "$s" cold_write direct $MIB
  timed ddw "$src" $R/d/f2 || return 1; row "$s" warm_write direct $MIB
  timed ddo "$src" $R/d/f || return 1; row "$s" overwrite direct $MIB
  echo "SPACE plat=linux r=$RND set=$s side=direct state=after_fsync kib=$(kib $R/d) apparent_kib=$(du -sk --apparent-size $R/d | cut -f1) logical_mib=$((2 * MIB))"
  # --reflink=never: a real copy; the file system of the container can clone blocks.
  timed bash -c "cp -R --reflink=never $R/d $R/d.snap && sync" || return 1; row "$s" snapshot direct $((2 * MIB))
  echo "SPACE plat=linux r=$RND set=$s side=direct state=after_snapshot kib=$(( $(kib $R/d) + $(kib $R/d.snap) )) logical_mib=$((4 * MIB))"
  rm -rf $R/d.snap
  drop; timed ddr $R/d/f || return 1; row "$s" cold_read direct $MIB
  timed ddr $R/d/f || return 1; row "$s" warm_read direct $MIB
  rm -rf $R/d
}

slicefs_file() { # $1 set
  local s=$1 src=$R/$1.bin c0 c1 h
  rm -rf $R/s; mkdir -p $R/s
  { $B store create $R/s/store && $B root create $R/s/store --name bench; } >/tmp/sc.log 2>&1 || { cat /tmp/sc.log; return 1; }
  mount_at /tmp/bm || return 1
  drop; reset_hwm $P; c0=$(ticks $P)
  timed ddw "$src" /tmp/bm/f || return 1; c1=$(ticks $P); row "$s" cold_write slicefs $MIB $((c1 - c0)) "$(hwm $P)"
  reset_hwm $P; c0=$(ticks $P)
  timed ddw "$src" /tmp/bm/f2 || return 1; c1=$(ticks $P); row "$s" warm_write slicefs $MIB $((c1 - c0)) "$(hwm $P)"
  reset_hwm $P; c0=$(ticks $P)
  timed ddo "$src" /tmp/bm/f || return 1; c1=$(ticks $P); row "$s" overwrite slicefs $MIB $((c1 - c0)) "$(hwm $P)"
  echo "SPACE plat=linux r=$RND set=$s side=slicefs state=after_fsync kib=$(kib $R/s) logical_mib=$((2 * MIB))"
  reset_hwm $P; c0=$(ticks $P)
  timed $B root commit $R/s/store bench --snapshot --name snap1 || return 1; c1=$(ticks $P)
  row "$s" snapshot slicefs $((2 * MIB)) $((c1 - c0)) "$(hwm $P)"
  unmount_at || { echo "FAIL=unmount"; return 1; }
  echo "UNMOUNT plat=linux r=$RND set=$s sec=$USEC"
  echo "SPACE plat=linux r=$RND set=$s side=slicefs state=after_snapshot_unmount kib=$(kib $R/s) logical_mib=$((4 * MIB))"
  mount_at /tmp/bm || return 1
  drop; reset_hwm $P; c0=$(ticks $P)
  timed ddr /tmp/bm/f || return 1; c1=$(ticks $P); row "$s" cold_read slicefs $MIB $((c1 - c0)) "$(hwm $P)"
  reset_hwm $P; c0=$(ticks $P)
  timed ddr /tmp/bm/f || return 1; c1=$(ticks $P); row "$s" warm_read slicefs $MIB $((c1 - c0)) "$(hwm $P)"
  cmp -s /tmp/bm/f "$src" && cmp -s /tmp/bm/f2 "$src" || echo "CONTENT_MISMATCH set=$s r=$RND"
  unmount_at || { echo "FAIL=unmount"; return 1; }
  rm -rf $R/s
}

# ---- timing rows: the tree of small files ------------------------------------
direct_tree() {
  local tmib; tmib=$(awk -v k="$TREE_KIB" 'BEGIN{printf "%.1f", k/1024}')
  rm -rf $R/dt; mkdir -p $R/dt
  drop; timed treecp $R/tree-src $R/dt || return 1; row tree tree_copy direct "$TREE_FILES"
  echo "SPACE plat=linux r=$RND set=tree side=direct state=after_sync kib=$(kib $R/dt) apparent_kib=$TREE_KIB logical_mib=$tmib"
  drop; timed treerd $R/dt || return 1; row tree tree_cold_read direct "$TREE_FILES"
  timed treerd $R/dt || return 1; row tree tree_warm_read direct "$TREE_FILES"
  rm -rf $R/dt
}
slicefs_tree() {
  local tmib c0 c1; tmib=$(awk -v k="$TREE_KIB" 'BEGIN{printf "%.1f", k/1024}')
  rm -rf $R/s; mkdir -p $R/s
  { $B store create $R/s/store && $B root create $R/s/store --name bench; } >/tmp/sc.log 2>&1 || { cat /tmp/sc.log; return 1; }
  mount_at /tmp/bm || return 1
  mkdir -p /tmp/bm/t
  drop; reset_hwm $P; c0=$(ticks $P)
  timed treecp $R/tree-src /tmp/bm/t || return 1; c1=$(ticks $P); row tree tree_copy slicefs "$TREE_FILES" $((c1 - c0)) "$(hwm $P)"
  echo "SPACE plat=linux r=$RND set=tree side=slicefs state=after_sync kib=$(kib $R/s) logical_mib=$tmib"
  unmount_at || { echo "FAIL=unmount"; return 1; }
  echo "SPACE plat=linux r=$RND set=tree side=slicefs state=after_unmount kib=$(kib $R/s) logical_mib=$tmib"
  mount_at /tmp/bm || return 1
  drop; reset_hwm $P; c0=$(ticks $P)
  timed treerd /tmp/bm/t || return 1; c1=$(ticks $P); row tree tree_cold_read slicefs "$TREE_FILES" $((c1 - c0)) "$(hwm $P)"
  reset_hwm $P; c0=$(ticks $P)
  timed treerd /tmp/bm/t || return 1; c1=$(ticks $P); row tree tree_warm_read slicefs "$TREE_FILES" $((c1 - c0)) "$(hwm $P)"
  diff -r -q $R/tree-src /tmp/bm/t >/dev/null || echo "CONTENT_MISMATCH set=tree r=$RND"
  unmount_at || { echo "FAIL=unmount"; return 1; }
  rm -rf $R/s
}

pair() { # $1 = direct function, $2 = slicefs function, $3 = arg
  if [ $((RND % 2)) = 1 ]; then "$1" ${3:+"$3"} && "$2" ${3:+"$3"}
  else "$2" ${3:+"$3"} && "$1" ${3:+"$3"}; fi
}

timing() {
  echo "== timing rows: rounds=$ROUNDS mib=$MIB quick=$QUICK date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "HOST plat=linux nproc=$(nproc) kernel=$(uname -r) load=$(cat /proc/loadavg) mem_kib=$(awk '/MemTotal/{print $2}' /proc/meminfo)"
  echo "HOST plat=linux workfs=$(stat -f -c %T $R) backing=$(df -h $R | tail -1 | awk '{print $1, $2}')"
  echo "HOST plat=linux store_profile=default(4/8/32) compression=default pools=default"
  local fails=0 set
  for RND in $(seq "$ROUNDS"); do
    for set in rand text; do
      pair direct_file slicefs_file "$set" || { echo "FAIL row r=$RND set=$set"; fails=$((fails + 1)); cleanup; }
    done
    pair direct_tree slicefs_tree || { echo "FAIL row r=$RND set=tree"; fails=$((fails + 1)); cleanup; }
  done
  echo "done timing fails=$fails load=$(load1)"
  [ $fails = 0 ]
}

# ---- profile runs: strace -c -w and perf, separate from the timing rows -------
SP=
trace_on() { # $1 = kind (strace|perf), $2 = name
  case $1 in
    strace) strace -f -c -w -o "/tmp/st.$2" -p "$P" 2>/tmp/st.err & SP=$! ;;
    perf) perf record -q -F 499 --call-graph dwarf,16384 -p "$P" -o "/tmp/pf.$2" 2>/tmp/pf.err & SP=$! ;;
  esac
  sleep 2
}
trace_off() {
  kill -INT $SP 2>/dev/null
  for _ in $(seq 240); do kill -0 $SP 2>/dev/null || break; sleep 0.25; done
  kill -0 $SP 2>/dev/null && kill -9 $SP 2>/dev/null
  wait $SP 2>/dev/null; SP=
}
# fold: perf stacks to "root;...;leaf count" lines.
fold() {
  perf script -i "$1" -F ip,sym --no-inline 2>/dev/null | awk '
    /^[^ \t]/ || /^$/ { if (n) { s=f[n]; for (i=n-1;i>=1;i--) s=s";"f[i]; c[s]++ } n=0; next }
    { sub(/^[ \t]+[0-9a-f]+ /, ""); sub(/\+0x[0-9a-f]+$/, ""); if ($0 == "") $0="[unknown]"; f[++n]=$0 }
    END { if (n) { s=f[n]; for (i=n-1;i>=1;i--) s=s";"f[i]; c[s]++ } for (k in c) print k, c[k] }'
}
report_trace() { # $1 kind, $2 name, $3 units, $4 unit name
  if [ "$1" = strace ]; then
    echo "--- strace -f -c -w name=$2 units=$3 unit=$4"
    cat "/tmp/st.$2"
  else
    fold "/tmp/pf.$2" > "$OUTD/prof/$2.folded"
    echo "--- perf name=$2 units=$3 unit=$4 samples=$(awk '{s+=$NF} END{print s+0}' "$OUTD/prof/$2.folded")"
    rm -f "/tmp/pf.$2"
  fi
}

# One pass of every op with one tracer; the tracer is attached to the running
# daemon after a first request, so the worker threads exist.
traced_pass() { # $1 = strace|perf
  local k=$1 s src
  for s in rand text; do
    src=$R/$s.bin
    rm -rf $R/s; mkdir -p $R/s; { $B store create $R/s/store && $B root create $R/s/store --name bench; } >/dev/null 2>&1 || return 1
    mount_at /tmp/bm || return 1
    stat /tmp/bm >/dev/null; echo "threads=$(ls /proc/$P/task | wc -l) before $k $s"
    drop; trace_on "$k" "cold_write.$s"; ddw "$src" /tmp/bm/f; trace_off; report_trace "$k" "cold_write.$s" $MIB MiB
    trace_on "$k" "warm_write.$s"; ddw "$src" /tmp/bm/f2; trace_off; report_trace "$k" "warm_write.$s" $MIB MiB
    echo "threads=$(ls /proc/$P/task | wc -l) after writes"
    unmount_at || return 1
    mount_at /tmp/bm || return 1
    stat /tmp/bm >/dev/null
    drop; trace_on "$k" "cold_read.$s"; ddr /tmp/bm/f; trace_off; report_trace "$k" "cold_read.$s" $MIB MiB
    trace_on "$k" "warm_read.$s"; ddr /tmp/bm/f; trace_off; report_trace "$k" "warm_read.$s" $MIB MiB
    unmount_at || return 1
  done
  rm -rf $R/s; mkdir -p $R/s; { $B store create $R/s/store && $B root create $R/s/store --name bench; } >/dev/null 2>&1 || return 1
  mount_at /tmp/bm || return 1
  mkdir -p /tmp/bm/t
  drop; trace_on "$k" tree_copy; treecp $R/tree-src /tmp/bm/t; trace_off; report_trace "$k" tree_copy "$TREE_FILES" file
  unmount_at || return 1
  mount_at /tmp/bm || return 1
  stat /tmp/bm >/dev/null
  drop; trace_on "$k" tree_cold_read; treerd /tmp/bm/t; trace_off; report_trace "$k" tree_cold_read "$TREE_FILES" file
  unmount_at || return 1
  rm -rf $R/s
  # The direct client under strace, for the syscall counts of the same ops.
  if [ "$k" = strace ]; then
    rm -rf $R/d; mkdir -p $R/d
    for s in rand text; do
      drop; strace -f -c -w -o /tmp/st.direct_cold_write.$s dd if=$R/$s.bin of=$R/d/f bs=1M conv=fsync status=none
      report_trace strace direct_cold_write.$s $MIB MiB
      drop; strace -f -c -w -o /tmp/st.direct_cold_read.$s dd if=$R/d/f of=/dev/null bs=1M status=none
      report_trace strace direct_cold_read.$s $MIB MiB
    done
    rm -rf $R/d
  fi
}

profile() {
  echo "== profile runs: mib=$MIB quick=$QUICK date=$(date -u +%Y-%m-%dT%H:%M:%SZ) load=$(load1)"
  timeout 300 apt-get update -qq >/tmp/apt.log 2>&1
  timeout 600 apt-get install -y -qq strace linux-perf >>/tmp/apt.log 2>&1
  command -v strace >/dev/null || { echo "FAIL=strace_install"; tail -5 /tmp/apt.log; return 1; }
  command -v perf >/dev/null || { echo "FAIL=perf_install"; return 1; }
  echo "TOOLS $(strace -V | head -1); $(perf version 2>&1 | head -1)"
  echo "TOOLS binary symbols: $(nm "$B" 2>/dev/null | grep -c -i -E 'blake3|zstd|fastcdc') blake3/zstd/fastcdc symbols"
  traced_pass strace || { echo "FAIL=strace_pass"; return 1; }
  traced_pass perf || { echo "FAIL=perf_pass"; return 1; }
  echo "done profile load=$(load1)"
}

main() {
  echo "== linux-in.sh commit=${COMMIT:-unknown} part=$PART"
  [ -x "$B" ] || { echo "FAIL=no_binary"; return 1; }
  echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || { echo "FAIL=drop_caches"; return 1; }
  local rc=0
  make_data > /tmp/data.log 2>&1 || rc=1
  tee -a "$RAW" < /tmp/data.log
  [ $rc = 0 ] || return 1
  case $PART in
    timing) timing 2>&1 | tee -a "$RAW"; rc=${PIPESTATUS[0]} ;;
    profile) profile 2>&1 | tee -a "$PROF"; rc=${PIPESTATUS[0]} ;;
    all) timing 2>&1 | tee -a "$RAW"; rc=${PIPESTATUS[0]}
         profile 2>&1 | tee -a "$PROF"; [ "${PIPESTATUS[0]}" = 0 ] || rc=1 ;;
    data) ;;
    *) echo "unknown part $PART"; return 2 ;;
  esac
  rm -rf $R/rand.bin $R/text.bin $R/tree-src
  return $rc
}
main
