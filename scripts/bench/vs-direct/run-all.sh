#!/bin/bash
# run-all.sh: the whole SliceFS-against-direct-disk benchmark, then the tables.
# 1. run-linux.sh (Linux FUSE in the test container, through run.sh cold-read):
#    the data sets, the timing rows, strace and perf.
# 2. run-macos.sh (FSKit through FUSE-T on this host): the same data sets,
#    the timing rows, `sample`.
# 3. make-tables.py writes <raw>/tables.md; make-report.py writes the whole
#    report docs/research/slicefs-vs-direct-disk.md from the raw output.
# The two platforms run one after the other, never at the same time.
#
# usage: scripts/bench/vs-direct/run-all.sh [--quick] [--rounds N] [--keep-volume]
#   --quick        1 round, 32 MiB files, 300 small files (a fast check of the
#                  scripts; raw output in raw-quick, the report is not changed)
#   --rounds N     rounds of timing rows on both platforms (default 4)
#   --keep-volume  keep the cargo target volume of the Linux part
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../../.." && pwd)
usage() { sed -n '2,16p' "$0"; }
QUICK=(); ROUNDS=(); KEEP=()
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --quick) QUICK=(--quick) ;;
    --rounds) ROUNDS=(--rounds "${2:?}"); shift ;;
    --keep-volume) KEEP=(--keep-volume) ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
RAW="$REPO/research_notes/SliceFS vs direct disk/raw"; [ ${#QUICK[@]} = 1 ] && RAW="$RAW-quick"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
"$HERE/run-linux.sh" ${QUICK[@]+"${QUICK[@]}"} ${ROUNDS[@]+"${ROUNDS[@]}"} ${KEEP[@]+"${KEEP[@]}"} --work "$WORK" --raw "$RAW"
"$HERE/run-macos.sh" ${QUICK[@]+"${QUICK[@]}"} ${ROUNDS[@]+"${ROUNDS[@]}"} --data "$WORK/data" --raw "$RAW"
python3 -I "$HERE/make-tables.py" "$RAW"
if [ ${#QUICK[@]} = 0 ]; then
  # Step 2 of "How to reproduce": the whole report, from the raw output only.
  python3 -I "$HERE/make-report.py" "$RAW"
fi
echo "tables: $RAW/tables.md"
