#!/bin/bash
# The two-machine test of Phase 41 (INT-05, criterion 3): two SliceFS containers and an
# S3 emulator under one Docker Compose file (two-machine.yml), project slicefs2m.
# Mounts happen inside the containers only.
#
#   two-machine.sh versitygw|rustfs
#
# Steps (each prints "TWO ok step=<name> ..."):
#   m1-copy   m1 makes the store s3://sf/<run> on the emulator, mounts its branch (the host
#             name, m1), copies the tree, compares the tree hash with the source, unmounts
#   m2-read   m2 mounts the branch m1 read-only, compares the tree hash, and checks that a
#             write fails with a read-only error
# The last line is "TWO ok server=<s> tree=<t> hash=<h>", or "TWO FAILED step=<name>: <reason>"
# with exit 1. The script writes that last line to target/two-machine/<server>-<tree>.result
# (an older file of the same server and tree goes away first).
# Env: TREE          boost (default; the Boost data volume of boost-docker.sh fetch, read only)
#                    or small (a 50 MiB seeded tree, for quick runs by hand)
#      BOOST_VERSION the Boost version of the volume (default 1_85_0)
#      BOOST_VOL     the Boost data volume (default slicefs-boost-data)
#      SLICEFS_TARGET_VOL the cargo target volume (default slicefs-target)
#      SLICEFS_CARGO_VOL  the cargo registry volume (default slicefs-cargo)
#      CARGO_BUILD_JOBS   passed to cargo when set
#      STEP_TIMEOUT  seconds for one docker exec step (default 3000)
# The script ends with every container of the project stopped and removed by name.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)

# ---- Inside a container -----------------------------------------------------
# Set by the driver (docker exec -e): B (slicefs), STORE_TOOL, RUN_ID, S3_ENDPOINT, TREE, BOOST_VERSION.
MNT=/mnt/sf
BUCKET=slicefs-two
STORE="s3://$BUCKET/${RUN_ID:-none}"
G=(--s3-endpoint "${S3_ENDPOINT:-}" --s3-path-style --s3-allow-http --local-dir /local)
MP=
MOUNT_MS=0

# gfail <step> <reason>: print the failure line, keep the first one for the driver, return 1.
gfail() {
  local line="TWO FAILED step=$1: $2"
  echo "$line" >&2
  [ -f /shared/failed ] || echo "$line" >/shared/failed
  return 1
}

# Mount in the background (log $1); the other arguments go to `slicefs mount`. The wait ends
# when the mount point is up, when the daemon is gone, or after 60 s. MOUNT_MS is the time
# from the start of the daemon to the mount point, in milliseconds.
mount_bg() {
  local log=$1 i t0; shift
  mkdir -p "$MNT"
  t0=$(date +%s%N)
  "$B" "${G[@]}" mount --store "$STORE" "$@" "$MNT" </dev/null >"$log" 2>&1 &
  MP=$!
  for i in $(seq 1 1200); do
    if mountpoint -q "$MNT"; then MOUNT_MS=$(( ($(date +%s%N) - t0) / 1000000 )); return 0; fi
    kill -0 "$MP" 2>/dev/null || break
    sleep 0.05
  done
  gfail mount "no mount point in 60 s ($*): $(tail -n 5 "$log" | tr '\n' ' ')"
}

# Unmount, wait for the daemon (it commits first; up to 15 min), wait for the mount point to go.
unmount_wait() {
  local i
  if ! timeout -s KILL 60 "$B" "${G[@]}" unmount "$MNT" >/dev/null 2>&1; then
    fusermount -u "$MNT" 2>/dev/null || { gfail unmount "unmount of $MNT failed"; return 1; }
  fi
  for i in $(seq 1 1800); do kill -0 "$MP" 2>/dev/null || break; sleep 0.5; done
  if kill -0 "$MP" 2>/dev/null; then kill -9 "$MP" 2>/dev/null || true; gfail unmount "the daemon did not exit in 15 min"; return 1; fi
  wait "$MP" || { MP=; gfail unmount "the daemon ended with an error status"; return 1; }
  MP=
  for i in $(seq 1 60); do mountpoint -q "$MNT" || return 0; sleep 0.5; done
  gfail unmount "the mount point stays"
}

# On each exit: stop a daemon that still runs and drop its mount. Never changes the status.
guest_cleanup() {
  if [ -n "$MP" ]; then kill -9 "$MP" 2>/dev/null || true; fi
  umount -l "$MNT" 2>/dev/null || true
}

