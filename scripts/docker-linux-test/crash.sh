#!/bin/bash
# The in-container driver of the crash tests (Phase 28, CRSH-01, CRSH-02).
# crash-host.sh runs it in named containers: the work volume at /work, the
# output folder at /out, the repo read-only at /src.
# Usage: crash.sh kill | stop-round R | stop-final | note TEXT... | soak
#   kill: CRASH_ROUNDS rounds (default 50) from one base seed (CRASH_SEED).
#   `crash_load plan --base-seed <seed> --round R` gives the seed, the
#   kill time, the kill kind (time or sight) and the wanted command class
#   (want=) of round R.
#   The setup also makes the tag t0 of the branch of the host (offline) and
#   keeps its target in t0.target.
#   Each round: load from CRASH_PROCS processes on a live mount and the ref
#   actor (`crash_load refs`: root create, root clone, root delete, root
#   commit, pin add and pin rm through the mount), kill -9 of the daemon at
#   a planned time (kill=time) or, after that time, on sight of a live
#   request of the wanted class in ctl/ of the store (kill=sight, half of
#   the rounds; `crash_load watch` polls every 200 microseconds for at most
#   20 s). Just before that kill, the freeze of the actor (SIGSTOP of its
#   process group, freeze_actor); after the load ends, the kill of that
#   group. Then a scratch copy of the crashed store,
#   remount, check every process subtree with crash_load, clean unmount,
#   the ref check (`crash_load refs-check`: the journal of the actor against
#   root list, the commits against root log of the host branch in the scratch copy
#   and the commit links of mount.log,
#   root log of every ref, the tag t0), a read-only mount of one tag or pin
#   of the actor (ro=), scrub, stats, gc. The store and the models carry
#   over from round to round. A run of 10 or more rounds with no live=yes
#   round fails (not with CRASH_ONLY).
#   stop-round R: the stop mode, one container per round. Check round R-1
#   (or make the fresh store in the first round), then start the load and
#   the ref actor of round R, write /work/run/round.env and print `LOAD
#   STARTED`. The host then stops the whole container with `docker kill`.
#   stop-final: check the last round of the stop mode, then the RESULT line.
#   note TEXT...: append each TEXT to the run log and copy the log to /out
#   (no build, no mount). CRASH_KEEP=R also keeps the files of round R.
#   The checks of both modes are the same functions (check_round).
#   soak (CRSH-03): the same load for SOAK_SECS (default 7200) in cycles of
#   SOAK_CYCLE_SECS (default 600), on one store. Each cycle: mount, load,
#   the stop file (each process ends at an operation boundary), the clean
#   check of every subtree (every journal entry must be there), a clean
#   unmount, scrub, stats (no ref actor). A sampler reads the daemon VmHWM until the daemon
#   exits; a cycle fails when it is above CRASH_CAP_MIB (default 512, the
#   cap of verify-phases.sh). No offline gc in the soak.
#   CRASH_ONLY=R runs round R alone on a fresh store (the seed and the kill
#   time of round R). CRASH_PLANT=R plants a file that no process made in
#   round R (a test control of the oracle).
# The run log is /work/run/run.log; it is copied to /out at the end. A failed
# round also copies its files to /out/failed-r<R>/ (the soak: failed-c<C>/).
# Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error.
set -u
CMD=${1:-}
B=/target/release/slicefs
T=/target/release/examples/crash_load
. "$(dirname "$0")/seed-flow.sh"
# The setup makes the store (store create), the tag base (seed) and the branch
# main (root clone). Every container of the run mounts and commits main.
export SLICEFS_BRANCH=main
W=/work/run
LOG=$W/run.log
P=${CRASH_PROCS:-4}
RATE=${CRASH_RATE_KIB:-1024}
KMAX=${CRASH_KILL_MAX_MS:-75000}
PLANT=${CRASH_PLANT:-}
SEED=${CRASH_SEED:?CRASH_SEED is not set}
N=${CRASH_ROUNDS:-50}
ONLY=${CRASH_ONLY:-}
KEEPR=${CRASH_KEEP:-}
SS=${SOAK_SECS:-7200}
CY=${SOAK_CYCLE_SECS:-600}
CAP=${CRASH_CAP_MIB:-512}
STOPF= # the stop file of the load (the soak only)
TAG=t0 # the setup tag (31-REVIEW IN-06), checked in each round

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
LIM_STOP_WAIT=600 # stop mode: the wait for docker kill after the kill time
LIM_LOAD_STOP=120    # soak: all load processes exit after the stop file
LIM_SOAK_UNMOUNT=120 # soak: the clean unmount after a cycle of load

die(){ echo "SETUP FAILED: $*" | tee -a $LOG; exit 2; }
bad(){ echo "SETUP FAILED: $*" >&2; exit 2; }
# A positive whole number with no leading zero.
num(){ case $1 in '' | *[!0-9]* | 0*) return 1 ;; esac; }

# RM is the run mode in the log names and the RESULT line: kill, stop or soak.
case "$CMD" in
  kill) RM=kill ;;
  stop-round | stop-final | note) RM=stop ;;
  soak) RM=soak ;;
  *) bad "usage: crash.sh kill | stop-round R | stop-final | note TEXT... | soak" ;;
