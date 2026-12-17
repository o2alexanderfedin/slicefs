#!/bin/bash
# cold-read.sh: cold reads of MIB MiB (default 256) on Linux FUSE, each next to
# a direct read of the same file on the plain file system under the store, for
# two chunk profiles, random and text data, pools on and off (plan 55-04,
# io-performance.md). The method of ab.sh: page cache dropped before each read,
# dd bs=1M, daemon CPU from /proc/PID/stat utime + stime, VmHWM.
# It runs only through the privileged bench mode of run.sh (drop_caches needs
# it); that mode builds the release binary of SLICEFS_SRC and waits until the
# container is 45 s old, so this script does not wait again:
#   OUT=<dir> scripts/docker-linux-test/run.sh cold-read "research_notes/SliceFS IO performance/cold-read.sh" /out/<file> [<bin2> <build2> <commit2>]
#   OUT=<dir> SLICEFS_SRC=<tree> scripts/docker-linux-test/run.sh cold-read "research_notes/SliceFS IO performance/cold-read.sh" --copy-bin /out/<name>
# The second form only copies the built binary to OUT, so that a later run can
# use it as <bin2> (copied into the container first): the rows of the two
# builds then run interleaved in one container, on the same load.
# Env: B = the binary (default /target/release/slicefs); BUILD = its label
# (default after); COMMIT = the commit that was built (printed only);
# ROUNDS (3); MIB (256); PROFILES ("4/8/32 1024/4096/16384", MIN/AVG/MAX KiB);
# CORPORA ("rand text"); CFGS ("on off"; off = --pools false).
# Each row, one store, four cold reads in this order (same drop, same dd):
#   d1: direct read of the source file (the plain file system of /work);
#   rw: SliceFS read on the writable mount that wrote the file (the daemon of
#       the earlier ab.sh rows, so its CPU compares with them);
#   d2: direct read again;
#   ro: SliceFS read on a fresh mount --read-only --follow-interval 0 that
#       only reads; its VmHWM is the peak RSS of the row.
# Fields: *_read MiB/s; *_cpu daemon ms/MiB; *_dcpu ms/MiB of the dd reader
# (user + sys); tx = time ratio SliceFS/direct (d1 for rw, d2 for ro);
# cx = CPU ratio (daemon + reader) / direct reader.
# The order of on and off, and of the two builds, is reversed in even rounds.
# Every wait has a bound: each step on a mount (store create, the writes, the
# dd reads, the cmp) runs under `timeout T` (T s, default 300; FAIL=<step>_time
# at the limit), and a trap unmounts a mount that is left at the exit. A
# process is stopped only through the pid that this script started.
# Everything is appended to the OUT file; no host path is printed.
set -u
B=${B:-/target/release/slicefs}; BUILD=${BUILD:-after}; COMMIT=${COMMIT:-unknown}
if [ "${1:-}" = --copy-bin ]; then
  cp "$B" "${2:?usage: cold-read.sh --copy-bin <dest>}" && echo "copied the binary of commit $COMMIT"
  exit
fi
OUTF=${1:?usage: cold-read.sh <out file> [<bin2> <build2> <commit2>]}
BIN2=${2:-}; BUILD2=${3:-before}; COMMIT2=${4:-unknown}
ROUNDS=${ROUNDS:-3}; MIB=${MIB:-256}; T=${T:-300}
PROFILES=${PROFILES:-4/8/32 1024/4096/16384}; CORPORA=${CORPORA:-rand text}; CFGS=${CFGS:-on off}
R=/work

drop() { sync; echo 3 > /proc/sys/vm/drop_caches; }
cpu() { awk '{print $14+$15}' /proc/$1/stat; }
msmib() { awk -v c=$1 -v m=$MIB 'BEGIN{printf "%.1f", c*10/m}'; } # clock ticks of 10 ms
ratio() { awk -v a=$1 -v b=$2 'BEGIN{if (b > 0) printf "%.2f", a/b; else print "-"}'; }
load1() { cut -d' ' -f1 /proc/loadavg; }

