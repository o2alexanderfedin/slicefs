#!/bin/bash
# `slicefs snapshot delete` then `slicefs gc` (#90): the objects that only the
# deleted snapshot used are freed; the live tree and the other snapshot keep
# theirs (scrub exits 0, the files read back). A bad chunk that only the
# deleted snapshot uses is gone after the GC: scrub exits 1 before the delete
# and 0 after it. Usage: snapshot-delete.sh SLICEFS
set -uo pipefail
B=$1; R=/tmp/snapdel; rm -rf $R; mkdir -p $R/src $R/mnt
fail(){ echo "FAIL: $*"; mountpoint -q $R/mnt && fusermount -u $R/mnt; exit 1; }
mnt(){ $B mount $R/mnt --store $R/store </dev/null >>$R/mount.log 2>&1 &
  for _ in $(seq 40); do mountpoint -q $R/mnt && return 0; sleep .5; done; tail -5 $R/mount.log; fail "no mount"; }
umnt(){ $B unmount $R/mnt >/dev/null 2>&1; for _ in $(seq 40); do mountpoint -q $R/mnt || return 0; sleep .5; done; fail "no unmount"; }
stored(){ $B --json stats $R/store | jq -r '.physical_bytes'; }
head -c 4000000 /dev/urandom > $R/a.bin; head -c 3000000 /dev/urandom > $R/b.bin; head -c 2000000 /dev/urandom > $R/c.bin
cp $R/a.bin $R/src/a.bin; printf 'marker of snapshot delete 7\n' > $R/src/m.txt; $B seed $R/store $R/src >/dev/null || fail "seed"
$B snapshot create $R/store --name with-a >/dev/null || fail "snapshot 1"
mnt; rm $R/mnt/a.bin $R/mnt/m.txt; cp $R/b.bin $R/mnt/b.bin; umnt
$B snapshot create $R/store --name with-b >/dev/null || fail "snapshot 2"
mnt; cp $R/c.bin $R/mnt/c.bin; umnt
$B gc $R/store --full >/dev/null || fail "gc 1"
s1=$(stored); [ -n "$s1" ] || { $B --json stats $R/store; fail "no pack bytes in stats"; }
# The stored content of m.txt (tiny, stored as is) gets one changed digit.
python3 -I -c '
import glob, sys
pat = b"marker of snapshot delete 7\n"
hits = [(p, o) for p in sorted(glob.glob(sys.argv[1] + "/**/*.pack", recursive=True)) for o in [open(p, "rb").read().find(pat)] if o >= 0]
if len(hits) != 1: sys.exit("plant: %d packs match" % len(hits))
p, o = hits[0]
with open(p, "r+b") as f: f.seek(o + len(pat) - 2); f.write(b"8")
' $R/store || fail "plant"
$B scrub $R/store > $R/scrub1.txt; rc=$?
[ $rc -eq 1 ] && grep -q "m.txt" $R/scrub1.txt || { cat $R/scrub1.txt; fail "scrub before the delete: exit $rc, want 1 with m.txt"; }
$B snapshot delete $R/store with-a || fail "delete"
$B snapshot list $R/store | grep -q with-a && fail "with-a still listed"
$B gc $R/store --full || fail "gc 2"
s2=$(stored)
echo "pack bytes: before delete $s1, after delete and gc $s2"
[ $((s1 - s2)) -ge 3500000 ] || fail "gc freed $((s1 - s2)) bytes, want about 4 MB (a.bin)"
$B scrub $R/store > $R/scrub2.txt || { cat $R/scrub2.txt; fail "scrub after the delete and gc"; }
mnt; cmp $R/b.bin $R/mnt/b.bin && cmp $R/c.bin $R/mnt/c.bin || fail "live tree"; [ -e $R/mnt/a.bin ] && fail "a.bin in the live tree"; umnt
echo "snapshot-delete: PASS"