esac
num "$P" || bad "CRASH_PROCS must be a positive number: $P"
num "$N" || bad "CRASH_ROUNDS must be a positive number: $N"
[ -z "$ONLY" ] || num "$ONLY" || bad "CRASH_ONLY must be a positive number: $ONLY"
[ -z "$KEEPR" ] || num "$KEEPR" || bad "CRASH_KEEP must be a positive number: $KEEPR"
[ -z "$PLANT" ] || num "$PLANT" || bad "CRASH_PLANT must be a positive number: $PLANT"
if [ $RM = soak ]; then
  num "$SS" || bad "SOAK_SECS must be a positive number: $SS"
  num "$CY" || bad "SOAK_CYCLE_SECS must be a positive number: $CY"
  num "$CAP" || bad "CRASH_CAP_MIB must be a positive number: $CAP"
  [ -z "$ONLY" ] || bad "the soak has no rounds: CRASH_ONLY is not used"
  [ -z "$PLANT" ] || bad "the soak has no plant: CRASH_PLANT is not used"
  NC=$((SS / CY)); [ $NC -ge 1 ] || NC=1
fi
# CRASH_ONLY=R runs only round R, on a fresh store.
if [ -n "$ONLY" ]; then RLIST=$ONLY; N=1; FIRST=$ONLY; LAST=$ONLY
else RLIST=$(seq 1 "$N"); FIRST=1; LAST=$N; fi
if [ "$CMD" = stop-round ]; then
  SR=${2:-}
  num "$SR" || bad "usage: crash.sh stop-round R"
  [ "$SR" -ge "$FIRST" ] && [ "$SR" -le "$LAST" ] || bad "stop-round $SR is not a round of this run ($FIRST to $LAST)"
fi

log(){ echo "$*" | tee -a $LOG; }
whole(){ head -n "$(wc -l < "$1")" "$1"; } # the lines of a file that have a line end
copy_log(){
  [ -f $LOG ] || return 0
  if [ $RM = soak ]; then cp $LOG /out/soak-$SEED.log; else cp $LOG /out/crash-$RM-$SEED.log; fi
}

# --- The build: the daemon and the tool in two calls, so that the features of
# the dev-dependencies of the tool do not reach the daemon.
build(){ # build <what> <cargo args...>: the cargo output goes to /tmp/build.log
  local what=$1; shift
  timeout 2400 cargo build -q --release --locked -p slicefs-cli "$@" >>/tmp/build.log 2>&1 && return 0
  tail -20 /tmp/build.log; echo "SETUP FAILED: build of $what"; exit 2
}
build_wait(){
  cd /src || exit 2
  build slicefs --bin slicefs
  build crash_load --example crash_load
  # On OrbStack the first FUSE mount waits until the container is 45 s old
  # (see run.sh): OrbStack holds the mounts of a new container for about
  # 40 s. Other Docker hosts (the GitHub runners) do not need the wait (#779).
  case $(uname -r) in
    *orbstack*) local w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w ;;
  esac
}

MP=; HP=; RP=; LP=()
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
# Stop whatever still runs after a bad round: the load, the ref actor (its
# process group), the daemon, the mount.
stop_all(){
  local p
  for p in ${LP[@]+"${LP[@]}"}; do kill -9 $p 2>/dev/null; done
  [ -n "$RP" ] && kill -9 -- -$RP 2>/dev/null
  [ -n "$MP" ] && kill -9 $MP 2>/dev/null
  [ -n "$HP" ] && kill $HP 2>/dev/null
  mountpoint -q $W/mnt && fusermount -uz $W/mnt 2>/dev/null
  return 0
}
# Freeze the ref actor before the kill of the daemon (review WR-02): SIGSTOP
# of its process group, then a wait until each process of the group is
# stopped (T) or a zombie (Z). A process in a system call stops only when
# the call returns, so the wait is needed. Then no command of the actor
# starts or goes on after the kill: none can find the store lock free and
# run offline on the crashed store before the copy and the remount. The
# driver never continues the group; it kills it after the load ends.
# Returns 1 when a process of the group did not stop within 2 s. Only shell
# builtins in the loop, so the kill on sight is not slowed down.
freeze_actor(){
  [ -n "$RP" ] || return 0
  kill -STOP -- -$RP 2>/dev/null
  local t f s st
  for ((t = 0; t < 200; t++)); do
    st=ok
    for f in /proc/[0-9]*/stat; do
      s=; read -r s 2>/dev/null <"$f"; [ -n "$s" ] || continue
      # The fields after the name: state, ppid, pgrp.
      set -- ${s##*) }
      [ "${3:-}" = "$RP" ] || continue
      case $1 in T | t | Z | X | x) ;; *) st=no; break ;; esac
    done
    [ $st = ok ] && return 0
    sleep 0.01
  done
  return 1
}