P=; M=
# fail_as <step> <exit code>: the FAIL name of a step (<step>_time at the
# limit of timeout).
fail_as() { if [ "$2" = 124 ]; then fail=$1_time; else fail=$1; fi; }
# At the exit (also on a signal): a mount that is still there is unmounted,
# with the bounds of unmount_at.
# main sets the traps: it runs in the subshell of the tee pipe.
cleanup() { [ -n "$P" ] && kill -0 "$P" 2>/dev/null && unmount_at; P=; }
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

# timed_read <file> [<daemon pid>]: drop the caches, read the file with dd
# bs=1M under the bash time keyword. Sets RD (MiB/s), DC (ms/MiB of dd, user
# + sys), CP (ms/MiB of the daemon, - with no pid), SEC (seconds), CPUS (dd
# seconds plus daemon seconds).
timed_read() {
  local f=$1 pid=${2:-} c0=0 c1=0 t
  drop; [ -n "$pid" ] && c0=$(cpu $pid)
  t=$( { TIMEFORMAT='%3R %3U %3S'; time timeout "$T" dd if="$f" of=/dev/null bs=1M status=none; } 2>&1 ) || return $?
  [ -n "$pid" ] && c1=$(cpu $pid)
  set -- $t
  SEC=$1
  RD=$(awk -v s=$1 -v m=$MIB 'BEGIN{printf "%.1f", m/s}')
  DC=$(awk -v u=$2 -v y=$3 -v m=$MIB 'BEGIN{printf "%.2f", (u+y)*1000/m}')
  CP=-; [ -n "$pid" ] && CP=$(msmib $((c1 - c0)))
  CPUS=$(awk -v u=$2 -v y=$3 -v t=$((c1 - c0)) 'BEGIN{printf "%.3f", u+y+t/100}')
}

