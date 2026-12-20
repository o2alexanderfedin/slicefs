#!/bin/bash
# Interleaved A/B of a first commit through the chunk store API (BOPEN-05,
# Phase 57): chunk profile 256/1024/4096 against 4/8/32, on a backend that
# really waits a fixed time for each request, with one putting thread and with
# several. One JSON file for each run, then one table with medians and
# [min-max]. By hand only, never in cargo test. Runs on macOS and Linux.
#
# usage: ab.sh smoke OUT      small run (16 MiB, 2 rounds, 5 ms, jobs 1, both profiles)
#        ab.sh run OUT        the full run
#        ab.sh table OUT      write OUT/table.md from the JSON files of OUT
# env:   AB_BYTES        total bytes of a run (default 1073741824)
#        AB_ROUNDS       rounds (default 3)
#        AB_DELAYS       ms of wait for each request (default "0 40")
#        AB_JOBS         putting threads, one file each (default "1 4")
#        AB_PROFILES     profiles MIN/AVG/MAX in KiB (default "4/8/32 256/1024/4096");
#                        a profile whose MAX is 16384 (16 MiB chunks) is refused
#        AB_LARGE_SLOTS  values of Tuning::large_seals_in_flight (the slot override), each run
#                        with each (default empty: the default of the build, no flag: slots from
#                        the 32 MiB budget of Tuning::large_seal_bytes_in_flight)
#        AB_BACKGROUND   values of Tuning::background_uploads, "on" and/or "off", each run
#                        with each (default empty: the default of the build, no flag)
#        AB_BACKEND      dir or mem (default mem: the request wait alone; the dir backend adds a local
#                        fsync for each pack, which is not an S3 cost: see runs/upload-before-dir of
#                        phase 57, 143 packs in 9.9 s at 0 ms delay on macOS)
#        AB_DIRECT       bytes of an object that each thread puts straight into the chunk store, with
#                        no file writer (default empty: the file writer); use one profile, for
#                        example AB_PROFILES=256/1024/4096 AB_DIRECT=1572864
#        AB_WORK         folder for the stores of the runs (default: a new temp folder)
#        BIN             the first_commit_ab binary (default: build it in release)
# order: for round r, for each delay and jobs value, the variants (slot value,
#        background value, profile) run in the listed order when r is odd and in the reverse
#        order when r is even. OUT/order.txt lists the runs in the order that
#        they ran, and OUT/command.txt the settings.
# OUT    one JSON per run: r<round>-d<delay>-j<jobs>-s<slots>[-b<background>]-p<profile>.json
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
usage() { sed -n '2,/^set -euo/p' "$0" | sed '$d' | sed 's/^# \{0,1\}//' >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
MODE=${1:-}; OUT=${2:-}
[ -n "$MODE" ] && [ -n "$OUT" ] || usage
case $MODE in smoke | run | table) ;; *) usage ;; esac
command -v python3 > /dev/null || { echo "python3 is needed (the table)" >&2; exit 2; }
mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
[ -n "$OUT" ] && [ "$OUT" != / ] || { echo "refusing OUT=$OUT" >&2; exit 2; }

make_table() { (cd "$REPO" && python3 -I scripts/upload-slots/table.py "$OUT" < /dev/null > "$OUT/table.md.new") && mv "$OUT/table.md.new" "$OUT/table.md"; }
if [ "$MODE" = table ]; then make_table; exit 0; fi

if [ "$MODE" = smoke ]; then
  AB_BYTES=${AB_BYTES:-16777216}; AB_ROUNDS=${AB_ROUNDS:-2}; AB_DELAYS=${AB_DELAYS:-5}; AB_JOBS=${AB_JOBS:-1}