# --- Setup: a fresh store, one folder per process, the empty models, the
# header of the run log. run.t0 is the start of the run (epoch seconds): the
# stop mode runs in many containers, so SECONDS cannot measure the run.
MAINB=$(cat $W/main.branch 2>/dev/null) # the mounted branch (main); setup() writes it
setup(){
  local i
  rm -rf $W; mkdir -p $W/empty $W/mnt
  trap copy_log EXIT
  date +%s > $W/run.t0
  sb(){ timeout 120 $B "$@"; } # each command of the seed flow has the 120 s bound
  seed_flow sb $W/store $W/empty base main >$W/seed.out 2>&1 || die "seed: $(tail -3 $W/seed.out)"
  # The format number is in the header object (tag sys/format), not in a file:
  # `slicefs stats` prints it on the line "Store format : N".
  FMT=$(timeout 30 $B stats $W/store 2>/dev/null | sed -n 's/^Store format  *: *//p')
  case "$FMT" in 11) ;; *) echo "format: $FMT" >>$LOG; die "the store is not of format 11: $FMT" ;; esac
  mnt $W/mnt $LIM_MOUNT || die "the first mount ($(tail -3 $W/mount.log | tr '\n' ' '))"
  MP=$DPID
  WL=$(grep -m1 -o 'Workers: [0-9]* ([a-z]*)' $W/mount.log | sed 's/Workers: //; s/ //')
  for ((i = 0; i < P; i++)); do timeout -s KILL 30 mkdir $W/mnt/p$i || die "mkdir p$i"; done
  umnt $W/mnt $MP || die "the first unmount (status ${UMNT_ST:-hang})"
  MP=
  for ((i = 0; i < P; i++)); do timeout 30 $T init --model-out $W/p$i.model || die "init p$i"; done
  # The setup tag and its first target; the ref check of each round wants it.
  # The branch is main (SLICEFS_BRANCH), made by the seed flow; every
  # container of a stop run mounts it.
  MAINB=$($B --json root list $W/store | jq -r '[.refs[] | select(.kind == "branch")][0].name')
  [ -n "$MAINB" ] && [ "$MAINB" != null ] || die "no branch in the seeded store"
  echo "$MAINB" > $W/main.branch
  timeout 60 $B --json root clone $W/store "$MAINB" --kind tag --name t0 2>>$W/seed.out | jq -r .target > $W/t0.target
  grep -qE '^[0-9a-f]+$' $W/t0.target || die "the tag $TAG ($(tail -1 $W/seed.out))"
  : > $W/refs.model

  if [ $RM = soak ]; then
    log "crash-test mode=soak base_seed=$SEED soak_secs=$SS cycle_secs=$CY cycles=$NC cap_mib=$CAP procs=$P rate_kib=$RATE build=release rev=${CRASH_REV:-unknown} code=${CRASH_CODE:-unknown} dirty=${CRASH_DIRTY:-unknown}"
  else
    log "crash-test mode=$RM base_seed=$SEED rounds=$N only=${ONLY:--} procs=$P rate_kib=$RATE kill_ms=3000-$KMAX plant=${PLANT:--} build=release rev=${CRASH_REV:-unknown} code=${CRASH_CODE:-unknown} dirty=${CRASH_DIRTY:-unknown}"
  fi
  log "env kernel=$(uname -r) cpus=$(nproc) workers=${WL:-unknown} commit_interval=default gc_interval=default"
  log "format: $FMT"
  [ -n "$ONLY" ] && log "NOTE round $ONLY alone: a fresh store and empty models, so the start state differs from round $ONLY of the full run"
  return 0
}

# --- The fields of a round. RES is PASS, FAIL, HANG or VOID; WHY is the
# reason. RT0 is the start of the round (epoch seconds); N0 is the line count
# of mount.log before the load mount.
reset_vars(){
  RES=PASS; WHY=; OPS=; FSY=; MAT=; COM=; GCS=; REM=; SCRUB=; STA=; GCR=; MIB=
  REFS=; LIVE=; LIVEOP=; KM=; WANT=; RO=
  LP=(); RP=; RSEED=-; KILL=-; N0=0; RT0=$(date +%s)
}

# --- The load of round R: plan it, mount, start the P load processes. All
# modes; the soak sets STOPF, the stop file of the load. Returns 1 (RES and
# WHY set) when the round cannot start.
load_round(){
  local R=$1 i c pl rs ka
  reset_vars
  # No file of the round before may stay: keep would save it as this round's.
  rm -rf $W/crashed $W/crashed-check; rm -f $W/check.out $W/scrub.out $W/stats.out $W/gc.out $W/p*.journal $W/p*.run.out $W/p*.model.out $W/load-ended $W/round.env
  rm -f $W/refs.journal $W/refs.out $W/refs.model.out $W/refs-check.out $W/ro.out $W/freeze-failed
  pl=$(timeout 30 $T plan --base-seed $SEED --round $R --kill-max-ms $KMAX) || { RES=FAIL; WHY="plan"; return 1; }
  read -r _ rs ka km wt <<<"$pl"; RSEED=${rs#seed=}; KILL=${ka#kill_after_ms=}; KM=${km#kill=}; WANT=${wt#want=}
  N0=$(wc -l < $W/mount.log)
  mnt $W/mnt $LIM_MOUNT; c=$?; MP=$DPID
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=mount; } || { RES=FAIL; WHY="mount: the daemon exited"; }; return 1; }
  for ((i = 0; i < P; i++)); do
    cp $W/p$i.model $W/p$i.model-in
    $T run --root $W/mnt/p$i --proc $i --seed $RSEED --journal $W/p$i.journal --model-in $W/p$i.model \
      --rate-kib $RATE ${STOPF:+--stop-file $STOPF} </dev/null >$W/p$i.run.out 2>&1 & LP[i]=$!
  done
  # The ref actor (kill and stop modes, not the soak): the root and pin
  # commands through the mount. setsid gives it its own process group, so
  # kill_round can freeze and then kill it and any slicefs command that it
  # started (freeze_actor). In the stop mode it ends with the container.
  if [ $RM != soak ]; then
    setsid $T refs --bin $B --store $W/store --seed $RSEED --round $R --journal $W/refs.journal \
      --model-in $W/refs.model --main "$MAINB" --daemon-pid $MP --tag-target "$(cat $W/t0.target)" </dev/null >$W/refs.out 2>&1 & RP=$!
  fi
  return 0
}

