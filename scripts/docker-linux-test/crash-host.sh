#!/bin/bash
# The host side of the crash and soak tests (Phase 28, CRSH-01..04).
# run.sh runs it: `run.sh crash kill|stop` and `run.sh soak`.
# It sets the seed and the code hash, and runs scripts/docker-linux-test/crash.sh
# in named containers. The store and the journals stay on the work volume
# (CRASH_WORK_VOL, default slicefs-crash-work); the run log and the files of a
# failed round go to CRASH_OUT (default <repo>/target/crash-out).
#   crash kill: one container runs all rounds (kill -9 of the daemon).
#   crash stop: one container per round, slicefs-crash-<seed>-r<R>. It checks
#   the round before and starts the load of round R. When it prints
#   `LOAD STARTED`, this script waits kill_after_ms and stops the whole
#   container with `docker kill`. A last container checks the last round.
#   The log of each round container is kept in CRASH_OUT/containers/r<R>.log.
#   soak: one container, slicefs-crash-<seed>-soak, runs all cycles.
# Env: CRASH_SEED (16 hex digits; default random), CRASH_ROUNDS (default 50),
#      CRASH_ONLY (run one round R alone, on a fresh store), CRASH_PROCS
#      (default 4), CRASH_RATE_KIB (default
#      1024), CRASH_KILL_MAX_MS (default 75000; smoke runs only), CRASH_PLANT
#      (test control: R plants a file that no process made in round R),
#      CRASH_OUT,
#      CRASH_WORK_VOL; the soak: SOAK_SECS (default 7200), SOAK_CYCLE_SECS
#      (default 600), CRASH_CAP_MIB (default 512).
# Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error.
# Runs on the macOS host (bash 3.2, BSD tools) and on Linux CI.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../.." && pwd)

case "${1:-}/${2:-}" in
  crash/kill) MODE=kill ;;
  crash/stop) MODE=stop ;;
  soak/) MODE=soak ;;
  *) echo "usage: $0 crash kill|stop | soak" >&2; exit 2 ;;
esac

# A positive whole number with no leading zero.
num(){ case $1 in '' | *[!0-9]* | 0*) return 1 ;; esac; }

docker build -q -t slicefs-fusetest "$HERE" >/dev/null

if [ -z "${CRASH_SEED:-}" ]; then
  CRASH_SEED=$(od -An -N8 -tx1 /dev/urandom | tr -d ' \n')
fi
case "$CRASH_SEED" in
  [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;;
  *) echo "CRASH_SEED must be 16 hex digits (0-9, a-f): $CRASH_SEED" >&2; exit 2 ;;
esac

# /src in the container has no usable .git in a worktree, so the host gives
# the revision and the hash of the tested code: the product and the crash_load
# tool (crates, vendor, the cargo files), both driver scripts and the seed
# helper that crash.sh sources.
CODE_PATHS="crates vendor Cargo.toml Cargo.lock scripts/docker-linux-test/crash.sh scripts/docker-linux-test/crash-host.sh scripts/docker-linux-test/seed-flow.sh"
CRASH_REV=$(git -C "$REPO" rev-parse HEAD)
# shellcheck disable=SC2086 # CODE_PATHS is a list of words
CRASH_CODE=$(git -C "$REPO" ls-tree HEAD $CODE_PATHS | git -C "$REPO" hash-object --stdin)
# shellcheck disable=SC2086
if [ -n "$(git -C "$REPO" status --porcelain -- $CODE_PATHS)" ]; then CRASH_DIRTY=yes; else CRASH_DIRTY=no; fi

CRASH_OUT=${CRASH_OUT:-$REPO/target/crash-out}
mkdir -p "$CRASH_OUT"; CRASH_OUT=$(cd "$CRASH_OUT" && pwd)
export CRASH_SEED CRASH_REV CRASH_CODE CRASH_DIRTY CRASH_OUT

