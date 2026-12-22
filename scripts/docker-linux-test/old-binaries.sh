#!/bin/bash
# The release binaries v2.6.0 and v2.7.0 on a store that this build made and
# that has a store index in `sindex/` (Phase 57, docs/design/store-index.md) and
# records of bad copies in `badcopy/` (#719, docs/design/store-format.md), inside
# the container only. They must ignore both folders: open, write, scrub and gc
# the store with no harm, and keep each key of `sindex/`, each index object of
# `snap/` and each record of `badcopy/`.
# Usage: [INDEXED=1] old-binaries.sh <new-binary> <binaries-dir> [store-dir]
# <binaries-dir> holds v2.6.0/slicefs and v2.7.0/slicefs (run.sh mode
# old-binaries downloads them and checks their SHA256SUMS line).
# Without [store-dir], the script makes the base store itself, with <new-binary>
# and default settings: `store create`, `seed` of a small tree (a few files with
# a known sha256, one above 1 MiB) as the tag `base`, `root clone` of the tag as
# the branch `main`, and then this build runs `gc` on it once, so the base has
# a store index (`sindex/` and its objects in `snap/`). With [store-dir] (plan
# 57-11: a store that this build indexed and whose scrub may have written
# records; it must have the tag `base`), the script copies that store and puts
# no probe record in it; the read back then checks only the file that the old
# binary wrote.
# With INDEXED=1 and no [store-dir] (plan 57-11), this build also mounts the
# branch `main` writable after its gc, writes the file indexed.bin and
# unmounts: its commit writes a delta key, so the base store has a real index
# with a base and a delta. The script fails when the gc gives no `store index:
# built` line or when no delta key is there after the write. Then this build
# clones the tag `base` as the branch `idx-doomed`, writes the file doomed.bin
# on it the same way (a second delta), and keeps the names of the packs that
# this write added: the index names them (WR-03 to WR-08 review of phase 57,
# gap of IN-06).
# For each tag, on a fresh copy of the base store in /tmp/old-bin/<tag>:
#   store-create  (a fact, no ok/FAIL: the old `store create` on the copy, once
#                  before the probe folder is there as a control, once after it.
#                  v2.6.0 has no `store create`: its answer is a usage error.)
#   root-create   the old `root create` (an empty branch) and `root clone` of
#                 the tag `base` as the branch `feat-<tag>`; both exit 0
#   branch-write  the old `mount --branch feat-<tag>` (writable); a new file of
#                 known bytes; unmount; exit 0; the daemon ends in 15 s
#   scrub         the old `scrub`; exit 0 (the store has no damage); the
#                 files of sindex/ and the records of badcopy/ stay
#   gc            the old `gc`; exit 0
#   old-gc-keeps-index  after the old `gc`: sindex/ has the same files as
#                 before it, each file of snap/ that was there before stays, and
#                 each record of `badcopy/` stays
#   old-delete-indexed  (INDEXED=1, no [store-dir]) the old binary mounts
#                 `idx-doomed` writable, removes doomed.bin and unmounts
#   old-gc-deletes-indexed-pack  (INDEXED=1, no [store-dir]) the old `gc`
#                 (exit 0) deletes at least one pack that the delta of
#                 doomed.bin names, and the files of sindex/ do not change
#   new-write-after-old-delete  (INDEXED=1, no [store-dir]) this build mounts
#                 `idx-doomed` writable (a lazy writer: the index names the
#                 deleted pack), writes doomed.bin again and unmounts; then it
#                 mounts the branch read-only and checks the sha256
#   rehash-dry-run the old `rehash --branch feat-<tag> --dry-run --to sha256`; exit
#                 0; the tree listing (names, kinds, sizes) is the same before and
#                 after. A fact line `rehash-dry-run-control` first gives the
#                 answer on a copy with no probe folder and no --branch.
#   read-back     this build mounts the branch read-only and checks the sha256
#                 of the new file and of each seeded file
#   new-gc-after-old  this build mounts each branch read-only (`main` and
#                 feat-<tag>) and checks the sha256 of each file that it must
#                 have (the seeded files, indexed.bin of this build on `main`
#                 with INDEXED=1, new.bin of the old binary on feat-<tag>); then
#                 this build runs `gc` with exit 0. Its `store index:` line is a
#                 fact line `fact <tag> new-gc ...`.
# The index is the real one of this build (the `gc` of the base store, or the
# given store). The probe record is a record as this build writes it:
# `badcopy/<pack>-<id>` (the key of a pack of the store and an object ID), a
# value file of 24 random bytes (the version of a directory store) and an
# empty value, and an empty file `lock-badcopy` in the store root (the engine
# keeps a `lock-<space>` file beside each space folder). The object ID is not
# in the pack, so the record changes nothing for this build either.
# Each step prints `<tag> <name>: ok` or `<tag> <name>: FAIL` at column 0, and
# nothing else on that line; details are indented lines. Each fact prints as
# `fact <tag> <name> key=value ...`. The exit code is 1 when a step failed. A
# failed step never stops the later steps.
B=$1; OLD=$2; GIVEN=${3:-}
W=/tmp/old-bin; R=$W/work; MNT=$W/mnt; F=0; MP=
TAGS="v2.6.0 v2.7.0"
[ -x "$B" ] || { echo "usage: $0 <new-binary> <binaries-dir> [store-dir]" >&2; exit 2; }
for t in $TAGS; do [ -x "$OLD/$t/slicefs" ] || { echo "no binary $OLD/$t/slicefs" >&2; exit 2; }; done
# On each exit (also after a failed step), stop a daemon that still runs and
# remove its mount.
trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $MNT 2>/dev/null' EXIT
# step TAG NAME FUNCTION: FUNCTION runs in this shell (it sets MP) and its output
# goes to a log; each command in it has its own `timeout`. On a failure the last
# lines of the log are printed indented, after the step line.
step(){ local tag=$1 n=$2; shift 2
  if "$@" > $W/step.log 2>&1; then echo "$tag $n: ok"
  else echo "$tag $n: FAIL"; F=1; tail -n 8 $W/step.log | sed 's/^/    | /'; fi; }