# --- One round of the kill mode: the load and the ref actor, the freeze of
# the actor and kill -9 of the daemon at the planned time (or after it, on
# sight of a live ctl request), the kill of the actor, then the check.
kill_round(){
  local R=$1 i c t alive seen
  load_round $R || return
  log "LOAD STARTED round=$R seed=$RSEED kill_after_ms=$KILL"
  sleep "$((KILL / 1000)).$(printf '%03d' $((KILL % 1000)))"
  for ((i = 0; i < P; i++)); do
    kill -0 ${LP[i]} 2>/dev/null || { RES=FAIL; WHY="load p$i exited before the kill ($(tail -1 $W/p$i.journal))"; return; }
  done
  # Kill on sight: the server of the mount keeps <id>.running while a
  # request runs. crash_load watch prints the label of the first live
  # request of the class WANT; the reader of the pipe freezes the actor and
  # kills at once. At the limit (20 s) the kill is a time kill.
  if [ "$KM" = sight ]; then
    seen=$(timeout -s KILL 30 $T watch --ctl $W/store/ctl --want "$WANT" --limit-ms 20000 \
      | { read -r l || exit 0; freeze_actor || : >$W/freeze-failed; kill -9 $MP && echo "$l"; })
    [ -n "$seen" ] || { KM=sight-limit; log "NOTE round $R: no live $WANT request within 20 s; the kill is a time kill"; }
  fi
  # The time kill (after a sight kill, the freeze finds the group stopped).
  freeze_actor || : >$W/freeze-failed
  kill -9 $MP 2>/dev/null
  [ -f $W/freeze-failed ] && { RES=HANG; WHY=refs-freeze; return; }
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
  # The actor is frozen since before the kill: now the kill of its process
  # group, never a SIGCONT (Pitfall P4, review WR-02). Its command in flight,
  # if any, has an S record and no end. Status 137 is this kill. Any other
  # status: the actor ended before the freeze, so the daemon was gone before
  # the kill (status 3) or a command failed (status 1).
  kill -9 -- -$RP 2>/dev/null; wait $RP; c=$?
  [ $c -eq 137 ] || { [ $RES = PASS ] && { RES=FAIL; WHY="refs actor ended before the kill, status $c ($(tail -1 $W/refs.journal 2>/dev/null; tail -1 $W/refs.out))"; }; }
  RP=
  [ $RES = PASS ] || return
  # Only now, with no load process left, the lazy unmount of the dead mount.
  fusermount -uz $W/mnt 2>/dev/null; wait $MP 2>/dev/null; MP=
  check_round $R
}

