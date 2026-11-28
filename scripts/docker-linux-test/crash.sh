#!/bin/bash
# The in-container driver of the crash tests (Phase 28, CRSH-01). crash-host.sh
# runs it in a named container: the work volume at /work, the output folder at
# /out, the repo read-only at /src.
# Usage: crash.sh kill
#   kill: load from CRASH_PROCS processes on a live mount, kill -9 of the
#   daemon at a planned time, remount, check every process subtree with
#   crash_load, unmount, scrub and stats. This plan runs one round.
# The run log is /work/run/run.log; it is copied to /out at the end. A failed
# round also copies its files to /out/failed-r<R>/.
# Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error.
set -u
MODE=${1:-}
B=/target/release/slicefs
T=/target/release/examples/crash_load
W=/work/run
LOG=$W/run.log
P=${CRASH_PROCS:-4}
RATE=${CRASH_RATE_KIB:-1024}
KMAX=${CRASH_KILL_MAX_MS:-75000}
PLANT=${CRASH_PLANT:-}
SEED=${CRASH_SEED:?CRASH_SEED is not set}
N=1

[ "$MODE" = kill ] || { echo "usage: crash.sh kill" >&2; exit 2; }

log(){ echo "$*" | tee -a $LOG; }
die(){ echo "SETUP FAILED: $*" | tee -a $LOG; exit 2; }
copy_log(){ [ -f $LOG ] && cp $LOG /out/crash-$MODE-$SEED.log; }

# --- The build: the daemon and the tool in two calls, so that the features of
# the dev-dependencies of the tool do not reach the daemon.
cd /src || exit 2
build(){ # build <what> <cargo args...>: the cargo output goes to /tmp/build.log
  local what=$1; shift
  timeout 2400 cargo build -q --release --locked -p slicefs-cli "$@" >>/tmp/build.log 2>&1 && return 0
  tail -20 /tmp/build.log; echo "SETUP FAILED: build of $what"; exit 2
}
build slicefs --bin slicefs
build crash_load --example crash_load
# The first FUSE mount waits until the container is 45 s old (see run.sh).
w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w

rm -rf $W; mkdir -p $W/empty $W/mnt
trap copy_log EXIT
T0=$SECONDS

MP=
mnt(){ # mnt <limit-s>: mount the store in the background and wait for it.
  # Returns 0 when mounted, 1 when the daemon exited, 2 at the time limit.
  local lim=$1 i
  $B mount --store $W/store $W/mnt </dev/null >>$W/mount.log 2>&1 & MP=$!
  for ((i = 0; i < lim * 4; i++)); do
    mountpoint -q $W/mnt && return 0
    kill -0 $MP 2>/dev/null || return 1
    sleep 0.25
  done
  return 2
}
umnt(){ # umnt: clean unmount; the daemon must exit within 60 s with status 0.
  # Returns 0, 1 when the daemon exit status is not 0, 2 at the time limit.
  local i st
  timeout -s KILL 60 $B unmount $W/mnt >>$W/mount.log 2>&1 || fusermount -u $W/mnt 2>/dev/null
  for ((i = 0; i < 240; i++)); do
    if ! kill -0 $MP 2>/dev/null; then
      wait $MP; st=$?
      [ $st -eq 0 ] && return 0
      UMNT_ST=$st; return 1
    fi
    sleep 0.25
  done
  return 2
}
# Stop whatever still runs after a bad round: the load, the daemon, the mount.
stop_all(){
  local p
  for p in ${LP[@]+"${LP[@]}"}; do kill -9 $p 2>/dev/null; done
  [ -n "$MP" ] && kill -9 $MP 2>/dev/null
  mountpoint -q $W/mnt && fusermount -uz $W/mnt 2>/dev/null
  return 0
}

# --- Setup: a fresh store, one folder per process, the empty models.
timeout 120 $B seed $W/store $W/empty >$W/seed.out 2>&1 || die "seed: $(tail -3 $W/seed.out)"
FMT=$(head -1 $W/store/FORMAT 2>/dev/null)
case "$FMT" in "slicefs-store 8"*) ;; *) echo "format: $FMT" >>$LOG; die "the store is not of format 8: $FMT" ;; esac
mnt 60 || die "the first mount ($(tail -3 $W/mount.log | tr '\n' ' '))"
WL=$(grep -m1 -o 'Workers: [0-9]* ([a-z]*)' $W/mount.log | sed 's/Workers: //; s/ //')
for ((i = 0; i < P; i++)); do timeout -s KILL 30 mkdir $W/mnt/p$i || die "mkdir p$i"; done
umnt || die "the first unmount (status ${UMNT_ST:-hang})"
for ((i = 0; i < P; i++)); do timeout 30 $T init --model-out $W/p$i.model || die "init p$i"; done

