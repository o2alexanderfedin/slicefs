#!/bin/bash
# The serial, resumable driver of the Phase 37 baseline (BASE-01).
# It runs the cells one at a time and writes one CSV row for each run. The
# CSV has the fixed columns of tolerance.py, then the metric columns.
#
# usage: run-all.sh [--pilot] [--dry-run] [--accept-loaded]
#                   [--only CELL[,CELL...]] [--warm N] [--cold N]
#   --pilot          warm 1, cold 1, and --accept-loaded. Pilot data is not baseline data.
#   --dry-run        print the commands of the selected cells and run nothing
#   --accept-loaded  keep a run on a loaded host (status loaded) at once. Without it,
#                    a loaded run is void and the run is repeated, up to MAX_RERUNS times.
#   --only           run only these cells
#   --warm, --cold   runs for each cache class (default: WARM_RUNS and COLD_RUNS of tolerance.py)
# Env (required): OUT         the result directory
#                 SRC         a clean detached git worktree of the product code
#                 HOST_WORK   a work directory on the host, outside the repo
#                 BOOST_DIR   the host directory with boost_1_85_0.tar and x/boost_1_85_0/
#                 C0_FILE     runs/c0.txt (c0_rev= and product_code=)
# Env (optional): SLICEFS_TARGET_VOL (default slicefs-target-p37)  the cargo target volume of the Linux cells
#                 SLICEFS_CARGO_VOL (default slicefs-cargo)    the cargo registry volume
#                 BOOST_VOL (default slicefs-boost-data)       the Boost data volume (read only in the jobs)
#                 INDEX_VOL (default slicefs-index-p37)        the index stores of the Linux index cells
#                 CRASH_WORK_VOL (default slicefs-crash-work-p37), CRASH_SEED (default 3737373737373737)
#                 TIMEOUTS_FILE  lines `cell=seconds`
#                 BOOST_WORKLOAD_FILE  a line `skip_tree=0|1` (default 0)
# Files: $OUT/<cell>.csv, $OUT/<cell>.extra, $OUT/logs/<cell>-<cache>-<seq>-a<attempt>.log.gz,
#        $OUT/logs/<cell>-build.log.gz, $OUT/machine.txt, $OUT/driver.log, $OUT/driver.pid
# Exit status: 0 every run finished; 1 a run stayed failed after MAX_RERUNS re-runs
#              (the queue goes on); 2 a setup error.
# Process control: the driver stops only its own job, by the PID that it started, and
# only the containers that it named. It never stops a process by a name pattern.
# Runs on the macOS host (bash 3.2, BSD tools).
set -euo pipefail
export LC_ALL=C
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"

HERE=$(cd "$(dirname "$0")" && pwd)         # scripts/baseline of the tree of this driver
DTREE=$(cd "$HERE/../.." && pwd)
TOL=$HERE/tolerance.py
PARSE=$HERE/parsejob.py

ALL_CELLS="chunk-macos chunk-linux index1m-macos index1m-linux index10m-macos index10m-linux crash-linux boost-linux tests-linux coverage-linux tests-macos"
IMG=slicefs-fusetest
TARGET_VOL=${SLICEFS_TARGET_VOL:-slicefs-target-p37}
CARGO_VOL=${SLICEFS_CARGO_VOL:-slicefs-cargo}
BOOST_VOL=${BOOST_VOL:-slicefs-boost-data}
INDEX_VOL=${INDEX_VOL:-slicefs-index-p37}
CRASH_WORK_VOL=${CRASH_WORK_VOL:-slicefs-crash-work-p37}
CRASH_SEED=${CRASH_SEED:-3737373737373737}

die(){ echo "run-all.sh: $*" >&2; exit 2; }
tol_const(){ sed -n "s/^$1 = \([0-9][0-9]*\).*/\1/p" "$TOL" | head -n 1; }

WARM=$(tol_const WARM_RUNS); COLD=$(tol_const COLD_RUNS); MAX_RERUNS=$(tol_const MAX_RERUNS)
[ -n "$WARM" ] && [ -n "$COLD" ] && [ -n "$MAX_RERUNS" ] || die "cannot read the constants of tolerance.py"

DRY=0; PILOT=0; ACCEPT=0; ONLY=
while [ $# -gt 0 ]; do
  case "$1" in
    --pilot) PILOT=1 ;;
    --dry-run) DRY=1 ;;
    --accept-loaded) ACCEPT=1 ;;
    --only) [ $# -ge 2 ] || die "--only needs a value"; ONLY=$2; shift ;;
    --warm) [ $# -ge 2 ] || die "--warm needs a value"; WARM=$2; shift ;;
    --cold) [ $# -ge 2 ] || die "--cold needs a value"; COLD=$2; shift ;;
    *) die "unknown option: $1" ;;
  esac
  shift
done
if [ "$PILOT" = 1 ]; then WARM=1; COLD=1; ACCEPT=1; fi
case "$WARM$COLD" in *[!0-9]* | '') die "--warm and --cold need whole numbers" ;; esac

for v in OUT SRC HOST_WORK BOOST_DIR C0_FILE; do
  eval "val=\${$v:-}"
  [ -n "$val" ] || die "the env variable $v is not set"
