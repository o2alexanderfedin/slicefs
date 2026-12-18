#!/bin/bash
# The generator of the chunk-index layout tables (Phase 62). It runs the `layouts` mode of
# index-bench and writes the tables.
#
#   layouts.sh smoke OUT   build and run the bench: a small case of every layout into OUT/smoke-layouts.json and
#                          a small case of the shard counts 1 and 4, with the store model on mem, into OUT/smoke-shards.json, then write
#                          OUT/tables.md (a check of the whole chain; seconds, not a result)
#   layouts.sh emulator OUT  the store model on an S3 emulator (IDX-03 confirmation): make a versitygw container
#                          of its own name from the image pin of scripts/storage-s3/emulator.sh, run the shard
#                          counts with the dir backend and then with s3 at the same ids, remove the container
#                          by name, write OUT/emu-<ids>-dir.json, OUT/emu-<ids>-s3.json and OUT/tables.md.
#                          Env: IB_EMU_IDS (default 10000000), IB_EMU_SHARDS (default 1,64), IB_EMU_INRAM
#                          (default: the bench default), IB_TIMEOUT (seconds for each bench run, default 5400)
#   layouts.sh linux OUT   the result runs of IDX-01, IDX-02 and IDX-03 on Linux in Docker, through
#                          scripts/docker-linux-test/run.sh index-bench run. For each size of IB_SIZES and each round of
#                          IB_ROUNDS, three cases in this order, one at a time in the VM:
#                            <ids>-free-r<k>    free: layouts current,mapped,mapped-checked on the S = 1 index,
#                                               IDX-02 for S = 1, IDX-03 with the dir backend
#                            <ids>-capped-r<k>  the same layouts under a cgroup memory limit (OUT/<ids>.cap), with
#                                               --shards none: the cap is the memory of the layouts, and the shard stage
#                                               (a second lookup pass and a full merge) needs more than that
#                            <ids>-shards-r<k>  IDX-02 and IDX-03 for the shard counts (free)
#                          The cap of a size is computed once, from <ids>-free-r1.json: ceil((cgroup.after_passes.anon +
#                          exe_bytes + build.side_bytes / 2) / 1 MiB) MiB, and kept in OUT/<ids>.cap for round 2.
#                          Every case start is logged to OUT/run.log (commit, load, other containers). A case with a
#                          JSON is skipped; a case with an outcome and no JSON is a failure that stays recorded: the
#                          script stops there (exit 1) until the owner removes its .outcome file. A smaller size never
#                          takes the place of a failed size.
#                          Env: IB_SIZES ("10000000 100000000"), IB_ROUNDS ("1 2"), IB_LOOKUPS (50000), IB_PASSES (3),
#                          IB_BATCH (1000,100000), IB_LATENCY (0,10,40), IB_SHARDS_SMALL (16,64,256; sizes up to 10M),
#                          IB_SHARDS_LARGE (64; larger sizes), INDEX_BENCH_TIMEOUT (seconds for each case, passed on)
#   layouts.sh all OUT     linux OUT, then emulator OUT, then table OUT
#   layouts.sh table OUT   write OUT/tables.md from the layouts JSON files in OUT (table.py)
#
# The tables have one row for each system, size, memory condition and layout (IDX-01), and for each
# system, size and shard count (IDX-02), and for each system, size, shard count, backend, batch size and
# kind (IDX-03, the runs as objects of a store). A number that is exact
# (bytes, counts) and differs between runs of one row is shown with all its values, never as a mean.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
cd "$REPO"

usage() { echo "usage: layouts.sh smoke OUT | linux OUT | emulator OUT | all OUT | table OUT" >&2; exit 2; }

table() {
  python3 -I benchmarks/index-bench/table.py "$1" > "$1/tables.md" </dev/null
}

log() { printf '%s\n' "$*" >>"$out/run.log"; }

host_load() { sysctl -n vm.loadavg | tr -d '{}' | awk '{print $1","$2","$3}'; }