N=0; FAILS=0
one_row() { # $1 round, $2 profile, $3 corpus, $4 cfg, $5 binary, $6 build label
  local round=$1 prof=$2 corpus=$3 cfg=$4 B=$5 build=$6 G=() line fail= ro_hwm=- ro_pools=-
  local d1=(- - -) rw=(- - - - -) d2=(- - -) ro=(- - - - -)
  N=$((N + 1))
  [ "$cfg" = off ] && G=(--pools false)
  rm -rf $R/store
  local rc
  timeout "$T" $B store create --chunk-profile "$prof" $R/store >/tmp/sc.log 2>&1; rc=$?
  [ $rc = 0 ] || { fail_as store_create $rc; tail -3 /tmp/sc.log; }
  # The writable mount: write the file and a filler; d1, then the rw read.
  if [ -z "$fail" ]; then
    if mount_at /tmp/m$N-rw /tmp/m$N-rw.log ${G[@]+"${G[@]}"} --; then
      timeout "$T" dd if=$R/$corpus of="$M/f" bs=1M conv=fsync status=none; rc=$?
      if [ $rc != 0 ]; then fail_as write $rc
      else timeout "$T" dd if=$R/filler of="$M/filler" bs=1M conv=fsync status=none; rc=$?; [ $rc = 0 ] || fail_as filler $rc; fi
      if [ -z "$fail" ]; then timed_read $R/$corpus; rc=$?; [ $rc = 0 ] || fail_as d1_read $rc; fi
      if [ -z "$fail" ]; then
        d1=($RD $DC $SEC $CPUS)
        timed_read "$M/f" $P; rc=$?
        if [ $rc != 0 ]; then fail_as rw_read $rc
        else
          rw=($RD $CP $DC $(ratio $SEC ${d1[2]}) $(ratio $CPUS ${d1[3]}))
          timeout "$T" cmp -s "$M/f" $R/$corpus; rc=$?
          [ $rc = 0 ] || { fail=CONTENT_MISMATCH_rw; [ $rc = 124 ] && fail=cmp_rw_time; }
        fi
      fi
      unmount_at || fail=${fail:-rw_unmount}
    else
      fail=mount; tail -3 /tmp/m$N-rw.log; unmount_at
    fi
  fi
  # d2, then a fresh read-only mount that only reads.
  if [ -z "$fail" ]; then
    timed_read $R/$corpus; rc=$?
    if [ $rc != 0 ]; then fail_as d2_read $rc
    elif d2=($RD $DC $SEC $CPUS) && mount_at /tmp/m$N-ro /tmp/m$N-ro.log ${G[@]+"${G[@]}"} -- --read-only --follow-interval 0; then
      timed_read "$M/f" $P; rc=$?
      if [ $rc != 0 ]; then fail_as ro_read $rc
      else
        ro=($RD $CP $DC $(ratio $SEC ${d2[2]}) $(ratio $CPUS ${d2[3]}))
        timeout "$T" cmp -s "$M/f" $R/$corpus; rc=$?
        [ $rc = 0 ] || { fail=CONTENT_MISMATCH_ro; [ $rc = 124 ] && fail=cmp_ro_time; }
        # After the cmp, as in ab.sh: the peak of every read of this mount.
        ro_hwm=$(awk '/^VmHWM/{print int($2/1024)}' /proc/$P/status)
      fi
      unmount_at || fail=${fail:-ro_unmount}
      ro_pools=$(grep -m1 -o 'pools: .*' /tmp/m$N-ro.log | tr ' ' '_')
    else
      fail=${fail:-ro_mount}; tail -3 /tmp/m$N-ro.log; unmount_at
    fi
  fi
  line="ROW build=$build r=$round profile=$prof corpus=$corpus cfg=$cfg d1_read=${d1[0]} d1_dcpu=${d1[1]} rw_read=${rw[0]} rw_cpu=${rw[1]} rw_dcpu=${rw[2]} rw_tx=${rw[3]} rw_cx=${rw[4]} d2_read=${d2[0]} d2_dcpu=${d2[1]} ro_read=${ro[0]} ro_cpu=${ro[1]} ro_dcpu=${ro[2]} ro_tx=${ro[3]} ro_cx=${ro[4]} ro_hwm=$ro_hwm load=$(load1) ro_pools=${ro_pools:--}"
  case "$fail" in
    "") ;;
    CONTENT_MISMATCH*) line="$line CONTENT_MISMATCH"; FAILS=$((FAILS + 1)) ;;
    *) line="$line FAIL=$fail"; FAILS=$((FAILS + 1)) ;;
  esac
  echo "$line"
  rm -rf $R/store
}

main() {
  trap cleanup EXIT
  trap 'cleanup; exit 130' INT TERM
  echo "== $BUILD, commit $COMMIT${BIN2:+; $BUILD2, commit $COMMIT2 (interleaved)}, date $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "HOST nproc=$(nproc) load=$(load1) kernel=$(uname -r) mib=$MIB rounds=$ROUNDS"
  [ -x "$B" ] || { echo "FAIL=no_binary"; return 1; }
  local B2=
  if [ -n "$BIN2" ]; then
    # A local copy: the reads of the binary do not go to the host share.
    B2=/tmp/slicefs-$BUILD2; cp "$BIN2" $B2 && chmod +x $B2 || { echo "FAIL=no_binary2"; return 1; }
  fi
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
        for cfg in "${ORD[@]}"; do
          if [ -z "$B2" ]; then one_row $round $prof $corpus $cfg $B $BUILD
          elif [ $((round % 2)) = 1 ]; then
            one_row $round $prof $corpus $cfg $B $BUILD; one_row $round $prof $corpus $cfg $B2 $BUILD2
          else
            one_row $round $prof $corpus $cfg $B2 $BUILD2; one_row $round $prof $corpus $cfg $B $BUILD
          fi
        done
      done
    done
  done
  echo "done rows=$N fails=$FAILS load=$(load1)"
  rm -rf $R/*
  [ $FAILS = 0 ]
}

main 2>&1 | tee -a "$OUTF"
exit "${PIPESTATUS[0]}"
