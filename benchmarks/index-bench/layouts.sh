#!/bin/bash
# The generator of the chunk-index layout tables (Phase 62). It runs the `layouts` mode of
# index-bench and writes the tables.
#
#   layouts.sh smoke OUT   build and run the bench: a small case of every layout into OUT/smoke-layouts.json and
#                          a small case of the shard counts 1 and 4, with the store model on mem, into OUT/smoke-shards.json, then write
#                          OUT/tables.md (a check of the whole chain; seconds, not a result)
#   layouts.sh table OUT   write OUT/tables.md from the layouts JSON files in OUT (table.py)
#
# The tables have one row for each system, size, memory condition and layout (IDX-01), and for each
# system, size and shard count (IDX-02), and for each system, size, shard count, backend, batch size and
# kind (IDX-03, the runs as objects of a store). A number that is exact
# (bytes, counts) and differs between runs of one row is shown with all its values, never as a mean.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
cd "$REPO"

usage() { echo "usage: layouts.sh smoke OUT | table OUT" >&2; exit 2; }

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
  table)
    table "$out"
    ;;
  *) usage ;;
esac
