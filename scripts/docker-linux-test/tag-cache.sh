#!/bin/bash
# Kernel cache check of a tag mount through the Linux kernel (plan 49-09,
# OBJ-05, R-7), inside the container only. Usage: tag-cache.sh <slicefs-binary>
# A mount of one fixed commit (a tag) replies with a long entry and attribute
# TTL, FOPEN_KEEP_CACHE on open and FOPEN_CACHE_DIR on opendir. So:
# 1. Round 1 (`cat` a file, `stat` it, `ls -l` the root) reaches the daemon with
#    read, getattr or lookup, and readdir requests (SLICEFS_FUSE_TRACE=1 prints
#    one ENTRY line per request into the log).
# 2. Round 2 (the same three commands, 3 s later, after the TTL of 1 s of
#    the other mounts) reaches the daemon with no read, no getattr, no lookup
#    and no readdir request: the kernel keeps the pages, the entries, the
#    attributes and the listing.
# 3. `slicefs gc` on the store runs while the mount runs (the mount takes no
#    store lock) and exits 0; the file still reads after it.
. "$(dirname "$0")/seed-flow.sh"
# The store is made by store create, the tag base by seed, and the branch main
# by root clone; the script clones the tag v1 from main.
export SLICEFS_BRANCH=main
B=$1; R=/tmp/tag-cache; rm -rf $R; mkdir -p $R/src $R/mnt
echo tag-cache-file > $R/src/a.txt; head -c 300000 /dev/urandom > $R/src/big.bin
F=0; MP=
# On each exit (also after a failed step), stop a daemon that still runs and
# remove its mount.
trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
# The ENTRY lines of the operation $2 in the file $1 (0 when there is none).
count(){ grep -c "\] $2: ENTRY" "$1" || true; }

seed_flow "$B" $R/store $R/src base main >/dev/null 2>&1 || { echo "  seed: FAIL"; exit 1; }
BR=$($B --json root list $R/store | jq -r '[.refs[] | select(.kind == "branch")][0].name')
step tag-clone 10 $B root clone $R/store "$BR" --kind tag --name v1

SLICEFS_FUSE_TRACE=1 $B mount --store $R/store --root v1 $R/mnt </dev/null > $R/mount.log 2>&1 &
MP=$!
for i in $(seq 1 20); do mountpoint -q $R/mnt && break; sleep 1; done
mountpoint -q $R/mnt || { echo "  mount: FAIL (not mounted)"; tail $R/mount.log; exit 1; }

# The three commands; each one must work.
round(){ local n=$1
  step "$n-cat" 10 cmp $R/src/a.txt $R/mnt/a.txt
  step "$n-cat-big" 10 cmp $R/src/big.bin $R/mnt/big.bin
  step "$n-stat" 10 stat $R/mnt/a.txt
  step "$n-ls" 10 ls -l $R/mnt; }

round round1
# The trace goes to stderr with no buffer, so the log has each line of round 1 now.
cp $R/mount.log $R/round1.log
N=$(wc -l < $R/round1.log)
echo "  round1 requests: read=$(count $R/round1.log read) getattr=$(count $R/round1.log getattr) lookup=$(count $R/round1.log lookup) readdir=$(count $R/round1.log readdir) open=$(count $R/round1.log open)"
# Positive control: round 1 reached the daemon, so a quiet round 2 means the cache.
[ "$(count $R/round1.log read)" -gt 0 ] && echo "  round1-read-seen: ok" || { echo "  round1-read-seen: FAIL"; F=1; }
[ "$(count $R/round1.log readdir)" -gt 0 ] && echo "  round1-readdir-seen: ok" || { echo "  round1-readdir-seen: FAIL"; F=1; }

# Wait longer than the TTL of 1 s of the other mounts: with that TTL, round 2
# would ask for the entries and attributes again.
sleep 3
round round2
tail -n +$((N + 1)) $R/mount.log > $R/round2.log
echo "  round2 requests: read=$(count $R/round2.log read) getattr=$(count $R/round2.log getattr) lookup=$(count $R/round2.log lookup) readdir=$(count $R/round2.log readdir) open=$(count $R/round2.log open)"
for op in read getattr lookup readdir; do
  c=$(count $R/round2.log $op)
  if [ "$c" = 0 ]; then echo "  round2-no-$op: ok"; else echo "  round2-no-$op: FAIL ($c requests)"; grep "\] $op: ENTRY" $R/round2.log | head -5; F=1; fi
done

# No store lock: gc runs beside the mount.
if timeout -s KILL 120 $B gc $R/store > $R/gc.log 2>&1; then echo "  gc-beside-mount: ok"; else echo "  gc-beside-mount: FAIL"; tail $R/gc.log; F=1; fi
step after-gc-read 10 cmp $R/src/big.bin $R/mnt/big.bin

step unmount 15 $B unmount $R/mnt
for i in $(seq 20); do kill -0 $MP 2>/dev/null || break; sleep .5; done
if kill -0 $MP 2>/dev/null; then echo "  daemon-exit: FAIL (still running 10 s after unmount)"; F=1; kill -9 $MP; else echo "  daemon-exit: ok"; fi
MP=
exit $F