host_txt() {
  echo "date_utc=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "commit=$(git rev-parse HEAD) changed_tracked_files=$(git status --porcelain --untracked-files=no </dev/null | wc -l | tr -d ' ')"
  echo "macos=$(sw_vers -productVersion 2>/dev/null || echo unknown)"
  echo "cpu=$(sysctl -n machdep.cpu.brand_string 2>/dev/null) ncpu=$(sysctl -n hw.ncpu) memsize=$(sysctl -n hw.memsize)"
  docker info </dev/null 2>/dev/null | grep -E '^ *(CPUs|Total Memory|Kernel Version|Cgroup Version):' | sed 's/^ *//; s/: /=/'
  echo "IB_SIZES=${IB_SIZES:-10000000 100000000} IB_ROUNDS=${IB_ROUNDS:-1 2} IB_LOOKUPS=${IB_LOOKUPS:-50000} IB_PASSES=${IB_PASSES:-3}"
  echo "IB_BATCH=${IB_BATCH:-1000,100000} IB_LATENCY=${IB_LATENCY:-0,10,40} IB_SHARDS_SMALL=${IB_SHARDS_SMALL:-16,64,256} IB_SHARDS_LARGE=${IB_SHARDS_LARGE:-64}"
  echo "INDEX_BENCH_TIMEOUT=${INDEX_BENCH_TIMEOUT:-5400}"
}

