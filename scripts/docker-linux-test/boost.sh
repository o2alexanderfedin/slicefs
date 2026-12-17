#!/bin/bash
# Boost round trip through a SliceFS mount on Linux (libfuse), inside the Docker
# container of boost-docker.sh. This is the Linux port of
# scripts/macos-mount-test/boost-test.sh: copy to the mount, copy back, compare;
# remount and compare again; delete all; GC on the mounted store, then offline;
# check that the data is freed. Phase 37 (BASE-01) uses it as the Boost cell.
#
# usage: boost.sh <slicefs-binary> <version>...     e.g. boost.sh /target/release/slicefs 1_85_0
# env:   BOOST_DIR     dir with boost_<v>.tar and x/boost_<v>/ (default /data)
#        WORK          work dir (default /work); the run dir is $WORK/bt-linux
#        STEP_TIMEOUT  seconds for one step (default 3600)
#        SKIP_TAR=1, SKIP_TREE=1   leave out the tar part or the tree part
#        SYNC_SHIM     path of a compiled syncshim.so; only the daemon gets LD_PRELOAD and
#                      SYNCSHIM_LOG=$R/syncs.log (the sync counter of Phase 37)
# files in the run dir: perf.csv dedup.csv metrics.txt top.log mount.log mount.err syncs.log
# The last line is "RESULT boost-linux: <n> failure(s)". The exit status is 0 with 0 failures.
B=$1; shift; VERS=("$@")
[ -x "$B" ] && [ ${#VERS[@]} -gt 0 ] || { echo "usage: $0 <slicefs-binary> <version>..." >&2; exit 2; }
. "$(dirname "$0")/seed-flow.sh"
# The mounts and commands with no --branch use the branch main of the seed flow.
export SLICEFS_BRANCH=main
DL=${BOOST_DIR:-/data}
R=${WORK:-/work}/bt-linux; rm -rf "$R"
T=${STEP_TIMEOUT:-3600}
mkdir -p $R/seed $R/mnt $R/out; echo s > $R/seed/s.txt; echo "version,step,mb,files,secs" > $R/perf.csv
: > $R/steps.tsv
seed_flow "$B" $R/store $R/seed base main >/dev/null 2>&1
echo "run dir: $R"
# CPU sampler: a timestamped snapshot every 30 s in top.log, to see what
# else uses the CPU when a step is slow.
( while :; do echo "== $(date +%T)"; cat /proc/loadavg; ps -eo pid,pcpu,rss,state,comm --sort=-pcpu | head -13; sleep 30; done ) > $R/top.log 2>&1 &
SAMPLER=$!
trap 'kill $SAMPLER 2>/dev/null' EXIT
FAILS=0
SKIP_TAR_ON=; [ "${SKIP_TAR:-}" = 1 ] && SKIP_TAR_ON=1
SKIP_TREE_ON=; [ "${SKIP_TREE:-}" = 1 ] && SKIP_TREE_ON=1

now_ms() { echo $(( $(date +%s%N) / 1000000 )); }
secs() { awk -v ms="$1" 'BEGIN{printf "%.3f", ms/1000}'; }

# finish: write metrics.txt, print the RESULT line, exit with the result.
finish() {
  {
    # One <step>_s line for each timed step (the sum, when a step runs for more than one version).
    awk -F'\t' '{ s[$1]+=$2 } END { for (k in s) printf "%s_s=%.3f\n", k, s[k]/1000 }' $R/steps.tsv | sort
    # Rates from perf.csv: the sum of MB (or files) over the sum of seconds.
    awk -F, 'NR>1 && $5>0 { k=$2; gsub("-","_",k); mb[k]+=$3; f[k]+=$4; d[k]+=$5 }
      END { for (k in mb) { printf "%s_mb_per_s=%.2f\n", k, mb[k]/d[k]; if (k ~ /^tree/) printf "%s_files_per_s=%.1f\n", k, f[k]/d[k] } }' $R/perf.csv | sort
    [ -n "${LOGICAL_COPY:-}" ] && echo "logical_after_copy_bytes=$LOGICAL_COPY"
    [ -n "${CAS_COPY:-}" ] && echo "cas_after_copy_bytes=$CAS_COPY"
    [ -n "${LOGICAL_GC:-}" ] && echo "logical_after_gc_bytes=$LOGICAL_GC"
    [ -n "${CAS_GC:-}" ] && echo "cas_after_gc_bytes=$CAS_GC"
    [ -n "${NF_ALL:-}" ] && { echo "store_files_count=$NF_ALL"; echo "pack_files_count=$NF_PACKS"
      echo "snap_files_count=$NF_SNAP"; echo "index_files_count=$NF_INDEX"; echo "segment_files_count=$NF_SEGS"; }
    [ "$HWM" -gt 0 ] && echo "daemon_hwm_bytes=$HWM"
    echo "failures_count=$FAILS"
    echo "skip_tree_info=${SKIP_TREE_ON:-0}"
    [ -n "${TAR_BYTES:-}" ] && echo "boost_tar_bytes_info=$TAR_BYTES"
  } > $R/metrics.txt
  echo "csv: $R/perf.csv"
  echo "RESULT boost-linux: $FAILS failure(s)"
  [ $FAILS -eq 0 ]
  exit $?
}

mount_fs() {
  # With SYNC_SHIM set, only the daemon gets the preload (scripts/baseline/syncshim.c):
  # the copy, compare and GC commands run without it. The log is outside the mount.
  if [ -n "${SYNC_SHIM:-}" ]; then
    LD_PRELOAD=$SYNC_SHIM SYNCSHIM_LOG=$R/syncs.log $B mount --store $R/store $R/mnt </dev/null >>$R/mount.log 2>>$R/mount.err &
  else
    $B mount --store $R/store $R/mnt </dev/null >>$R/mount.log 2>>$R/mount.err &
  fi
  MP=$!
  for i in $(seq 1 60); do mountpoint -q $R/mnt && { echo "  workers: $(grep '^Workers:' $R/mount.log | tail -1)"; return 0; }; sleep 1; done
  echo "MOUNT FAILED"; tail -5 $R/mount.log $R/mount.err
  FAILS=$((FAILS+1)); kill -9 $MP 2>/dev/null; finish
}
# read_hwm: the peak RSS (VmHWM) of the daemon, in bytes. daemon_hwm_bytes is the larger
# value of the two mount sessions.
HWM=0
read_hwm() {
  local kb; kb=$(awk '/^VmHWM:/{print $2}' /proc/$MP/status 2>/dev/null)
  [ -n "$kb" ] && [ $(( kb * 1024 )) -gt $HWM ] && HWM=$(( kb * 1024 ))
  return 0
}
unmount_fs() {
  read_hwm
  step unmount 60 $B unmount $R/mnt
  for i in $(seq 1 40); do kill -0 $MP 2>/dev/null || break; sleep 0.5; done
  if kill -0 $MP 2>/dev/null; then echo "  daemon-exit: FAIL"; FAILS=$((FAILS+1)); kill -9 $MP; else echo "  daemon-exit: ok"; fi
}
# step <name> <timeout> <cmd...>: run with a time limit, print status and duration.
# The metric key is the first word of the name, in lower case, with "_" for "-".
step() {
  local n=$1 t=$2; shift 2; local s=$(now_ms) k
  k=$(echo "${n%% *}" | tr 'A-Z-' 'a-z_')
  echo "  [$(date +%T)] $n ..."
  ( timeout -s KILL $t "$@" ) >$R/step.out 2>&1 & local p=$!
  # The outer limit is a backstop for a process that the kill cannot end.
  while kill -0 $p 2>/dev/null; do
    if [ $(( $(now_ms) - s )) -ge $(( (t + 10) * 1000 )) ]; then kill -9 $p 2>/dev/null; echo "  $n: HANG (>${t}s)"; FAILS=$((FAILS+1)); return 1; fi
    sleep 0.2
  done
  wait $p; local rc=$?; LAST_MS=$(( $(now_ms) - s ))
  printf '%s\t%s\n' "$k" "$LAST_MS" >> $R/steps.tsv
  if [ $rc -eq 0 ]; then echo "  $n: ok ($(secs $LAST_MS)s)"
  elif [ $rc -eq 137 ]; then echo "  $n: HANG (>${t}s)"; FAILS=$((FAILS+1))
  else echo "  $n: FAIL rc=$rc ($(secs $LAST_MS)s)"; head -5 $R/step.out | sed 's/^/      /'; FAILS=$((FAILS+1)); fi
  return $rc
}
# rate <mb> <files> <step>: print the rate of the last step and add a row to perf.csv.
rate() {
  awk -v mb=$1 -v f=$2 -v ms=$LAST_MS 'BEGIN{ s=ms/1000; if (s<0.001) s=0.001; printf "      -> %.1f MB/s", mb/s; if (f>1) printf ", %.0f files/s", f/s; printf "\n" }'
  echo "$CUR,$3,$1,$2,$(secs $LAST_MS)" >> $R/perf.csv
}
# "Logical bytes    : 908.24 KiB (930038 bytes)", or "... : 2 B" when small.
bytes() { $B stats $R/store 2>/dev/null | awk -v k="$1" '$0 ~ "^"k { if (match($0, /\([0-9]+ bytes\)/)) print substr($0, RSTART+1, RLENGTH-8); else { sub(/.*: /, ""); print $1 } }'; }
# Sum of file sizes under a path (bytes).
fbytes() { find "$1" -type f -exec stat -c %s {} + 2>/dev/null | awk '{s+=$1} END{print s+0}'; }
# Dedup across versions: after each version, the data added and how much the
# store grew (CAS bytes: packs and objects, apparent size).
echo "version,data_added,store_growth,data_total,store_total" > $R/dedup.csv
DATA_TOTAL=0; CAS_PREV=$(bytes "CAS bytes"); CAS_PREV=${CAS_PREV:-0}
# dedup <bytes added> <label>
dedup() {
  local cas=$(bytes "CAS bytes"); cas=${cas:-0}
  DATA_TOTAL=$((DATA_TOTAL + $1))
  awk -v v="$2" -v a=$1 -v g=$((cas - CAS_PREV)) -v dt=$DATA_TOTAL -v st=$cas 'BEGIN{ m=1048576; if (g<1) g1=1; else g1=g; if (st<1) st1=1; else st1=st;
    printf "  dedup %s: data +%.1f MiB, store +%.1f MiB (%.1fx); total data %.1f MiB, store %.1f MiB (%.2fx)\n", v, a/m, g/m, a/g1, dt/m, st/m, dt/st1 }'
  echo "$2,$1,$((cas - CAS_PREV)),$DATA_TOTAL,$cas" >> $R/dedup.csv
  CAS_PREV=$cas
}
stats() { echo "  stats: $($B stats $R/store 2>/dev/null | awk -F': ' '/Logical|CAS bytes/{printf "%s=%s  ", $1, $2}' | tr -s ' ')"; }
objects() { bytes "CAS bytes"; }
mb() { du -sm "$1" | cut -f1; }

mount_fs
mount | grep " $R/mnt " | sed 's/^/  /'
for v in "${VERS[@]}"; do
  echo "== boost_$v"
  if [ -z "$SKIP_TAR_ON" ]; then
    tarf=$DL/boost_$v.tar
    TAR_BYTES=$(stat -c %s $tarf)
    echo "  tar: $(mb $tarf) MB"
    CUR=$v; TMB=$(mb $tarf)
    step tar-to $T cp $tarf $R/mnt/ && rate $TMB 1 tar-to
    stats
    step tar-from $T cp $R/mnt/boost_$v.tar $R/out/ && rate $TMB 1 tar-from
    step tar-cmp $T cmp $tarf $R/out/boost_$v.tar
    rm -f $R/out/boost_$v.tar
    dedup $TAR_BYTES "$v tar"
  fi
  if [ -z "$SKIP_TREE_ON" ]; then
    src=$DL/x/boost_$v
    CUR=$v; XMB=$(mb $src); XN=$(find $src -type f | wc -l | tr -d ' ')
    echo "  tree: $XMB MB, $XN files"
    mkdir -p $R/mnt/trees 2>/dev/null
    step tree-to $T cp -Rp $src $R/mnt/trees/ && rate $XMB $XN tree-to
    stats
    step tree-from $T cp -Rp $R/mnt/trees/boost_$v $R/out/ && rate $XMB $XN tree-from
    step tree-diff $T diff -r --no-dereference $src $R/out/boost_$v
    step tree-modes $T bash -c "diff <(cd $src && find . -exec stat -c '%A %s %n' {} + | LC_ALL=C sort) <(cd $R/out/boost_$v && find . -exec stat -c '%A %s %n' {} + | LC_ALL=C sort)"
    rm -rf $R/out/boost_$v
    dedup $(fbytes $src) "$v tree"
  fi
done
echo "== dedup summary (data added -> store growth)"
sed 's/^/  /' $R/dedup.csv
# Store file count after the copies (#8: tens, not hundreds of thousands).
nf() { if [ -d "$1" ]; then find "$1" -type f | wc -l | tr -d ' '; else echo 0; fi; }
# Format 11 layout (docs/design/store-format.md): objects in pack/ and snap/.
# A format 11 store has no index/ or segments/: their counts are 0, and they
# stay in metrics.txt only because the baseline (scripts/baseline) has them.
NF_ALL=$(nf $R/store); NF_PACKS=$(nf $R/store/pack); NF_SNAP=$(nf $R/store/snap); NF_INDEX=$(nf $R/store/index); NF_SEGS=$(nf $R/store/segments)
echo "  store files: $NF_ALL (pack $NF_PACKS, snap $NF_SNAP)"
unmount_fs
# The logical bytes of a mounted store show only the committed files, so they are read after the unmount.
LOGICAL_COPY=$(bytes "Logical bytes"); CAS_COPY=$(bytes "CAS bytes")

echo "== remount + re-verify"
mount_fs
for v in "${VERS[@]}"; do
  [ -z "$SKIP_TAR_ON" ] && step "tar-cmp-after-remount $v" $T cmp $DL/boost_$v.tar $R/mnt/boost_$v.tar
  [ -z "$SKIP_TREE_ON" ] && step "tree-diff-after-remount $v" $T diff -r --no-dereference $DL/x/boost_$v $R/mnt/trees/boost_$v
done
stats
step "rm-all" $T rm -rf $R/mnt/trees $R/mnt/boost_*.tar
step "empty-after-rm" 30 bash -c "[ \$(ls -A $R/mnt | grep -v -e '^s.txt\$' | wc -l) -eq 0 ]"
# The deletes must be in a commit before the collector can free their data. The
# collector is the engine one: it takes no lock, so it runs beside the mount.
step "commit-mounted" $T $B root commit $R/store -m rm-all
before=$(objects)
step "gc-mounted" $T $B gc $R/store && sed 's/^/      /' $R/step.out
after=$(objects); echo "  CAS bytes: $before -> $after"
# The file left on the mount is s.txt.
left=$(find $R/mnt -type f -exec stat -c %s {} + 2>/dev/null | awk '{s+=$1} END{print s+0}')
unmount_fs
step "gc-offline-check" $T $B gc $R/store && head -1 $R/step.out | sed 's/^/      /'
# After the GCs, the store holds only the data of the files left: the logical
# bytes equal their sizes (+ up to 1 MiB), and the stored objects are at most
# 2x that + 1 MiB (block and format cost). A leak of the deleted Boost data
# (GBs) fails here.
logical=$(bytes "Logical bytes"); cas=$(bytes "CAS bytes")
LOGICAL_GC=$logical; CAS_GC=$cas
echo "  left: $left bytes in files; store: logical $logical, CAS $cas bytes"
if [ -n "$logical" ] && [ "$logical" -ge "$left" ] && [ "$logical" -le $(( left + 1048576 )) ] \
   && [ "$cas" -le $(( 2 * logical + 1048576 )) ]; then echo "  gc-freed: ok"
else echo "  gc-freed: FAIL"; FAILS=$((FAILS+1)); fi
finish