# The hash of a tree: the sha256 of every regular file, sorted, then hashed again.
tree_hash() { (cd "$1" && find . -type f -print0 | xargs -0 -P 8 -n 200 sha256sum | LC_ALL=C sort | sha256sum | cut -d' ' -f1); }

# gen <seed> <bytes>: repeatable data that does not compress.
gen() { head -c "$2" <(openssl enc -aes-256-ctr -pass "pass:$1" -pbkdf2 -nosalt </dev/zero 2>/dev/null); }

# The source tree: the Boost tree of the data volume, or 200 seeded files of 256 KiB.
source_tree() {
  if [ "${TREE:-}" = boost ]; then
    local d=/boost/x/boost_${BOOST_VERSION:-1_85_0}
    [ -d "$d" ] || { gfail source "no Boost tree at $d: run boost-docker.sh fetch ${BOOST_VERSION:-1_85_0}"; return 1; }
    echo "$d"
  else
    local d=/local/src-small i=0 f
    rm -rf "$d" /tmp/small-chunks; mkdir -p "$d" /tmp/small-chunks
    gen small-tree 52428800 | split -b 262144 -a 3 -d - /tmp/small-chunks/c
    for f in /tmp/small-chunks/c*; do
      mkdir -p "$d/d$((i / 20))"; mv "$f" "$d/d$((i / 20))/f$i.bin"; i=$((i + 1))
    done
    rm -rf /tmp/small-chunks
    echo "$d"
  fi
}

# On m1: make the bucket and the store, copy the tree through a mount of the branch m1.
guest_write() {
  trap guest_cleanup EXIT
  local i src h0 h1 t0
  for i in $(seq 1 60); do curl -s -o /dev/null --max-time 2 "$S3_ENDPOINT/" && break; sleep 1; done
  curl -s -o /dev/null --max-time 2 "$S3_ENDPOINT/" || { gfail setup "the emulator is not reached from m1"; return 1; }
  "$STORE_TOOL" --store "$STORE" --endpoint "$S3_ENDPOINT" --path-style --allow-http make-bucket >/tmp/make-bucket.log 2>&1 \
    || { gfail setup "make-bucket: $(tail -n 3 /tmp/make-bucket.log | head -c 300 | tr '\n' ' ')"; return 1; }
  src=$(source_tree) || return 1
  h0=$(tree_hash "$src")
  echo "$h0" >/shared/hash
  rm -rf /tmp/seed; mkdir -p /tmp/seed; echo seed-file >/tmp/seed/seed.txt
  "$B" "${G[@]}" seed "$STORE" /tmp/seed >/tmp/seed.log 2>&1 || { gfail seed "$(tail -n 3 /tmp/seed.log | tr '\n' ' ')"; return 1; }
  mount_bg /tmp/m1-mount.log || return 1
  mkdir -p "$MNT/tree"
  t0=$SECONDS
  timeout -s KILL "${STEP_TIMEOUT:-3000}" cp -Rp "$src/." "$MNT/tree/" || { gfail m1-copy "the copy failed"; return 1; }
  sync
  h1=$(tree_hash "$MNT/tree")
  [ "$h1" = "$h0" ] || { gfail m1-copy "tree hash on the mount $h1, source $h0"; return 1; }
  unmount_wait || return 1
  echo "TWO ok step=m1-copy files=$(find "$src" -type f | wc -l) copy_s=$((SECONDS - t0)) hash=$h0"
}

# On m2: mount the branch m1 read-only, compare the hash, check that a write fails.
guest_read() {
  trap guest_cleanup EXIT
  local h want
  mount_bg /tmp/m2-mount.log --read-only --branch m1 || return 1
  h=$(tree_hash "$MNT/tree"); want=$(cat /shared/hash)
  [ "$h" = "$want" ] || { gfail m2-read "tree hash on m2 $h, on m1 $want"; return 1; }
  if (echo x >"$MNT/new.txt") 2>/tmp/m2-write.err; then gfail m2-read "a write on m2 was accepted"; return 1; fi
  grep -q 'Read-only file system' /tmp/m2-write.err || { gfail m2-read "write error on m2: $(cat /tmp/m2-write.err)"; return 1; }
  unmount_wait || return 1
  echo "TWO ok step=m2-read hash=$h"
}

# A step of the in-container work, for the driver.
case "${1:-}" in
  guest-write) guest_write; exit $? ;;
  guest-read) guest_read; exit $? ;;
esac

# ---- On the host ------------------------------------------------------------
P=slicefs2m
SERVER=${1:-}
case "$SERVER" in
  versitygw) S3_HOST=s3v; S3_PORT=7070 ;;
  rustfs) S3_HOST=s3r; S3_PORT=9000 ;;
  *) sed -n '2,12p' "${BASH_SOURCE[0]}" >&2; exit 2 ;;