# The cap of a size, as <n>m, computed once from the free case of round 1 and kept in OUT/<ids>.cap.
cap_of() {
  local ids=$1 f="$out/$1.cap" j="$out/$1-free-r1.json" line
  if [ ! -f "$f" ]; then
    [ -f "$j" ] || { log "STOP: $j is missing, the cap of $ids cannot be computed"; echo "layouts.sh: $j is missing, the cap of $ids cannot be computed" >&2; exit 1; }
    line=$(python3 -I -c '
import json, math, sys
v = json.load(open(sys.argv[1]))
anon = ((v.get("cgroup") or {}).get("after_passes") or {}).get("anon")
exe = v.get("exe_bytes")
side = (v.get("build") or {}).get("side_bytes")
if None in (anon, exe, side):
    sys.exit("anon=%s exe_bytes=%s side_bytes=%s: a number is missing" % (anon, exe, side))
print("%dm anon=%d exe_bytes=%d side_bytes=%d" % (math.ceil((anon + exe + side / 2) / 1048576), anon, exe, side))
' "$j" </dev/null) || { log "STOP: no cap for $ids from $j"; echo "layouts.sh: no cap for $ids from $j" >&2; exit 1; }
    echo "${line%% *}" >"$f"
    log "cap of $ids = ${line%% *} (cap rule: ceil((anon + exe_bytes + side_bytes / 2) / MiB); ${line#* })"
  fi
  tr -d '[:space:]' <"$f"
}

# run_case NAME CAP BENCH-ARGS...: one case through the Docker helper, logged; stops the script on a failure.
run_case() {
  local name=$1 cap=$2 rc=0; shift 2
  if [ -f "$out/$name.json" ]; then log "skip $name: JSON exists"; return 0; fi
  if [ -f "$out/$name.outcome" ]; then
    log "STOP $name: an outcome without JSON is in $out ($(cat "$out/$name.outcome")); remove $name.outcome to run it again"
    echo "layouts.sh: $name has an outcome and no JSON: $(cat "$out/$name.outcome")" >&2
    exit 1
  fi
  log "case=$name cap=$cap utc=$(date -u +%Y-%m-%dT%H:%M:%SZ) commit=$(git rev-parse HEAD) changed_tracked_files=$(git status --porcelain --untracked-files=no </dev/null | wc -l | tr -d ' ') host_load=$(host_load) containers=$(docker ps --format '{{.Names}}' </dev/null | paste -sd, -)"
  scripts/docker-linux-test/run.sh index-bench run "$cap" "$out" "$name" -- "$@" >"$out/$name.log" 2>&1 </dev/null || rc=$?
  if [ -f "$out/$name.outcome" ]; then log "$(cat "$out/$name.outcome")"; else log "case=$name helper_exit=$rc and no outcome line (see $name.log)"; fi
  if [ "$rc" -ne 0 ]; then
    log "STOP $name: the helper exited $rc"
    echo "layouts.sh: $name failed (exit $rc), see $out/run.log" >&2
    exit 1
  fi
}

linux() {
  local ids k shards cap
  mkdir -p "$out"; out=$(cd "$out" && pwd)
  [ -f "$out/HOST.txt" ] || host_txt >"$out/HOST.txt"
  export INDEX_BENCH_TIMEOUT=${INDEX_BENCH_TIMEOUT:-5400}
  local lookups=${IB_LOOKUPS:-50000} passes=${IB_PASSES:-3} batch=${IB_BATCH:-1000,100000} latency=${IB_LATENCY:-0,10,40}
  local layouts=current,mapped,mapped-checked
  for ids in ${IB_SIZES:-10000000 100000000}; do
    if [ "$ids" -le 10000000 ]; then shards=${IB_SHARDS_SMALL:-16,64,256}; else shards=${IB_SHARDS_LARGE:-64}; fi
    for k in ${IB_ROUNDS:-1 2}; do
      run_case "$ids-free-r$k" free layouts --ids "$ids" --lookups "$lookups" --passes "$passes" --layouts "$layouts" \
        --shards 1 --store dir --batch "$batch" --latency-ms "$latency"
      cap=$(cap_of "$ids")
      run_case "$ids-capped-r$k" "$cap" layouts --ids "$ids" --lookups "$lookups" --passes "$passes" --layouts "$layouts" --shards none
      run_case "$ids-shards-r$k" free layouts --ids "$ids" --layouts none --shards "$shards" --lookups "$lookups" --passes "$passes" \
        --store dir --batch "$batch" --latency-ms "$latency"
    done
  done
}

cmd=${1:-}; out=${2:-}
[ -n "$out" ] || usage
case "$cmd" in
  smoke)
    mkdir -p "$out"
    cargo run -q --release -p index-bench -- layouts --ids 20000 --in-ram 1024 --cache 16384 --lookups 2000 \
      --passes 2 --layouts all --json "$out/smoke-layouts.json" </dev/null
    cargo run -q --release -p index-bench -- layouts --ids 20000 --in-ram 1024 --cache 16384 --lookups 2000 \
      --passes 2 --layouts none --shards 1,4 --store mem --batch 100,1000 --json "$out/smoke-shards.json" </dev/null
    table "$out"
    ;;
  emulator)
    mkdir -p "$out"
    ids=${IB_EMU_IDS:-10000000}; shards=${IB_EMU_SHARDS:-1,64}
    # The image pin is the one of the S3 lane.
    image=$(sed -n 's/^versitygw_image=//p' scripts/storage-s3/emulator.sh)
    [ -n "$image" ] || { echo "layouts.sh: no versitygw_image in scripts/storage-s3/emulator.sh" >&2; exit 1; }
    access=storage-access-key; secret=storage-secret-key
    cargo build -q --release -p index-bench --features s3 </dev/null
    target=$(cargo metadata --format-version 1 --no-deps </dev/null | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
    bin="$target/release/index-bench"
    # A container with a name of its own, removed by that name at the end, also after a failure.
    name="slicefs-index-bench-s3-$$"
    docker create --name "$name" -p 127.0.0.1::7070 -v /data \
      -e ROOT_ACCESS_KEY="$access" -e ROOT_SECRET_KEY="$secret" \
      "$image" --port :7070 posix /data </dev/null >/dev/null
    # shellcheck disable=SC2064
    trap "docker rm -f -v $name >/dev/null" EXIT
    trap 'exit 130' INT TERM HUP
    docker start "$name" </dev/null >/dev/null
    port=$(docker port "$name" </dev/null | sed -n 's/.*127\.0\.0\.1://p' | head -n 1)
    endpoint="http://127.0.0.1:$port"
    ready=0
    for ((i = 0; i < 60; i++)); do
      if curl -s -o /dev/null --noproxy '*' --max-time 2 "$endpoint/"; then ready=1; break; fi
      sleep 0.5
    done
    [ "$ready" = 1 ] || { echo "layouts.sh: the emulator did not answer at $endpoint" >&2; exit 1; }
    ram=(); [ -z "${IB_EMU_INRAM:-}" ] || ram=(--in-ram "$IB_EMU_INRAM")
    for backend in dir s3; do
      INDEX_BENCH_S3_ENDPOINT="$endpoint" INDEX_BENCH_S3_ACCESS_KEY="$access" INDEX_BENCH_S3_SECRET_KEY="$secret" \
        timeout "${IB_TIMEOUT:-5400}" "$bin" layouts --ids "$ids" --layouts none --shards "$shards" ${ram[@]+"${ram[@]}"} \
        --store "$backend" --json "$out/emu-$ids-$backend.json" </dev/null
    done
    table "$out"
    ;;
  linux)
    linux
    ;;
  all)
    linux
    "$HERE/layouts.sh" emulator "$out"
    "$HERE/layouts.sh" table "$out"
    ;;
  table)
    table "$out"
    ;;
  *) usage ;;
esac