done
abs(){ ( cd "$1" 2>/dev/null && pwd ) || die "not a directory: $1"; }
SRC=$(abs "$SRC"); BOOST_DIR=$(abs "$BOOST_DIR")
[ -f "$C0_FILE" ] || die "C0_FILE is not a file: $C0_FILE"
C0_FILE=$(cd "$(dirname "$C0_FILE")" && pwd)/$(basename "$C0_FILE")
if [ "$DRY" = 0 ]; then
  mkdir -p "$OUT" "$HOST_WORK/bin"
  OUT=$(abs "$OUT"); HOST_WORK=$(abs "$HOST_WORK")
else
  [ -d "$OUT" ] && OUT=$(abs "$OUT")
  [ -d "$HOST_WORK" ] && HOST_WORK=$(abs "$HOST_WORK")
fi

# The cells of this run, in the order of the queue.
CELLS=
if [ -z "$ONLY" ]; then
  CELLS=$ALL_CELLS
else
  for c in $(echo "$ONLY" | tr ',' ' '); do
    case " $ALL_CELLS " in *" $c "*) ;; *) die "unknown cell: $c" ;; esac
  done
  for c in $ALL_CELLS; do
    case ",$ONLY," in *",$c,"*) CELLS="$CELLS $c" ;; esac
  done
fi

# --- the pinned source: clean, and the same product code as C0.
kv(){ sed -n "s/^$1=//p" "$2" | head -n 1; }
[ -z "$(git -C "$SRC" status --porcelain 2>/dev/null)" ] || die "SRC is not clean"
SRC_REV=$(git -C "$SRC" rev-parse HEAD)
PRODUCT=$(git -C "$SRC" ls-tree HEAD crates vendor Cargo.toml Cargo.lock | git -C "$SRC" hash-object --stdin)
C0_PRODUCT=$(kv product_code "$C0_FILE")
[ -n "$C0_PRODUCT" ] || die "C0_FILE has no product_code"
[ "$PRODUCT" = "$C0_PRODUCT" ] || die "the product code of SRC ($PRODUCT) is not the product code of C0 ($C0_PRODUCT)"

cell_job(){ echo "${1%-*}"; }
cell_place(){ echo "${1##*-}"; }

cell_timeout(){
  local t=
  if [ -n "${TIMEOUTS_FILE:-}" ] && [ -f "$TIMEOUTS_FILE" ]; then
    t=$(sed -n "s/^$1=\([0-9][0-9]*\)\$/\1/p" "$TIMEOUTS_FILE" | head -n 1)
  fi
  if [ -z "$t" ]; then
    case "$(cell_job "$1")" in
      chunk) t=900 ;;
      index1m) t=1800 ;;
      index10m) t=3600 ;;
      tests | coverage | crash) t=3600 ;;
      boost) t=7200 ;;
      *) t=3600 ;;
    esac
  fi
  echo "$t"
}

# --- the commands of each cell, as text (the dry run prints them)
CHUNK_SPEC=fastcdc:4:8:32
# The options of RUN in scripts/docker-linux-test/run.sh (a container that can mount). Change both together.
FUSE_OPTS="--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined"
TEST_CMD='cargo test -q --workspace && rm -rf /tmp/fuser && cp -r vendor/fuser /tmp/fuser && cd /tmp/fuser && cargo test -q --lib'
LINUX_BUILD_CMD='cargo build -q --release --locked -p chunk-bench -p index-bench -p slicefs-cli'
cell_commands(){
  local c=$1 n
  case "$c" in
    chunk-macos)
      echo "build: cargo build --release --locked -p chunk-bench -p index-bench   (in <src>, target <src>/target)"
      echo "job:   python3 maxrss.py <work>/bin/chunk-bench $CHUNK_SPEC tar-1.85=<boost>/boost_1_85_0.tar tree-1.85=<boost>/x/boost_1_85_0"
      echo "cold:  the same on a copy of the input in <work>/fresh/<seq> (label fresh-dir, not a cold page cache)" ;;
    chunk-linux)
      echo "build: docker run --name slicefs-baseline-build-linux -v <src>:/src:ro -v $TARGET_VOL:/target ... $LINUX_BUILD_CMD"
      echo "job:   docker run --name slicefs-baseline-chunk-linux-<cache>-<seq>-a<n> -v $TARGET_VOL:/target:ro -v $BOOST_VOL:/data:ro $IMG python3 /p37/maxrss.py /target/p37-bin/chunk-bench $CHUNK_SPEC tar-1.85=/data/boost_1_85_0.tar tree-1.85=/data/x/boost_1_85_0"
      echo "cold:  dropcaches.sh (a privileged container, no mount) right before the job" ;;
    index1m-macos | index10m-macos)
      n=1000000; [ "$c" = index10m-macos ] && n=10000000
      echo "build: as chunk-macos"
      echo "job:   python3 maxrss.py <work>/bin/index-bench run --dir <work>/index/$n --objects $n   (warm-up: the store is made again)"
      echo "cold:  the same on a new dir <work>/index-cold/$n-<seq>, removed after (label fresh-dir, not a cold page cache)" ;;
    index1m-linux | index10m-linux)
      n=1000000; [ "$c" = index10m-linux ] && n=10000000
      echo "build: as chunk-linux"
      echo "job:   docker run --name slicefs-baseline-$c-<cache>-<seq>-a<n> -v $TARGET_VOL:/target:ro -v $INDEX_VOL:/bench ...: python3 /p37/maxrss.py env LD_PRELOAD=/tmp/syncshim.so SYNCSHIM_LOG=/tmp/syncs.log /target/p37-bin/index-bench run --dir /bench/$n --objects $n"
      echo "cold:  --privileged container (no source mount), a new dir /bench/cold-$n-<seq>, index-bench run --drop-caches, dir removed after" ;;
    crash-linux)
      echo "job:   CRASH_SEED=$CRASH_SEED CRASH_ROUNDS=10 CRASH_OUT=<work>/crash-<cache>-<seq> CRASH_WORK_VOL=$CRASH_WORK_VOL python3 maxrss.py bash <tree>/scripts/docker-linux-test/run.sh crash kill"
      echo "stop:  docker kill slicefs-crash-$CRASH_SEED-kill"
      echo "cold:  dropcaches.sh right before the job" ;;
    boost-linux)
      echo "build: as chunk-linux (the slicefs binary is /target/p37-bin/slicefs)"
      echo "job:   BOOST_NAME=slicefs-baseline-boost-linux-<cache>-<seq>-a<n> BOOST_OUT=<work>/boost-<cache>-<seq> BOOST_BIN=/target/p37-bin/slicefs BOOST_SYNC_SHIM=1 BOOST_SKIP_TREE=<skip_tree> python3 maxrss.py bash <tree>/scripts/docker-linux-test/boost-docker.sh run 1_85_0"
      echo "cold:  dropcaches.sh right before the job" ;;
    tests-linux)
      echo "build: docker run --name slicefs-baseline-build-linux ... cargo test -q --workspace --locked --no-run"
      echo "job:   docker run --name slicefs-baseline-tests-linux-<cache>-<seq>-a<n> $FUSE_OPTS -v <src>:/src:ro -v $TARGET_VOL:/target ... $IMG unshare -m --propagation private python3 /p37/maxrss.py bash -c '$TEST_CMD'"
      echo "cold:  dropcaches.sh right before the job" ;;
    coverage-linux)
      echo "job:   docker run --name slicefs-baseline-coverage-linux-<cache>-<seq>-a<n> $FUSE_OPTS -e COVERAGE_FLOOR=<floor> ... $IMG unshare -m --propagation private python3 /p37/maxrss.py bash /dk/coverage.sh"
      echo "cold:  dropcaches.sh right before the job" ;;
    tests-macos)
      echo "build: cargo test --workspace --locked --no-run   (in <src>, target <src>/target)"
      echo "job:   python3 maxrss.py cargo test --workspace --locked   (in <src>)"
      echo "cold:  TMPDIR is a new empty dir <work>/tmp-<seq> (label fresh-tmp, not a cold page cache)" ;;
  esac
}

