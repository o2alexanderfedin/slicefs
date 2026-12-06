#!/bin/bash
# The two-machine test of Phase 41 (INT-05): two SliceFS containers and an S3
# emulator under one Docker Compose file (two-machine.yml), project slicefs2m.
# Mounts happen inside the containers only.
#
#   two-machine.sh probe   m1 writes 50 files through a FUSE mount; m2 reads the
#                          same bytes through a read-only FUSE mount; then both
#                          reach the emulator by service name and make a bucket
#                          with slicefs-store (later plans add versitygw and rustfs
#                          runs of the whole mount)
#
# Prints "PROBE s3 ok", "PROBE ok hash=<h>", or "PROBE FAILED: <step>" (exit 1).
# Env: SLICEFS_TARGET_VOL the cargo target volume (default slicefs-target)
#      SLICEFS_CARGO_VOL  the cargo registry volume (default slicefs-cargo)
#      CARGO_BUILD_JOBS   passed to cargo when set
# The script ends with every container of the project stopped and removed by name.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)

# ---- Inside a container -----------------------------------------------------
B=/target/debug/slicefs
MNT=/mnt/sf
STORE=/shared/store
MP=

# Mount in the background (log $1); the other arguments go to `slicefs mount`.
mount_bg() {
  local log=$1; shift
  mkdir -p "$MNT"
  "$B" mount --store "$STORE" "$@" "$MNT" </dev/null >"$log" 2>&1 &
  MP=$!
  local i
  for i in $(seq 1 30); do mountpoint -q "$MNT" && return 0; sleep 1; done
  echo "PROBE FAILED: mount ($*)"; tail -n 20 "$log"; return 1
}

# Unmount, wait for the daemon, wait for the mount point to go.
unmount_wait() {
  local i
  timeout -s KILL 30 "$B" unmount "$MNT" >/dev/null 2>&1 || { echo "PROBE FAILED: unmount"; return 1; }
  for i in $(seq 1 30); do kill -0 "$MP" 2>/dev/null || break; sleep .5; done
  if kill -0 "$MP" 2>/dev/null; then kill -9 "$MP" 2>/dev/null || true; echo "PROBE FAILED: daemon did not exit"; return 1; fi
  wait "$MP" || { echo "PROBE FAILED: daemon status"; return 1; }
  MP=
  for i in $(seq 1 30); do mountpoint -q "$MNT" || return 0; sleep .5; done
  echo "PROBE FAILED: mount point stays"; return 1
}

# On each exit: stop a daemon that still runs and drop its mount. Never changes the status.
guest_cleanup() {
  if [ -n "$MP" ]; then kill -9 "$MP" 2>/dev/null || true; fi
  umount -l "$MNT" 2>/dev/null || true
}

tree_hash() { (cd "$MNT" && find . -type f | LC_ALL=C sort | xargs -d '\n' sha256sum | sha256sum | cut -d' ' -f1); }

# On m1: make the store, write 50 files, unmount, tag the result.
guest_write() {
  trap guest_cleanup EXIT
  rm -rf "$STORE" /tmp/seed; mkdir -p /tmp/seed; echo seed-file >/tmp/seed/seed.txt
  "$B" seed "$STORE" /tmp/seed >/dev/null 2>&1 || { echo "PROBE FAILED: seed"; return 1; }
  mount_bg /tmp/m1-mount.log
  local i
  for i in $(seq 1 50); do
    # Seeded, repeatable, not compressible: 60 KiB to 160 KiB each, a few MiB in all.
    # (head ends first; the process substitution keeps pipefail out of it.)
    head -c $((60000 + i * 2000)) <(openssl enc -aes-256-ctr -pass "pass:file-$i" -pbkdf2 -nosalt </dev/zero 2>/dev/null) \
      >"$MNT/file-$i.bin" || { echo "PROBE FAILED: write file $i"; return 1; }
  done
  sync
  local h; h=$(tree_hash)
  echo "$h" >/shared/hash
  unmount_wait
  # The branch is named after the host of m1.
  local br; br=$("$B" --json root list "$STORE" | jq -r '[.refs[] | select(.kind == "branch")][0].name')
  "$B" root clone "$STORE" "$br" --kind tag --name v1 >/dev/null 2>&1 || { echo "PROBE FAILED: tag"; return 1; }
  echo "m1 wrote 51 files hash=$h"
}

# On m2: mount the tag (read-only), compare the hash, check that a write fails.
guest_read() {
  trap guest_cleanup EXIT
  mount_bg /tmp/m2-mount.log --root v1
  local h want; h=$(tree_hash); want=$(cat /shared/hash)
  if [ "$h" != "$want" ]; then echo "PROBE FAILED: hash m2=$h m1=$want"; return 1; fi
  if (echo x >"$MNT/new.txt") 2>/tmp/m2-write.err; then echo "PROBE FAILED: m2 write was accepted"; return 1; fi
  grep -q 'Read-only file system' /tmp/m2-write.err || { echo "PROBE FAILED: m2 write error: $(cat /tmp/m2-write.err)"; return 1; }
  unmount_wait
  echo "m2 read hash=$h"
}

