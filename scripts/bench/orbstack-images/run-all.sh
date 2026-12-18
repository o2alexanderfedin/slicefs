#!/bin/bash
# run-all.sh: container images on SliceFS in the OrbStack Linux VM, then the report.
# 1. The images of images.tsv: pull the public ones that are not present (and
#    record which), record the Docker facts of each image, and put two files
#    of each image on a Docker volume of this script: the rootfs
#    (docker create + docker export) and the image as Docker stores it
#    (docker save: the OCI layout with the layer blobs).
# 2. images-in.sh in the test container, through
#    scripts/docker-linux-test/run.sh cold-read (privileged: drop_caches, perf,
#    overlay mounts), with BENCH_VOL set to the volume of this script.
# 3. make-report.py writes docs/research/orbstack-images-on-slicefs.md from the raw output.
#
# usage: scripts/bench/orbstack-images/run-all.sh [--quick] [--rounds N] [--part P]
#                                                 [--keep-volume] [--remove-pulled]
#   --quick          the images marked q, 1 round: a fast check of the scripts
#                    (raw output in raw-quick; the report is not changed)
#   --rounds N       rounds of the timed A/B rows (default 4)
#   --part P         all (default), dedup, import, read, lowerread, readdiag or
#                    profile (images-in.sh)
#   --keep-volume    keep the volumes (the bench volume and the cargo target volume
#                    slicefs-target-orbimg; the next run then reuses the exports)
#   --remove-pulled  at the end, remove the images that this run pulled
# Env: BENCH_TIMEOUT (seconds for the container, default 10800).
# It never prunes, and it removes only the containers, the volume and the
# images that it made or pulled itself.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); REPO=$(cd "$HERE/../../.." && pwd)
usage() { sed -n '2,22p' "$0"; }
ORIG_ARGS="$*"
QUICK=0; ROUNDS=4; PART=all; KEEP=0; RMPULL=0
while [ $# -gt 0 ]; do
  case "$1" in
    --help|-h) usage; exit 0 ;;
    --quick) QUICK=1; ROUNDS=1 ;;
    --rounds) ROUNDS=${2:?}; shift ;;
    --part) PART=${2:?}; shift ;;
    --keep-volume) KEEP=1 ;;
    --remove-pulled) RMPULL=1 ;;
    *) echo "unknown option $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