if [ "$DRY" = 1 ]; then
  for c in $CELLS; do
    echo "cell $c job=$(cell_job "$c") place=$(cell_place "$c") warm=$WARM cold=$COLD timeout_s=$(cell_timeout "$c")"
    cell_commands "$c" | sed 's/^/  /'
  done
  exit 0
fi

# --- the driver files
PIDFILE=$OUT/driver.pid
if [ -f "$PIDFILE" ]; then
  old=$(cat "$PIDFILE" 2>/dev/null || true)
  if [ -n "$old" ] && kill -0 "$old" 2>/dev/null; then die "a driver runs already (PID $old)"; fi
fi
mkdir -p "$OUT/logs"
SCR=$(mktemp -d "${TMPDIR:-/tmp}/p37-run.XXXXXX")
echo $$ > "$PIDFILE"

CUR_CONTAINER=
CUR_PID=
stop_current(){
  if [ -n "$CUR_CONTAINER" ]; then docker kill "$CUR_CONTAINER" >/dev/null 2>&1 </dev/null || true; fi
  if [ -n "$CUR_PID" ]; then kill "$CUR_PID" 2>/dev/null || true; fi
}
cleanup(){ rm -f "$PIDFILE"; rm -rf "$SCR"; }
trap 'cleanup' EXIT
trap 'stop_current; exit 130' INT
trap 'stop_current; exit 143' TERM

log(){ echo "$(date -u +%Y-%m-%dT%H:%M:%SZ) $*" >> "$OUT/driver.log"; echo "$*"; }

# --- sanitize: no home, user or host name in a kept log
sed_esc(){ printf '%s' "$1" | sed -e 's/[][\.*^$|]/\\&/g'; }
SAN=$SCR/sanitize.sed
{
  for pair in "$SRC=<src>" "$HOST_WORK=<work>" "$BOOST_DIR=<boost>" "$OUT=<out>" "$DTREE=<tree>" "$HOME=<home>"; do
    printf 's|%s|%s|g\n' "$(sed_esc "${pair%%=<*}")" "<${pair##*=<}"
  done
  echo 's|/Users/[^/[:space:]]*|<home>|g'
  echo 's|/home/[^/[:space:]]*|<home>|g'
  [ -z "${USER:-}" ] || printf 's|%s|<user>|g\n' "$(sed_esc "$USER")"
  h=$(hostname 2>/dev/null || true)
  [ -z "$h" ] || printf 's|%s|<host>|g\n' "$(sed_esc "$h")"
} > "$SAN"

keep_log(){ # keep_log <file> <name>: sanitize, compress, write to $OUT/logs
  sed -f "$SAN" "$1" | gzip -9 -n > "$OUT/logs/$2.log.gz"
}