log "crash-test mode=$MODE base_seed=$SEED rounds=$N only=- procs=$P rate_kib=$RATE kill_ms=3000-$KMAX snap_every=- plant=${PLANT:--} build=release rev=${CRASH_REV:-unknown} code=${CRASH_CODE:-unknown} dirty=${CRASH_DIRTY:-unknown}"
log "env kernel=$(uname -r) cpus=$(nproc) workers=${WL:-unknown} commit_interval=default gc_interval=default"
log "format: $FMT"

# --- One round of the kill mode. It sets RES (PASS, FAIL, HANG, VOID) and
# WHY, and the fields of the round line that it measured.
round(){
  local R=$1 i c pl rs ka n0 n1 t alive names want k pm
  RES=PASS; WHY=; OPS=; FSY=; MAT=; COM=; GCS=; REM=; SCRUB=; STA=; MIB=; LP=(); RSEED=-; KILL=-
  pl=$(timeout 30 $T plan --base-seed $SEED --round $R --kill-max-ms $KMAX) || { RES=FAIL; WHY="plan"; return; }
  read -r _ rs ka <<<"$pl"; RSEED=${rs#seed=}; KILL=${ka#kill_after_ms=}
  n0=$(wc -l < $W/mount.log)
  mnt 60; c=$?
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=mount; } || { RES=FAIL; WHY="mount: the daemon exited"; }; return; }
  for ((i = 0; i < P; i++)); do
    cp $W/p$i.model $W/p$i.model-in; rm -f $W/p$i.journal
    $T run --root $W/mnt/p$i --proc $i --seed $RSEED --journal $W/p$i.journal --model-in $W/p$i.model \
      --rate-kib $RATE </dev/null >$W/p$i.run.out 2>&1 & LP[i]=$!
  done
  log "LOAD STARTED round=$R seed=$RSEED kill_after_ms=$KILL"
  sleep "$((KILL / 1000)).$(printf '%03d' $((KILL % 1000)))"
  for ((i = 0; i < P; i++)); do
    kill -0 ${LP[i]} 2>/dev/null || { RES=FAIL; WHY="load p$i exited before the kill ($(tail -1 $W/p$i.journal))"; return; }
  done
  kill -9 $MP
  for ((t = 0; t < 120; t++)); do
    alive=0; for ((i = 0; i < P; i++)); do kill -0 ${LP[i]} 2>/dev/null && alive=1; done
    [ $alive -eq 0 ] && break; sleep 0.25
  done
  [ $alive -eq 0 ] || { RES=HANG; WHY=load-exit; return; }
  for ((i = 0; i < P; i++)); do
    wait ${LP[i]}; c=$?
    [ $c -eq 3 ] || { RES=FAIL; WHY="load p$i exit status $c, not 3 ($(tail -1 $W/p$i.run.out))"; }
  done
  LP=()
  [ $RES = PASS ] || return
  OPS=$(for ((i = 0; i < P; i++)); do grep -c '^S ' $W/p$i.journal; done | paste -sd,)
  FSY=$(for ((i = 0; i < P; i++)); do awk '$1 == "F" { k = $2 } END { print k + 0 }' $W/p$i.journal; done | paste -sd,)
  n1=$(wc -l < $W/mount.log)
  COM=$(sed -n "$((n0 + 1)),${n1}p" $W/mount.log | grep -c '\[commit-timer\] committed:')
  GCS=$(sed -n "$((n0 + 1)),${n1}p" $W/mount.log | grep -c '\[slicefs-gc\]')
  # Only now, with no load process left, the lazy unmount of the dead mount.
  fusermount -uz $W/mnt 2>/dev/null; wait $MP 2>/dev/null; MP=
  rm -rf $W/crashed; cp -a $W/store $W/crashed || { RES=FAIL; WHY="copy of the crashed store"; return; }
  t=$SECONDS; mnt 300; c=$?; REM=$((SECONDS - t))
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=remount; } || { RES=FAIL; WHY="remount: the daemon exited ($(tail -2 $W/mount.log | tr '\n' ' '))"; }; return; }
  mountpoint -q $W/mnt || { RES=FAIL; WHY="no mount after the remount"; return; }
  names=$(timeout -s KILL 60 ls -A $W/mnt | sort | paste -sd' ')
  want=$(for ((i = 0; i < P; i++)); do echo p$i; done | sort | paste -sd' ')
  [ "$names" = "$want" ] || { RES=FAIL; WHY="the mount root holds: $names"; }
  # The test control of the oracle: a file that no process made.
  [ "$PLANT" = 1 ] && timeout -s KILL 30 bash -c "printf x > $W/mnt/p0/planted"
  : > $W/check.out
  for ((i = 0; i < P; i++)); do
    timeout -s KILL 600 $T check --root $W/mnt/p$i --journal $W/p$i.journal --model-in $W/p$i.model \
      --model-out $W/p$i.model.out --mode crashed >>$W/check.out 2>&1; c=$?
    case $c in
      0) ;;
      1) [ $RES = PASS ] && { RES=FAIL; WHY="check p$i"; } ;;
      137) [ $RES = PASS ] && { RES=HANG; WHY=check-p$i; } ;;
      *) [ $RES = PASS ] && { RES=FAIL; WHY="check p$i: input error (status $c)"; } ;;
    esac
  done
  tee -a $LOG < $W/check.out
  MAT=$(for ((i = 0; i < P; i++)); do
    k=$(sed -n "s/^check p$i: pass k=\([0-9]*\).*/\1/p" $W/check.out | head -1)
    pm=$(sed -n "s/^check p$i: pass .* partial=\([0-9]*\)\/.*/\1/p" $W/check.out | head -1)
    echo "${k:--}${pm:++$pm}"
  done | paste -sd,)
  umnt; c=$?
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=unmount; } || { [ $RES = PASS ] && { RES=FAIL; WHY="unmount: daemon exit status $UMNT_ST"; }; }; return; }
  MP=
  timeout -s KILL 600 $B scrub $W/store >$W/scrub.out 2>&1; c=$?
  if [ $c -eq 137 ]; then SCRUB=hang; [ $RES = PASS ] && { RES=HANG; WHY=scrub; }
  elif [ $c -eq 0 ] && grep -q 'Status *: clean' $W/scrub.out; then SCRUB=clean
  else SCRUB=bad; [ $RES = PASS ] && { RES=FAIL; WHY="scrub status $c: $(grep -m1 'Status' $W/scrub.out)"; }; fi
  timeout -s KILL 300 $B stats $W/store >$W/stats.out 2>&1; c=$?
  if [ $c -eq 0 ]; then STA=ok; elif [ $c -eq 137 ]; then STA=hang; [ $RES = PASS ] && { RES=HANG; WHY=stats; }; else STA=bad; [ $RES = PASS ] && { RES=FAIL; WHY="stats status $c"; }; fi
  MIB=$(du -sm $W/store | cut -f1)
  if [ $RES = PASS ]; then
    for ((i = 0; i < P; i++)); do mv $W/p$i.model.out $W/p$i.model; done
  fi
}

