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
# Env (optional): TIMEOUTS_FILE  lines `cell=seconds`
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

ALL_CELLS="chunk-macos"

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
FUSE_SPEC=fastcdc:4:8:32
cell_commands(){
  case "$1" in
    chunk-macos)
      echo "build: cargo build --release --locked -p chunk-bench -p index-bench   (in <src>, target <src>/target)"
      echo "job:   python3 maxrss.py <work>/bin/chunk-bench $FUSE_SPEC tar-1.85=<boost>/boost_1_85_0.tar tree-1.85=<boost>/x/boost_1_85_0"
      echo "cold:  the same on a copy of the input in <work>/fresh/<seq> (label fresh-dir, not a cold cache)" ;;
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
SHA_CHUNK_MACOS=-
SHA_INDEX_MACOS=-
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

ensure_build(){
  case "$1" in
    chunk-macos) build_macos "$1" ;;
  esac
}

bin_sha_of(){
  case "$1" in
    chunk-macos) echo "$SHA_CHUNK_MACOS" ;;
    *) echo "-" ;;
  esac
}

# --- the jobs. Each one writes $RD/job.out and $RD/metrics.txt and sets RUN_RC.
RD=$SCR/run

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
    python3 "$HERE/maxrss.py" "$HOST_WORK/bin/chunk-bench" "$FUSE_SPEC" "tar-1.85=$tar" "tree-1.85=$tree"
  [ -z "$fresh" ] || rm -rf "$fresh"
  { python3 "$PARSE" wrapper "$RD/job.out"; python3 "$PARSE" chunk "$RD/job.out"; } > "$RD/metrics.txt"
}

run_job(){ # run_job <cell> <cache> <seq> <attempt>
  case "$1" in
    chunk-macos) job_chunk_macos "$2" "$3" ;;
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