# --- run one command with a time limit. Output goes to <file>. Sets RUN_RC.
run_limited(){
  local limit=$1 out=$2; shift 2
  rm -f "$SCR/timed-out"
  "$@" > "$out" 2>&1 < /dev/null &
  CUR_PID=$!
  local pid=$CUR_PID container=$CUR_CONTAINER
  (
    waited=0
    while [ "$waited" -lt "$limit" ] && kill -0 "$pid" 2>/dev/null; do sleep 2; waited=$((waited + 2)); done
    if kill -0 "$pid" 2>/dev/null; then
      : > "$SCR/timed-out"
      [ -z "$container" ] || docker kill "$container" >/dev/null 2>&1 </dev/null || true
      kill "$pid" 2>/dev/null || true
    fi
  ) &
  local dog=$!
  RUN_RC=0
  wait "$pid" || RUN_RC=$?
  kill "$dog" 2>/dev/null || true
  wait "$dog" 2>/dev/null || true
  CUR_PID=
  [ ! -f "$SCR/timed-out" ] || RUN_RC=124
}

# --- machine.txt, once
write_machine(){
  [ ! -f "$OUT/machine.txt" ] || return 0
  {
    echo "os_version=$(sw_vers -productVersion 2>/dev/null || uname -r)"
    echo "host_cpus=$(sysctl -n hw.ncpu 2>/dev/null || echo unknown)"
    echo "host_mem_bytes=$(sysctl -n hw.memsize 2>/dev/null || echo unknown)"
    echo "docker_server=$(docker version --format '{{.Server.Version}}' 2>/dev/null </dev/null || echo unknown)"
    echo "vm_cpus_mem=$(docker info --format '{{.NCPU}} cpus, {{.MemTotal}} bytes' 2>/dev/null </dev/null || echo unknown)"
    echo "vm_kernel=$(docker run --rm --name slicefs-baseline-probe slicefs-fusetest uname -r 2>/dev/null </dev/null || echo unknown)"
    echo "vm_rustc=$(docker run --rm --name slicefs-baseline-probe slicefs-fusetest rustc -V 2>/dev/null </dev/null || echo unknown)"
    echo "host_rustc=$(rustc -V 2>/dev/null || echo unknown)"
    echo "rustc_wrapper_set=$([ -n "${RUSTC_WRAPPER:-}" ] && echo yes || echo no)"
    echo "src_rev=$SRC_REV"
    echo "product_code=$PRODUCT"
    echo "driver_tree_rev=$(git -C "$DTREE" rev-parse HEAD)"
    echo "driver_tree_dirty=$([ -n "$(git -C "$DTREE" status --porcelain -- scripts/baseline scripts/docker-linux-test 2>/dev/null)" ] && echo yes || echo no)"
    echo "boost_tar_sha256=$(shasum -a 256 "$BOOST_DIR/boost_1_85_0.tar" | cut -d' ' -f1)"
    echo "macos_cold=fresh-dir (no sudo for purge): the first run on a new directory, not a cold page cache"
  } > "$OUT/machine.txt"
}

# --- builds (once for each driver start, before the first run that needs them)
BUILT_MACOS=
BUILT_LINUX=
BUILT_TESTS_MACOS=
BUILT_TESTS_LINUX=
BOOST_VOL_OK=
SHA_CHUNK_MACOS=-
SHA_INDEX_MACOS=-
SHA_CHUNK_LINUX=-
SHA_INDEX_LINUX=-
SHA_SLICEFS_LINUX=-

build_macos(){
  [ -z "$BUILT_MACOS" ] || return 0
  local out=$SCR/build-macos.out rc=0
  log "build macos (for $1)"
  ( cd "$SRC" && CARGO_TARGET_DIR="$SRC/target" cargo build --release --locked -p chunk-bench -p index-bench ) > "$out" 2>&1 < /dev/null || rc=$?
  keep_log "$out" "$1-build"
  [ "$rc" = 0 ] || die "the macOS build failed (see $OUT/logs/$1-build.log.gz)"
  cp "$SRC/target/release/chunk-bench" "$SRC/target/release/index-bench" "$HOST_WORK/bin/"
  SHA_CHUNK_MACOS=$(shasum -a 256 "$HOST_WORK/bin/chunk-bench" | cut -d' ' -f1)
  SHA_INDEX_MACOS=$(shasum -a 256 "$HOST_WORK/bin/index-bench" | cut -d' ' -f1)
  BUILT_MACOS=1
}

build_tests_macos(){
  [ -z "$BUILT_TESTS_MACOS" ] || return 0
  local out=$SCR/build-tests-macos.out rc=0
  log "build tests macos (for $1)"
  ( cd "$SRC" && CARGO_TARGET_DIR="$SRC/target" cargo test --workspace --locked --no-run ) > "$out" 2>&1 < /dev/null || rc=$?
  keep_log "$out" "$1-build"
  [ "$rc" = 0 ] || die "the macOS test build failed (see $OUT/logs/$1-build.log.gz)"
  BUILT_TESTS_MACOS=1
}

