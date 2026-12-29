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
command -v file
export GOMAXPROCS=2
mkdir -p "$WORKROOT/home"
export HOME="$WORKROOT/home"
df -h .
uname -r
nproc
free -m
dpkg-query -W python3 fuse3 util-linux curl ca-certificates file
python3 -B "$BENCH" prepare "$WORKROOT/fixtures"
fetch() {
  curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --max-time 600 -o "$2" "$1"
  printf '%s  %s\n' "$3" "$2" | sha256sum -c
}
fetch "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.2/slicefs-v2.9.2-linux-x86_64-gnu.tar.gz" "$WORKROOT/tools/slicefs.tar.gz" e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b
mkdir "$WORKROOT/tools/slice"
tar -xzf "$WORKROOT/tools/slicefs.tar.gz" -C "$WORKROOT/tools/slice"
slice=$(find "$WORKROOT/tools/slice" -type f -name slicefs -executable)
test -x "$slice"
"$slice" --version
fetch "https://github.com/Barre/ZeroFS/releases/download/v1.2.5/zerofs-pgo-multiplatform.tar.gz" "$WORKROOT/tools/zerofs.tar.gz" af0a6a5e85bfcba96d5b2bb81608584d03b9543cde22b8dac432f5ad336a4647
mkdir "$WORKROOT/tools/zero"
# The official pinned setup script names the Linux binary explicitly.
# It sets the executable bit after extraction, so the tar mode is not assumed.
tar --no-same-owner -xzf "$WORKROOT/tools/zerofs.tar.gz" -C "$WORKROOT/tools/zero" zerofs-linux-amd64-pgo
zero="$WORKROOT/tools/zero/zerofs-linux-amd64-pgo"
test -f "$zero" && test ! -L "$zero"
file "$zero" | tee "$WORKROOT/logs/zerofs-asset-type.txt"
file -b "$zero" | grep -q 'ELF 64-bit.*x86-64'
chmod u+x "$zero"
"$zero" --version | tee "$WORKROOT/logs/zerofs-version.txt"
grep -Eq '(^|[[:space:]])1\.2\.5([[:space:]]|$)' "$WORKROOT/logs/zerofs-version.txt"
"$zero" mount --help | tee "$WORKROOT/logs/zerofs-mount-help.txt"
vgw=/usr/local/bin/versitygw
"$vgw" --version | tee "$WORKROOT/logs/versitygw-version.txt"
"$vgw" --help > "$WORKROOT/logs/versitygw-help.txt"
grep -q -- "--access-log" "$WORKROOT/logs/versitygw-help.txt"
export AWS_ACCESS_KEY_ID=storage-access-key AWS_SECRET_ACCESS_KEY=storage-secret-key AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1 AWS_EC2_METADATA_DISABLED=true
unset AWS_SESSION_TOKEN AWS_PROFILE AWS_DEFAULT_PROFILE
endpoint=http://127.0.0.1:7070
store=s3://slicefs-bench/workspace
grep -q -- '--writeback' "$WORKROOT/logs/zerofs-mount-help.txt"
pid=""
server=""
gateway=""
mnt=""
cleanup() {
  if [ -n "$mnt" ] && mountpoint -q "$mnt"; then fusermount3 -u "$mnt" || true; fi
  if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then kill -TERM "$pid" || true; fi
  if [ -n "$server" ] && kill -0 "$server" 2>/dev/null; then kill -TERM "$server" || true; fi
  if [ -n "$gateway" ] && kill -0 "$gateway" 2>/dev/null; then kill -TERM "$gateway" || true; fi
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
stop_process() {
  local p="$1"
  for ((i=0;i<120;i++)); do
    if ! kill -0 "$p" 2>/dev/null; then break; fi
    sleep 1
  done
  if kill -0 "$p" 2>/dev/null; then echo "Process did not stop: $p"; return 1; fi
  wait "$p"
}
end_mount() {
  local start end
  start=$(date +%s%N)
  if [ "$kind" = slice ]; then timeout 180 "$slice" "${slice_args[@]}" unmount "$mnt" --store "$store"
  else
    # ZeroFS v1.2.5 explicitly waits for SIGINT/SIGTERM and invokes
    # bg.umount_and_join(); external fusermount alone leaves the client waiting.
    kill -TERM "$pid"
  fi
  stop_process "$pid"
  pid=""
  if mountpoint -q "$mnt"; then echo "Mount still active"; return 1; fi
  end=$(date +%s%N)
  printf '{"phase":"clean_unmount","stage":"%s","elapsed_ns":%s}\n' "$phase" "$((end-start))" >> "$logdir/operations.jsonl"
}
start_zero() {
  local start end
  mkdir -p "$trial/cache-$phase"
  sock="$trial/9p.sock"
  test ! -e "$sock"
  # Public synthetic password; unique fixture store per trial, not a secret.
  export ZEROFS_PASSWORD="local-synthetic-test-round-$round-position-$position"
  cat > "$trial/config.toml" <<EOF
[cache]
dir = "$trial/cache-$phase"
disk_size_gb = 0.064
memory_size_gb = 0.25

[storage]
url = "$store"
encryption_password = "\${ZEROFS_PASSWORD}"

[aws]
access_key_id = "${AWS_ACCESS_KEY_ID}"
secret_access_key = "${AWS_SECRET_ACCESS_KEY}"
endpoint = "$endpoint"
default_region = "us-east-1"
allow_http = "true"

[filesystem]
compression = "zstd-3"

[servers.ninep]
addresses = []
unix_socket = "$sock"
EOF
  start=$(date +%s%N)
  "$zero" run -c "$trial/config.toml" > "$logdir/server-$phase.log" 2>&1 & server=$!
  for ((i=0;i<120;i++)); do
    if [ -S "$sock" ]; then break; fi
    if ! kill -0 "$server" 2>/dev/null; then echo "server exited"; return 1; fi
    sleep 1
  done
  test -S "$sock"
  end=$(date +%s%N)
  printf '{"phase":"server_start_to_socket","stage":"%s","elapsed_ns":%s}\n' "$phase" "$((end-start))" >> "$logdir/operations.jsonl"
}
end_zero() {
  local start end
  start=$(date +%s%N)
  kill -TERM "$server"
  stop_process "$server"
  server=""
  rm -f "$sock"
  end=$(date +%s%N)
  printf '{"phase":"server_shutdown","stage":"%s","elapsed_ns":%s}\n' "$phase" "$((end-start))" >> "$logdir/operations.jsonl"
}
start_gateway() {
  mkdir -p "$trial/store" "$trial/iam"
  touch "$logdir/s3-access.log"
  ROOT_ACCESS_KEY="$AWS_ACCESS_KEY_ID" ROOT_SECRET_KEY="$AWS_SECRET_ACCESS_KEY" \
    "$vgw" --port 127.0.0.1:7070 --iam-dir "$trial/iam" --access-log "$logdir/s3-access.log" --quiet posix "$trial/store" > "$logdir/gateway.log" 2>&1 & gateway=$!
  for ((i=0;i<120;i++)); do
    if curl --silent --noproxy "*" --max-time 2 -o /dev/null "$endpoint/"; then break; fi
    kill -0 "$gateway"; sleep 1
  done
  kill -0 "$gateway"
  curl --fail --silent --show-error --noproxy "*" --max-time 30 --aws-sigv4 "aws:amz:us-east-1:s3" \
    --user "$AWS_ACCESS_KEY_ID:$AWS_SECRET_ACCESS_KEY" -H "x-amz-content-sha256: e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855" \
    -X PUT "$endpoint/slicefs-bench"
  test -d "$trial/store/slicefs-bench"
  test -s "$logdir/s3-access.log"
}
end_gateway() {
  kill -TERM "$gateway"; stop_process "$gateway"; gateway=""
}
orders=("slice-2.9.2 zerofs-1.2.5" "zerofs-1.2.5 slice-2.9.2")
for round in "${!orders[@]}"; do
  position=0
  for arm in ${orders[$round]}; do
    trial="$WORKROOT/trial-$round-$arm"; logdir="$WORKROOT/logs/round-$round/$arm"; mkdir -p "$trial/mnt" "$logdir"
    printf '{"round":%s,"position":%s,"arm":"%s"}\n' "$round" "$position" "$arm" > "$logdir/trial.json"
    mnt="$trial/mnt"
    start_gateway
    if [[ $arm = slice-* ]]; then kind=slice; else kind=zero; fi
    for phase in populate read; do
      before=$(wc -l < "$logdir/s3-access.log")
      if [ "$kind" = slice ]; then
        slice_args=(--s3-endpoint "$endpoint" --s3-path-style --local-dir "$trial/local-$phase")
        if [ "$phase" = populate ]; then "$slice" "${slice_args[@]}" store create "$store"; fi
        measure_mount "$slice" "${slice_args[@]}" mount --store "$store" --branch bench --workers 2 "$mnt"
      else
        start_zero
        measure_mount "$zero" mount --writeback false "$sock" "$mnt"
      fi
      python3 -B "$BENCH" "$phase" "$WORKROOT/fixtures" "$mnt" | tee -a "$logdir/operations.jsonl"
      end_mount
      if [ "$kind" = zero ]; then end_zero; fi
      after=$(wc -l < "$logdir/s3-access.log")
      test "$after" -gt "$before"
      sed -n "$((before+1)),${after}p" "$logdir/s3-access.log" > "$logdir/s3-$phase.log"
      printf '{"phase":"s3_audit_records","stage":"%s","records":%s}\n' "$phase" "$((after-before))" >> "$logdir/operations.jsonl"
      kill -0 "$gateway"
      du -sB1 "$trial"/* > "$logdir/allocated-$phase.txt"
      du -sb "$trial"/* > "$logdir/apparent-$phase.txt"
    done
    end_gateway
    echo "FUSE_ARM_PASS round=$round position=$position arm=$arm"
    if mountpoint -q "$mnt"; then echo "Refusing cleanup of active mount"; exit 1; fi
    case "$trial" in "$WORKROOT"/trial-*) rm -rf -- "$trial" ;; *) exit 1 ;; esac
    mnt=""
    position=$((position+1))
  done
done
echo "MOUNTED_ZEROFS_S3_DIAGNOSTIC_PASS"
