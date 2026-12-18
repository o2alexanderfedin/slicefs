#!/bin/bash
# The layouts mode of index-bench on Linux in Docker (Phase 62, plan 62-03, IDX-01).
# Linux numbers only: the work runs in Docker (OrbStack), never on the macOS host.
#
#   index-bench.sh test
#       run `cargo test -p index-bench` in the build container (the Linux code paths: /proc and
#       cgroup counters, mincore). The exit code of the helper is the exit code of cargo.
#   index-bench.sh run <free|CAP> OUT NAME -- layouts <bench args>
#       build the release bench, then run one case in a container of its own. CAP is a memory
#       limit with no swap (digits, with an optional m or g, as the docker flag), or `free` for
#       no limit. The bench gets --work and --json added. Output files:
#         OUT/NAME.json      the JSON of the bench (its cgroup.memory_max shows the limit)
#         OUT/NAME.outcome   one line: INDEX-BENCH name= cap= cap_bytes= exit= oom_killed= seconds=
#                            load_before= load_after=
#       Exit 0 only when the bench exit is 0 and the JSON exists. A timeout (exit 124) or an OOM
#       kill is written to the outcome line as it is, and the helper exits 1.
#
# Env: INDEX_BENCH_TIMEOUT  seconds for the bench in the container (default 5400)
#      SLICEFS_TARGET_VOL   the cargo target volume (default slicefs-target)
#      SLICEFS_CARGO_VOL    the cargo registry volume (default slicefs-cargo)
#      CARGO_BUILD_JOBS     passed to cargo when set
# The helper refuses to start when another slicefs-index-bench-* container runs, so that two
# measurements never share the VM. It removes the containers and the volume that it made, by exact
# name. By hand, not in CI.
set -uo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)

usage() {
  echo "usage: $0 test" >&2
  echo "       $0 run <free|CAP> OUT NAME -- layouts <bench args>" >&2
  echo "  CAP: digits with an optional m or g (for example 64m); NAME: letters, digits, . _ -" >&2
  exit 2
}

MODE=${1:-}
case "$MODE" in
  test) [ $# -eq 1 ] || usage ;;
  run)
    [ $# -ge 6 ] || usage
    CAP=$2; OUT=$3; NAME=$4
    [ "$5" = -- ] || usage
    shift 5
    ARGS=("$@")
    [ "${ARGS[0]}" = layouts ] || usage
    [[ "$NAME" =~ ^[A-Za-z0-9._-]+$ ]] || usage
    [ "$CAP" = free ] || [[ "$CAP" =~ ^[0-9]+[mg]?$ ]] || usage
    # --work and --json belong to the helper.
    for a in "${ARGS[@]}"; do
      case "$a" in --work|--json) echo "$0: $a is set by the helper" >&2; exit 2 ;; esac
    done
    mkdir -p "$OUT" || usage
    OUT=$(cd "$OUT" && pwd)
    ;;
  *) usage ;;
esac

# Two measurements must not share the VM.
BUSY=$(docker ps --filter 'name=^slicefs-index-bench-' --format '{{.Names}}' </dev/null) || { echo "docker does not answer" >&2; exit 1; }
if [ -n "$BUSY" ]; then
  echo "another index-bench container runs: $BUSY" >&2
  exit 2
fi

B=slicefs-index-bench-$$-build
R=slicefs-index-bench-$$-run
WV=slicefs-index-bench-work-$$
cleanup() {
  local rc=$?
  docker rm -f -v "$B" "$R" </dev/null >/dev/null 2>&1 || true
  docker volume rm "$WV" </dev/null >/dev/null 2>&1 || true
  exit $rc
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

outcome() { # outcome <line>: write it to OUT/NAME.outcome (run only) and print it
  [ "$MODE" = run ] && printf '%s\n' "$1" >"$OUT/$NAME.outcome"
  printf '%s\n' "$1"
}
host_load() {
  if [ -r /proc/loadavg ]; then cut -d' ' -f1-3 /proc/loadavg
  else sysctl -n vm.loadavg | tr -d '{}' | awk '{print $1","$2","$3}'
  fi
}

docker build -q -t slicefs-fusetest "$HERE" >/dev/null </dev/null || { echo "image build failed" >&2; [ "$MODE" = run ] && outcome "INDEX-BENCH name=$NAME cap=$CAP step=image exit=1"; exit 1; }
docker volume create "${SLICEFS_TARGET_VOL:-slicefs-target}" >/dev/null </dev/null
docker volume create "${SLICEFS_CARGO_VOL:-slicefs-cargo}" >/dev/null </dev/null

# The build container never has a memory limit. Limits go inside the container (timeout), because
# a limit on the host stops only the docker client.
BUILD_RUN=(docker run --rm --name "$B" -v "$REPO":/src:ro -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target
  -v "${SLICEFS_CARGO_VOL:-slicefs-cargo}":/usr/local/cargo/registry -e CARGO_TARGET_DIR=/target -e CARGO_INCREMENTAL -e CARGO_BUILD_JOBS
  -w /src slicefs-fusetest)

if [ "$MODE" = test ]; then
  "${BUILD_RUN[@]}" bash -c 'rustc -V && timeout 2400 cargo test -q --locked -p index-bench' </dev/null
  exit $?
fi

rm -f "$OUT/$NAME.json" "$OUT/$NAME.outcome"
"${BUILD_RUN[@]}" bash -c 'timeout 2400 cargo build -q --locked --release -p index-bench' </dev/null || {
  outcome "INDEX-BENCH name=$NAME cap=$CAP step=build exit=1"
  exit 1
}

# The cap as bytes, for the outcome line.
CAPB=0
case "$CAP" in
  free) CAPB=0 ;;
  *g) CAPB=$(( ${CAP%g} * 1073741824 )) ;;
  *m) CAPB=$(( ${CAP%m} * 1048576 )) ;;
  *) CAPB=$CAP ;;
esac
LIMIT=()
# memory and memory-swap with the same value: no swap, so the cgroup v2 limit covers the heap and
# the file pages of the run files.
[ "$CAP" = free ] || LIMIT=(--memory "$CAP" --memory-swap "$CAP")

docker volume create "$WV" >/dev/null </dev/null || { echo "volume create failed" >&2; exit 1; }
LOAD0=$(host_load)
T0=$(date +%s)
# No --rm: the state of the container is read after the end.
docker run --name "$R" ${LIMIT[@]+"${LIMIT[@]}"} -v "${SLICEFS_TARGET_VOL:-slicefs-target}":/target:ro -v "$WV":/work -v "$OUT":/out \
  slicefs-fusetest timeout "${INDEX_BENCH_TIMEOUT:-5400}" /target/release/index-bench "${ARGS[@]}" --work /work/run --json "/out/$NAME.json" </dev/null
RC=$?
T1=$(date +%s)
LOAD1=$(host_load)
OOM=$(docker inspect -f '{{.State.OOMKilled}}' "$R" </dev/null 2>/dev/null || echo unknown)
LINE="INDEX-BENCH name=$NAME cap=$CAP cap_bytes=$CAPB exit=$RC oom_killed=$OOM seconds=$((T1 - T0)) load_before=$LOAD0 load_after=$LOAD1"
outcome "$LINE"
[ "$RC" -eq 0 ] && [ "$OOM" = false ] && [ -f "$OUT/$NAME.json" ] && exit 0
exit 1