# A build in a named container (no FUSE). Output goes to the log of the cell.
linux_build_container(){ # linux_build_container <cell> <logname> <script>
  local out=$SCR/build-linux.out name=slicefs-baseline-build-linux
  docker image inspect "$IMG" > /dev/null 2>&1 < /dev/null || docker build -q -t "$IMG" "$DTREE/scripts/docker-linux-test" > /dev/null
  docker rm -f "$name" > /dev/null 2>&1 < /dev/null || true
  CUR_CONTAINER=$name
  run_limited 3600 "$out" docker run --rm --name "$name" \
    -v "$SRC":/src:ro -v "$TARGET_VOL":/target -v "$CARGO_VOL":/usr/local/cargo/registry \
    -e CARGO_TARGET_DIR=/target "$IMG" bash -c "$3"
  CUR_CONTAINER=
  keep_log "$out" "$2"
  [ "$RUN_RC" = 0 ] || die "the Linux build failed (see $OUT/logs/$2.log.gz)"
  LINUX_BUILD_OUT=$out
}

build_linux(){
  [ -z "$BUILT_LINUX" ] || return 0
  log "build linux (for $1)"
  linux_build_container "$1" "$1-build" "set -e; cd /src; $LINUX_BUILD_CMD; mkdir -p /target/p37-bin
for b in chunk-bench index-bench slicefs; do cp /target/release/\$b /target/p37-bin/\$b; done
cd /target/p37-bin && sha256sum chunk-bench index-bench slicefs"
  SHA_CHUNK_LINUX=$(awk '$2 == "chunk-bench" {print $1}' "$LINUX_BUILD_OUT")
  SHA_INDEX_LINUX=$(awk '$2 == "index-bench" {print $1}' "$LINUX_BUILD_OUT")
  SHA_SLICEFS_LINUX=$(awk '$2 == "slicefs" {print $1}' "$LINUX_BUILD_OUT")
  BUILT_LINUX=1
}

build_tests_linux(){
  [ -z "$BUILT_TESTS_LINUX" ] || return 0
  log "build tests linux (for $1)"
  linux_build_container "$1" "$1-build" "set -e; cd /src; cargo test -q --workspace --locked --no-run; echo ok"
  BUILT_TESTS_LINUX=1
}

# The Boost data volume: made from BOOST_DIR when it has no input yet.
ensure_boost_volume(){
  [ -z "$BOOST_VOL_OK" ] || return 0
  local out=$SCR/boostvol.out name=slicefs-baseline-boostvol
  docker rm -f "$name" > /dev/null 2>&1 < /dev/null || true
  CUR_CONTAINER=$name
  run_limited 600 "$out" docker run --rm --name "$name" -v "$BOOST_VOL":/data:ro "$IMG" \
    sh -c 'test -f /data/boost_1_85_0.tar && test -d /data/x/boost_1_85_0'
  if [ "$RUN_RC" != 0 ]; then
    log "copy the Boost input into the volume $BOOST_VOL"
    run_limited 3600 "$out" docker run --rm --name "$name" -v "$BOOST_DIR":/in:ro -v "$BOOST_VOL":/data "$IMG" \
      sh -c 'cp -a /in/boost_1_85_0.tar /data/ && mkdir -p /data/x && cp -a /in/x/boost_1_85_0 /data/x/'
    [ "$RUN_RC" = 0 ] || die "cannot fill the volume $BOOST_VOL"
  fi
  CUR_CONTAINER=
  BOOST_VOL_OK=1
}

ensure_build(){
  case "$1" in
    chunk-macos | index1m-macos | index10m-macos) build_macos "$1" ;;
    tests-macos) build_tests_macos "$1" ;;
    chunk-linux) build_linux "$1"; ensure_boost_volume ;;
    index1m-linux | index10m-linux | boost-linux) build_linux "$1" ;;
    tests-linux) build_tests_linux "$1" ;;
  esac
}

bin_sha_of(){
  case "$1" in
    chunk-macos) echo "$SHA_CHUNK_MACOS" ;;
    index1m-macos | index10m-macos) echo "$SHA_INDEX_MACOS" ;;
    chunk-linux) echo "$SHA_CHUNK_LINUX" ;;
    index1m-linux | index10m-linux) echo "$SHA_INDEX_LINUX" ;;
    boost-linux) echo "$SHA_SLICEFS_LINUX" ;;
    *) echo "-" ;;
  esac
}

# --- the jobs. Each one writes $RD/job.out and $RD/metrics.txt and sets RUN_RC.
RD=$SCR/run

wrapper_metrics(){ python3 "$PARSE" wrapper "$RD/job.out" "$@"; }

# On Linux a cold run follows a drop of the page cache of the whole VM.
linux_cold(){ # linux_cold <cache>   returns 1 when the drop failed
  [ "$1" = cold ] || return 0
  if ! bash "$HERE/dropcaches.sh" >> "$RD/job.out" 2>&1 < /dev/null; then RUN_RC=1; return 1; fi
  return 0
}

dk_name(){ echo "slicefs-baseline-$1-$2-$3-a$4"; } # cell cache seq attempt

# Start a named container under the time limit. Output goes to $RD/job.out.
docker_job(){ # docker_job <cell> <name> <docker run options and command...>
  local cell=$1 name=$2; shift 2
  docker rm -f "$name" > /dev/null 2>&1 < /dev/null || true
  CUR_CONTAINER=$name
  run_limited "$(cell_timeout "$cell")" "$RD/job.out.part" docker run --rm --name "$name" "$@"
  cat "$RD/job.out.part" >> "$RD/job.out"; rm -f "$RD/job.out.part"
  CUR_CONTAINER=
}