# The S3 steps use the keys of the compose file in AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY.
S3_ENDPOINT=${S3_ENDPOINT:-http://s3v:7070}
store_tool() { /target/debug/slicefs-store --store s3://probe/p --endpoint "$S3_ENDPOINT" --path-style --allow-http "$@"; }

# On m1: wait for the emulator, make the bucket (two times: it is no error to have it), put a directory.
guest_s3_put() {
  local i
  for i in $(seq 1 60); do curl -s -o /dev/null --max-time 2 "$S3_ENDPOINT/" && break; sleep 1; done
  curl -s -o /dev/null --max-time 2 "$S3_ENDPOINT/" || { echo "PROBE FAILED: s3 emulator not reached from m1"; return 1; }
  store_tool make-bucket && store_tool make-bucket || { echo "PROBE FAILED: make-bucket"; return 1; }
  rm -rf /local/s3src; mkdir -p /local/s3src/d
  for i in 1 2 3; do head -c $((1000 * i)) <(openssl enc -aes-256-ctr -pass "pass:s3-$i" -pbkdf2 -nosalt </dev/zero 2>/dev/null) >"/local/s3src/d/f$i"; done
  store_tool put probe-dir /local/s3src || { echo "PROBE FAILED: s3 put"; return 1; }
  (cd /local/s3src && find . -type f | LC_ALL=C sort | xargs -d '\n' sha256sum | sha256sum | cut -d' ' -f1) >/shared/s3-hash
}

# On m2: get the directory that m1 put, compare.
guest_s3_get() {
  rm -rf /local/s3dst
  store_tool get probe-dir /local/s3dst || { echo "PROBE FAILED: s3 get"; return 1; }
  local h; h=$(cd /local/s3dst && find . -type f | LC_ALL=C sort | xargs -d '\n' sha256sum | sha256sum | cut -d' ' -f1)
  [ "$h" = "$(cat /shared/s3-hash)" ] || { echo "PROBE FAILED: s3 hash m2=$h"; return 1; }
  echo "PROBE s3 ok"
}

# A step of the in-container work, for the driver.
case "${1:-}" in
  guest-write) guest_write; exit $? ;;
  guest-read) guest_read; exit $? ;;
  guest-s3-put) guest_s3_put; exit $? ;;
  guest-s3-get) guest_s3_get; exit $? ;;
esac

# ---- On the host ------------------------------------------------------------
P=slicefs2m
COMPOSE=(docker compose -f "$HERE/two-machine.yml" -p "$P" --profile versitygw)
export REPO SLICEFS_TARGET_VOL="${SLICEFS_TARGET_VOL:-slicefs-target}" SLICEFS_CARGO_VOL="${SLICEFS_CARGO_VOL:-slicefs-cargo}"

cleanup() {
  "${COMPOSE[@]}" --profile rustfs down -v --remove-orphans -t 2 </dev/null >/dev/null 2>&1 || true
  docker rm -f -v slicefs2m-m1 slicefs2m-m2 slicefs2m-s3v slicefs2m-s3r </dev/null >/dev/null 2>&1 || true
}
fail() { echo "PROBE FAILED: $1"; exit 1; }

probe() {
  trap cleanup EXIT
  trap 'exit 130' INT TERM HUP
  docker build -q -t slicefs-fusetest "$HERE" >/dev/null </dev/null || fail "image build"
  docker volume create "$SLICEFS_TARGET_VOL" >/dev/null </dev/null
  docker volume create "$SLICEFS_CARGO_VOL" >/dev/null </dev/null
  cleanup
  local start=$SECONDS
  "${COMPOSE[@]}" up -d </dev/null >/dev/null || fail "compose up"
  local jobs=""; [ -n "${CARGO_BUILD_JOBS:-}" ] && jobs="-j $CARGO_BUILD_JOBS"
  # shellcheck disable=SC2086
  docker exec -w /src slicefs2m-m1 cargo build -q -p slicefs-cli -p storage-cli $jobs </dev/null || fail "cargo build"
  # Both containers must be 45 s old before the first mount (see run.sh).
  local w=$((45 - (SECONDS - start))); [ $w -le 0 ] || sleep "$w"
  docker exec slicefs2m-m1 unshare -m --propagation private /dk/two-machine.sh guest-write </dev/null || fail "m1 write"
  docker exec slicefs2m-m2 unshare -m --propagation private /dk/two-machine.sh guest-read </dev/null || fail "m2 read"
  docker exec slicefs2m-m1 /dk/two-machine.sh guest-s3-put </dev/null || fail "m1 s3 put"
  docker exec slicefs2m-m2 /dk/two-machine.sh guest-s3-get </dev/null || fail "m2 s3 get"
  echo "PROBE ok hash=$(docker exec slicefs2m-m2 cat /shared/hash </dev/null)"
}

case "${1:-}" in
  probe) probe ;;
  *) sed -n '2,12p' "${BASH_SOURCE[0]}" >&2; exit 2 ;;
esac
