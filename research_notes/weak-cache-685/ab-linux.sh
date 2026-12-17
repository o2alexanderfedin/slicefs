#!/bin/bash
# ab-linux.sh: the interleaved A/B of spike #685 on Linux FUSE: the per-reader
# slot (arm slot, the default) against the shared weak cache (arm weak,
# SLICEFS_CHUNK_CACHE=weak). Each row is next to a direct read of the same
# file. It runs only through the privileged cold-read mode of run.sh (the
# page cache drop needs it):
#   OUT=<dir> SLICEFS_TARGET_VOL=slicefs-target-weak \
#     scripts/docker-linux-test/run.sh cold-read research_notes/weak-cache-685/ab-linux.sh /out/linux.txt
# Env (the ones that run.sh passes): ROUNDS (3); MIB ("32 256": file sizes);
# PROFILES ("4/8/32"): timing rows; CORPORA ("rand text").
# The big profile 1024/4096/16384 runs one more set of rows (mode=hit) that
# record only the counters, never a time (owner rule: no 16 MiB timing rows).
# Per row: one store; a writable mount writes f (the corpus) and g (the first
# half of f, then new bytes) and unmounts. Then, for the arm and the worker
# count of the row:
#   d1   direct read of the source of f (cold);
#   M1   a fresh read-only mount: cold read of f, then a warm read (page cache
#        dropped, daemon kept): time, daemon CPU ms/MiB, VmHWM, pools line;
#   M2   a fresh read-only mount: 4 readers at once, each a quarter of f
#        (cold): time, CPU, VmHWM, pools line (lock counters);
#   M3   a fresh read-only mount: cold read of f, then cold read of g: the
#        decodes of the two files that share half of their chunks.
# The order of the arms is reversed in even rounds. Every wait has a bound; a
# process is stopped only through the pid that this script started. No host
# path is printed. The raw lines go to the OUT file; tables.py makes tables.
set -u
OUTF=${1:?usage: ab-linux.sh <out file>}
B=${B:-/target/release/slicefs}; COMMIT=${COMMIT:-unknown}
ROUNDS=${ROUNDS:-3}; SIZES=${MIB:-32 256}; PROFILES=${PROFILES:-4/8/32}; CORPORA=${CORPORA:-rand text}
BIG=1024/4096/16384
ARMS="slot weak"; WORKERS="1 4"
R=/work

drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
cpu() { [ -n "${1:-}" ] && awk '{print $14+$15}' /proc/$1/stat 2>/dev/null || echo 0; }
load1() { cut -d' ' -f1 /proc/loadavg; }
now() { date +%s.%N; }

P=; M=
# mount_at <mnt> <log> <arm> <args after mount ...>
mount_at() {
  M=$1; local log=$2 arm=$3; shift 3
  mkdir -p "$M"
  SLICEFS_CHUNK_CACHE=$arm $B mount "$@" --store $R/store "$M" </dev/null >"$log" 2>&1 & P=$!
  for _ in $(seq 60); do mountpoint -q "$M" && return 0; kill -0 $P 2>/dev/null || break; sleep 0.5; done
  mountpoint -q "$M"
}
unmount_at() {
  timeout 60 $B unmount "$M" >/dev/null 2>&1 || fusermount -u "$M" 2>/dev/null
  for _ in $(seq 120); do kill -0 $P 2>/dev/null || break; sleep 0.5; done
  if kill -0 $P 2>/dev/null; then
    kill -9 $P 2>/dev/null; wait $P 2>/dev/null; fusermount -u "$M" 2>/dev/null
    return 1
  fi
  wait $P 2>/dev/null
  return 0
}
hwm() { awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status; }
pools() { grep -m1 -o 'pools: .*' "$1" | tr ' ' '_'; }

# timed <mib> <cmd...>: run the command with a 300 s limit, measure the wall
# time and the daemon CPU of P. Sets SEC, CPU (daemon ms/MiB), RD (MiB/s).
timed() {
  local mib=$1 c0 c1 t0 t1; shift
  c0=$(cpu $P); t0=$(now)
  timeout 300 "$@" || return 1
  t1=$(now); c1=$(cpu $P)
  SEC=$(awk -v a=$t0 -v b=$t1 'BEGIN{printf "%.3f", b-a}')
  RD=$(awk -v s=$SEC -v m=$mib 'BEGIN{printf "%.1f", m/s}')
  CPU=$(awk -v c=$((c1 - c0)) -v m=$mib 'BEGIN{printf "%.2f", c*10/m}')
}
DD=(dd of=/dev/null bs=1M status=none)
# Four readers, each a quarter of the file $1 of $2 MiB, at once.
PAR='q=$(( $2 / 4 )); rc=0; pids=""
for k in 0 1 2 3; do dd if="$1" of=/dev/null bs=1M skip=$((k * q)) count=$q status=none & pids="$pids $!"; done
for p in $pids; do wait $p || rc=1; done; exit $rc' 

