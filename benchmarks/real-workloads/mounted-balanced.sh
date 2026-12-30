#!/usr/bin/env bash
set -euo pipefail
: "${WORKROOT:?}"
: "${BENCH:?}"
cd "$WORKROOT"
mkdir -p logs tools
exec > >(tee -a logs/run.log) 2>&1
test "$(uname -m)" = x86_64
test -f /.dockerenv; test ! -e /Users; test ! -S /var/run/docker.sock
python3 -c 'import os; f=os.open("/dev/fuse",os.O_RDWR); os.close(f); print("FUSE_DEVICE_OPEN_PASS")'
command -v fusermount3
PYTHONPYCACHEPREFIX="$WORKROOT/pycache" python3 -m py_compile "$BENCH"
df -h .
uname -r
nproc
free -m
dpkg-query -W python3 fuse3 util-linux curl ca-certificates
python3 -B "$BENCH" prepare "$WORKROOT/fixtures"
fetch() {
  curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --max-time 300 -o "$2" "$1"
  printf '%s  %s\n' "$3" "$2" | sha256sum -c
}
for version in 2.8.0 2.9.2; do
  asset="slicefs-v$version-linux-x86_64-gnu.tar.gz"
  if [ "$version" = 2.8.0 ]; then sha=313553753740811f5f33c87a1368ecf1be2509b9644def732650a46b9d562cc6
  else sha=e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b; fi
  fetch "https://github.com/o2alexanderfedin/slicefs/releases/download/v$version/$asset" "$WORKROOT/tools/$asset" "$sha"
  mkdir "$WORKROOT/tools/$version"
  tar -xzf "$WORKROOT/tools/$asset" -C "$WORKROOT/tools/$version"
done
# Pinned release asset and digest from official GitHub release metadata.
curl -fsSL --proto '=https' --proto-redir '=https' --max-time 60 https://api.github.com/repos/juicedata/juicefs/releases/tags/v1.4.2 > logs/juicefs-release.json
JASSET=juicefs-1.4.2-linux-amd64.tar.gz
JSHA=$(python3 -c 'import json,sys,re; d=json.load(open(sys.argv[1])); assert d["tag_name"]=="v1.4.2"; a=[a for a in d["assets"] if a["name"]==sys.argv[2]]; assert len(a)==1; h=a[0]["digest"]; assert re.fullmatch("sha256:[0-9a-f]{64}",h); print(h[7:])' logs/juicefs-release.json "$JASSET")
test "$JSHA" = 79648a0a67145bf42ca4e8336578c13a5bbc9a0bd34df340b3b93dac1e975247
fetch "https://github.com/juicedata/juicefs/releases/download/v1.4.2/$JASSET" "$WORKROOT/tools/$JASSET" "$JSHA"
mkdir tools/juicefs
tar -xzf "tools/$JASSET" -C tools/juicefs
JFS=$(find "$WORKROOT/tools/juicefs" -type f -name juicefs -executable)
test -x "$JFS"
"$JFS" version
# All caches, metadata, stores, mounts and logs are isolated in the job scratch.
# Balanced six independent trials per arm, cache and fsync
# semantics are recorded, do not claim equivalent durability.
export GOMAXPROCS=2
pid=""
mnt=""
cleanup() {
  if [ -n "$mnt" ] && mountpoint -q "$mnt"; then fusermount3 -u "$mnt" || true; fi
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then kill -TERM "$pid" || true; fi
}
trap cleanup EXIT
wait_mount() {
  for ((i=0;i<120;i++)); do
    if mountpoint -q "$mnt" && timeout 5 stat "$mnt/." >/dev/null; then return 0; fi
    if ! kill -0 "$pid" 2>/dev/null; then echo "mount process exited"; return 1; fi
    sleep 1
  done
  return 1
}
measure_mount() {
  local start end
  start=$(date +%s%N)
  "$@" > "$logdir/mount-$phase.log" 2>&1 & pid=$!
  wait_mount
  end=$(date +%s%N)
  printf '{"phase":"mount_to_stat","stage":"%s","elapsed_ns":%s}\n' "$phase" "$((end-start))" >> "$logdir/operations.jsonl"
  findmnt --mountpoint "$mnt" >> "$logdir/mounts.txt"
}
end_mount() {
  local start end
  start=$(date +%s%N)
  if [ "$kind" = slice ]; then timeout 180 "$bin" unmount "$mnt" --store "$trial/store"
  else timeout 180 "$JFS" umount "$mnt"; fi
  for ((i=0;i<120;i++)); do
    if ! kill -0 "$pid" 2>/dev/null; then break; fi
    sleep 1
  done
  if kill -0 "$pid" 2>/dev/null; then echo "Mount process did not stop"; return 1; fi
  wait "$pid"
  pid=""
  if mountpoint -q "$mnt"; then echo "Mount still active"; return 1; fi
  end=$(date +%s%N)
  printf '{"phase":"clean_unmount","stage":"%s","elapsed_ns":%s}\n' "$phase" "$((end-start))" >> "$logdir/operations.jsonl"
}
# All six permutations, each arm appears twice in each position.
orders=("slice-2.8.0 juicefs-1.4.2 slice-2.9.2" "juicefs-1.4.2 slice-2.9.2 slice-2.8.0" "slice-2.9.2 slice-2.8.0 juicefs-1.4.2" "slice-2.9.2 juicefs-1.4.2 slice-2.8.0" "juicefs-1.4.2 slice-2.8.0 slice-2.9.2" "slice-2.8.0 slice-2.9.2 juicefs-1.4.2")
for round in "${!orders[@]}"; do
  position=0
  for arm in ${orders[$round]}; do
  trial="$WORKROOT/trial-$round-$arm"; logdir="$WORKROOT/logs/round-$round/$arm"; mkdir -p "$trial/mnt" "$logdir"
  printf '{"round":%s,"position":%s,"arm":"%s"}\n' "$round" "$position" "$arm" > "$logdir/trial.json"
  mnt="$trial/mnt"
  if [[ $arm = slice-* ]]; then
    kind=slice
    bin=$(find "$WORKROOT/tools/${arm#slice-}" -type f -name slicefs -executable)
    test -x "$bin"; "$bin" --version
    "$bin" store create "$trial/store"
  else
    kind=juice
    mkdir "$trial/store"
    meta="sqlite3://$trial/meta.db?_sync=FULL"
    "$JFS" format --storage file --bucket "$trial/store" --compress zstd "$meta" bench
  fi
  for phase in populate read; do
    if [ "$kind" = slice ]; then
      # Reopen from a clean commit with independent client-local log directory.
      measure_mount "$bin" mount --store "$trial/store" --branch bench --workers 2 --local-dir "$trial/local-$phase" "$mnt"
    else
      measure_mount "$JFS" mount --no-usage-report --cache-dir "$trial/cache-$phase" --cache-size 0 --backup-meta 0 "$meta" "$mnt"
    fi
    python3 -B "$BENCH" "$phase" "$WORKROOT/fixtures" "$mnt" | tee -a "$logdir/operations.jsonl"
    end_mount
    du -sB1 "$trial"/* > "$logdir/allocated-$phase.txt"
    du -sb "$trial"/* > "$logdir/apparent-$phase.txt"
  done
  echo "FUSE_ARM_PASS round=$round position=$position arm=$arm"
  if mountpoint -q "$mnt"; then echo "Refusing cleanup of active mount"; exit 1; fi
  case "$trial" in "$WORKROOT"/trial-*) rm -rf -- "$trial" ;; *) exit 1 ;; esac
  mnt=""
  position=$((position+1))
  done
done
echo "MOUNTED_BALANCED_PASS"
