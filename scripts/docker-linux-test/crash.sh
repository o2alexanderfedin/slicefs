#!/bin/bash
# The in-container driver of the crash tests (Phase 28, CRSH-01, CRSH-02).
# crash-host.sh runs it in a named container: the work volume at /work, the
# output folder at /out, the repo read-only at /src.
# Usage: crash.sh kill
#   kill: CRASH_ROUNDS rounds (default 50) from one base seed (CRASH_SEED).
#   `crash_load plan --base-seed <seed> --round R` gives the seed and the
#   kill time of round R.
#   Each round: load from CRASH_PROCS processes on a live mount, kill -9 of
#   the daemon at a planned time, remount, check every process subtree with
#   crash_load, clean unmount, scrub, stats, gc. The store and the models
#   carry over from round to round.
#   Every CRASH_SNAP_EVERY rounds (default 5), after a passing check, the
#   manifest of the mounted tree is recorded, and after the gc an offline
#   snapshot is made. Every later round mounts each snapshot read-only and
#   compares its manifest with the record.
#   CRASH_ONLY=R runs round R alone on a fresh store (the seed and the kill
#   time of round R). CRASH_PLANT=R plants a file that no process made in
#   round R; CRASH_PLANT=snap<R> changes the first snapshot record in round
#   R (test controls of the oracle and of the compare).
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
N=${CRASH_ROUNDS:-50}
ONLY=${CRASH_ONLY:-}
SE=${CRASH_SNAP_EVERY:-5}

# Time limits of the steps, in seconds: about 5 times the time measured in
# plan 28-01, at least 60 s. 28-01 measured (OrbStack, 32 CPUs, stores up to
# 238 MiB): a mount under 1 s; the load exit after the kill under 1 s; the
# remount with the log replay 0 to 1 s; the four checks, the unmount, scrub
# and stats 1 to 2 s together. So each step limit is the minimum of 60 s.
LIM_MOUNT=60     # a mount of the store
LIM_LOAD_EXIT=60 # all load processes exit after the kill
LIM_REMOUNT=60   # the remount after the kill (the log replay)
LIM_CHECK=60     # one crash_load check
LIM_UNMOUNT=60   # a clean unmount: the daemon exits
LIM_SCRUB=60     # slicefs scrub
LIM_STATS=60     # slicefs stats
LIM_GC=60        # slicefs gc (offline)
LIM_SNAP=60      # snapshot create; a manifest; a snapshot mount

die(){ echo "SETUP FAILED: $*" | tee -a $LOG; exit 2; }
bad(){ echo "SETUP FAILED: $*" >&2; exit 2; }
# A positive whole number with no leading zero.
num(){ case $1 in '' | *[!0-9]* | 0*) return 1 ;; esac; }

[ "$MODE" = kill ] || bad "usage: crash.sh kill"
num "$P" || bad "CRASH_PROCS must be a positive number: $P"
num "$N" || bad "CRASH_ROUNDS must be a positive number: $N"
[ -z "$ONLY" ] || num "$ONLY" || bad "CRASH_ONLY must be a positive number: $ONLY"
num "$SE" || bad "CRASH_SNAP_EVERY must be a positive number: $SE"
case "$PLANT" in
  '') ;;
  snap*) num "${PLANT#snap}" || bad "CRASH_PLANT must be R or snap<R>: $PLANT" ;;
  *) num "$PLANT" || bad "CRASH_PLANT must be R or snap<R>: $PLANT" ;;
esac
# CRASH_ONLY=R runs only round R, on a fresh store.
if [ -n "$ONLY" ]; then RLIST=$ONLY; N=1; else RLIST=$(seq 1 "$N"); fi

log(){ echo "$*" | tee -a $LOG; }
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

rm -rf $W; mkdir -p $W/empty $W/mnt $W/snapmnt $W/snap
trap copy_log EXIT
T0=$SECONDS

MP=; SP=
mnt(){ # mnt <dir> <limit-s> [mount options]: mount the store at <dir> in the
  # background and wait for it. DPID is the daemon. Returns 0 when mounted,
  # 1 when the daemon exited, 2 at the time limit.
  local dir=$1 lim=$2 i; shift 2
  $B mount --store $W/store "$@" $dir </dev/null >>$W/mount.log 2>&1 & DPID=$!
  for ((i = 0; i < lim * 4; i++)); do
    mountpoint -q $dir && return 0
    kill -0 $DPID 2>/dev/null || return 1
    sleep 0.25
  done
  return 2
}
umnt(){ # umnt <dir> <pid>: clean unmount; the daemon must exit within
  # LIM_UNMOUNT with status 0. Returns 0, 1 when the daemon exit status is
  # not 0 (UMNT_ST), 2 at the time limit.
  local dir=$1 pid=$2 i st
  timeout -s KILL $LIM_UNMOUNT $B unmount $dir >>$W/mount.log 2>&1 || fusermount -u $dir 2>/dev/null
  for ((i = 0; i < LIM_UNMOUNT * 4; i++)); do
    if ! kill -0 $pid 2>/dev/null; then
      wait $pid; st=$?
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
  [ -n "$SP" ] && kill -9 $SP 2>/dev/null
  mountpoint -q $W/mnt && fusermount -uz $W/mnt 2>/dev/null
  mountpoint -q $W/snapmnt && fusermount -uz $W/snapmnt 2>/dev/null
  return 0
}

