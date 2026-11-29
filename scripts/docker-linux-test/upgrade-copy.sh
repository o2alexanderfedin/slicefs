#!/bin/bash
# The copy steps of docs/user/upgrade.md, run for real: a store of SliceFS
# v2.3.0 (store format 7) with two snapshots is copied into a new format 8
# store, the snapshots first, then the live tree. Checks: the trees, the
# xattrs and the hard links match, `slicefs scrub` exits 0, and the new store
# has the two snapshots with their names. Usage: upgrade-copy.sh NEW OLD
# (NEW: this build of slicefs, OLD: the slicefs of v2.3.0).
set -uo pipefail
NEW=$1; OLD=$2; R=/tmp/upg; rm -rf $R; mkdir -p $R/old-mnt $R/new-mnt $R/tree
fail(){ echo "FAIL: $*"; umount_all; exit 1; }
mnt(){ local b=$1 m=$2; shift 2; "$b" mount "$m" "$@" </dev/null >>$R/mount.log 2>&1 &
  for _ in $(seq 40); do mountpoint -q "$m" && return 0; sleep .5; done; tail -5 $R/mount.log; fail "no mount at $m"; }
umnt(){ "$1" unmount "$2" >/dev/null 2>&1; for _ in $(seq 40); do mountpoint -q "$2" || return 0; sleep .5; done; fail "no unmount of $2"; }
umount_all(){ for m in $R/old-mnt $R/new-mnt; do mountpoint -q $m && fusermount -u $m; done; }
"$OLD" --version; "$NEW" --version

# The old store: version 1 of the tree, snapshot "one", version 2, snapshot
# "two", version 3 (the live tree).
mkdir $R/empty; "$OLD" seed $R/old-store $R/empty >/dev/null || fail "old seed"
mnt "$OLD" $R/old-mnt --store $R/old-store
mkdir -p $R/old-mnt/d/e; echo one > $R/old-mnt/a.txt; head -c 200000 /dev/urandom > $R/old-mnt/d/big.bin
ln $R/old-mnt/a.txt $R/old-mnt/d/e/a-link; ln -s ../a.txt $R/old-mnt/d/sym
setfattr -n user.k -v v1 $R/old-mnt/a.txt || fail "setfattr"
umnt "$OLD" $R/old-mnt; "$OLD" snapshot create $R/old-store --name one || fail "old snapshot one"
mnt "$OLD" $R/old-mnt --store $R/old-store
echo two >> $R/old-mnt/a.txt; rm $R/old-mnt/d/big.bin; echo new > $R/old-mnt/d/e/n.txt
umnt "$OLD" $R/old-mnt; "$OLD" snapshot create $R/old-store --name two || fail "old snapshot two"
mnt "$OLD" $R/old-mnt --store $R/old-store
setfattr -n user.k -v v3 $R/old-mnt/a.txt; chmod 600 $R/old-mnt/d/e/n.txt
umnt "$OLD" $R/old-mnt
head -c 15 $R/old-store/FORMAT | grep -q '^slicefs-store 7' || fail "the old store is not format 7: $(head -1 $R/old-store/FORMAT)"
"$NEW" stats $R/old-store >/dev/null 2>&1 && fail "this build opened a format 7 store"

# The steps of the page: each snapshot, oldest first, then the live tree.
"$NEW" seed $R/new-store $R/empty >/dev/null || fail "new seed"
copy(){ rsync -aHAX --numeric-ids --delete $R/old-mnt/ $R/new-mnt/ || fail "rsync"; }
for n in 1 2; do
  mnt "$OLD" $R/old-mnt --store $R/old-store --snapshot $n
  mnt "$NEW" $R/new-mnt --store $R/new-store
  copy; umnt "$NEW" $R/new-mnt; umnt "$OLD" $R/old-mnt
  name=$("$OLD" snapshot list $R/old-store | awk -v v=$n '$1==v {print $2}')
  "$NEW" snapshot create $R/new-store --name "$name" || fail "new snapshot $n"
done
mnt "$OLD" $R/old-mnt --store $R/old-store; mnt "$NEW" $R/new-mnt --store $R/new-store
copy; umnt "$NEW" $R/new-mnt; umnt "$OLD" $R/old-mnt
"$NEW" scrub $R/new-store >/dev/null || fail "scrub of the new store"

# Compare each root: the trees, the modes, the xattrs and the hard links.
same(){ local what=$1; shift
  mnt "$OLD" $R/old-mnt --store $R/old-store "$@"; mnt "$NEW" $R/new-mnt --store $R/new-store "$@"
  diff -r --no-dereference $R/old-mnt $R/new-mnt || fail "$what: the trees differ"
  for m in old new; do (cd $R/$m-mnt && find . -printf '%p %m %n %l\n' | sort && getfattr -R -d -h . 2>/dev/null) > $R/$m.meta; done
  cmp -s $R/old.meta $R/new.meta || { diff $R/old.meta $R/new.meta; fail "$what: modes, links or xattrs differ"; }
  umnt "$NEW" $R/new-mnt; umnt "$OLD" $R/old-mnt; echo "same: $what"; }
same "live tree"
same "snapshot 1" --snapshot 1
same "snapshot 2" --snapshot 2
names=$("$NEW" snapshot list $R/new-store | awk '$1 ~ /^[0-9]+$/ && !/total/ {print $2}' | tr '\n' ' ')
[ "$names" = "one two " ] || { "$OLD" snapshot list $R/old-store; "$NEW" snapshot list $R/new-store; fail "snapshot names: '$names', want 'one two '"; }
echo "upgrade-copy: PASS"
