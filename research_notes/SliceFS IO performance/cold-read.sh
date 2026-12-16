#!/bin/bash
# cold-read.sh: cold reads of MIB MiB (default 256) on Linux FUSE, the method
# of ab.sh (page cache dropped before each read, dd bs=1M, daemon CPU from
# /proc/PID/stat utime + stime, VmHWM), for two chunk profiles, random and
# text data, pools on and off (plan 55-04, io-performance.md).
# It runs only through the privileged bench mode of run.sh (drop_caches needs
# it); that mode builds the release binary of SLICEFS_SRC and waits until the
# container is 45 s old, so this script does not wait again:
#   OUT=<dir> scripts/docker-linux-test/run.sh cold-read "research_notes/SliceFS IO performance/cold-read.sh" /out/<file>
# Env: B = the binary (default /target/release/slicefs); BUILD = a label
# (default after); COMMIT = the commit that was built (printed only);
# ROUNDS (3); MIB (256); PROFILES ("4/8/32 1024/4096/16384", MIN/AVG/MAX KiB);
# CORPORA ("rand text"); CFGS ("on off"; off = --pools false).
# Each row has two cold reads of one store:
#   rw: on the writable mount that wrote the file (the daemon of the earlier
#       ab.sh rows, so its CPU compares with them);
#   ro: on a fresh mount --read-only --follow-interval 0 that only reads; its
#       VmHWM is the peak RSS of the row.
# The order of on and off is reversed in even rounds, as in ab.sh. Every wait
# has a bound; a process is stopped only through the pid that this script
# started. Everything is appended to the OUT file; no host path is printed.
set -u
OUTF=${1:?usage: cold-read.sh <out file>}
B=${B:-/target/release/slicefs}; BUILD=${BUILD:-after}; COMMIT=${COMMIT:-unknown}
ROUNDS=${ROUNDS:-3}; MIB=${MIB:-256}
PROFILES=${PROFILES:-4/8/32 1024/4096/16384}; CORPORA=${CORPORA:-rand text}; CFGS=${CFGS:-on off}
R=/work

drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
now() { date +%s.%N; }
cpu() { awk '{print $14+$15}' /proc/$1/stat; }
rate() { awk -v a=$1 -v b=$2 -v m=$MIB 'BEGIN{printf "%.1f", m/(b-a)}'; }
msmib() { awk -v c=$1 -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}'; } # clock ticks of 10 ms
load1() { cut -d' ' -f1 /proc/loadavg; }