# --- The check of round R after the crash, the same for both modes: the
# counts from the journals and mount.log, the copy of the crashed store, the
# remount, the check of each subtree, the clean unmount, scrub, stats and
# gc. No load process and
# no daemon of round R runs. It sets RES, WHY and the fields of the round line.
check_round(){
  local R=$1 i c t n1 names want k pm void= tot ros id
  # Stop mode: a load process ended while the container still ran.
  if [ -f $W/load-ended ]; then RES=FAIL; WHY="load $(head -1 $W/load-ended)"; return; fi
  # Only whole lines: a docker kill can cut the last record (crash_load
  # check counts a cut last record as absent, so these counts do too).
  OPS=$(for ((i = 0; i < P; i++)); do whole $W/p$i.journal | grep -c '^S '; done | paste -sd,)
  FSY=$(for ((i = 0; i < P; i++)); do whole $W/p$i.journal | awk '$1 == "F" { k = $2 } END { print k + 0 }'; done | paste -sd,)
  # VOID: a round with no real crash under load. It is applied at the end,
  # only when the round would pass, so that a FAIL is not hidden.
  case ",$FSY," in *,0,*) void="a process had no fsync reply before the kill (fsynced=$FSY)" ;; esac
  tot=$(( ${OPS//,/+} ))
  [ $tot -ge 10 ] || void="only $tot operations in all (ops=$OPS)"
  n1=$(wc -l < $W/mount.log)
  COM=$(sed -n "$((N0 + 1)),${n1}p" $W/mount.log | grep -c '\[commit-timer\] committed:')
  GCS=$(sed -n "$((N0 + 1)),${n1}p" $W/mount.log | grep -c '^gc: freed ')
  cp -a $W/store $W/crashed || { RES=FAIL; WHY="copy of the crashed store"; return; }
  # A scratch copy for the commit rule of refs-check: root log may write
  # lock files, so the kept copy `crashed` stays as the crash left it.
  cp -a $W/crashed $W/crashed-check || { RES=FAIL; WHY="copy of the crashed store"; return; }
  # live=yes: the kill came while the mount ran a ctl request; liveop= is
  # the label of that request (crash_load live).
  if compgen -G "$W/crashed/ctl/*.running" >/dev/null; then
    LIVE=yes; LIVEOP=$(timeout 30 $T live --ctl $W/crashed/ctl); LIVEOP=${LIVEOP:-unknown}
  else LIVE=no; fi
  [ -f $W/refs.journal ] && REFS="$(whole $W/refs.journal | grep -c '^D ')/$(whole $W/refs.journal | grep -c '^S ')"
  # The harness killed the old daemon itself (kill -9 or docker kill). The
  # lease of the dead daemon proves it dead (same boot, same lock file: the
  # check container has the same kernel, and the store is on the same work
  # volume), so the remount takes the branch at once with no force.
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
  umnt $W/mnt $MP; c=$?
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=unmount; } || { [ $RES = PASS ] && { RES=FAIL; WHY="unmount: daemon exit status $UMNT_ST"; }; }; return; }
  MP=
  # The ref check on the unmounted store: the journal of the actor against
  # root list, the commits against the chain of the host branch in the scratch copy
  # and the commit links of mount.log,
  # root log of every ref, the tag t0.
  timeout -s KILL $LIM_CHECK $T refs-check --bin $B --store $W/store --journal $W/refs.journal --model-in $W/refs.model \
    --model-out $W/refs.model.out --tag-name $TAG --tag-target "$(cat $W/t0.target)" --main "$MAINB" --crashed $W/crashed-check --mount-log $W/mount.log >$W/refs-check.out 2>&1; c=$?
  rm -rf $W/crashed-check
  tee -a $LOG < $W/refs-check.out
  case $c in
    0) ;;
    1) [ $RES = PASS ] && { RES=FAIL; WHY="refs-check: $(grep -m1 '^refs-check: FAIL' $W/refs-check.out)"; } ;;
    137) [ $RES = PASS ] && { RES=HANG; WHY=refs-check; } ;;
    *) [ $RES = PASS ] && { RES=FAIL; WHY="refs-check: input error (status $c: $(tail -1 $W/refs-check.out))"; } ;;
  esac
  # One tag or pin of the actor (by the round seed) mounts read-only and its
  # root lists (ro=ok); with no tag or pin of the actor, ro=-.
  RO=-
  if [ -f $W/refs.model.out ]; then
    mapfile -t ros < <(awk '$3 == "tag" || $3 == "pin" { print $1 }' $W/refs.model.out)
    if [ ${#ros[@]} -gt 0 ]; then
      id=${ros[$((16#${RSEED:0:8} % ${#ros[@]}))]}
      mnt $W/mnt $LIM_MOUNT --root "$id"; c=$?; MP=$DPID
      if [ $c -ne 0 ]; then
        RO=bad; [ $RES = PASS ] && { [ $c -eq 2 ] && { RES=HANG; WHY="read-only mount of $id"; } || { RES=FAIL; WHY="read-only mount of $id: the daemon exited ($(tail -1 $W/mount.log))"; }; }
      elif ! timeout -s KILL 60 ls -A $W/mnt >$W/ro.out 2>&1; then
        RO=bad; [ $RES = PASS ] && { RES=FAIL; WHY="read-only mount of $id: ls of its root failed ($(tail -1 $W/ro.out))"; }
      else
        umnt $W/mnt $MP; c=$?
        if [ $c -eq 0 ]; then RO=ok; MP=
        else RO=bad; [ $RES = PASS ] && { RES=FAIL; WHY="read-only mount of $id: unmount (status ${UMNT_ST:-hang})"; }; fi
      fi
      [ $RO = bad ] && return
    fi
  fi
  timeout -s KILL $LIM_SCRUB $B scrub $W/store >$W/scrub.out 2>&1; c=$?
  if [ $c -eq 137 ]; then SCRUB=hang; [ $RES = PASS ] && { RES=HANG; WHY=scrub; }
  elif [ $c -eq 0 ] && grep -q 'Status *: clean' $W/scrub.out; then SCRUB=clean
  else SCRUB=bad; [ $RES = PASS ] && { RES=FAIL; WHY="scrub status $c: $(grep -m1 'Status' $W/scrub.out)"; }; fi
  timeout -s KILL $LIM_STATS $B stats $W/store >$W/stats.out 2>&1; c=$?
  if [ $c -eq 0 ]; then STA=ok; elif [ $c -eq 137 ]; then STA=hang; [ $RES = PASS ] && { RES=HANG; WHY=stats; }; else STA=bad; [ $RES = PASS ] && { RES=FAIL; WHY="stats status $c"; }; fi
  # The GC changes the store: only on a round that passed so far, so that
  # the kept store of a bad round is the store as the check left it.
  if [ $RES = PASS ] && [ -z "$void" ]; then
    timeout -s KILL $LIM_GC $B gc $W/store >$W/gc.out 2>&1; c=$?
    if [ $c -eq 0 ]; then GCR=ok; elif [ $c -eq 137 ]; then GCR=hang; RES=HANG; WHY=gc; else GCR=bad; RES=FAIL; WHY="gc status $c: $(tail -1 $W/gc.out)"; fi
    # A round that shows a pack that does not read, or a live object that no
    # pack has, is a failure (the command says so with status 1 too).
    if grep -Eq '^gc: freed .*(damaged|missing) [1-9]' $W/gc.out; then GCR=bad; [ $RES = PASS ] && { RES=FAIL; WHY="gc: $(grep -m1 -E '(damaged|missing) [1-9]' $W/gc.out)"; }; fi
  fi
  MIB=$(du -sm $W/store | cut -f1)
  [ $RES = PASS ] && [ -n "$void" ] && { RES=VOID; WHY=$void; }
  if [ $RES = PASS ]; then
    for ((i = 0; i < P; i++)); do mv $W/p$i.model.out $W/p$i.model; done
    mv $W/refs.model.out $W/refs.model
  fi
}

# Keep the files of a failed round in /out/failed-r<R> (or /out/<name>).
keep(){ # keep R [name [what]]
  local R=$1 F=/out/${2:-failed-r$1} i
  rm -rf $F; mkdir -p $F
  [ -d $W/crashed ] && cp -a $W/crashed $F/store-crashed
  cp -a $W/store $F/store
  for ((i = 0; i < P; i++)); do
    cp $W/p$i.journal $W/p$i.model-in $W/p$i.run.out $F/ 2>/dev/null
  done
  cp $W/mount.log $W/check.out $W/scrub.out $W/stats.out $W/gc.out $W/load-ended $W/hwm.last $F/ 2>/dev/null
  cp $W/refs.journal $W/refs.model $W/refs.out $W/refs-check.out $W/t0.target $W/ro.out $F/ 2>/dev/null
  echo "kept the files of ${3:-round $R} in ${F#/out/}/"
}

# --- The round line of round R. A round that is not PASS also keeps its
# files, writes the RESULT line and ends the run with exit 1.
finish_round(){
  local R=$1 L
  [ $RES = PASS ] || stop_all
  L="round $R/$N seed=$RSEED kill_after_ms=$KILL"
  [ -n "$KM" ] && L="$L kill=$KM"
  [ -n "$KM" ] && [ "$KM" != time ] && L="$L want=$WANT"
  [ -n "$OPS" ] && L="$L ops=$OPS fsynced=$FSY"
  [ -n "$MAT" ] && L="$L matched=$MAT"
  [ -n "$REFS" ] && L="$L refs=$REFS"
  [ -n "$LIVE" ] && L="$L live=$LIVE"
  [ -n "$LIVEOP" ] && L="$L liveop=$LIVEOP"
  [ -n "$RO" ] && L="$L ro=$RO"
  [ -n "$COM" ] && L="$L commits=$COM gcs=$GCS"
  [ -n "$REM" ] && L="$L remount_s=$REM"
  [ -n "$SCRUB" ] && L="$L scrub=$SCRUB"
  [ -n "$STA" ] && L="$L stats=$STA"
  [ -n "$GCR" ] && L="$L gc=$GCR"
  [ -n "$MIB" ] && L="$L store_mib=$MIB"
  L="$L time=$(($(date +%s) - RT0))s"
  case $RES in
    PASS) log "$L result=PASS" ;;
    HANG) log "$L result=HANG step=$WHY" ;;
    *) log "$L result=$RES reason=$WHY" ;;
  esac
  if [ $RES != PASS ]; then
    keep $R | tee -a $LOG
    log "RESULT crash-$RM: FAIL round=$R reason=${RES}: $WHY"
    exit 1
  fi
}

# The stats of the last round and the RESULT line of a passing run. The
# kill mode also counts the live=yes rounds and the labels of their live
# requests, with a NOTE for each class of CLASSES (refs.rs) that no round
# killed live. A run of 10 or more rounds (not CRASH_ONLY) with no live=yes
# round fails.
end_run(){
  local nl ops c pat
  sed 's/^/stats: /' $W/stats.out | tee -a $LOG
  if [ $RM = kill ]; then
    nl=$(grep -c '^round .* live=yes' $LOG)
    ops=$(grep -o 'liveop=[a-z,-]*' $LOG | sed 's/liveop=//' | tr ',' '\n' | sort | uniq -c | awk '{ printf "%s%s=%s", s, $2, $1; s = "," }')
    log "live rounds=$nl of $N ops=${ops:--}"
    for c in commit snapshot; do
      pat=$c
      grep -qE "liveop=([a-z-]*,)*($pat)(,| |$)" $LOG || log "NOTE class $c: no live kill in this run"
    done
    if [ -z "$ONLY" ] && [ "$N" -ge 10 ] && [ "$nl" -eq 0 ]; then
      log "RESULT crash-$RM: FAIL reason=no round killed the daemon during a live request"
      exit 1
    fi
  fi
  log "RESULT crash-$RM: PASS rounds=$N time=$(($(date +%s) - $(cat $W/run.t0)))s"
  exit 0
}

# --- The stop mode passes the data of a loaded round to the next container
# in round.env on the work volume.
save_env(){
  printf 'RR=%s\nRSEED=%s\nKILL=%s\nRT0=%s\nN0=%s\n' "$1" "$RSEED" "$KILL" "$RT0" "$N0" > $W/round.env
  sync $W/round.env
}
load_env(){ # load_env R: the data of round R
  [ -f $W/round.env ] || die "no round.env: round $1 left no round data"
  reset_vars
  RR=
  . $W/round.env
  [ "$RR" = "$1" ] || die "round.env is of round ${RR:-none}, not of round $1"
}

# --- One container of the stop mode: the check of round R-1 (or the setup),
# then the load of round R until the host stops the container.
stop_round(){
  local R=$1 i c lim ended=() rended=
  build_wait
  if [ "$R" -eq "$FIRST" ]; then
    setup
  else
    trap copy_log EXIT
    load_env $((R - 1))
    check_round $((R - 1))
    finish_round $((R - 1))
  fi
  load_round $R || finish_round $R
  save_env $R
  log "LOAD STARTED round=$R seed=$RSEED kill_after_ms=$KILL"
  # Watch the load until the host stops the container. A load process that
  # ends first is a failed round: the host and the next check see it.
  lim=$((SECONDS + KILL / 1000 + LIM_STOP_WAIT))
  while [ $SECONDS -lt $lim ]; do
    for ((i = 0; i < P; i++)); do
      [ -n "${ended[i]:-}" ] && continue
      kill -0 ${LP[i]} 2>/dev/null && continue
      # A docker kill also ends this script during this sleep; then the end
      # of the load process was part of the stop, not before it.
      sleep 0.5
      wait ${LP[i]}; c=$?; ended[i]=1
      echo "p$i ended before the stop (rc=$c, last record: $(tail -1 $W/p$i.journal))" >> $W/load-ended
      sync $W/load-ended
      log "LOAD ENDED p$i rc=$c"
    done
    # The ref actor also runs until the stop.
    if [ -n "$RP" ] && [ -z "$rended" ] && ! kill -0 $RP 2>/dev/null; then
      sleep 0.5
      wait $RP; c=$?; rended=1
      echo "the ref actor ended before the stop (rc=$c, last record: $(tail -1 $W/refs.journal 2>/dev/null))" >> $W/load-ended
      sync $W/load-ended
      log "REFS ENDED rc=$c"
    fi
    sleep 0.25
  done
  log "no stop came within $((KILL / 1000 + LIM_STOP_WAIT)) s of the load start of round $R"
  stop_all
  exit 1
}

stop_final(){
  build_wait
  trap copy_log EXIT
  load_env $LAST
  check_round $LAST
  finish_round $LAST
  end_run
}

# --- The soak (CRSH-03). One container, one store, NC cycles.
# The daemon peak RSS in MiB, read as in verify-phases.sh.
hwm(){ awk '/^VmHWM:/{print int($2/1024)}' /proc/$1/status 2>/dev/null; }
ms(){ local t=${EPOCHREALTIME/[.,]/}; echo $((t / 1000)); } # epoch ms
HV=; HMAX=0

# One cycle C: mount and load, the stop file, the clean check, the clean
# unmount, VmHWM, scrub, stats. It sets RES, WHY and the fields of the cycle
# line. The models of the processes carry over from cycle to cycle.
soak_cycle(){
  local C=$1 i c t0 end alive names want void= n1 h
  CHK=; HWM=; T_STOP=; T_CHECK=; T_UNMOUNT=; T_SCRUB=; T_STATS=
  rm -f $W/stop $W/hwm.last
  STOPF=$W/stop
  load_round $C || return
  # The sampler: VmHWM only grows, and it runs until the daemon exits, so the
  # last value also covers the final commit at the unmount.
  ( while kill -0 $MP 2>/dev/null; do h=$(hwm $MP); [ -n "$h" ] && echo $h > $W/hwm.last; sleep 0.1; done ) & HP=$!
  log "LOAD STARTED cycle=$C seed=$RSEED"
  # The load of the cycle. Every process and the daemon must run until the end.
  end=$((SECONDS + CY))
  while [ $SECONDS -lt $end ]; do
    for ((i = 0; i < P; i++)); do
      kill -0 ${LP[i]} 2>/dev/null || { RES=FAIL; WHY="load p$i ended before the stop ($(tail -1 $W/p$i.journal); $(tail -1 $W/p$i.run.out))"; return; }
    done
    kill -0 $MP 2>/dev/null || { RES=FAIL; WHY="the daemon exited under load ($(tail -1 $W/mount.log))"; return; }
    sleep 1
  done
  # The clean stop: each process ends at an operation boundary with status 0.
  t0=$(ms); touch $W/stop
  for ((i = 0; i < LIM_LOAD_STOP * 4; i++)); do
    alive=0; for ((c = 0; c < P; c++)); do kill -0 ${LP[c]} 2>/dev/null && alive=1; done
    [ $alive -eq 0 ] && break; sleep 0.25
  done
  [ $alive -eq 0 ] || { RES=HANG; WHY=load-stop; return; }
  for ((i = 0; i < P; i++)); do
    wait ${LP[i]}; c=$?
    [ $c -eq 0 ] || { [ $RES = PASS ] && { RES=FAIL; WHY="load p$i exit status $c at the stop, not 0 ($(tail -1 $W/p$i.run.out))"; }; }
  done
  LP=(); T_STOP=$(($(ms) - t0))
  OPS=$(for ((i = 0; i < P; i++)); do grep -c '^S ' $W/p$i.journal; done | paste -sd,)
  [ $RES = PASS ] || return
  case ",$OPS," in *,0,*) void="a process made no operation in the cycle (ops=$OPS)" ;; esac
  # The clean check of each subtree on the live mount.
  t0=$(ms)
  mountpoint -q $W/mnt || { RES=FAIL; WHY="no mount at the end of the load"; return; }
  names=$(timeout -s KILL 60 ls -A $W/mnt | sort | paste -sd' ')
  want=$(for ((i = 0; i < P; i++)); do echo p$i; done | sort | paste -sd' ')
  [ "$names" = "$want" ] || { RES=FAIL; WHY="the mount root holds: $names"; }
  : > $W/check.out
  for ((i = 0; i < P; i++)); do
    timeout -s KILL $LIM_CHECK $T check --root $W/mnt/p$i --journal $W/p$i.journal --model-in $W/p$i.model \
      --model-out $W/p$i.model.out --mode clean >>$W/check.out 2>&1; c=$?
    case $c in
      0) ;;
      1) [ $RES = PASS ] && { RES=FAIL; WHY="check p$i"; } ;;
      137) [ $RES = PASS ] && { RES=HANG; WHY=check-p$i; } ;;
      *) [ $RES = PASS ] && { RES=FAIL; WHY="check p$i: input error (status $c)"; } ;;
    esac
  done
  tee -a $LOG < $W/check.out
  T_CHECK=$(($(ms) - t0))
  if [ $RES = PASS ]; then CHK=pass; else CHK=fail; return; fi
  # The clean unmount: the daemon exits, then the sampler ends.
  t0=$(ms)
  LIM_UNMOUNT=$LIM_SOAK_UNMOUNT umnt $W/mnt $MP; c=$?
  [ $c -eq 0 ] || { [ $c -eq 2 ] && { RES=HANG; WHY=unmount; } || { RES=FAIL; WHY="unmount: daemon exit status $UMNT_ST"; }; return; }
  MP=; T_UNMOUNT=$(($(ms) - t0))
  wait $HP; HP=
  n1=$(wc -l < $W/mount.log)
  COM=$(sed -n "$((N0 + 1)),${n1}p" $W/mount.log | grep -c '\[commit-timer\] committed:')
  GCS=$(sed -n "$((N0 + 1)),${n1}p" $W/mount.log | grep -c '^gc: freed ')
  # The memory check. An empty sample is a FAIL, not a pass.
  HWM=$(cat $W/hwm.last 2>/dev/null)
  case $HWM in
    '' | *[!0-9]*) RES=FAIL; WHY="no VmHWM sample of the daemon"; HWM=- ;;
    *) [ $HWM -le $CAP ] || { RES=FAIL; WHY="vmhwm $HWM MiB > cap $CAP MiB"; } ;;
  esac
  t0=$(ms)
  timeout -s KILL $LIM_SCRUB $B scrub $W/store >$W/scrub.out 2>&1; c=$?
  if [ $c -eq 137 ]; then SCRUB=hang; [ $RES = PASS ] && { RES=HANG; WHY=scrub; }
  elif [ $c -eq 0 ] && grep -q 'Status *: clean' $W/scrub.out; then SCRUB=clean
  else SCRUB=bad; [ $RES = PASS ] && { RES=FAIL; WHY="scrub status $c: $(grep -m1 'Status' $W/scrub.out)"; }; fi
  T_SCRUB=$(($(ms) - t0)); t0=$(ms)
  timeout -s KILL $LIM_STATS $B stats $W/store >$W/stats.out 2>&1; c=$?
  if [ $c -eq 0 ]; then STA=ok; elif [ $c -eq 137 ]; then STA=hang; [ $RES = PASS ] && { RES=HANG; WHY=stats; }; else STA=bad; [ $RES = PASS ] && { RES=FAIL; WHY="stats status $c"; }; fi
  T_STATS=$(($(ms) - t0))
  MIB=$(du -sm $W/store | cut -f1)
  [ $RES = PASS ] && [ -n "$void" ] && { RES=VOID; WHY=$void; }
  if [ $RES = PASS ]; then
    for ((i = 0; i < P; i++)); do mv $W/p$i.model.out $W/p$i.model; done
    HV=$HV${HV:+,}$HWM; [ $HWM -le $HMAX ] || HMAX=$HWM
  fi
}

