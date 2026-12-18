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
#   layouts.sh table OUT   write OUT/tables.md from the layouts JSON files in OUT (table.py)
#
# The tables have one row for each system, size, memory condition and layout (IDX-01), and for each
# system, size and shard count (IDX-02), and for each system, size, shard count, backend, batch size and
# kind (IDX-03, the runs as objects of a store). A number that is exact
# (bytes, counts) and differs between runs of one row is shown with all its values, never as a mean.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
cd "$REPO"

usage() { echo "usage: layouts.sh smoke OUT | emulator OUT | table OUT" >&2; exit 2; }

table() {
  python3 -I benchmarks/index-bench/table.py "$1" > "$1/tables.md" </dev/null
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
  table)
    table "$out"
    ;;
  *) usage ;;
esac
