#!/bin/bash
# The two-machine test of Phase 41 (INT-05, criterion 3): two SliceFS containers and an
# S3 emulator under one Docker Compose file (two-machine.yml), project slicefs2m.
# Mounts happen inside the containers only.
#
#   two-machine.sh versitygw|rustfs
#
# Steps (each prints "TWO ok step=<name> ..."):
#   m1-copy   m1 makes the store s3://sf/<run> on the emulator (store create, seed --name base,
#             root clone --name m1), mounts its branch (the host name, m1), copies the tree, compares the tree hash with the source, unmounts
#   s3-one-store-process  m1 mounts its branch with --local-dir /local (the store process) and a
#             clone of base with --local-dir /local at a second mount point: it joins (its
#             process holds no /dev/fuse); a third mount with --local-dir /local2 is refused
#             with status 1 and the text that names --local-dir and both values; root list with
#             --local-dir /local2 shows both mount points; both unmount (R8 of Phase 61: the
#             ctl/ folder of an s3:// store is in the run folder, the same for each --local-dir)
#   gc-cut    m1 runs gc-cut.sh (R7 of Phase 61, MULTI-03) on a second, small s3:// store of
#             the run (s3://<bucket>/gc-<run>, only the tag base), not on the store with the tree:
#             slicefs gc in another process with --local-dir /local-gc beside two joined
#             roots with an uncommitted sibling hit on a pack that no commit names, a
#             read-only and a tag mount; every file reads back, scrub is clean, then GC
#             frees the dropped pack (it must end with RESULT gc-cut: PASS)
#   m2-read   m2 mounts the branch m1 read-only, compares the tree hash, and checks that a
#             write fails with a read-only error
#   kill      m1 writes and commits 20 files, starts a large write, and the host runs
#             docker kill on the m1 container, then docker compose start m1 (the volume
#             /local with the write log stays)
#   kill-remount  m1 mounts its branch again, with no --force-takeover: the mount must be up
#             in under 60 s and the 20 files and the tree must read back
#   follow    m2 mounts the branch m1 read-only with --follow-interval 2 and keeps a file open;
#             m1 changes that file, adds a file and commits; m2 must show the new file within
#             10 s, and the open file must keep its old bytes
#   packs     the number of packs of the store before the copy and at the end (the pack count
#             of research pitfall 4), and the peak memory (VmHWM) of each daemon, which must
#             stay below 512 MiB
# The last line is "TWO ok server=<s> tree=<t> hash=<h> remount_s=<n> follow_s=<n> packs_before=<n>
# packs_after=<n> m1_peak_rss_mib=<n> m2_peak_rss_mib=<n>", or "TWO FAILED step=<name>: <reason>"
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
# Each slicefs call in a container gets SLICEFS_RUN_DIR, a folder of the run in /tmp of the
# container (the run folder of R8), never the state folder of a user.
# The script ends with every container of the project stopped and removed by name.
set -euo pipefail
HERE=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); REPO=$(cd "$HERE/../.." && pwd)
. "$HERE/seed-flow.sh"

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

# rss_note: keep the largest VmHWM (KiB) of the daemon in /shared/<host>.rss. The high-water
# mark only grows, so the last look before the daemon ends gives its peak.
rss_note() {
  local kb cur=0 f; f=/shared/$(hostname).rss
  kb=$(awk '/^VmHWM:/{print $2}' "/proc/$MP/status" 2>/dev/null) || true
  [ -n "$kb" ] || return 0
  [ -f "$f" ] && cur=$(cat "$f")
  [ "$kb" -le "$cur" ] || echo "$kb" >"$f"
  return 0
}