# Two runs on one work volume break each other.
busy=$(docker ps --format '{{.Names}}' | grep '^slicefs-crash-' || true)
if [ -n "$busy" ]; then
  echo "a crash or soak container runs already: $busy" >&2; exit 2
fi
PFX=slicefs-crash-$CRASH_SEED

# These are the options of RUN in run.sh, plus --init, the work volume and
# the output folder. Change both together. Each container gets its name
# (slicefs-crash-<seed>-...) at its docker run.
IMG=slicefs-fusetest
# One host name for every round: the store is seeded in one container and mounted in
# the next (plan 41-29). crash.sh sets SLICEFS_BRANCH=main, so every mount writes
# the branch main that its setup made with root clone.
DOPT=(--init --hostname slicefs-crash --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined
  -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry
  -v "$HERE":/dk:ro -v "${CRASH_WORK_VOL:-slicefs-crash-work}":/work -v "$CRASH_OUT":/out
  -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e CARGO_BUILD_JOBS
  -e CRASH_SEED -e CRASH_ROUNDS -e CRASH_ONLY -e CRASH_PROCS -e CRASH_RATE_KIB
  -e CRASH_KILL_MAX_MS -e CRASH_PLANT -e CRASH_REV -e CRASH_CODE -e CRASH_DIRTY -e CRASH_KEEP
  -e SOAK_SECS -e SOAK_CYCLE_SECS -e CRASH_CAP_MIB)

# CUR is the container that runs now. A stop of this script (INT, TERM, or
# the end) kills and removes it.
CUR=
stop_cur(){
  if [ -n "$CUR" ]; then
    docker kill "$CUR" >/dev/null 2>&1 || true
    docker rm -f "$CUR" >/dev/null 2>&1 || true
    CUR=
  fi
}
trap 'rc=$?; stop_cur; exit $rc' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Run one container in the background and wait for it; its exit status is
# the exit status of this script.
run_last(){
  local rc=0
  CUR=$1; shift
  docker rm -f "$CUR" >/dev/null 2>&1 || true
  docker run --rm --name "$CUR" "${DOPT[@]}" "$IMG" "$@" </dev/null &
  wait $! || rc=$?
  CUR=
  exit $rc
}

if [ "$MODE" = kill ]; then
  echo "crash-host: mode=$MODE seed=$CRASH_SEED out=$CRASH_OUT container=$PFX-kill"
  run_last "$PFX-kill" unshare -m --propagation private bash /dk/crash.sh kill
fi
if [ "$MODE" = soak ]; then
  echo "crash-host: mode=$MODE seed=$CRASH_SEED out=$CRASH_OUT container=$PFX-soak"
  run_last "$PFX-soak" unshare -m --propagation private bash /dk/crash.sh soak
fi

# --- The stop mode.
if [ -n "${CRASH_ONLY:-}" ]; then
  num "$CRASH_ONLY" || { echo "CRASH_ONLY must be a positive number: $CRASH_ONLY" >&2; exit 2; }
  NR=1; RL=$CRASH_ONLY
else
  NR=${CRASH_ROUNDS:-50}
  num "$NR" || { echo "CRASH_ROUNDS must be a positive number: $NR" >&2; exit 2; }
  RL=$(seq 1 "$NR")
fi
CDIR=$CRASH_OUT/containers
mkdir -p "$CDIR"; rm -f "$CDIR"/r*.log