job_chunk_macos(){ # job_chunk_macos <cache> <seq>
  local cache=$1 seq=$2 tar=$BOOST_DIR/boost_1_85_0.tar tree=$BOOST_DIR/x/boost_1_85_0 fresh=
  if [ "$cache" = cold ]; then
    fresh=$HOST_WORK/fresh/$seq
    rm -rf "$fresh"; mkdir -p "$fresh"
    cp "$tar" "$fresh/boost_1_85_0.tar"
    cp -R "$tree" "$fresh/tree"
    tar=$fresh/boost_1_85_0.tar; tree=$fresh/tree
  fi
  run_limited "$(cell_timeout chunk-macos)" "$RD/job.out" \
    python3 "$HERE/maxrss.py" "$HOST_WORK/bin/chunk-bench" "$CHUNK_SPEC" "tar-1.85=$tar" "tree-1.85=$tree"
  [ -z "$fresh" ] || rm -rf "$fresh"
  { wrapper_metrics; python3 "$PARSE" chunk "$RD/job.out"; } > "$RD/metrics.txt"
}

job_chunk_linux(){ # job_chunk_linux <cache> <seq> <attempt>
  local name; name=$(dk_name chunk-linux "$1" "$2" "$3")
  linux_cold "$1" || return 0
  docker_job chunk-linux "$name" -v "$HERE":/p37:ro -v "$TARGET_VOL":/target:ro -v "$BOOST_VOL":/data:ro "$IMG" \
    python3 /p37/maxrss.py /target/p37-bin/chunk-bench "$CHUNK_SPEC" tar-1.85=/data/boost_1_85_0.tar tree-1.85=/data/x/boost_1_85_0
  { wrapper_metrics; python3 "$PARSE" chunk "$RD/job.out"; } > "$RD/metrics.txt"
}

index_objects(){ case "$1" in index1m-*) echo 1000000 ;; index10m-*) echo 10000000 ;; esac; }

job_index_macos(){ # job_index_macos <cell> <cache> <seq>
  local cell=$1 cache=$2 seq=$3 n dir
  n=$(index_objects "$cell")
  dir=$HOST_WORK/index/$n
  [ "$cache" != warmup ] || rm -rf "$dir"
  if [ "$cache" = cold ]; then dir=$HOST_WORK/index-cold/$n-$seq; rm -rf "$dir"; mkdir -p "$(dirname "$dir")"; fi
  run_limited "$(cell_timeout "$cell")" "$RD/job.out" \
    python3 "$HERE/maxrss.py" "$HOST_WORK/bin/index-bench" run --dir "$dir" --objects "$n"
  [ "$cache" != cold ] || rm -rf "$dir"
  { wrapper_metrics; python3 "$PARSE" index "$RD/job.out"; } > "$RD/metrics.txt"
}

# The shell text that a Linux index container runs. Arguments: dir, objects,
# 1 when the store is made again, extra index-bench flags, 1 when the dir is
# removed after. The shim is built first, outside the wrapper; only the bench
# gets LD_PRELOAD.
LINUX_INDEX_SCRIPT='set -u
gcc -O2 -shared -fPIC -o /tmp/syncshim.so /p37/syncshim.c -ldl || { echo "shim build failed"; exit 97; }
[ "$3" != 1 ] || rm -rf "$1"
: > /tmp/syncs.log
python3 /p37/maxrss.py env LD_PRELOAD=/tmp/syncshim.so SYNCSHIM_LOG=/tmp/syncs.log /target/p37-bin/index-bench run --dir "$1" --objects "$2" $4
rc=$?
sort /tmp/syncs.log | uniq -c | awk "{print \"SYNC\", \$2, \$3, \$1}"
[ "$5" != 1 ] || rm -rf "$1"
exit $rc'

job_index_linux(){ # job_index_linux <cell> <cache> <seq> <attempt>
  local cell=$1 cache=$2 seq=$3 n name
  n=$(index_objects "$cell")
  name=$(dk_name "$cell" "$cache" "$seq" "$4")
  if [ "$cache" = cold ]; then
    # Cold: a privileged container, no source mount, a new dir, the drop inside index-bench.
    docker_job "$cell" "$name" --privileged -v "$HERE":/p37:ro -v "$TARGET_VOL":/target:ro -v "$INDEX_VOL":/bench "$IMG" \
      bash -c "$LINUX_INDEX_SCRIPT" _ "/bench/cold-$n-$seq" "$n" 1 --drop-caches 1
  else
    local fresh=0; [ "$cache" != warmup ] || fresh=1
    docker_job "$cell" "$name" -v "$HERE":/p37:ro -v "$TARGET_VOL":/target:ro -v "$INDEX_VOL":/bench "$IMG" \
      bash -c "$LINUX_INDEX_SCRIPT" _ "/bench/$n" "$n" "$fresh" "" 0
  fi
  { wrapper_metrics; python3 "$PARSE" index "$RD/job.out"; python3 "$PARSE" syncs "$RD/job.out"; } > "$RD/metrics.txt"
}