fi
AB_BYTES=${AB_BYTES:-1073741824}; AB_ROUNDS=${AB_ROUNDS:-3}; AB_DELAYS=${AB_DELAYS:-0 40}; AB_JOBS=${AB_JOBS:-1 4}
AB_PROFILES=${AB_PROFILES:-4/8/32 256/1024/4096}; AB_LARGE_SLOTS=${AB_LARGE_SLOTS:-}; AB_BACKGROUND=${AB_BACKGROUND:-}; AB_BACKEND=${AB_BACKEND:-mem}; AB_DIRECT=${AB_DIRECT:-}
[ -z "$AB_DIRECT" ] || [[ "$AB_DIRECT" =~ ^[1-9][0-9]*$ ]] || { echo "AB_DIRECT: not a positive number: $AB_DIRECT" >&2; exit 2; }
[ "$AB_BACKEND" = dir ] || [ "$AB_BACKEND" = mem ] || { echo "AB_BACKEND: want dir or mem" >&2; exit 2; }
for v in "$AB_BYTES" "$AB_ROUNDS"; do [[ "$v" =~ ^[1-9][0-9]*$ ]] || { echo "not a positive number: $v" >&2; exit 2; }; done
for v in $AB_DELAYS; do [[ "$v" =~ ^[0-9]+$ ]] || { echo "not a number: $v" >&2; exit 2; }; done
for v in $AB_BACKGROUND; do [ "$v" = on ] || [ "$v" = off ] || { echo "AB_BACKGROUND: want on or off, got $v" >&2; exit 2; }; done
for v in $AB_JOBS $AB_LARGE_SLOTS; do [[ "$v" =~ ^[1-9][0-9]*$ ]] || { echo "not a positive number: $v" >&2; exit 2; }; done
# No 16 MiB chunks: they are refused here, before any run.
for p in $AB_PROFILES; do
  [[ "$p" =~ ^[1-9][0-9]*/[1-9][0-9]*/[1-9][0-9]*$ ]] || { echo "bad profile: $p (want MIN/AVG/MAX in KiB)" >&2; exit 2; }
  [ "${p##*/}" -lt 16384 ] || { echo "refusing profile $p: no profile with 16 MiB chunks (memory)" >&2; exit 2; }
done

if [ -z "${BIN:-}" ]; then
  echo "building first_commit_ab (release)" >&2
  (cd "$REPO" && cargo build --release -q -p chunk-store --example first_commit_ab < /dev/null >&2)
  BIN=${CARGO_TARGET_DIR:-$REPO/target}/release/examples/first_commit_ab
fi
case $BIN in /*) ;; *) BIN=$PWD/$BIN ;; esac
[ -x "$BIN" ] || { echo "BIN is not executable: $BIN" >&2; exit 2; }

# The stores go in a folder that this script makes (mktemp), so the rm -rf of
# the end never removes a path that the script did not make.
if [ -n "${AB_WORK:-}" ]; then mkdir -p "$AB_WORK"; WORK=$(mktemp -d "$AB_WORK/upload-slots.XXXXXX")
else WORK=$(mktemp -d "${TMPDIR:-/tmp}/upload-slots.XXXXXX"); fi
trap 'rm -rf "${WORK:?}"' EXIT

{
  echo "mode=$MODE bytes=$AB_BYTES rounds=$AB_ROUNDS delays=\"$AB_DELAYS\" jobs=\"$AB_JOBS\" profiles=\"$AB_PROFILES\" large_slots=\"$AB_LARGE_SLOTS\" background=\"$AB_BACKGROUND\" backend=$AB_BACKEND direct=$AB_DIRECT"
  echo "commit=$(cd "$REPO" && git rev-parse HEAD < /dev/null)"
  echo "command: scripts/upload-slots/ab.sh $MODE <OUT> (the env settings above)"
} > "$OUT/command.txt"
: > "$OUT/order.txt"

# The variants, in the listed order: "<slots>:<background>:<profile>" ("-" for
# no value: the default of the build).
VARIANTS=()
for s in ${AB_LARGE_SLOTS:--}; do for b in ${AB_BACKGROUND:--}; do for p in $AB_PROFILES; do VARIANTS+=("$s:$b:$p"); done; done; done

one() { # one <round> <delay> <jobs> <slots> <background> <profile>
  local r=$1 d=$2 j=$3 s=$4 b=$5 p=$6 name args=()
  name="r$r-d$d-j$j-s$s"
  [ "$b" = - ] || name="$name-b$b"
  name="$name-p${p//\//_}"
  args=(--profile "$p" --jobs "$j" --bytes "$AB_BYTES" --delay-ms "$d" --backend "$AB_BACKEND" --work "$WORK" --json "$OUT/$name.json")
  [ "$s" = - ] || args+=(--large-slots "$s")
  [ "$b" = - ] || args+=(--background-uploads "$b")
  [ -z "$AB_DIRECT" ] || args+=(--direct "$AB_DIRECT")
  echo "$name" >> "$OUT/order.txt"
  echo "run $name" >&2
  "$BIN" "${args[@]}" < /dev/null
}

r=1
while [ "$r" -le "$AB_ROUNDS" ]; do
  for d in $AB_DELAYS; do
    for j in $AB_JOBS; do
      if [ $((r % 2)) -eq 1 ]; then ORDER=("${VARIANTS[@]}")
      else ORDER=(); for ((i = ${#VARIANTS[@]} - 1; i >= 0; i--)); do ORDER+=("${VARIANTS[i]}"); done; fi
      for v in "${ORDER[@]}"; do
        IFS=: read -r vs vb vp <<< "$v"
        one "$r" "$d" "$j" "$vs" "$vb" "$vp"
      done
    done
  done
  r=$((r + 1))
done
make_table
echo "table: $OUT/table.md" >&2