N=0; FAILS=0
# row <round> <profile> <mib> <corpus> <workers> <arm> <mode: time|hit>
row() {
  local round=$1 prof=$2 mib=$3 corpus=$4 w=$5 arm=$6 mode=$7 fail= f=
  local d1=- c_rd=- c_cpu=- w_rd=- w_cpu=- m1_hwm=- p_rd=- p_cpu=- m2_hwm=- m1=- m2=- m3=-
  N=$((N + 1))
  rm -rf $R/store
  $B store create --chunk-profile "$prof" $R/store >/tmp/sc.log 2>&1 || { fail=store_create; tail -3 /tmp/sc.log; }
  head -c ${mib}M $R/$corpus > $R/f
  { head -c $((mib / 2))M $R/f; head -c $((mib / 2))M $R/other; } > $R/g
  if [ -z "$fail" ]; then
    if mount_at /tmp/m$N-rw /tmp/m$N-rw.log slot; then
      dd if=$R/f of="$M/f" bs=1M conv=fsync status=none || fail=write
      dd if=$R/g of="$M/g" bs=1M conv=fsync status=none || fail=${fail:-write_g}
      unmount_at || fail=${fail:-rw_unmount}
    else fail=rw_mount; tail -3 /tmp/m$N-rw.log; unmount_at; fi
  fi
  # d1: the direct read of the same bytes.
  if [ -z "$fail" ] && [ $mode = time ]; then
    P=; drop; timed $mib "${DD[@]}" if=$R/f || fail=d1
    d1=$RD
  fi
  # M1: cold, then warm.
  if [ -z "$fail" ]; then
    if mount_at /tmp/m$N-a /tmp/m$N-a.log $arm --read-only --follow-interval 0 --workers $w; then
      drop; timed $mib "${DD[@]}" if="$M/f" || fail=m1_cold
      c_rd=$RD; c_cpu=$CPU
      if [ -z "$fail" ]; then drop; timed $mib "${DD[@]}" if="$M/f" || fail=m1_warm; w_rd=$RD; w_cpu=$CPU; fi
      [ -z "$fail" ] && { cmp -s "$M/f" $R/f || fail=CONTENT_MISMATCH_f; }
      m1_hwm=$(hwm)
      unmount_at || fail=${fail:-m1_unmount}
      m1=$(pools /tmp/m$N-a.log)
    else fail=m1_mount; tail -3 /tmp/m$N-a.log; unmount_at; fi
  fi
  # M2: four readers at once (timing rows only).
  if [ -z "$fail" ] && [ $mode = time ]; then
    if mount_at /tmp/m$N-b /tmp/m$N-b.log $arm --read-only --follow-interval 0 --workers $w; then
      drop; timed $mib bash -c "$PAR" _ "$M/f" $mib || fail=m2_par
      p_rd=$RD; p_cpu=$CPU; m2_hwm=$(hwm)
      unmount_at || fail=${fail:-m2_unmount}
      m2=$(pools /tmp/m$N-b.log)
    else fail=m2_mount; tail -3 /tmp/m$N-b.log; unmount_at; fi
  fi
  # M3: f then g (they share the first half).
  if [ -z "$fail" ]; then
    if mount_at /tmp/m$N-c /tmp/m$N-c.log $arm --read-only --follow-interval 0 --workers $w; then
      drop; timeout 300 "${DD[@]}" if="$M/f" || fail=m3_f
      drop; timeout 300 "${DD[@]}" if="$M/g" || fail=${fail:-m3_g}
      [ -z "$fail" ] && { cmp -s "$M/g" $R/g || fail=CONTENT_MISMATCH_g; }
      unmount_at || fail=${fail:-m3_unmount}
      m3=$(pools /tmp/m$N-c.log)
    else fail=m3_mount; tail -3 /tmp/m$N-c.log; unmount_at; fi
  fi
  if [ $mode = hit ]; then c_rd=-; c_cpu=-; w_rd=-; w_cpu=-; fi
  local line="ROW mode=$mode r=$round profile=$prof mib=$mib corpus=$corpus workers=$w arm=$arm d1_read=$d1 cold_read=$c_rd cold_cpu=$c_cpu warm_read=$w_rd warm_cpu=$w_cpu m1_hwm=$m1_hwm par_read=$p_rd par_cpu=$p_cpu m2_hwm=$m2_hwm load=$(load1) m1=${m1:--} m2=${m2:--} m3=${m3:--}"
  [ -n "$fail" ] && { line="$line FAIL=$fail"; FAILS=$((FAILS + 1)); }
  echo "$line"
  rm -rf $R/store /tmp/m$N-*.log
}

main() {
  echo "== spike #685 A/B, commit $COMMIT, date $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "HOST nproc=$(nproc) load=$(load1) kernel=$(uname -r) sizes=$SIZES rounds=$ROUNDS"
  [ -x "$B" ] || { echo "FAIL=no_binary"; return 1; }
  echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || { echo "FAIL=drop_caches"; return 1; }
  mkdir -p $R; rm -rf $R/*
  local max=0 s
  for s in $SIZES 64; do [ $s -gt $max ] && max=$s; done
  head -c ${max}M /dev/urandom > $R/rand
  (tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c ${max}M > $R/text
  head -c ${max}M /dev/urandom > $R/other
  local round prof mib corpus w arm ORD
  for round in $(seq $ROUNDS); do
    ORD=($ARMS); [ $((round % 2)) = 0 ] && ORD=("${ORD[1]}" "${ORD[0]}")
    for prof in $PROFILES; do for mib in $SIZES; do for corpus in $CORPORA; do for w in $WORKERS; do
      for arm in "${ORD[@]}"; do row $round $prof $mib $corpus $w $arm time; done
    done; done; done; done
    # The big profile: counters only, 64 MiB files, one worker count.
    for corpus in $CORPORA; do for arm in "${ORD[@]}"; do row $round $BIG 64 $corpus 4 $arm hit; done; done
  done
  echo "done rows=$N fails=$FAILS load=$(load1)"
  rm -rf $R/*
  [ $FAILS = 0 ]
}

main 2>&1 | tee -a "$OUTF"
exit "${PIPESTATUS[0]}"