# The current round container ends: kill it if it still runs, wait for it,
# keep its log in CL and print it, remove it.
end_cur(){
  docker kill "$CUR" >/dev/null 2>&1 || true
  docker wait "$CUR" >/dev/null 2>&1 || true
  docker logs "$CUR" >"$CL" 2>&1 || true
  cat "$CL"
  docker rm -f "$CUR" >/dev/null 2>&1 || true
  CUR=
}
# note <R|""> LINE...: write the lines of a failed round to the run log
# through crash.sh note. A round number also keeps the files of that round.
note(){
  CRASH_KEEP=$1; export CRASH_KEEP; shift
  CUR=$PFX-note
  docker rm -f "$CUR" >/dev/null 2>&1 || true
  docker run --rm --name "$CUR" "${DOPT[@]}" "$IMG" bash /dk/crash.sh note "$@" </dev/null || true
  CUR=
}
# The kill time and the round seed from the LOAD STARTED line of round R in
# the container log OUT. Empty when the line is not there yet.
started(){
  KA=$(printf '%s\n' "$OUT" | sed -n "s/^LOAD STARTED round=$R seed=[0-9a-f]* kill_after_ms=\([0-9][0-9]*\)\$/\1/p")
  RS=$(printf '%s\n' "$OUT" | sed -n "s/^LOAD STARTED round=$R seed=\([0-9a-f]*\) kill_after_ms=[0-9][0-9]*\$/\1/p")
}

echo "crash-host: mode=$MODE seed=$CRASH_SEED rounds=$NR out=$CRASH_OUT containers=$PFX-r<R>"
for R in $RL; do
  CUR=$PFX-r$R; CL=$CDIR/r$R.log
  docker rm -f "$CUR" >/dev/null 2>&1 || true
  docker run -d --name "$CUR" "${DOPT[@]}" "$IMG" unshare -m --propagation private bash /dk/crash.sh stop-round "$R" </dev/null >/dev/null
  # Wait for LOAD STARTED: up to 600 polls, one per second. This covers the
  # build, the 45 s wait, the check of the round before and the load start.
  i=0
  while :; do
    OUT=$(docker logs "$CUR" 2>&1 || true); started
    [ -n "$KA" ] && break
    RUN=$(docker inspect -f '{{.State.Running}}' "$CUR" 2>/dev/null || echo gone)
    if [ "$RUN" != true ]; then
      # The line can come just before the end: read the log once more.
      OUT=$(docker logs "$CUR" 2>&1 || true); started
      [ -n "$KA" ] && break
      EC=$(docker inspect -f '{{.State.ExitCode}}' "$CUR" 2>/dev/null || echo unknown)
      end_cur
      echo "host: round $R: the container ended before LOAD STARTED (exit status $EC)"
      case $EC in
        1 | 2) exit "$EC" ;; # crash.sh wrote the RESULT or SETUP FAILED line
        *) note "" "RESULT crash-stop: FAIL round=$R reason=FAIL: the container of round $R ended with status $EC before LOAD STARTED"
           exit 1 ;;
      esac
    fi
    i=$((i + 1))
    if [ $i -ge 600 ]; then
      end_cur
      note "" "round $R/$NR seed=- kill_after_ms=- result=HANG step=load-start" "RESULT crash-stop: FAIL round=$R reason=HANG: load-start"
      exit 1
    fi
    sleep 1
  done
  sleep "$((KA / 1000)).$(printf '%03d' $((KA % 1000)))"
  # Just before the stop: the container must run, and no load process may
  # have ended.
  OUT=$(docker logs "$CUR" 2>&1 || true)
  RUN=$(docker inspect -f '{{.State.Running}}' "$CUR" 2>/dev/null || echo gone)
  WHY=$(printf '%s\n' "$OUT" | sed -n 's/^LOAD ENDED \(p[0-9]*\) rc=\([0-9]*\)$/load \1 ended before the stop (rc=\2)/p')
  WHY=${WHY%%$'\n'*}
  [ "$RUN" = true ] || WHY=${WHY:-the container ended before the stop}
  if [ -z "$WHY" ] && ! docker kill "$CUR" >/dev/null 2>&1; then WHY="the container ended before the stop"; fi
  if [ -n "$WHY" ]; then
    end_cur
    note "$R" "round $R/$NR seed=$RS kill_after_ms=$KA result=FAIL reason=$WHY" "RESULT crash-stop: FAIL round=$R reason=FAIL: $WHY"
    exit 1
  fi
  end_cur
  echo "host: round $R killed after $KA ms"
done
run_last "$PFX-final" unshare -m --propagation private bash /dk/crash.sh stop-final