job_tests_macos(){ # job_tests_macos <cache> <seq>
  local cache=$1 seq=$2 tmp= deps
  if [ "$cache" = cold ]; then tmp=$HOST_WORK/tmp-$seq; rm -rf "$tmp"; mkdir -p "$tmp"; fi
  deps=$(ls "$SRC/target/debug/deps" 2> /dev/null | wc -l | tr -d ' ')
  run_limited "$(cell_timeout tests-macos)" "$RD/job.out" \
    bash -c 'cd "$1" && shift && exec "$@"' _ "$SRC" env CARGO_TARGET_DIR="$SRC/target" ${tmp:+"TMPDIR=$tmp"} \
    python3 "$HERE/maxrss.py" cargo test --workspace --locked
  [ -z "$tmp" ] || rm -rf "$tmp"
  { wrapper_metrics; python3 "$PARSE" tests "$RD/job.out"; echo "deps_entries_info=$deps"; } > "$RD/metrics.txt"
}

# The options of RUN in run.sh, with the source of the pinned tree.
fuse_container(){ # fuse_container <cell> <name> <command...>
  local cell=$1 name=$2; shift 2
  # shellcheck disable=SC2086 # FUSE_OPTS is a list of words
  docker_job "$cell" "$name" $FUSE_OPTS -v "$SRC":/src:ro -v "$TARGET_VOL":/target -v "$CARGO_VOL":/usr/local/cargo/registry \
    -v "$SRC/scripts/docker-linux-test":/dk:ro -v "$HERE":/p37:ro -e CARGO_TARGET_DIR=/target "$@"
}

job_tests_linux(){ # job_tests_linux <cache> <seq> <attempt>
  linux_cold "$1" || return 0
  fuse_container tests-linux "$(dk_name tests-linux "$1" "$2" "$3")" "$IMG" unshare -m --propagation private \
    python3 /p37/maxrss.py bash -c "$TEST_CMD"
  { wrapper_metrics; python3 "$PARSE" tests "$RD/job.out"; } > "$RD/metrics.txt"
}

coverage_floor(){
  local f
  f=$(grep -v '^#' "$SRC/scripts/safety/coverage-floor.txt" 2> /dev/null | head -n 1 | tr -d ' ')
  echo "${f:-95.00}"
}

job_coverage_linux(){ # job_coverage_linux <cache> <seq> <attempt>
  linux_cold "$1" || return 0
  fuse_container coverage-linux "$(dk_name coverage-linux "$1" "$2" "$3")" -e "COVERAGE_FLOOR=$(coverage_floor)" "$IMG" \
    unshare -m --propagation private python3 /p37/maxrss.py bash /dk/coverage.sh
  { wrapper_metrics; python3 "$PARSE" coverage "$RD/job.out"; } > "$RD/metrics.txt"
}

job_crash_linux(){ # job_crash_linux <cache> <seq>
  local out=$HOST_WORK/crash-$1-$2
  linux_cold "$1" || return 0
  rm -rf "$out"; mkdir -p "$out"
  CUR_CONTAINER=slicefs-crash-$CRASH_SEED-kill
  run_limited "$(cell_timeout crash-linux)" "$RD/job.out.part" \
    env CRASH_SEED="$CRASH_SEED" CRASH_ROUNDS=10 CRASH_OUT="$out" CRASH_WORK_VOL="$CRASH_WORK_VOL" SLICEFS_TARGET_VOL="$TARGET_VOL" \
    python3 "$HERE/maxrss.py" bash "$DTREE/scripts/docker-linux-test/run.sh" crash kill
  cat "$RD/job.out.part" >> "$RD/job.out"; rm -f "$RD/job.out.part"
  CUR_CONTAINER=
  [ "$RUN_RC" = 0 ] && rm -rf "$out"
  # The wrapper numbers are those of the docker client, so only the wall time is kept.
  { wrapper_metrics wall_s; python3 "$PARSE" crash "$RD/job.out"; } > "$RD/metrics.txt"
}

job_boost_linux(){ # job_boost_linux <cache> <seq> <attempt>
  local out=$HOST_WORK/boost-$1-$2 name skip=0
  name=$(dk_name boost-linux "$1" "$2" "$3")
  if [ -n "${BOOST_WORKLOAD_FILE:-}" ] && [ -f "$BOOST_WORKLOAD_FILE" ]; then
    skip=$(kv skip_tree "$BOOST_WORKLOAD_FILE"); skip=${skip:-0}
  fi
  linux_cold "$1" || return 0
  rm -rf "$out"; mkdir -p "$out"
  CUR_CONTAINER=$name
  run_limited "$(cell_timeout boost-linux)" "$RD/job.out.part" \
    env BOOST_NAME="$name" BOOST_OUT="$out" BOOST_BIN=/target/p37-bin/slicefs BOOST_SYNC_SHIM=1 BOOST_SKIP_TREE="$skip" \
    BOOST_VOL="$BOOST_VOL" SLICEFS_TARGET_VOL="$TARGET_VOL" SLICEFS_CARGO_VOL="$CARGO_VOL" \
    python3 "$HERE/maxrss.py" bash "$DTREE/scripts/docker-linux-test/boost-docker.sh" run 1_85_0
  cat "$RD/job.out.part" >> "$RD/job.out"; rm -f "$RD/job.out.part"
  CUR_CONTAINER=
  { wrapper_metrics wall_s; [ ! -f "$out/metrics.txt" ] || cat "$out/metrics.txt"; python3 "$PARSE" syncs "$out/syncs.log"; } > "$RD/metrics.txt"
  [ -f "$out/metrics.txt" ] && { echo "== boost metrics.txt"; cat "$out/metrics.txt"; } >> "$RD/job.out"
  rm -rf "$out"
}