# --- Setup: a fresh store, one folder per process, the empty models.
timeout 120 $B seed $W/store $W/empty >$W/seed.out 2>&1 || die "seed: $(tail -3 $W/seed.out)"
FMT=$(head -1 $W/store/FORMAT 2>/dev/null)
case "$FMT" in "slicefs-store 8"*) ;; *) echo "format: $FMT" >>$LOG; die "the store is not of format 8: $FMT" ;; esac
mnt $W/mnt $LIM_MOUNT || die "the first mount ($(tail -3 $W/mount.log | tr '\n' ' '))"
MP=$DPID
WL=$(grep -m1 -o 'Workers: [0-9]* ([a-z]*)' $W/mount.log | sed 's/Workers: //; s/ //')
for ((i = 0; i < P; i++)); do timeout -s KILL 30 mkdir $W/mnt/p$i || die "mkdir p$i"; done
umnt $W/mnt $MP || die "the first unmount (status ${UMNT_ST:-hang})"
MP=
for ((i = 0; i < P; i++)); do timeout 30 $T init --model-out $W/p$i.model || die "init p$i"; done

log "crash-test mode=$MODE base_seed=$SEED rounds=$N only=${ONLY:--} procs=$P rate_kib=$RATE kill_ms=3000-$KMAX snap_every=$SE plant=${PLANT:--} build=release rev=${CRASH_REV:-unknown} code=${CRASH_CODE:-unknown} dirty=${CRASH_DIRTY:-unknown}"
log "env kernel=$(uname -r) cpus=$(nproc) workers=${WL:-unknown} commit_interval=default gc_interval=default"
log "format: $FMT"
[ -n "$ONLY" ] && log "NOTE round $ONLY alone: a fresh store and empty models, so the start state differs from round $ONLY of the full run"

# --- The compare of every recorded snapshot (snap/<N>.manifest, in the order
# of N) with the manifest of a fresh read-only mount of it. The store is
# unmounted. Sets SNOK (equal) and SNN (recorded); sets RES and WHY on a
# difference or a bad step. The first 20 lines of a diff go to check.out.
snap_compare(){
  local R=$1 n c low ns
  SNOK=0; SNN=0
  ns=$(ls $W/snap | sed -n 's/^\([0-9][0-9]*\)\.manifest$/\1/p' | sort -n)
  # The test control of the compare: a changed record.
  if [ "$PLANT" = "snap$R" ]; then
    low=$(echo "$ns" | head -1)
    [ -n "$low" ] || { RES=FAIL; WHY="CRASH_PLANT=snap$R: no snapshot record yet"; return; }
    printf 'planted\tf\t1\t-\n' >> $W/snap/$low.manifest
  fi
  for n in $ns; do
    SNN=$((SNN + 1))
    mnt $W/snapmnt $LIM_SNAP --snapshot $n; c=$?; SP=$DPID
    [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=snapshot-mount-$n; } || { RES=FAIL; WHY="snapshot $n: the mount failed ($(tail -1 $W/mount.log))"; }; return; }
    timeout -s KILL $LIM_SNAP $T manifest --dir $W/snapmnt >$W/snap/$n.found 2>&1; c=$?
    [ $c -eq 0 ] || { [ $c -eq 137 ] && { RES=HANG; WHY=snapshot-manifest-$n; } || { RES=FAIL; WHY="snapshot $n: manifest status $c"; }; return; }
    umnt $W/snapmnt $SP; c=$?
    [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=snapshot-unmount-$n; } || { RES=FAIL; WHY="snapshot $n: daemon exit status $UMNT_ST"; }; return; }
    SP=
    if cmp -s $W/snap/$n.manifest $W/snap/$n.found; then
      SNOK=$((SNOK + 1))
    else
      { echo "snapshot $n differs (< record, > found):"; diff $W/snap/$n.manifest $W/snap/$n.found | head -20; } >>$W/check.out
      [ $RES = PASS ] && { RES=FAIL; WHY="snapshot $n differs"; }
    fi
  done
}