# The listing of a tree: names, kinds and sizes (no times).
tree(){ (cd "$1" && find . -printf '%P\t%y\t%s\n' | LC_ALL=C sort); }
# Wait until $MNT is a mount point (bounded: 20 s), or give up.
wait_mount(){ for i in $(seq 1 40); do mountpoint -q $MNT && return 0; sleep 0.5; done; return 1; }
# Unmount with BIN, then wait for the daemon (bounded: 15 s). 0 only when the
# daemon ended with status 0 and the mount point is gone.
unmount_wait(){ local bin=$1 rc=0
  timeout -s KILL 15 $bin unmount $MNT >/dev/null 2>&1 || rc=1
  for i in $(seq 30); do kill -0 $MP 2>/dev/null || break; sleep 0.5; done
  if kill -0 $MP 2>/dev/null; then echo "daemon still running 15 s after unmount"; kill -9 $MP; rc=1
  else wait $MP || { echo "daemon status $?"; rc=1; }; fi
  MP=
  for i in $(seq 20); do mountpoint -q $MNT || break; sleep 0.5; done
  mountpoint -q $MNT && { echo "mount point still there"; umount -l $MNT; rc=1; }
  return $rc; }
# Mount with BIN (the rest are mount arguments); 0 when mounted.
mount_bg(){ local bin=$1 store=$2; shift 2
  $bin mount --store $store "$@" $MNT </dev/null > $W/mount.log 2>&1 &
  MP=$!
  wait_mount || { echo "not mounted in 20 s"; tail -n 5 $W/mount.log; kill -9 $MP 2>/dev/null; MP=; umount -l $MNT 2>/dev/null; return 1; }; }

rm -rf $W; mkdir -p $R $MNT $W/src/sub
if [ -n "$GIVEN" ]; then
  [ -d "$GIVEN" ] || { echo "no store dir $GIVEN" >&2; exit 2; }
  cp -a "$GIVEN" $R/base
  echo "base store: copy of the given store (no probe folder is made)"