P=; M=
# mount_at <mnt> <log> <args before mount ...> -- <args after mount ...>
mount_at() {
  local pre=() post=()
  M=$1; local log=$2; shift 2
  while [ $# -gt 0 ] && [ "$1" != -- ]; do pre+=("$1"); shift; done
  [ $# -gt 0 ] && shift
  post=("$@")
  mkdir -p "$M"
  $B ${pre[@]+"${pre[@]}"} mount ${post[@]+"${post[@]}"} --store $R/store "$M" </dev/null >"$log" 2>&1 & P=$!
  for _ in $(seq 60); do mountpoint -q "$M" && return 0; kill -0 $P 2>/dev/null || break; sleep 0.5; done
  mountpoint -q "$M"
}

# Unmount M and wait at most 60 s for the daemon P to end; else stop P.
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

# cold_read <src>: drop the caches, read M/f with dd bs=1M; sets RD (MiB/s) and CP (ms/MiB).
cold_read() {
  local c0 c1 a b
  drop; c0=$(cpu $P); a=$(now)
  dd if="$M/f" of=/dev/null bs=1M status=none || return 1
  b=$(now); c1=$(cpu $P)
  RD=$(rate $a $b); CP=$(msmib $((c1 - c0)))
}

N=0; FAILS=0
one_row() { # $1 round, $2 profile, $3 corpus, $4 cfg
  local round=$1 prof=$2 corpus=$3 cfg=$4 G=() line fail= hwm pools rw_read=- rw_cpu=- ro_read=- ro_cpu=- ro_hwm=- ro_pools=-
  N=$((N + 1))
  [ "$cfg" = off ] && G=(--pools false)
  rm -rf $R/store
  if ! $B store create --chunk-profile "$prof" $R/store >/tmp/sc.log 2>&1; then
    fail=store_create; tail -3 /tmp/sc.log
  fi
  # The writable mount: write the file, then a filler, then the cold read.
  if [ -z "$fail" ]; then
    if mount_at /tmp/m$N-rw /tmp/m$N-rw.log ${G[@]+"${G[@]}"} --; then
      if ! dd if=$R/$corpus of="$M/f" bs=1M conv=fsync status=none; then fail=write
      elif ! dd if=$R/filler of="$M/filler" bs=1M conv=fsync status=none; then fail=filler
      elif ! cold_read; then fail=rw_read
      else
        rw_read=$RD; rw_cpu=$CP
        cmp -s "$M/f" $R/$corpus || fail=CONTENT_MISMATCH_rw
      fi
      unmount_at || fail=${fail:-rw_unmount}
    else
      fail=mount; tail -3 /tmp/m$N-rw.log; unmount_at
    fi
  fi
  # A fresh read-only mount that only reads.
  if [ -z "$fail" ]; then
    if mount_at /tmp/m$N-ro /tmp/m$N-ro.log ${G[@]+"${G[@]}"} -- --read-only --follow-interval 0; then
      if ! cold_read; then fail=ro_read
      else
        ro_read=$RD; ro_cpu=$CP
        cmp -s "$M/f" $R/$corpus || fail=CONTENT_MISMATCH_ro
        # After the cmp, as in ab.sh: the peak of every read of this mount.
        ro_hwm=$(awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status)
      fi
      unmount_at || fail=${fail:-ro_unmount}
      ro_pools=$(grep -m1 -o 'pools: .*' /tmp/m$N-ro.log | tr ' ' '_')
    else
      fail=ro_mount; tail -3 /tmp/m$N-ro.log; unmount_at
    fi
  fi
  line="ROW build=$BUILD r=$round profile=$prof corpus=$corpus cfg=$cfg rw_read=$rw_read rw_cpu=$rw_cpu ro_read=$ro_read ro_cpu=$ro_cpu ro_hwm=$ro_hwm load=$(load1) ro_pools=${ro_pools:--}"
  case "$fail" in
    "") ;;
    CONTENT_MISMATCH*) line="$line CONTENT_MISMATCH"; FAILS=$((FAILS + 1)) ;;
    *) line="$line FAIL=$fail"; FAILS=$((FAILS + 1)) ;;
  esac
  echo "$line"
  rm -rf $R/store
}

main() {
  echo "== $BUILD, commit $COMMIT, date $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "HOST nproc=$(nproc) load=$(load1) kernel=$(uname -r) mib=$MIB rounds=$ROUNDS"
  [ -x "$B" ] || { echo "FAIL=no_binary"; return 1; }
  echo 3 > /proc/sys/vm/drop_caches 2>/dev/null || { echo "FAIL=drop_caches"; return 1; }
  mkdir -p $R; rm -rf $R/*
  head -c ${MIB}M /dev/urandom > $R/rand
  (tar cf - /usr/lib /usr/share /usr/include 2>/dev/null; cat /usr/bin/* 2>/dev/null) | head -c ${MIB}M > $R/text
  head -c 64M /dev/urandom > $R/filler
  local c
  for c in $CORPORA; do
    [ "$(stat -c %s $R/$c)" = $((MIB * 1048576)) ] || { echo "FAIL=corpus_size $c"; return 1; }
  done
  local round prof corpus cfg ORD
  for round in $(seq $ROUNDS); do
    for prof in $PROFILES; do
      for corpus in $CORPORA; do
        ORD=($CFGS)
        [ $((round % 2)) = 0 ] && [ ${#ORD[@]} = 2 ] && ORD=("${ORD[1]}" "${ORD[0]}")
        for cfg in "${ORD[@]}"; do one_row $round $prof $corpus $cfg; done
      done
    done
  done
  echo "done rows=$N fails=$FAILS load=$(load1)"
  rm -rf $R/*
  [ $FAILS = 0 ]
}

main 2>&1 | tee -a "$OUTF"
exit "${PIPESTATUS[0]}"