# --- One round of the kill mode. It sets RES (PASS, FAIL, HANG, VOID) and
# WHY, and the fields of the round line that it measured.
round(){
  local R=$1 i c pl rs ka n0 n1 t alive names want k pm void= tot sn out
  RES=PASS; WHY=; OPS=; FSY=; MAT=; COM=; GCS=; REM=; SCRUB=; STA=; SNOK=; SNN=; GCR=; MIB=; LP=(); RSEED=-; KILL=-
  # No file of the round before may stay: keep would save it as this round's.
  rm -rf $W/crashed; rm -f $W/check.out $W/scrub.out $W/stats.out $W/gc.out $W/p*.journal $W/p*.run.out $W/p*.model.out $W/snap/*.found $W/snap/pending.*
  pl=$(timeout 30 $T plan --base-seed $SEED --round $R --kill-max-ms $KMAX) || { RES=FAIL; WHY="plan"; return; }
  read -r _ rs ka <<<"$pl"; RSEED=${rs#seed=}; KILL=${ka#kill_after_ms=}
  n0=$(wc -l < $W/mount.log)
  mnt $W/mnt $LIM_MOUNT; c=$?; MP=$DPID
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=mount; } || { RES=FAIL; WHY="mount: the daemon exited"; }; return; }
  for ((i = 0; i < P; i++)); do
    cp $W/p$i.model $W/p$i.model-in
    $T run --root $W/mnt/p$i --proc $i --seed $RSEED --journal $W/p$i.journal --model-in $W/p$i.model \
      --rate-kib $RATE </dev/null >$W/p$i.run.out 2>&1 & LP[i]=$!
  done
  log "LOAD STARTED round=$R seed=$RSEED kill_after_ms=$KILL"
  sleep "$((KILL / 1000)).$(printf '%03d' $((KILL % 1000)))"
  for ((i = 0; i < P; i++)); do
    kill -0 ${LP[i]} 2>/dev/null || { RES=FAIL; WHY="load p$i exited before the kill ($(tail -1 $W/p$i.journal))"; return; }
  done
  kill -9 $MP
  for ((t = 0; t < LIM_LOAD_EXIT * 4; t++)); do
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
  # VOID: a round with no real crash under load. It is applied at the end,
  # only when the round would pass, so that a FAIL is not hidden.
  case ",$FSY," in *,0,*) void="a process had no fsync reply before the kill (fsynced=$FSY)" ;; esac
  tot=$(( ${OPS//,/+} ))
  [ $tot -ge 10 ] || void="only $tot operations in all (ops=$OPS)"
  n1=$(wc -l < $W/mount.log)
  COM=$(sed -n "$((n0 + 1)),${n1}p" $W/mount.log | grep -c '\[commit-timer\] committed:')
  GCS=$(sed -n "$((n0 + 1)),${n1}p" $W/mount.log | grep -c '\[slicefs-gc\]')
  # Only now, with no load process left, the lazy unmount of the dead mount.
  fusermount -uz $W/mnt 2>/dev/null; wait $MP 2>/dev/null; MP=
  cp -a $W/store $W/crashed || { RES=FAIL; WHY="copy of the crashed store"; return; }
  t=$SECONDS; mnt $W/mnt $LIM_REMOUNT; c=$?; MP=$DPID; REM=$((SECONDS - t))
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=remount; } || { RES=FAIL; WHY="remount: the daemon exited ($(tail -2 $W/mount.log | tr '\n' ' '))"; }; return; }
  mountpoint -q $W/mnt || { RES=FAIL; WHY="no mount after the remount"; return; }
  names=$(timeout -s KILL 60 ls -A $W/mnt | sort | paste -sd' ')
  want=$(for ((i = 0; i < P; i++)); do echo p$i; done | sort | paste -sd' ')
  [ "$names" = "$want" ] || { RES=FAIL; WHY="the mount root holds: $names"; }
  # The test control of the oracle: a file that no process made.
  [ "$PLANT" = "$R" ] && timeout -s KILL 30 bash -c "printf x > $W/mnt/p0/planted"
  : > $W/check.out
  for ((i = 0; i < P; i++)); do
    timeout -s KILL $LIM_CHECK $T check --root $W/mnt/p$i --journal $W/p$i.journal --model-in $W/p$i.model \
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
  # A snapshot round: record the tree now. No load runs, so the tree does
  # not change until the unmount; the snapshot after the gc holds it.
  if [ $RES = PASS ] && [ -z "$void" ] && [ $((R % SE)) -eq 0 ]; then
    timeout -s KILL $LIM_SNAP $T manifest --dir $W/mnt >$W/snap/pending.manifest 2>$W/snap/pending.err; c=$?
    [ $c -eq 0 ] || { [ $c -eq 137 ] && { RES=HANG; WHY=manifest; } || { RES=FAIL; WHY="manifest status $c: $(tail -1 $W/snap/pending.err)"; }; }
  fi
  umnt $W/mnt $MP; c=$?
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=unmount; } || { [ $RES = PASS ] && { RES=FAIL; WHY="unmount: daemon exit status $UMNT_ST"; }; }; return; }
  MP=
  timeout -s KILL $LIM_SCRUB $B scrub $W/store >$W/scrub.out 2>&1; c=$?
  if [ $c -eq 137 ]; then SCRUB=hang; [ $RES = PASS ] && { RES=HANG; WHY=scrub; }
  elif [ $c -eq 0 ] && grep -q 'Status *: clean' $W/scrub.out; then SCRUB=clean
  else SCRUB=bad; [ $RES = PASS ] && { RES=FAIL; WHY="scrub status $c: $(grep -m1 'Status' $W/scrub.out)"; }; fi
  timeout -s KILL $LIM_STATS $B stats $W/store >$W/stats.out 2>&1; c=$?
  if [ $c -eq 0 ]; then STA=ok; elif [ $c -eq 137 ]; then STA=hang; [ $RES = PASS ] && { RES=HANG; WHY=stats; }; else STA=bad; [ $RES = PASS ] && { RES=FAIL; WHY="stats status $c"; }; fi
  # The read-only compare of every snapshot made in an earlier round.
  snap_compare $R
  # The GC changes the store: only on a round that passed so far, so that
  # the kept store of a bad round is the store as the check left it.
  if [ $RES = PASS ] && [ -z "$void" ]; then
    timeout -s KILL $LIM_GC $B gc $W/store >$W/gc.out 2>&1; c=$?
    if [ $c -eq 0 ]; then GCR=ok; elif [ $c -eq 137 ]; then GCR=hang; RES=HANG; WHY=gc; else GCR=bad; RES=FAIL; WHY="gc status $c: $(tail -1 $W/gc.out)"; fi
  fi
  # The offline snapshot of the tree that the manifest recorded.
  if [ $RES = PASS ] && [ -f $W/snap/pending.manifest ]; then
    t=$SECONDS
    out=$(timeout -s KILL $LIM_SNAP $B snapshot create $W/store --name crash-r$R 2>&1); c=$?
    sn=$(echo "$out" | sed -n 's/^Snapshot \([0-9][0-9]*\) created.*/\1/p' | head -1)
    if [ $c -eq 137 ]; then RES=HANG; WHY=snapshot-create
    elif [ $c -ne 0 ] || [ -z "$sn" ]; then RES=FAIL; WHY="snapshot create status $c: $(echo "$out" | tail -1)"
    else
      mv $W/snap/pending.manifest $W/snap/$sn.manifest
      log "snapshot $sn made after round $R: name=crash-r$R entries=$(wc -l < $W/snap/$sn.manifest) sha256=$(sha256sum $W/snap/$sn.manifest | cut -c1-16) time=$((SECONDS - t))s"
    fi
  fi
  MIB=$(du -sm $W/store | cut -f1)
  [ $RES = PASS ] && [ -n "$void" ] && { RES=VOID; WHY=$void; }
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
  cp $W/mount.log $W/check.out $W/scrub.out $W/stats.out $W/gc.out $F/ 2>/dev/null
  cp -a $W/snap $F/snap
  echo "kept the files of round $R in failed-r$R/"
}