esac
TREE=${TREE:-boost}
case "$TREE" in boost|small) ;; *) echo "TREE must be boost or small" >&2; exit 2 ;; esac
COMPOSE=(docker compose -f "$HERE/two-machine.yml" -p "$P" --profile "$SERVER")
export REPO SLICEFS_TARGET_VOL="${SLICEFS_TARGET_VOL:-slicefs-target}" SLICEFS_CARGO_VOL="${SLICEFS_CARGO_VOL:-slicefs-cargo}" \
  BOOST_VOL="${BOOST_VOL:-slicefs-boost-data}"
RESULT_DIR=$REPO/target/two-machine
RESULT=$RESULT_DIR/$SERVER-$TREE.result
FINAL=
SHOWN=0   # 1 when a guest has printed the FAILED line already
# Boost runs in release (as boost-docker.sh does); the small tree runs in debug.
if [ "$TREE" = boost ]; then PROFILE_FLAG=--release; BINDIR=/target/release; else PROFILE_FLAG=; BINDIR=/target/debug; fi
RUN_ID=run$(date +%s)

cleanup() {
  local rc=$?
  "${COMPOSE[@]}" down -v --remove-orphans -t 2 </dev/null >/dev/null 2>&1 || true
  docker rm -f -v slicefs2m-m1 slicefs2m-m2 slicefs2m-s3v slicefs2m-s3r </dev/null >/dev/null 2>&1 || true
  [ -n "$FINAL" ] || FINAL="TWO FAILED step=driver: the script ended with status $rc"
  mkdir -p "$RESULT_DIR"; printf '%s\n' "$FINAL" >"$RESULT"
  [ $rc -eq 0 ] || [ "$SHOWN" = 1 ] || echo "$FINAL"
  exit $rc
}

# die <step> <reason>: the guest has printed its own FAILED line when it has /shared/failed.
die() {
  local line
  line=$(docker exec slicefs2m-m2 cat /shared/failed 2>/dev/null </dev/null || true)
  if [ -n "$line" ]; then SHOWN=1; else line="TWO FAILED step=$1: $2"; fi
  FINAL=$line
  exit 1
}

# gexec <container> <guest step>: a step in a private mount namespace, with a time limit.
gexec() {
  local c=$1; shift
  timeout "${STEP_TIMEOUT:-3000}" docker exec -e B="$BINDIR/slicefs" -e STORE_TOOL="$BINDIR/slicefs-store" -e RUN_ID="$RUN_ID" \
    -e S3_ENDPOINT="http://$S3_HOST:$S3_PORT" -e TREE="$TREE" -e BOOST_VERSION="${BOOST_VERSION:-1_85_0}" \
    -e STEP_TIMEOUT="${STEP_TIMEOUT:-3000}" "$c" unshare -m --propagation private /dk/two-machine.sh "$@" </dev/null
}

main() {
  trap cleanup EXIT
  trap 'exit 130' INT TERM HUP
  rm -f "$RESULT"
  docker build -q -t slicefs-fusetest "$HERE" >/dev/null </dev/null || die image "image build"
  docker volume create "$SLICEFS_TARGET_VOL" >/dev/null </dev/null
  docker volume create "$SLICEFS_CARGO_VOL" >/dev/null </dev/null
  docker volume create "$BOOST_VOL" >/dev/null </dev/null
  "${COMPOSE[@]}" down -v --remove-orphans -t 2 </dev/null >/dev/null 2>&1 || true
  local start=$SECONDS jobs=""
  "${COMPOSE[@]}" up -d </dev/null >/dev/null || die setup "compose up"
  [ -n "${CARGO_BUILD_JOBS:-}" ] && jobs="-j $CARGO_BUILD_JOBS"
  # shellcheck disable=SC2086
  docker exec -w /src slicefs2m-m1 cargo build -q --locked -p slicefs-cli -p storage-cli --features slicefs-cli/s3 $PROFILE_FLAG $jobs </dev/null \
    || die build "cargo build"
  # Both containers must be 45 s old before the first mount (see run.sh).
  local w=$((45 - (SECONDS - start))); [ $w -le 0 ] || sleep "$w"
  gexec slicefs2m-m1 guest-write || die m1-copy "the step failed"
  gexec slicefs2m-m2 guest-read || die m2-read "the step failed"
  FINAL="TWO ok server=$SERVER tree=$TREE hash=$(docker exec slicefs2m-m2 cat /shared/hash </dev/null)"
  echo "$FINAL"
}

main