TMO=$(command -v timeout || command -v gtimeout || true)
[ -n "$TMO" ] || { echo "run-all.sh needs timeout (GNU coreutils)" >&2; exit 2; }
VOL=slicefs-orbimg-bench; PLAT=linux/amd64
export SLICEFS_TARGET_VOL=${SLICEFS_TARGET_VOL:-slicefs-target-orbimg}
RAW="$REPO/research_notes/OrbStack images on SliceFS/raw"; [ "$QUICK" = 1 ] && RAW="$RAW-quick"
WORK=$(mktemp -d); mkdir -p "$RAW"
HOSTF="$WORK/host.txt"; PULLED=()
LP=
cleanup() {
  if [ -n "$LP" ]; then { kill "$LP"; wait "$LP"; } 2>/dev/null || true; fi
  [ "$KEEP" = 1 ] || docker volume rm "$VOL" "$SLICEFS_TARGET_VOL" >/dev/null 2>&1 || true
  if [ "$RMPULL" = 1 ] && [ ${#PULLED[@]} -gt 0 ]; then
    for i in "${PULLED[@]}"; do docker image rm "$i" >/dev/null 2>&1 || true; done
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
# helper <cmd>: a command in a helper container with the volume at /vol; it
# reads stdin only when the command needs it (helper_in).
helper() { "$TMO" 1800 docker run --rm -v "$VOL":/vol slicefs-fusetest bash -c "$1" </dev/null; }
helper_in() { "$TMO" 1800 docker run -i --rm -v "$VOL":/vol slicefs-fusetest bash -c "$1"; }

# The commit of the tree, and the last commit that changed the code under test.
COMMIT="$(git -C "$REPO" rev-parse --short=8 HEAD) (code: $(git -C "$REPO" log -1 --format=%h --abbrev=8 -- crates vendor Cargo.toml Cargo.lock))"
git -C "$REPO" diff --quiet HEAD -- crates vendor Cargo.toml Cargo.lock || COMMIT="$COMMIT (with local changes)"
{
  echo "== run-all.sh date=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "COMMIT $COMMIT"
  echo "CMD scripts/bench/orbstack-images/run-all.sh $ORIG_ARGS"
  echo "HOSTOS $(uname -s) $(uname -r) $(sw_vers -productVersion 2>/dev/null || true) arch=$(uname -m) cpus=$(sysctl -n hw.ncpu 2>/dev/null || nproc)"
  echo "DOCKER server=$(docker version --format '{{.Server.Version}}' 2>/dev/null) os=$(docker info --format '{{.OperatingSystem}} kernel={{.KernelVersion}} ncpu={{.NCPU}} mem={{.MemTotal}} driver={{.Driver}} arch={{.Architecture}}' 2>/dev/null)"
  echo "DOCKER storage: $(docker info 2>/dev/null | grep -A1 'Storage Driver' | tr -s ' \n' ' ')"
} > "$HOSTF"

# ---- 1. the images --------------------------------------------------------------
docker build -q -t slicefs-fusetest "$REPO/scripts/docker-linux-test" >/dev/null
LIST="$WORK/list.txt"; : > "$LIST"
while IFS=$'\t' read -r key img roles note; do
  case "$key" in ''|'#'*) continue ;; esac
  [ "$QUICK" = 1 ] && [[ "$roles" != *q* ]] && continue
  if ! docker image inspect "$img" >/dev/null 2>&1; then
    case "$img" in slicefs-*) echo "local image $img is not present" >&2; exit 2 ;; esac
    "$TMO" 1200 docker pull -q --platform "$PLAT" "$img" >/dev/null
    PULLED+=("$img"); echo "PULLED $img" >> "$HOSTF"
  fi
  a=$(docker image inspect --format '{{.Os}}/{{.Architecture}}' "$img")
  [ "$a" = "$PLAT" ] || { echo "image $img is $a, not $PLAT" >&2; exit 2; }
  id=$(docker image inspect --format '{{.Id}}' "$img")
  echo "IMAGE key=$key image=$img id=$id arch=$(docker image inspect --format '{{.Architecture}}' "$img") roles=$roles repodigest=$(docker image inspect --format '{{join .RepoDigests ","}}' "$img") note=$note" >> "$HOSTF"
  printf '%s\t%s\t%s\t%s\n' "$key" "$img" "$id" "$roles" >> "$LIST"
done < "$HERE/images.tsv"
# Docker's own size columns for these images only (the other rows are dropped).
"$TMO" 600 docker system df -v --format '{{json .Images}}' > "$WORK/df.json" 2>/dev/null || echo "FAIL docker_system_df" >> "$HOSTF"
python3 -I - "$LIST" "$WORK/df.json" >> "$HOSTF" <<'PY'
import json, sys
ids = {l.split("\t")[2]: l.split("\t")[0] for l in open(sys.argv[1]) if l.strip()}
try:
    rows = json.load(open(sys.argv[2]))
except Exception:
    rows = []
for r in rows:
    k = ids.get(r.get("ID"))
    if k:
        print(f"DOCKERDF key={k} size={r['Size']} shared={r['SharedSize']} unique={r['UniqueSize']}")
PY

# The exports go to the volume; a key whose image id did not change is reused.
docker volume create "$VOL" >/dev/null
helper 'mkdir -p /vol/src/rootfs /vol/src/save; cat /vol/src/list.txt 2>/dev/null || true' > "$WORK/oldlist.txt"
while IFS=$'\t' read -r key img id roles <&3; do
  if grep -q "^$key	$img	$id	" "$WORK/oldlist.txt" && helper "test -s /vol/src/rootfs/$key.tar && test -s /vol/src/save/$key/index.json"; then
    continue
  fi
  cid=$(docker create --platform "$PLAT" --entrypoint /bench-not-started "$img")
  rc=0
  docker export "$cid" | helper_in "cat > /vol/src/rootfs/$key.tar" || rc=$?
  docker rm -v "$cid" >/dev/null  # -v: also the anonymous volumes of the image
  [ $rc = 0 ] || { echo "FAIL export $key rc=$rc" >> "$HOSTF"; continue; }
  "$TMO" 1800 docker save --platform "$PLAT" "$img" \
    | helper_in "rm -rf /vol/src/save/$key && mkdir -p /vol/src/save/$key && tar -xf - -C /vol/src/save/$key" \
    || echo "FAIL save $key" >> "$HOSTF"
done 3< "$LIST" < /dev/null
helper_in 'cat > /vol/src/list.txt' < "$LIST"

# ---- 2. the benchmark in the test container --------------------------------------
LIM=${BENCH_TIMEOUT:-10800}
( end=$((SECONDS + LIM + 3600)); while [ $SECONDS -lt $end ]; do
    echo "LOAD host $(date -u +%H:%M:%S) $(sysctl -n vm.loadavg 2>/dev/null || cut -d' ' -f1-3 /proc/loadavg)" >> "$HOSTF"; sleep 60
  done ) & LP=$!
ARGS=(--rounds "$ROUNDS" --part "$PART"); [ "$QUICK" = 1 ] && ARGS+=(--quick)
echo "CMD inner: scripts/docker-linux-test/run.sh cold-read scripts/bench/orbstack-images/images-in.sh /out ${ARGS[*]}" >> "$HOSTF"
rc=0
OUT="$WORK/out" BENCH_VOL="$VOL" COMMIT="$COMMIT" COLD_READ_TIMEOUT=$LIM "$TMO" $((LIM + 3000)) \
  "$REPO/scripts/docker-linux-test/run.sh" cold-read scripts/bench/orbstack-images/images-in.sh /out "${ARGS[@]}" \
  > "$WORK/console.txt" 2>&1 || rc=$?
echo "EXIT run.sh rc=$rc date=$(date -u +%Y-%m-%dT%H:%M:%SZ)" >> "$HOSTF"
{ kill "$LP"; wait "$LP"; } 2>/dev/null || true; LP=

# ---- 3. raw output and the report ------------------------------------------------
HF=host.txt; [ "$PART" = all ] || HF=host-$PART.txt
cp "$HOSTF" "$RAW/$HF"
# A run of one part goes to images-raw-<part>.txt; make-report.py then takes
# that part from it in place of images-raw.txt.
RF=images-raw.txt; [ "$PART" = all ] || RF=images-raw-$PART.txt
# A full run replaces the files of the runs of one part.
[ "$PART" = all ] && rm -f "$RAW"/images-raw-*.txt "$RAW"/host-*.txt
[ -f "$WORK/out/images-raw.txt" ] && cp "$WORK/out/images-raw.txt" "$RAW/$RF"
# Profiles: only a run with profiles replaces them.
if ls "$WORK"/out/prof/*.folded >/dev/null 2>&1; then
  rm -rf "$RAW/prof"; cp -R "$WORK/out/prof" "$RAW/prof"; gzip -f "$RAW"/prof/*.folded
fi
tail -30 "$WORK/console.txt" > "$RAW/console-tail.txt"
for f in "$RAW"/*.txt; do  # no host path in the raw files
  sed -e "s#$WORK#<work>#g" -e "s#$REPO#<repo>#g" -e "s#$HOME#~#g" "$f" > "$f.tmp" && mv "$f.tmp" "$f"
done
if [ "$QUICK" = 0 ]; then python3 -I "$HERE/make-report.py" "$RAW"; fi
echo "raw output: $RAW (rc=$rc)"
exit $rc
