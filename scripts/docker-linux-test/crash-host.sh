#!/bin/bash
# The host side of the crash and soak tests (Phase 28, CRSH-01..04).
# run.sh runs it: `run.sh crash kill|stop` and `run.sh soak`.
# It sets the seed and the code hash, and runs scripts/docker-linux-test/crash.sh
# in one named container. The store and the journals stay on the work volume
# (CRASH_WORK_VOL, default slicefs-crash-work); the run log and the files of a
# failed round go to CRASH_OUT (default <repo>/target/crash-out).
# Env: CRASH_SEED (16 hex digits; default random), CRASH_ROUNDS (default 50),
#      CRASH_ONLY (run one round R alone, on a fresh store), CRASH_PROCS
#      (default 4), CRASH_SNAP_EVERY (default 5), CRASH_RATE_KIB (default
#      1024), CRASH_KILL_MAX_MS (default 75000; smoke runs only), CRASH_PLANT
#      (test control: R plants a file that no process made in round R;
#      snap<R> changes a snapshot record in round R), CRASH_OUT,
#      CRASH_WORK_VOL.
# Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error.
# Runs on the macOS host (bash 3.2, BSD tools) and on Linux CI.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../.." && pwd)

case "${1:-}/${2:-}" in
  crash/kill) MODE=kill ;;
  *) echo "usage: $0 crash kill" >&2; exit 2 ;;
esac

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
# tool (crates, vendor, the cargo files) and both driver scripts.
CODE_PATHS="crates vendor Cargo.toml Cargo.lock scripts/docker-linux-test/crash.sh scripts/docker-linux-test/crash-host.sh"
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
NAME=slicefs-crash-$CRASH_SEED-$MODE
docker rm -f "$NAME" >/dev/null 2>&1 || true

echo "crash-host: mode=$MODE seed=$CRASH_SEED out=$CRASH_OUT container=$NAME"
# These are the options of RUN in run.sh, plus --init, the name, the work
# volume and the output folder. Change both together.
docker run --rm --init --name "$NAME" --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
  -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry \
  -v "$HERE":/dk:ro -v "${CRASH_WORK_VOL:-slicefs-crash-work}":/work -v "$CRASH_OUT":/out \
  -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e CARGO_BUILD_JOBS \
  -e CRASH_SEED -e CRASH_ROUNDS -e CRASH_ONLY -e CRASH_PROCS -e CRASH_SNAP_EVERY -e CRASH_RATE_KIB \
  -e CRASH_KILL_MAX_MS -e CRASH_PLANT -e CRASH_REV -e CRASH_CODE -e CRASH_DIRTY \
  -e SOAK_SECS -e SOAK_CYCLE_SECS -e CRASH_CAP_MIB \
  slicefs-fusetest unshare -m --propagation private bash /dk/crash.sh "$MODE" </dev/null &
PID=$!

# A stop of this script (INT, TERM, or the end) also stops the container.
stop_container() {
  if docker ps --format '{{.Names}}' | grep -qx "$NAME"; then
    docker kill "$NAME" >/dev/null 2>&1 || true
  fi
}
trap 'rc=$?; stop_container; exit $rc' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

rc=0; wait "$PID" || rc=$?
exit $rc
