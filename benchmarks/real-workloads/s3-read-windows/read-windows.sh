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
mkdir -p "$WORKROOT/fixtures"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --max-time 600 -o "$WORKROOT/fixtures/sdk.tar.gz" https://go.dev/dl/go1.23.5.linux-amd64.tar.gz
printf '%s  %s\n' cbcad4a6482107c7c7926df1608106c189417163428200ce357695cc7e01d091 "$WORKROOT/fixtures/sdk.tar.gz" | sha256sum -c
tar -xzf "$WORKROOT/fixtures/sdk.tar.gz" -C "$WORKROOT/fixtures"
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
vgw=/usr/local/bin/versitygw
"$vgw" --version | tee "$WORKROOT/logs/versitygw-version.txt"
"$vgw" --help > "$WORKROOT/logs/versitygw-help.txt"
grep -q -- "--access-log" "$WORKROOT/logs/versitygw-help.txt"
export AWS_ACCESS_KEY_ID=storage-access-key AWS_SECRET_ACCESS_KEY=storage-secret-key AWS_REGION=us-east-1 AWS_DEFAULT_REGION=us-east-1 AWS_EC2_METADATA_DISABLED=true
unset AWS_SESSION_TOKEN AWS_PROFILE AWS_DEFAULT_PROFILE
endpoint=http://127.0.0.1:7070
store=s3://slicefs-bench/workspace

pid=""
server=""
gateway=""
mnt=""
cleanup() {
  if [ -n "${cap:-}" ] && kill -0 "$cap" 2>/dev/null; then kill -INT "$cap" || true; wait "$cap" || true; fi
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
unused_start_zero() {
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
unused_end_zero() {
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
# Seed one immutable revision and a branch at the same commit, then read identical
# inputs without writing. Fixed --root tag, never --read-only follower.
trial="$WORKROOT/shared-trial"; logdir="$WORKROOT/logs/shared"; mkdir -p "$trial/mnt" "$logdir"
mnt="$trial/mnt"; kind=slice; phase=seed
start_gateway
slice_args=(--s3-endpoint "$endpoint" --s3-path-style --local-dir "$trial/local-seed")
"$slice" "${slice_args[@]}" store create "$store"
"$slice" "${slice_args[@]}" seed "$store" "$WORKROOT/fixtures/go" --name sdk
"$slice" "${slice_args[@]}" root clone "$store" sdk --name bench
"$slice" "${slice_args[@]}" root list "$store" > "$logdir/roots-before.txt"
command -v tcpdump; command -v tshark
# Each arm is a fresh mount with a separate job-local state directory; the
# immutable backend is shared; branch is never modified. Reverse order once.
orders=("rw-off ro-on rw-on ro-off" "ro-off rw-on ro-on rw-off")
for round in "${!orders[@]}"; do
  for arm in ${orders[$round]}; do
    phase=read
    oldlog="$logdir"
    out="$WORKROOT/logs/round-$round/$arm"; mkdir -p "$out"
    logdir="$out"
    slice_args=(--s3-endpoint "$endpoint" --s3-path-style --local-dir "$trial/local-$round-$arm")
    export SLICEFS_FUSE_TRACE=1
    case "$arm" in *-off) unset SLICEFS_IO_MIB;; *-on) export SLICEFS_IO_MIB=96;; esac
    root=bench; [[ "$arm" == ro-* ]] && root=sdk || true
    measure_mount "$slice" "${slice_args[@]}" mount --store "$store" --root "$root" --workers 2 "$mnt"
    findmnt --mountpoint "$mnt" -n -o FSTYPE | grep -E '^fuse(\.|$)'
    options=$(findmnt --mountpoint "$mnt" -n -o OPTIONS)
    if [[ "$arm" == ro-* ]]; then grep -Eq '(^|,)ro(,|$)' <<< "$options"; else grep -Eq '(^|,)rw(,|$)' <<< "$options"; fi
    # Capture only this synthetic loopback service in this isolated child.
    pcap="$trial/$round-$arm.pcap"
    tcpdump -i lo -s 0 -w "$pcap" 'tcp port 7070' > "$out/tcpdump.log" 2>&1 & cap=$!
    for i in $(seq 1 30); do grep -q 'listening on' "$out/tcpdump.log" && break; kill -0 "$cap"; sleep .1; done
    grep -q 'listening on' "$out/tcpdump.log"
    python3 /input/s3-read-windows.py "$mnt" "$WORKROOT/fixtures/go" "$oldlog/s3-access.log" "$out/mount-read.log" > "$out/windows.json"
    kill -INT "$cap"; wait "$cap"; cap=""
    grep -Eq '^0 packets dropped by kernel' "$out/tcpdump.log"
    tshark -r "$pcap" -d tcp.port==7070,http -Y 'http.request && tcp.dstport==7070' -T fields -E separator=/t -e frame.time_epoch -e http.request.method -e http.request.uri -e http.range > "$trial/http.tsv"
    python3 /input/s3-read-ranges.py "$out/windows.json" "$trial/http.tsv" "$round" "$arm" > "$out/summary.json"
    cat "$out/summary.json"
    rm -f -- "$pcap" "$trial/http.tsv"
    # Exact full executable hashes already validated per window, verify no mount remains.
    end_mount
    logdir="$oldlog"
  done
done
"$slice" "${slice_args[@]}" root list "$store" > "$logdir/roots-after.txt"
# Branch and tag identities must remain unchanged; ignore lease timing only.
python3 - "$logdir/roots-before.txt" "$logdir/roots-after.txt" <<'PY'
import sys
def roots(p):
 return sorted((v[1],v[2],v[3]) for l in open(p) if len(v:=l.split())>=4 and v[1] in ("tag","branch"))
a,b=map(roots,sys.argv[1:]);assert a and a==b,(a,b)
PY
end_gateway
echo S3_READ_WINDOWS_PASS