else
  # The base store: default settings, a small tree with known sums.
  echo "seed-file-a" > $W/src/a.txt
  printf 'seed-file-b\n%.0s' $(seq 1 200) > $W/src/sub/b.txt
  head -c 1572864 /dev/urandom > $W/src/big.bin
  (cd $W/src && sha256sum a.txt sub/b.txt big.bin > $W/seed.sums)
  . /dk/seed-flow.sh
  if seed_flow "$B" $R/base $W/src base main > $W/base.log 2>&1; then echo "base store: made by the new binary"
  else echo "base store: FAIL"; cat $W/base.log; exit 1; fi
  # The store index of this build: its first gc builds it.
  if timeout -s KILL 300 $B gc $R/base > $W/base-gc.log 2>&1 && [ -n "$(find $R/base/sindex -type f 2>/dev/null)" ]; then
    echo "base store: indexed by the new binary ($(find $R/base/sindex -type f | wc -l) keys in sindex/)"
  else echo "base store: FAIL (no store index after gc)"; cat $W/base-gc.log; exit 1; fi
  if [ "${INDEXED:-}" = 1 ]; then
    grep -q '^store index: built ' $W/base-gc.log || { echo "base store: FAIL (the gc did not build the index)"; cat $W/base-gc.log; exit 1; }
    echo "fact base gc $(grep '^store index: ' $W/base-gc.log)"
    # A commit of this build on the indexed store: it writes a delta key.
    head -c 131072 /dev/urandom > $W/indexed.bin; IDXSUM=$(sha256sum < $W/indexed.bin | cut -d' ' -f1)
    iw(){ mount_bg $B $R/base --branch main || return 1
      timeout -s KILL 60 cp $W/indexed.bin $MNT/indexed.bin && timeout -s KILL 60 sync -f $MNT/indexed.bin || { unmount_wait $B; return 1; }
      unmount_wait $B; }
    if iw > $W/base-write.log 2>&1 && [ -n "$(find $R/base/sindex -type f -name 'd-*' 2>/dev/null)" ]; then
      echo "base store: a write of this build on main wrote a delta"
    else echo "base store: FAIL (no delta key after the write of this build)"; cat $W/base-write.log; exit 1; fi
    # A second delta: doomed.bin on its own branch. The packs that this
    # write adds are named by the index; the old binary frees them below.
    head -c 262144 /dev/urandom > $W/doomed.bin; DOOMSUM=$(sha256sum < $W/doomed.bin | cut -d' ' -f1)
    (cd $R/base/pack && find . -type f | LC_ALL=C sort) > $W/packs.before
    dw(){ timeout -s KILL 60 $B root clone $R/base base --name idx-doomed || return 1
      mount_bg $B $R/base --branch idx-doomed || return 1
      timeout -s KILL 60 cp $W/doomed.bin $MNT/doomed.bin && timeout -s KILL 60 sync -f $MNT/doomed.bin || { unmount_wait $B; return 1; }
      unmount_wait $B; }
    if dw > $W/base-doomed.log 2>&1 && [ "$(find $R/base/sindex -type f -name 'd-*' | wc -l)" -ge 2 ]; then
      echo "base store: a write of this build on idx-doomed wrote a second delta"
    else echo "base store: FAIL (no second delta key after the write on idx-doomed)"; cat $W/base-doomed.log; exit 1; fi
    DOOMED=$(comm -13 $W/packs.before <(cd $R/base/pack && find . -type f | LC_ALL=C sort))
    [ -n "$DOOMED" ] || { echo "base store: FAIL (the write on idx-doomed added no pack)"; exit 1; }
    echo "fact base index-keys manifests=$(find $R/base/sindex -type f -name 'm-*' | wc -l) deltas=$(find $R/base/sindex -type f -name 'd-*' | wc -l) snap-files=$(find $R/base/snap -type f | wc -l) doomed-packs=$(printf '%s\n' "$DOOMED" | grep -c .)"
  fi