# Keep the files of a failed round in /out/failed-r<R>.
keep(){
  local R=$1 F=/out/failed-r$1 i
  rm -rf $F; mkdir -p $F
  [ -d $W/crashed ] && cp -a $W/crashed $F/store-crashed
  cp -a $W/store $F/store
  for ((i = 0; i < P; i++)); do
    cp $W/p$i.journal $W/p$i.model-in $W/p$i.run.out $F/ 2>/dev/null
  done
  cp $W/mount.log $W/check.out $W/scrub.out $W/stats.out $F/ 2>/dev/null
  echo "kept the files of round $R in failed-r$R/"
}

R=1; t=$SECONDS
round $R
[ $RES = PASS ] || stop_all
L="round $R/$N seed=$RSEED kill_after_ms=$KILL"
[ -n "$OPS" ] && L="$L ops=$OPS fsynced=$FSY"
[ -n "$MAT" ] && L="$L matched=$MAT"
[ -n "$COM" ] && L="$L commits=$COM gcs=$GCS"
[ -n "$REM" ] && L="$L remount_s=$REM"
[ -n "$SCRUB" ] && L="$L scrub=$SCRUB"
[ -n "$STA" ] && L="$L stats=$STA"
[ -n "$MIB" ] && L="$L store_mib=$MIB"
L="$L time=$((SECONDS - t))s"
case $RES in
  PASS) log "$L result=PASS" ;;
  HANG) log "$L result=HANG step=$WHY" ;;
  *) log "$L result=$RES reason=$WHY" ;;
esac
if [ $RES = PASS ]; then
  log "RESULT crash-$MODE: PASS rounds=$N time=$((SECONDS - T0))s"; exit 0
fi
keep $R | tee -a $LOG
log "RESULT crash-$MODE: FAIL round=$R reason=${RES}: $WHY"
exit 1
