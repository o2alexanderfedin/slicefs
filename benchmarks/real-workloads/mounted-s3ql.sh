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
: "${S3QL_SOURCE:?}"
: "${S3QL_COMMIT:?}"
test "$S3QL_COMMIT" = d359a7405f77cf51d29b96fd3d9662e3578a124e
# Install official pinned source and its checked-in lock in isolated scratch.
cp -R "$S3QL_SOURCE" "$WORKROOT/tools/s3ql-src"
python3 -m venv "$WORKROOT/tools/uv-venv"
"$WORKROOT/tools/uv-venv/bin/pip" install --disable-pip-version-check uv==0.9.21
export UV_PROJECT_ENVIRONMENT="$WORKROOT/tools/s3ql-venv" UV_CACHE_DIR="$WORKROOT/tools/uv-cache"
"$WORKROOT/tools/uv-venv/bin/uv" sync --project "$WORKROOT/tools/s3ql-src" --locked --no-dev --no-editable
"$WORKROOT/tools/uv-venv/bin/uv" pip freeze --python "$UV_PROJECT_ENVIRONMENT/bin/python" > "$WORKROOT/logs/s3ql-dependencies.txt"
sha256sum "$WORKROOT/tools/s3ql-src/uv.lock" > "$WORKROOT/logs/s3ql-lock.txt"
S3QL="$UV_PROJECT_ENVIRONMENT/bin"
"$S3QL/python" -c 'from importlib.metadata import version; v=version("s3ql"); assert v=="6.3.1"; print("S3QL_VERSION",v)'
mkdir -p "$WORKROOT/home"
export HOME="$WORKROOT/home"
: > "$WORKROOT/home/authinfo2"; chmod 600 "$WORKROOT/home/authinfo2"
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
for version in 2.9.2; do
  asset="slicefs-v$version-linux-x86_64-gnu.tar.gz"
  if [ "$version" = 2.8.0 ]; then sha=313553753740811f5f33c87a1368ecf1be2509b9644def732650a46b9d562cc6
  else sha=e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b; fi
  fetch "https://github.com/o2alexanderfedin/slicefs/releases/download/v$version/$asset" "$WORKROOT/tools/$asset" "$sha"
  mkdir "$WORKROOT/tools/$version"
  tar -xzf "$WORKROOT/tools/$asset" -C "$WORKROOT/tools/$version"
done
# Two diagnostic rounds in reversed order. S3QL 6.3.1 uses the official
# local backend, plain (unencrypted) store, lzma-6 and a bounded 64 MiB cache.
# SliceFS uses its existing default zstd store; no equivalent durability claim.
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
  else timeout 180 "$S3QL/umount.s3ql" "$mnt"; fi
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
# Both permutations, one fresh store per arm per round.
orders=("slice-2.9.2 s3ql-6.3.1" "s3ql-6.3.1 slice-2.9.2")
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
    kind=s3ql
    mkdir "$trial/store" "$trial/cache-populate"
    backend="local://$trial/store"
    "$S3QL/mkfs.s3ql" --plain --max-connections 2 --max-threads 2 --authfile "$HOME/authinfo2" --cachedir "$trial/cache-populate" "$backend"
  fi
  for phase in populate read; do
    if [ "$kind" = slice ]; then
      # Reopen from a clean commit with independent client-local log directory.
      measure_mount "$bin" mount --store "$trial/store" --branch bench --workers 2 --local-dir "$trial/local-$phase" "$mnt"
    else
      measure_mount "$S3QL/mount.s3ql" --fg --max-connections 2 --max-threads 2 --compress lzma-6 --authfile "$HOME/authinfo2" --cachedir "$trial/cache-$phase" --cachesize 65536 "$backend" "$mnt"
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
echo "MOUNTED_S3QL_DIAGNOSTIC_PASS"