# The lines of cycle C. A cycle that is not PASS also keeps its files,
# writes the RESULT line and ends the run with exit 1.
finish_cycle(){
  local C=$1 L S
  [ $RES = PASS ] || stop_all
  S="steps cycle=$C"
  [ -n "$T_STOP" ] && S="$S stop_ms=$T_STOP"
  [ -n "$T_CHECK" ] && S="$S check_ms=$T_CHECK"
  [ -n "$T_UNMOUNT" ] && S="$S unmount_ms=$T_UNMOUNT"
  [ -n "$T_SCRUB" ] && S="$S scrub_ms=$T_SCRUB"
  [ -n "$T_STATS" ] && S="$S stats_ms=$T_STATS"
  log "$S"
  L="cycle $C/$NC seed=$RSEED"
  [ -n "$OPS" ] && L="$L ops=$OPS"
  [ -n "$CHK" ] && L="$L check=$CHK"
  [ -n "$COM" ] && L="$L commits=$COM gcs=$GCS"
  [ -n "$SCRUB" ] && L="$L scrub=$SCRUB"
  [ -n "$STA" ] && L="$L stats=$STA"
  [ -n "$HWM" ] && L="$L vmhwm_mib=$HWM"
  [ -n "$MIB" ] && L="$L store_mib=$MIB"
  L="$L time=$(($(date +%s) - RT0))s"
  case $RES in
    PASS) log "$L result=PASS" ;;
    HANG) log "$L result=HANG step=$WHY" ;;
    *) log "$L result=$RES reason=$WHY" ;;
  esac
  if [ $RES != PASS ]; then
    keep $C failed-c$C "cycle $C" | tee -a $LOG
    log "RESULT soak: FAIL cycle=$C reason=${RES}: $WHY"
    exit 1
  fi
}