for R in $RLIST; do
  t=$SECONDS
  round $R
  [ $RES = PASS ] || stop_all
  L="round $R/$N seed=$RSEED kill_after_ms=$KILL"
  [ -n "$OPS" ] && L="$L ops=$OPS fsynced=$FSY"
  [ -n "$MAT" ] && L="$L matched=$MAT"
  [ -n "$COM" ] && L="$L commits=$COM gcs=$GCS"
  [ -n "$REM" ] && L="$L remount_s=$REM"
  [ -n "$SCRUB" ] && L="$L scrub=$SCRUB"
  [ -n "$STA" ] && L="$L stats=$STA"
  [ -n "$SNN" ] && L="$L snapshots=$SNOK/$SNN"
  [ -n "$GCR" ] && L="$L gc=$GCR"
  [ -n "$MIB" ] && L="$L store_mib=$MIB"
  L="$L time=$((SECONDS - t))s"
  case $RES in
    PASS) log "$L result=PASS" ;;
    HANG) log "$L result=HANG step=$WHY" ;;
    *) log "$L result=$RES reason=$WHY" ;;
  esac
  if [ $RES != PASS ]; then
    keep $R | tee -a $LOG
    log "RESULT crash-$MODE: FAIL round=$R reason=${RES}: $WHY"
    exit 1
  fi
done
sed 's/^/stats: /' $W/stats.out | tee -a $LOG
log "RESULT crash-$MODE: PASS rounds=$N time=$((SECONDS - T0))s"
exit 0
