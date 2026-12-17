#!/bin/bash
# The .tar view as a mount through the Linux kernel (plan 49-19, OBJ-07),
# inside the container only.
# Usage: tar-view.sh <slicefs-binary>
# 1. A store is made (store create); a small tree is seeded with --tar-view --name rel; `root tar` writes the
#    view to a.tar.
# 2. `mount --root rel --tar` shows one file, rel.tar: its SHA-256 equals the
#    SHA-256 of a.tar, `tar -tf` lists the tree, two `dd` reads at offsets
#    equal the same ranges of a.tar, and a write is refused.
# 3. A tag with no view (seed --name plain, no --tar-view) is refused at
#    mount with the text that names --tar-view, and nothing is mounted.
B=$1; R=/tmp/tar-view; rm -rf $R; mkdir -p $R/src/d/e $R/src2 $R/mnt
printf 'hello\n' > $R/src/hello.txt
: > $R/src/empty
head -c 3000000 /dev/urandom > $R/src/d/big.bin
head -c 7777 /dev/urandom > $R/src/d/e/small.bin
ln -s d/big.bin $R/src/sym
printf 'no view\n' > $R/src2/plain.txt
F=0; MP=
# On each exit (also after a failed step), stop a daemon that still runs and
# remove its mount.
trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
same(){ local n=$1; shift; if [ "$1" = "$2" ]; then echo "  $n: ok"; else echo "  $n: FAIL"; echo "    want: $1"; echo "    got:  $2"; F=1; fi; }
# `len` bytes of the file $1 from byte `off` ($2, $3), as a SHA-256.
range(){ timeout -s KILL 20 dd if="$1" iflag=skip_bytes,count_bytes bs=64K skip=$2 count=$3 status=none | sha256sum | cut -d' ' -f1; }

$B store create $R/store >/dev/null 2>&1 || { echo "  store-create: FAIL"; exit 1; }
$B seed $R/store $R/src --tar-view --name rel >/dev/null 2>&1 || { echo "  seed: FAIL"; exit 1; }
$B seed $R/store $R/src2 --name plain >/dev/null 2>&1 || { echo "  seed-plain: FAIL"; exit 1; }
step root-tar 30 $B root tar $R/store rel -o $R/a.tar

$B mount --store $R/store --root rel --tar $R/mnt </dev/null > $R/mount.log 2>&1 &
MP=$!
for i in $(seq 1 20); do timeout -s KILL 10 mountpoint -q $R/mnt && break; sleep 1; done
timeout -s KILL 10 mountpoint -q $R/mnt || { echo "  mount: FAIL (not mounted)"; tail $R/mount.log; exit 1; }
echo "  mount: ok"
same listing "rel.tar" "$(ls -1 $R/mnt)"
same mode "444 $(stat -c %s $R/a.tar)" "$(stat -c '%a %s' $R/mnt/rel.tar)"
same sha256 "$(sha256sum < $R/a.tar)" "$(timeout -s KILL 30 sha256sum < $R/mnt/rel.tar)"
same tar-list "$(tar -tf $R/a.tar)" "$(timeout -s KILL 30 tar -tf $R/mnt/rel.tar)"
tar -tf $R/mnt/rel.tar 2>/dev/null | grep -qx 'd/e/small.bin' && echo "  tar-list-names: ok" || { echo "  tar-list-names: FAIL"; F=1; }
SIZE=$(stat -c %s $R/a.tar)
same dd-middle "$(range $R/a.tar 1234567 70000)" "$(range $R/mnt/rel.tar 1234567 70000)"
same dd-tail "$(range $R/a.tar $((SIZE - 1000)) 5000)" "$(range $R/mnt/rel.tar $((SIZE - 1000)) 5000)"
if timeout -s KILL 10 sh -c "echo x >> $R/mnt/rel.tar" 2>/dev/null; then echo "  write-refused: FAIL (the write worked)"; F=1; else echo "  write-refused: ok"; fi
step unmount 15 $B unmount $R/mnt
for i in $(seq 20); do kill -0 $MP 2>/dev/null || break; sleep .5; done
if kill -0 $MP 2>/dev/null; then echo "  daemon-exit: FAIL (still running 10 s after unmount)"; F=1; kill -9 $MP; else echo "  daemon-exit: ok"; fi
MP=

# A tag with no stored view: the mount ends at once with exit code 1.
timeout -s KILL 30 $B mount --store $R/store --root plain --tar $R/mnt </dev/null > $R/plain.log 2>&1
RC=$?
if [ $RC -eq 1 ] && grep -q 'plain has no stored tar view; make one with slicefs seed --tar-view or slicefs import --tar-view' $R/plain.log; then
  echo "  no-view-refused: ok"
else echo "  no-view-refused: FAIL (exit $RC)"; tail -5 $R/plain.log; F=1; fi
mountpoint -q $R/mnt && { echo "  no-view-not-mounted: FAIL"; F=1; } || echo "  no-view-not-mounted: ok"
exit $F