run_job(){ # run_job <cell> <cache> <seq> <attempt>
  case "$1" in
    chunk-macos) job_chunk_macos "$2" "$3" ;;
    chunk-linux) job_chunk_linux "$2" "$3" "$4" ;;
    index1m-macos | index10m-macos) job_index_macos "$1" "$2" "$3" ;;
    index1m-linux | index10m-linux) job_index_linux "$1" "$2" "$3" "$4" ;;
    tests-macos) job_tests_macos "$2" "$3" ;;
    tests-linux) job_tests_linux "$2" "$3" "$4" ;;
    coverage-linux) job_coverage_linux "$2" "$3" "$4" ;;
    crash-linux) job_crash_linux "$2" "$3" ;;
    boost-linux) job_boost_linux "$2" "$3" "$4" ;;
    *) die "no job for the cell $1" ;;
  esac
}

# --- one run: host state, the job, host state, one CSV row. Sets ROW_STATUS.
hs_get(){ sed -n "s/^$2=//p" "$1" | head -n 1; }
state_ok(){ # state_ok <hoststate file>
  local h v f
  h=$(hs_get "$1" host_load1); v=$(hs_get "$1" vm_load1); f=$(hs_get "$1" foreign)
  case "$v" in -*) return 1 ;; esac
  python3 "$TOL" host-ok --host-load1 "${h:--1}" --vm-load1 "$v" --foreign "${f:-0}" > /dev/null 2>&1 < /dev/null
}

ROW_STATUS=
do_run(){ # do_run <cell> <cache> <seq> <attempt> <final>   (final=1: the last attempt allowed)
  local cell=$1 cache=$2 seq=$3 attempt=$4 final=$5
  local job place started status raw logname rc
  job=$(cell_job "$cell"); place=$(cell_place "$cell")
  ensure_build "$cell"
  rm -rf "$RD"; mkdir -p "$RD"; : > "$RD/job.out"; : > "$RD/metrics.txt"
  bash "$HERE/hoststate.sh" "$HOST_WORK" > "$RD/hs-before" 2>/dev/null < /dev/null || true
  started=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  CUR_CONTAINER=
  RUN_RC=0
  run_job "$cell" "$cache" "$seq" "$attempt"
  rc=$RUN_RC
  CUR_CONTAINER=
  bash "$HERE/hoststate.sh" "$HOST_WORK" > "$RD/hs-after" 2>/dev/null < /dev/null || true
  if [ "$rc" != 0 ]; then raw=fail
  elif state_ok "$RD/hs-before" && state_ok "$RD/hs-after"; then raw=ok
  else raw=loaded; fi
  status=$raw
  if [ "$raw" = loaded ] && [ "$ACCEPT" = 0 ] && [ "$final" = 0 ]; then status=void; fi
  logname=$cell-$cache-$seq-a$attempt
  { echo "== host state before"; cat "$RD/hs-before"; echo "== job output"; cat "$RD/job.out"; echo "== host state after"; cat "$RD/hs-after"; } > "$RD/log.txt"
  keep_log "$RD/log.txt" "$logname"
  python3 "$PARSE" row --csv "$OUT/$cell.csv" --extra "$OUT/$cell.extra" --cache "$cache" --seq "$seq" --attempt "$attempt" \
    --metrics "$RD/metrics.txt" --fixed "$job,$place,$cache,$seq,$attempt,$started,$SRC_REV,$PRODUCT,$(bin_sha_of "$cell"),$(hs_get "$RD/hs-before" host_load1),$(hs_get "$RD/hs-after" host_load1),$(hs_get "$RD/hs-before" vm_load1),$(hs_get "$RD/hs-after" vm_load1),$(hs_get "$RD/hs-before" foreign),$(hs_get "$RD/hs-after" foreign),$status,$rc,logs/$logname.log.gz"
  log "run $cell $cache seq=$seq attempt=$attempt status=$status rc=$rc"
  ROW_STATUS=$status
}

ANY_FAIL=0
run_seq(){ # run_seq <cell> <cache> <seq>
  local cell=$1 cache=$2 seq=$3 last attempt=1 final
  last=$(python3 "$PARSE" last "$OUT/$cell.csv" "$cache" "$seq")
  if [ -n "$last" ]; then
    set -- $last
    case "$2" in ok | loaded) return 0 ;; esac
    if [ "$1" -gt "$MAX_RERUNS" ]; then ANY_FAIL=1; return 0; fi
    attempt=$(($1 + 1))
  fi
  while :; do
    final=0
    [ "$attempt" -gt "$MAX_RERUNS" ] && final=1
    do_run "$cell" "$cache" "$seq" "$attempt" "$final"
    case "$ROW_STATUS" in
      ok | loaded) return 0 ;;
    esac
    if [ "$final" = 1 ]; then ANY_FAIL=1; return 0; fi
    attempt=$((attempt + 1))
  done
}

write_machine
for cell in $CELLS; do
  log "cell $cell: warm-up, $WARM warm, $COLD cold"
  run_seq "$cell" warmup 0
  s=1; while [ "$s" -le "$WARM" ]; do run_seq "$cell" warm "$s"; s=$((s + 1)); done
  s=1; while [ "$s" -le "$COLD" ]; do run_seq "$cell" cold "$s"; s=$((s + 1)); done
done
[ "$ANY_FAIL" = 0 ] || { log "a run stayed failed after $MAX_RERUNS re-runs"; exit 1; }
log "done"