fi
# check_branch BRANCH FILE SUM ...: the files and sums that the branch must have.
check_branch(){ local br=$1 rc=0; shift
  mount_bg $B $C --read-only --branch $br || return 1
  while [ $# -gt 0 ]; do
    [ "$(timeout -s KILL 60 sha256sum < $MNT/$1 | cut -d' ' -f1)" = "$2" ] || { echo "$br/$1: sha256 differs"; rc=1; }
    shift 2; done
  if [ -z "$GIVEN" ]; then (cd $MNT && timeout -s KILL 60 sha256sum -c --strict --quiet $W/seed.sums) || { echo "$br: seeded files: sha256 differs"; rc=1; }; fi
  unmount_wait $B || rc=1
  return $rc; }
head -c 262144 /dev/urandom > $W/new.bin; NEWSUM=$(sha256sum < $W/new.bin | cut -d' ' -f1)

for tag in $TAGS; do
  O=$OLD/$tag/slicefs; C=$R/$tag; BR=feat-${tag//./-}
  echo "== $tag: $($O --version 2>&1)"
  cp -a $R/base $C
  # store-create: the control before the probe folder, then the run after it.
  tree $C > $W/tree.before
  out=$(timeout -s KILL 30 $O store create $C 2>&1 </dev/null); rc=$?
  echo "fact $tag store-create-control exit=$rc line=$(printf '%s' "$out" | head -n 1)"
  if [ -z "$GIVEN" ]; then
    P=$(cd $C/pack && find . -type f | head -n 1 | xargs basename)
    mkdir -p $C/badcopy; head -c 24 /dev/urandom > "$C/badcopy/$P-1e$(printf '%064d' 7)"; : > $C/lock-badcopy
  fi
  tree $C > $W/tree.before
  out=$(timeout -s KILL 30 $O store create $C 2>&1 </dev/null); rc=$?
  tree $C > $W/tree.after
  if cmp -s $W/tree.before $W/tree.after; then same=same; else same=changed; fi
  echo "fact $tag store-create exit=$rc line=$(printf '%s' "$out" | head -n 1) tree=$same"
  [ $same = changed ] && diff $W/tree.before $W/tree.after | head -n 5 | sed 's/^/    | /'

  rc_(){ timeout -s KILL 60 $O root create $C --name empty-${tag//./-} && timeout -s KILL 60 $O root clone $C base --name $BR; }
  step $tag root-create rc_

  # branch-write: a writable mount by the old binary, one new file.
  bw(){ mount_bg $O $C --branch $BR || return 1
    timeout -s KILL 60 cp $W/new.bin $MNT/new.bin && timeout -s KILL 60 sync -f $MNT/new.bin
    local s; s=$(sha256sum < $MNT/new.bin | cut -d' ' -f1); [ "$s" = "$NEWSUM" ] || { echo "sha256 differs inside the mount"; unmount_wait $O; return 1; }
    unmount_wait $O; }
  step $tag branch-write bw

  # The store index is in sindex/ (owner answer of plan 57-01), and its runs
  # and filters are in snap/. The old binaries must keep each key of sindex/
  # and each object of snap/ (research F14: an old collector keeps role 3 and
  # role 4 objects), and must not change or remove any record of badcopy/.
  idx_list(){ (cd $C && find sindex snap -type f ! -name 'lock-*' 2>/dev/null | LC_ALL=C sort); }
  sindex_list(){ (cd $C && find sindex -type f ! -name 'lock-*' 2>/dev/null | LC_ALL=C sort); }
  rec_list(){ (cd $C && find badcopy -type f -exec sha256sum {} + 2>/dev/null | LC_ALL=C sort); }
  RECS=$(rec_list)
  [ -n "$RECS" ] || echo "    | note: the store has no record"
  [ -n "$(cd $C && find sindex -type f 2>/dev/null)" ] || echo "    | note: the store has no store index"
  kept(){ local before=$1 what=$2 gone
    [ -d $C/sindex ] || { echo "$what: sindex/ is gone"; return 1; }
    gone=$(comm -23 <(printf '%s\n' "$before") <(idx_list))
    [ -z "$gone" ] || { echo "$what removed: $gone"; return 1; }
    [ "$(rec_list)" = "$RECS" ] || { echo "$what changed badcopy/"; return 1; }; }
  sc(){ local before; before=$(idx_list)
    timeout -s KILL 300 $O scrub $C || return 1
    kept "$before" scrub; }
  step $tag scrub sc
  GC_BEFORE=$(idx_list); SINDEX_BEFORE=$(sindex_list)
  gcs(){ timeout -s KILL 300 $O gc $C; }
  step $tag gc gcs
  ogk(){ kept "$GC_BEFORE" gc || return 1
    [ "$(sindex_list)" = "$SINDEX_BEFORE" ] || { echo "the files of sindex/ changed"; diff <(printf '%s\n' "$SINDEX_BEFORE") <(sindex_list) | head -n 5; return 1; }
    echo "kept $(printf '%s\n' "$GC_BEFORE" | grep -c .) files of sindex/ and snap/, $(printf '%s\n' "$RECS" | grep -c .) records of badcopy/"; }
  step $tag old-gc-keeps-index ogk

  # The old collector deletes a pack that the index names (IN-06 of the
  # phase 57 review): the old binary removes doomed.bin from idx-doomed, so
  # the packs of its write hold no live object, and the old `gc` deletes them.
  if [ -z "$GIVEN" ] && [ "${INDEXED:-}" = 1 ]; then
    od(){ mount_bg $O $C --branch idx-doomed || return 1
      timeout -s KILL 60 rm $MNT/doomed.bin && timeout -s KILL 60 sync || { unmount_wait $O; return 1; }
      unmount_wait $O; }
    step $tag old-delete-indexed od
    ogd(){ local gone
      timeout -s KILL 300 $O gc $C || return 1
      gone=$(comm -23 <(printf '%s\n' "$DOOMED") <(cd $C/pack && find . -type f | LC_ALL=C sort))
      [ -n "$gone" ] || { echo "the old gc deleted no pack that the index names"; return 1; }
      [ "$(sindex_list)" = "$SINDEX_BEFORE" ] || { echo "the files of sindex/ changed"; return 1; }
      echo "the old gc deleted $(printf '%s\n' "$gone" | grep -c .) of $(printf '%s\n' "$DOOMED" | grep -c .) packs that the index names"; }
    step $tag old-gc-deletes-indexed-pack ogd
    echo "fact $tag old-gc-deleted-indexed $(grep '^the old gc deleted ' $W/step.log || echo 'no count')"
    # This build: a lazy writer whose index names the deleted packs writes
    # the same bytes again (a dedup hit on a gone pack must store a copy),
    # and a read-only mount reads them back.
    nwd(){ mount_bg $B $C --branch idx-doomed || return 1
      [ ! -e $MNT/doomed.bin ] || { echo "doomed.bin is still on idx-doomed"; unmount_wait $B; return 1; }
      timeout -s KILL 60 cp $W/doomed.bin $MNT/doomed.bin && timeout -s KILL 60 sync -f $MNT/doomed.bin || { unmount_wait $B; return 1; }
      unmount_wait $B || return 1
      check_branch idx-doomed doomed.bin "$DOOMSUM"; }
    step $tag new-write-after-old-delete nwd
  fi

  # A control with no probe folder and no --branch: the answer of the old binary
  # on the base store alone (v2.6.0 asks for a commit on the branch of the host).
  cp -a $R/base $C.ctl
  out=$(timeout -s KILL 300 $O rehash --dry-run --to sha256 $C.ctl 2>&1 </dev/null); rc=$?
  echo "fact $tag rehash-dry-run-control exit=$rc line=$(printf '%s' "$out" | tail -n 1)"
  rm -rf $C.ctl
  tree $C > $W/tree.before
  rd(){ timeout -s KILL 300 $O rehash --branch $BR --dry-run --to sha256 $C || return 1; tree $C > $W/tree.after; cmp $W/tree.before $W/tree.after || { diff $W/tree.before $W/tree.after | head -n 8; return 1; }; }
  step $tag rehash-dry-run rd

  # read-back: this build, read-only.
  rb(){ mount_bg $B $C --read-only --branch $BR || return 1
    local rc=0
    [ "$(timeout -s KILL 60 sha256sum < $MNT/new.bin | cut -d' ' -f1)" = "$NEWSUM" ] || { echo "new.bin: sha256 differs"; rc=1; }
    if [ -z "$GIVEN" ]; then (cd $MNT && timeout -s KILL 60 sha256sum -c --strict --quiet $W/seed.sums) || { echo "seeded files: sha256 differs"; rc=1; }; fi
    unmount_wait $B || rc=1
    return $rc; }
  step $tag read-back rb

  # new-gc-after-old: this build reads every branch back, then runs its gc.
  nga(){ local rc=0
    if [ -z "$GIVEN" ]; then
      if [ "${INDEXED:-}" = 1 ]; then check_branch main indexed.bin "$IDXSUM" || rc=1; else check_branch main || rc=1; fi
    fi
    check_branch $BR new.bin "$NEWSUM" || rc=1
    timeout -s KILL 300 $B gc $C > $W/new-gc.log 2>&1 || { echo "gc of this build failed"; tail -n 5 $W/new-gc.log; return 1; }
    grep '^store index: ' $W/new-gc.log
    return $rc; }
  step $tag new-gc-after-old nga
  echo "fact $tag new-gc $(grep '^store index: ' $W/new-gc.log 2>/dev/null || echo 'no store index line')"
  rm -rf $C
done
exit $F
