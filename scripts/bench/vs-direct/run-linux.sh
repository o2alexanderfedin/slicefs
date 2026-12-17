#!/bin/bash
# run-linux.sh: the Linux part of the SliceFS-against-direct-disk benchmark.
# It runs linux-in.sh in the test container through
# scripts/docker-linux-test/run.sh cold-read (never a docker run of its own).
#
# usage: scripts/bench/vs-direct/run-linux.sh [--quick] [--rounds N] [--mib N] [--seed S]
#                                             [--part all|timing|profile] [--keep-volume]
#                                             [--work DIR] [--raw DIR]
#   --quick        1 round, 32 MiB files, a small tree: a fast check of the scripts
#   --rounds N     rounds of timing rows (default 4)
#   --mib N        file size in MiB (default 256)
#   --seed S       seed of the random data (default slicefs-bench-1)
#   --part P       timing rows, profile runs, both (all, the default), or data (only the data sets)
#   --keep-volume  keep the cargo target volume at the end (default: remove it)
#   --work DIR     work dir for the data sets and raw output (default: a new temp dir)
#   --raw DIR      where the raw files go (default: research_notes/SliceFS vs direct disk/raw,
#                  or raw-quick with --quick)
# Env: SLICEFS_TARGET_VOL (default slicefs-target-bench), BENCH_TIMEOUT
# (seconds for the container, default 5400).
# Output: <raw>/linux-raw.txt, linux-prof.txt, linux-host.txt, prof/*.folded.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../../.." && pwd)
usage() { sed -n '2,19p' "$0"; }
ORIG_ARGS="$*"
QUICK=0; ARGS=(); KEEP=0; WORK=; RAW=; PART=all
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --quick) QUICK=1; ARGS+=(--quick) ;;
    --rounds|--mib|--seed) ARGS+=("$1" "${2:?}"); shift ;;
    --part) PART=${2:?}; ARGS+=(--part "$PART"); shift ;;
    --keep-volume) KEEP=1 ;;
    --work) WORK=${2:?}; shift ;;
    --raw) RAW=${2:?}; shift ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
export SLICEFS_TARGET_VOL=${SLICEFS_TARGET_VOL:-slicefs-target-bench}
case "$SLICEFS_TARGET_VOL" in slicefs-target|slicefs-target-54) echo "use a volume of your own" >&2; exit 2 ;; esac
if [ -z "$RAW" ]; then
  RAW="$REPO/research_notes/SliceFS vs direct disk/raw"; [ "$QUICK" = 1 ] && RAW="$RAW-quick"
fi
OWNWORK=0
if [ -z "$WORK" ]; then WORK=$(mktemp -d); OWNWORK=1; fi
mkdir -p "$RAW" "$WORK"; WORK=$(cd "$WORK" && pwd)
TMO=$(command -v timeout || command -v gtimeout || true)
[ -n "$TMO" ] || { echo "run-linux.sh needs timeout (GNU coreutils)" >&2; exit 2; }

# The code under test: the commit of the tree, and a check that the code
# (not the bench scripts and docs) is the same as in CODE_COMMIT.
CODE_COMMIT=${CODE_COMMIT:-e122c6b1}
HEAD_COMMIT=$(git -C "$REPO" rev-parse --short=8 HEAD)
if git -C "$REPO" diff --quiet "$CODE_COMMIT" -- crates vendor Cargo.toml Cargo.lock 2>/dev/null; then
  COMMIT="$CODE_COMMIT (code; tree $HEAD_COMMIT)"
else
  COMMIT="$HEAD_COMMIT (code differs from $CODE_COMMIT)"
fi

LP=
cleanup() {
  if [ -n "$LP" ]; then { kill "$LP"; wait "$LP"; } 2>/dev/null || true; fi
  if [ "$KEEP" = 0 ]; then docker volume rm "$SLICEFS_TARGET_VOL" >/dev/null 2>&1 || true; fi
  if [ "$OWNWORK" = 1 ]; then rm -rf "$WORK"; fi
}
trap cleanup EXIT

LIM=${BENCH_TIMEOUT:-5400}
HOSTF="$WORK/linux-host.txt"
{
  echo "== run-linux.sh date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "COMMIT $COMMIT"
  echo "CMD scripts/bench/vs-direct/run-linux.sh $ORIG_ARGS"
  echo "CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/vs-direct/linux-in.sh /out ${ARGS[*]-}"
  echo "HOSTOS $(uname -s) $(uname -r) $(sw_vers -productVersion 2>/dev/null || true) cpus=$(sysctl -n hw.ncpu 2>/dev/null || nproc)"
  echo "DOCKER server=$(docker version --format '{{.Server.Version}}' 2>/dev/null) os=$(docker info --format '{{.OperatingSystem}} kernel={{.KernelVersion}} ncpu={{.NCPU}} mem={{.MemTotal}}' 2>/dev/null)"
} > "$HOSTF"
# Host load every 30 s while the container runs (bounded by LIM).
( end=$((SECONDS + LIM + 1200)); while [ $SECONDS -lt $end ]; do
    echo "LOAD host $(date -u +%H:%M:%S) $(sysctl -n vm.loadavg 2>/dev/null || cut -d' ' -f1-3 /proc/loadavg)" >> "$HOSTF"; sleep 30
  done ) & LP=$!

rm -f "$WORK/linux-raw.txt" "$WORK/linux-prof.txt"; rm -rf "$WORK/prof"
rc=0
OUT="$WORK" COMMIT="$COMMIT" COLD_READ_TIMEOUT=$LIM "$TMO" $((LIM + 3000)) \
  "$REPO/scripts/docker-linux-test/run.sh" cold-read scripts/bench/vs-direct/linux-in.sh /out ${ARGS[@]+"${ARGS[@]}"} \
  > "$WORK/linux-console.txt" 2>&1 || rc=$?
echo "EXIT run.sh rc=$rc date=$(date -u +%Y-%m-%dT%H:%M:%SZ)" >> "$HOSTF"
{ kill "$LP"; wait "$LP"; } 2>/dev/null || true; LP=

for f in linux-raw.txt linux-prof.txt; do [ -f "$WORK/$f" ] && cp "$WORK/$f" "$RAW/"; done
if [ -d "$WORK/prof" ]; then rm -rf "$RAW/prof"; cp -R "$WORK/prof" "$RAW/prof"; gzip -f "$RAW"/prof/*.folded 2>/dev/null || true; fi
cp "$HOSTF" "$RAW/"
tail -20 "$WORK/linux-console.txt" > "$RAW/linux-console-tail.txt"
# No host path in the raw files.
for f in "$RAW"/linux-*.txt; do
  sed -e "s#$WORK#<work>#g" -e "s#$REPO#<repo>#g" -e "s#$HOME#~#g" "$f" > "$f.tmp" && mv "$f.tmp" "$f"
done
# The data sets stay in the work dir for the macOS part (run-all.sh passes it on).
echo "raw output: $RAW (rc=$rc)"
exit $rc