# Unmount, wait for the daemon (it commits first; up to 15 min), wait for the mount point to go.
# The peak memory is read before the unmount and on each look at the daemon, because the
# commit at the end uploads the packs.
unmount_wait() {
  local i
  rss_note
  if ! timeout -s KILL 60 "$B" "${G[@]}" unmount "$MNT" >/dev/null 2>&1; then
    fusermount -u "$MNT" 2>/dev/null || { gfail unmount "unmount of $MNT failed"; return 1; }
  fi
  for i in $(seq 1 1800); do kill -0 "$MP" 2>/dev/null || break; rss_note; sleep 0.5; done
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

# The number of packs of the store (the field packs of `slicefs stats`).
store_packs() { "$B" "${G[@]}" --json stats "$STORE" 2>/dev/null | jq -r '.packs'; }

# wait_file <path> <seconds>: wait for a file of the other machine; stop at once when a step has failed.
wait_file() {
  local i
  for i in $(seq 1 $(($2 * 5))); do
    [ -f "$1" ] && return 0
    [ -f /shared/failed ] && return 1
    sleep 0.2
  done
  return 1
}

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
  # The branch m1 is the host name of this container, so the mounts here with no --branch use it.
  sl() { "$B" "${G[@]}" "$@"; }
  seed_flow sl "$STORE" /tmp/seed base m1 >/tmp/seed.log 2>&1 || { gfail seed "$(tail -n 3 /tmp/seed.log | tr '\n' ' ')"; return 1; }
  store_packs >/shared/packs_before
  [ -s /shared/packs_before ] || { gfail packs "slicefs stats gave no pack count"; return 1; }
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

# On m1: one store process for one s3:// store, whatever --local-dir a mount gives (R8).
ONE_B=/mnt/sf-one-b
ONE_C=/mnt/sf-one-c
PB_ONE=
one_cleanup() {
  if [ -n "$PB_ONE" ]; then kill -9 "$PB_ONE" 2>/dev/null || true; fi
  umount -l "$ONE_B" 2>/dev/null || true
  umount -l "$ONE_C" 2>/dev/null || true
}
guest_one() {
  trap 'guest_cleanup; one_cleanup' EXIT
  local i rc G2 list
  G2=(--s3-endpoint "${S3_ENDPOINT:-}" --s3-path-style --s3-allow-http --local-dir /local2)
  for i in one-b one-c; do
    timeout -s KILL 120 "$B" "${G[@]}" root clone "$STORE" base --name "$i" >/tmp/one-clone.log 2>&1 \
      || { gfail s3-one-store-process "root clone $i: $(tail -n 2 /tmp/one-clone.log | head -c 300 | tr '\n' ' ')"; return 1; }
  done
  mount_bg /tmp/one-a.log || return 1
  mkdir -p "$ONE_B" "$ONE_C"
  "$B" "${G[@]}" mount --store "$STORE" --branch one-b "$ONE_B" </dev/null >/tmp/one-b.log 2>&1 &
  PB_ONE=$!
  for i in $(seq 1 1200); do
    mountpoint -q "$ONE_B" && break
    kill -0 "$PB_ONE" 2>/dev/null || break
    sleep 0.05
  done
  mountpoint -q "$ONE_B" || { gfail s3-one-store-process "no second mount point in 60 s: $(tail -n 5 /tmp/one-b.log | tr '\n' ' ')"; return 1; }
  if ls -l "/proc/$PB_ONE/fd" 2>/dev/null | grep -q '/dev/fuse'; then
    gfail s3-one-store-process "the second mount holds /dev/fuse: it is a second store process"; return 1
  fi
  rc=0
  timeout -s KILL 60 "$B" "${G2[@]}" mount --store "$STORE" --branch one-c "$ONE_C" </dev/null >/tmp/one-c.log 2>&1 || rc=$?
  [ "$rc" = 1 ] || { gfail s3-one-store-process "a mount with --local-dir /local2 ended with status $rc, want 1: $(tail -n 3 /tmp/one-c.log | tr '\n' ' ')"; return 1; }
  grep -qF -- '--local-dir: the store process has /local, this mount has /local2' /tmp/one-c.log \
    || { gfail s3-one-store-process "the refusal does not name --local-dir and both values: $(tail -n 3 /tmp/one-c.log | tr '\n' ' ')"; return 1; }
  mountpoint -q "$ONE_C" && { gfail s3-one-store-process "the refused mount is mounted"; return 1; }
  list=$(timeout -s KILL 60 "$B" "${G2[@]}" root list "$STORE" 2>&1) || { gfail s3-one-store-process "root list with --local-dir /local2: $list"; return 1; }
  echo "$list" | grep -qF "$MNT" && echo "$list" | grep -qF "$ONE_B" \
    || { gfail s3-one-store-process "root list with --local-dir /local2 does not show both mount points: $(echo "$list" | tr '\n' ' ')"; return 1; }
  timeout -s KILL 60 "$B" "${G[@]}" unmount "$ONE_B" >/tmp/one-b-unmount.log 2>&1 \
    || { gfail s3-one-store-process "unmount of $ONE_B: $(tail -n 2 /tmp/one-b-unmount.log | tr '\n' ' ')"; return 1; }
  for i in $(seq 1 120); do kill -0 "$PB_ONE" 2>/dev/null || break; sleep 0.5; done
  kill -0 "$PB_ONE" 2>/dev/null && { gfail s3-one-store-process "the second mount did not exit in 60 s"; return 1; }
  wait "$PB_ONE" || { PB_ONE=; gfail s3-one-store-process "the second mount ended with an error status"; return 1; }
  PB_ONE=
  unmount_wait || return 1
  echo "TWO ok step=s3-one-store-process"
}

# On m1: the named proof test of E1 (R7) on a second s3:// store of the run, gc-<run>, with
# only the tag base (seed.txt). The store of the run is too large for the bounds of the step:
# a gc round reads each node of each live root, and each object that it copies, with one
# request at a time. On the Boost tree (77655 files, 232 MB, 51 packs) the first `slicefs gc`
# took more than 20 min on rustfs (its first round about 12 min; 2026-12-22), so each gc call
# of the step hit its bound. GC_BOUND is the bound of one gc call on the emulator: 60 s, about
# twice the longest call measured on versitygw with a small store (30 s; the whole gc-cut step
# took 155 s).
guest_gc_cut() {
  trap guest_cleanup EXIT
  local rc=0 gs="s3://$BUCKET/gc-${RUN_ID:-none}"
  rm -rf /tmp/gc-seed; mkdir -p /tmp/gc-seed; echo seed-file >/tmp/gc-seed/seed.txt
  sl() { "$B" "${G[@]}" "$@"; }
  seed_flow sl "$gs" /tmp/gc-seed base - >/tmp/gc-seed.log 2>&1 \
    || { gfail gc-cut "the seed of $gs: $(tail -n 3 /tmp/gc-seed.log | tr '\n' ' ')"; return 1; }
  GC_STORE="$gs" GC_ARGS="--s3-endpoint ${S3_ENDPOINT:-} --s3-path-style --s3-allow-http" GC_LOCAL=/local \
    GC_OTHER_LOCAL=/local-gc GC_RUN_DIR="${SLICEFS_RUN_DIR:-/tmp/slicefs-run}" GC_BOUND=60 \
    /dk/gc-cut.sh "$B" </dev/null >/tmp/gc-cut.log 2>&1 || rc=$?
  cat /tmp/gc-cut.log
  [ "$rc" = 0 ] && [ "$(tail -n 1 /tmp/gc-cut.log)" = "RESULT gc-cut: PASS" ] \
    || { gfail gc-cut "gc-cut.sh ended with status $rc: $(grep 'FAIL' /tmp/gc-cut.log | head -n 3 | tr '\n' ' ')"; return 1; }
  echo "TWO ok step=gc-cut"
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

# On m1: write 20 files and commit them, start a large write, tell the driver, wait for docker kill.
guest_kill() {
  trap guest_cleanup EXIT
  local i size
  mount_bg /tmp/m1-kill-mount.log --commit-interval 0 || return 1
  mkdir -p "$MNT/kill" "$MNT/follow"
  for i in $(seq 1 20); do
    gen "kill-$i" $((30000 + i * 1000)) | dd of="$MNT/kill/f$i.bin" conv=fsync status=none || { gfail kill "write of file $i"; return 1; }
  done
  gen old 4194304 | dd of="$MNT/follow/old.bin" bs=1M conv=fsync status=none || { gfail kill "write of old.bin"; return 1; }
  timeout -s KILL 300 "$B" "${G[@]}" root commit "$STORE" -m before-kill >/tmp/kill-commit.log 2>&1 \
    || { gfail kill "the commit before the kill failed: $(tail -n 2 /tmp/kill-commit.log | head -c 300 | tr '\n' ' ')"; return 1; }
  # A large write that is still running when the container dies: 1 MiB at a time, 400 MiB at most.
  ( for i in $(seq 1 400); do dd if=/dev/urandom bs=1M count=1 status=none >>"$MNT/big.bin" || exit 1; sleep 0.05; done ) &
  for i in $(seq 1 300); do
    size=$(stat -c %s "$MNT/big.bin" 2>/dev/null || echo 0)
    [ "$size" -ge 4194304 ] && break
    sleep 0.2
  done
  [ "$size" -ge 4194304 ] || { gfail kill "the large write did not start"; return 1; }
  rss_note
  touch /shared/kill-ready
  for i in $(seq 1 600); do [ -f /shared/failed ] && return 1; sleep 1; done
  gfail kill "the container was not killed in 10 min"
}

# On m1, after the restart: mount the same branch with no force, time it, read everything back; then
# change a file that m2 holds open, add a file and commit.
guest_remount() {
  trap guest_cleanup EXIT
  local i h t1 at_once=no
  mount_bg /tmp/m1-remount-mount.log --commit-interval 0 || return 1
  [ "$MOUNT_MS" -lt 60000 ] || { gfail kill-remount "the remount took $MOUNT_MS ms"; return 1; }
  echo "$MOUNT_MS" >/shared/remount_ms
  grep -q 'taking it at once' /tmp/m1-remount-mount.log && at_once=yes
  for i in $(seq 1 20); do
    cmp -s <(gen "kill-$i" $((30000 + i * 1000))) "$MNT/kill/f$i.bin" || { gfail kill-remount "file kill/f$i.bin reads back wrong"; return 1; }
  done
  cmp -s <(gen old 4194304) "$MNT/follow/old.bin" || { gfail kill-remount "follow/old.bin reads back wrong"; return 1; }
  h=$(tree_hash "$MNT/tree")
  [ "$h" = "$(cat /shared/hash)" ] || { gfail kill-remount "tree hash after the remount $h"; return 1; }
  echo "TWO ok step=kill-remount remount_ms=$MOUNT_MS at_once=$at_once machine_id=$([ -e /etc/machine-id ] && echo yes || echo no) files=20"
  wait_file /shared/m2-ready 900 || { gfail follow "m2 is not ready"; return 1; }
  gen new 4194304 >"$MNT/follow/old.bin" || { gfail follow "write of old.bin"; return 1; }
  echo new >"$MNT/follow/new.txt" || { gfail follow "write of new.txt"; return 1; }
  sync
  timeout -s KILL 300 "$B" "${G[@]}" root commit "$STORE" -m follow >/tmp/follow-commit.log 2>&1 \
    || { gfail follow "the commit failed: $(tail -n 2 /tmp/follow-commit.log | head -c 300 | tr '\n' ' ')"; return 1; }
  t1=$(date +%s%N)
  echo "$t1" >/shared/m1-committed
  wait_file /shared/m2-done 300 || { gfail follow "m2 did not finish"; return 1; }
  unmount_wait
}

# On m2: mount the branch m1 read-only with a follow interval of 2 s, keep a file open, wait for the
# next commit of m1, and time how long the new file takes to show.
guest_follow() {
  trap guest_cleanup EXIT
  local i t1 t2 ms
  mount_bg /tmp/m2-follow-mount.log --read-only --branch m1 --follow-interval 2 || return 1
  [ -f "$MNT/follow/old.bin" ] || { gfail follow "follow/old.bin is not in the branch that m2 sees"; return 1; }
  exec 3<"$MNT/follow/old.bin"
  touch /shared/m2-ready
  wait_file /shared/m1-committed 900 || { gfail follow "m1 did not commit"; return 1; }
  t1=$(cat /shared/m1-committed)
  for i in $(seq 1 300); do
    [ "$(cat "$MNT/follow/new.txt" 2>/dev/null)" = new ] && break
    sleep 0.1
  done
  t2=$(date +%s%N)
  ms=$(( (t2 - t1) / 1000000 )); [ "$ms" -ge 0 ] || ms=0
  [ "$(cat "$MNT/follow/new.txt" 2>/dev/null)" = new ] || { gfail follow "the new file did not show in 30 s"; return 1; }
  [ "$ms" -le 10000 ] || { gfail follow "the new file showed after $ms ms; the limit is 10000"; return 1; }
  cmp -s <(gen new 4194304) "$MNT/follow/old.bin" || { gfail follow "a new open of old.bin does not read the new commit"; return 1; }
  # A block that no read of the open descriptor touched before: the commit it was opened on.
  cmp -s <(dd bs=4096 skip=500 count=1 status=none <&3) <(gen old 4194304 | dd bs=4096 skip=500 count=1 status=none) \
    || { gfail follow "the open descriptor reads other bytes than the commit it was opened on"; return 1; }
  exec 3<&-
  echo "$ms" >/shared/follow_ms
  touch /shared/m2-done
  unmount_wait || return 1
  echo "TWO ok step=follow follow_ms=$ms"
}

# On m1, with no mount: the pack count at the end.
guest_stats() {
  local n; n=$(store_packs)
  [ -n "$n" ] || { gfail packs "slicefs stats gave no pack count"; return 1; }
  echo "$n" >/shared/packs_after
  echo "TWO ok step=packs before=$(cat /shared/packs_before) after=$n"
}

# A step of the in-container work, for the driver.
case "${1:-}" in
  guest-write) guest_write; exit $? ;;
  guest-one) guest_one; exit $? ;;
  guest-gc-cut) guest_gc_cut; exit $? ;;
  guest-read) guest_read; exit $? ;;
  guest-kill) guest_kill; exit $? ;;
  guest-remount) guest_remount; exit $? ;;
  guest-follow) guest_follow; exit $? ;;
  guest-stats) guest_stats; exit $? ;;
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
    -e STEP_TIMEOUT="${STEP_TIMEOUT:-3000}" -e SLICEFS_RUN_DIR="/tmp/slicefs-run-$RUN_ID" "$c" unshare -m --propagation private /dk/two-machine.sh "$@" </dev/null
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
  local start=$SECONDS jobs="" w
  "${COMPOSE[@]}" up -d </dev/null >/dev/null || die setup "compose up"
  [ -n "${CARGO_BUILD_JOBS:-}" ] && jobs="-j $CARGO_BUILD_JOBS"
  # shellcheck disable=SC2086
  docker exec -w /src slicefs2m-m1 cargo build -q --locked -p slicefs-cli -p storage-cli --features slicefs-cli/s3 $PROFILE_FLAG $jobs </dev/null \
    || die build "cargo build"
  # Both containers must be 45 s old before the first mount (see run.sh).
  local w=$((45 - (SECONDS - start))); [ $w -le 0 ] || sleep "$w"
  gexec slicefs2m-m1 guest-write || die m1-copy "the step failed"
  gexec slicefs2m-m1 guest-one || die s3-one-store-process "the step failed"
  gexec slicefs2m-m1 guest-gc-cut || die gc-cut "the step failed"
  gexec slicefs2m-m2 guest-read || die m2-read "the step failed"

  # The kill: m1 runs in the background; when it says that its write runs, the container is killed.
  local kp fp i
  gexec slicefs2m-m1 guest-kill & kp=$!
  for i in $(seq 1 1200); do
    docker exec slicefs2m-m2 test -f /shared/kill-ready </dev/null 2>/dev/null && break
    kill -0 "$kp" 2>/dev/null || break
    sleep 0.5
  done
  docker exec slicefs2m-m2 test -f /shared/kill-ready </dev/null 2>/dev/null || { wait "$kp" || true; die kill "m1 did not reach the large write"; }
  docker kill slicefs2m-m1 </dev/null >/dev/null || die kill "docker kill"
  wait "$kp" || true
  "${COMPOSE[@]}" start m1 </dev/null >/dev/null 2>&1 || die kill-remount "compose start m1"
  start=$SECONDS
  # m2 follows while m1 restarts; the remount waits until the container is 45 s old.
  gexec slicefs2m-m2 guest-follow & fp=$!
  w=$((45 - (SECONDS - start))); [ $w -le 0 ] || sleep "$w"
  gexec slicefs2m-m1 guest-remount || { wait "$fp" || true; die kill-remount "the step failed"; }
  wait "$fp" || die follow "the step failed"
  gexec slicefs2m-m1 guest-stats || die packs "the step failed"

  local m1 m2 rs
  shared() { docker exec slicefs2m-m2 cat "/shared/$1" </dev/null; }
  m1=$(( $(shared m1.rss) / 1024 )); m2=$(( $(shared m2.rss) / 1024 ))
  [ "$m1" -lt 512 ] && [ "$m2" -lt 512 ] || die rss "peak memory of a daemon: m1 $m1 MiB, m2 $m2 MiB; the limit is 512 MiB"
  rs=$(awk -v a="$(shared remount_ms)" -v b="$(shared follow_ms)" 'BEGIN { printf "remount_s=%.2f follow_s=%.1f", a / 1000, b / 1000 }')
  FINAL="TWO ok server=$SERVER tree=$TREE hash=$(shared hash) $rs packs_before=$(shared packs_before) packs_after=$(shared packs_after) m1_peak_rss_mib=$m1 m2_peak_rss_mib=$m2"
  echo "$FINAL"
}

main