# The VmHWM trend, the stats of the last cycle and the RESULT line.
end_soak(){
  local a=${HV%%,*} b=${HV##*,}
  log "vmhwm cycles=$HV first=$a last=$b max=$HMAX cap=$CAP"
  # A rise of more than 10 % from the first to the last cycle is a leak sign.
  [ $((b * 10)) -gt $((a * 11)) ] && log "NOTE vmhwm rose from $a to $b MiB over $NC cycles (a leak sign; not a failure by itself)"
  sed 's/^/stats: /' $W/stats.out | tee -a $LOG
  log "RESULT soak: PASS cycles=$NC time=$(($(date +%s) - $(cat $W/run.t0)))s"
  exit 0
}

case "$CMD" in
  kill)
    build_wait
    setup
    for R in $RLIST; do
      kill_round $R
      finish_round $R
    done
    end_run ;;
  stop-round) stop_round $SR ;;
  stop-final) stop_final ;;
  soak)
    build_wait
    setup
    for ((C = 1; C <= NC; C++)); do
      soak_cycle $C
      finish_cycle $C
    done
    end_soak ;;
  note)
    shift
    mkdir -p $W
    for x in "$@"; do log "$x"; done
    [ -n "$KEEPR" ] && keep $KEEPR | tee -a $LOG
    copy_log
    exit 0 ;;
esac
