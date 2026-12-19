#!/bin/bash
# ab.sh: A/B of the journal sync (#716) with two or three builds of the
# example `journal_sync_bench` (crates/storage/examples/journal_sync_bench.rs).
# The runs alternate (A, B, C, then C, B, A, ...) for each client count, so a
# busy machine hits each build the same way. Each run uses a new journal in a
# new folder on the local disk. The summary gives the median and min-max of
# each value over the runs.
#
# usage: scripts/journal-sync/ab.sh A_BIN B_BIN [ROUNDS] [OPS] [WORK_DIR] [THINK_US] [C_BIN]
#   ROUNDS    runs of each build for each client count (default 6)
#   OPS       append+sync calls of each client in a run (default 40)
#   WORK_DIR  where the journals go (default: a new temp folder)
#   THINK_US  0 (default): each client runs in a closed loop. Else each
#             client waits a random time before each op (exponential, with
#             this mean in microseconds). Use about one disk sync time.
#   C_BIN     a third build (optional)
# Output: one raw line per run on stderr, then a table on stdout.
set -euo pipefail
a=${1:?A_BIN}; b=${2:?B_BIN}; rounds=${3:-6}; ops=${4:-40}
work=${5:-$(mktemp -d)}; think=${6:-0}; c=${7:-}
sides="A B"; [ -n "$c" ] && sides="A B C"
back=$(echo "$sides" | awk '{for (i = NF; i > 0; i--) printf "%s%s", $i, (i > 1 ? " " : "")}')
mkdir -p "$work"
raw=$(mktemp)
trap 'rm -f "$raw"' EXIT
n=0
for r in $(seq 1 "$rounds"); do
  for clients in 1 4 8; do
    if [ $((r % 2)) -eq 1 ]; then order=$sides; else order=$back; fi
    for side in $order; do
      case $side in A) bin=$a ;; B) bin=$b ;; C) bin=$c ;; esac
      n=$((n + 1))
      dir="$work/run-$n"
      line=$("$bin" "$dir" "$clients" "$ops" "$think")
      rm -rf "$dir"
      echo "side=$side round=$r $line" | tee -a "$raw" >&2
    done
  done
done
python3 - "$raw" "$think" <<'PY'
import re, statistics, sys
rows = {}
for line in open(sys.argv[1]):
    kv = dict(re.findall(r"(\w+)=(\S+)", line))
    rows.setdefault((int(kv["clients"]), kv["side"]), []).append(kv)
def cell(runs, key):
    v = [float(r[key]) for r in runs]
    return f"{statistics.median(v):.1f} ({min(v):.1f}-{max(v):.1f})"
print(f"Think time (mean): {sys.argv[2]} us")
print("| Clients | Build | Runs | Syncs/s | mean ms | p50 ms | p99 ms |")
print("|---|---|---|---|---|---|---|")
for (clients, side), runs in sorted(rows.items()):
    print(f"| {clients} | {side} | {len(runs)} | {cell(runs, 'syncs_per_s')} | "
          f"{cell(runs, 'mean_ms')} | {cell(runs, 'p50_ms')} | {cell(runs, 'p99_ms')} |")
PY
