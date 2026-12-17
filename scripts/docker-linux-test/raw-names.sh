#!/bin/bash
# Raw byte names through the Linux kernel (plan 49-15, D-4: a seed keeps a
# name that is not UTF-8 as its bytes), inside the container only.
# Usage: raw-names.sh <slicefs-binary>
# 1. A source with a raw file name, a raw directory name and a symlink with a
#    raw target is seeded and tagged; the tag is mounted (--root).
# 2. On the tag mount: `find -print0` and `ls --quoting-style=escape` show the
#    same name bytes as the source; `cat` gives the same bytes (cmp);
#    `readlink` gives the same target bytes; `stat` works on the raw names.
# 3. On a writable mount of the branch: the raw names read too, a new UTF-8
#    name can be made, and a new raw name is refused (the stated limit of the
#    write path: EINVAL).
. "$(dirname "$0")/seed-flow.sh"
# The store is made by store create, the tag base by seed, and the branch main
# by root clone; the mounts with no --branch use main.
export SLICEFS_BRANCH=main
B=$1; R=/tmp/raw-names; rm -rf $R; mkdir -p $R/src $R/mnt
RAWF=$(printf 'caf\xe9'); RAWD=$(printf '\xff\xfe'); RAWT=$(printf 't\x80'); RAWN=$(printf 'x\xff')
printf 'raw-named file\n' > "$R/src/$RAWF"
mkdir "$R/src/$RAWD"; printf 'inside the raw directory\n' > "$R/src/$RAWD/in.txt"
ln -s "$RAWT" "$R/src/lnk"
echo plain > $R/src/a.txt
F=0; MP=
# On each exit (also after a failed step), stop a daemon that still runs and
# remove its mount.
trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
# The names below the folder $1, NUL-separated and sorted by bytes, as hex.
names(){ (cd "$1" && find . -mindepth 1 -print0 | LC_ALL=C sort -z | od -An -tx1); }
same(){ local n=$1; shift; if [ "$1" = "$2" ]; then echo "  $n: ok"; else echo "  $n: FAIL"; echo "    want: $1"; echo "    got:  $2"; F=1; fi; }
mount_on(){ local log=$1; shift
  $B mount --store $R/store "$@" $R/mnt </dev/null > $log 2>&1 &
  MP=$!
  for i in $(seq 1 20); do timeout -s KILL 10 mountpoint -q $R/mnt && return 0; sleep 1; done
  echo "  mount: FAIL (not mounted)"; tail $log; exit 1; }
unmount_wait(){
  step unmount 15 $B unmount $R/mnt
  for i in $(seq 20); do kill -0 $MP 2>/dev/null || break; sleep .5; done
  if kill -0 $MP 2>/dev/null; then echo "  daemon-exit: FAIL (still running 10 s after unmount)"; F=1; kill -9 $MP; else echo "  daemon-exit: ok"; fi
  MP=; }
# The read checks of the mount at $R/mnt (prefix $1).
reads(){ local n=$1
  same "$n-find" "$(names $R/src)" "$(names $R/mnt)"
  same "$n-ls" "$(ls -1a --quoting-style=escape $R/src)" "$(ls -1a --quoting-style=escape $R/mnt)"
  step "$n-cat" 10 cmp "$R/src/$RAWF" "$R/mnt/$RAWF"
  step "$n-cat-inner" 10 cmp "$R/src/$RAWD/in.txt" "$R/mnt/$RAWD/in.txt"
  same "$n-readlink" "$(readlink "$R/src/lnk" | od -An -tx1)" "$(readlink "$R/mnt/lnk" | od -An -tx1)"
  step "$n-stat-file" 10 stat "$R/mnt/$RAWF"
  step "$n-stat-dir" 10 stat "$R/mnt/$RAWD"
  same "$n-size" "$(stat -c %s "$R/src/$RAWF")" "$(stat -c %s "$R/mnt/$RAWF")"; }

seed_flow "$B" $R/store $R/src base main >/dev/null 2>&1 || { echo "  seed: FAIL"; exit 1; }
BR=$($B --json root list $R/store | jq -r '[.refs[] | select(.kind == "branch")][0].name')
step tag-clone 10 $B root clone $R/store "$BR" --kind tag --name raw

mount_on $R/tag.log --root raw
reads tag
unmount_wait

mount_on $R/branch.log --root "$BR"
reads branch
step branch-new-utf8-name 10 touch $R/mnt/ok.txt
if timeout -s KILL 10 touch "$R/mnt/$RAWN" 2>$R/touch.err; then
  echo "  branch-new-raw-name-refused: FAIL (the touch worked)"; F=1
elif grep -q 'Invalid argument' $R/touch.err; then echo "  branch-new-raw-name-refused: ok"
else echo "  branch-new-raw-name-refused: FAIL (not EINVAL: $(cat $R/touch.err))"; F=1; fi
[ -e "$R/mnt/$RAWN" ] && { echo "  branch-no-raw-entry: FAIL"; F=1; } || echo "  branch-no-raw-entry: ok"
unmount_wait
exit $F
