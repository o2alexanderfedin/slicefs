#!/bin/bash
# Smoke check of ref mounts through the Linux kernel (phases 34 and 35), inside the
# container only. Usage: roots-smoke.sh <slicefs-binary>
# 1. A mount of a tag is read-only: a write fails with "Read-only file system",
#    and the file is not there after it.
# 2. A mount of a commit with --temp takes a write. At `slicefs unmount` the
#    mount process prints "temp branch <id> removed; final commit <hash>", and
#    the store has no temp branch after it; the branch of the host does not move.
# 3. Live commands on a writable mount of the branch of the host (phase 35):
#    `root commit -m` prints the new hash of the branch, and `root create`
#    makes a branch, both while the mount runs; after the unmount, `root log`
#    shows the message, the branch is still there, and ctl/ holds only
#    server.lock and mounted.lock.
# 4. `root set` is refused: the properties of a ref are written once.
# The store is made by store create, the tag base by seed, and the branch main
# by root clone (a seed makes no branch); SLICEFS_BRANCH=main makes the mounts
# with no --branch and the live commands use it. The script reads the branch
# name from `root list`.
. "$(dirname "$0")/seed-flow.sh"
export SLICEFS_BRANCH=main
B=$1; R=/tmp/roots-smoke; rm -rf $R; mkdir -p $R/src $R/mnt; echo seed-file > $R/src/a.txt
F=0; MP=
# On each exit (also after a failed step), stop a daemon that still runs and
# remove its mount.
trap '[ -n "$MP" ] && kill -9 $MP 2>/dev/null; umount -l $R/mnt 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
# Mount in the background with the output in the log $1; the rest are the mount arguments.
mount_bg(){ local log=$1; shift
  $B mount --store $R/store "$@" $R/mnt </dev/null > $log 2>&1 &
  MP=$!
  for i in $(seq 1 20); do mountpoint -q $R/mnt && break; sleep 1; done
  mountpoint -q $R/mnt || { echo "  mount $*: FAIL (not mounted)"; tail $log; exit 1; }; }
# Unmount, then wait until the daemon has exited and the mount point is gone.
unmount_wait(){
  step unmount 15 $B unmount $R/mnt
  for i in $(seq 20); do kill -0 $MP 2>/dev/null || break; sleep .5; done
  if kill -0 $MP 2>/dev/null; then echo "  daemon-exit: FAIL (still running 10s after unmount)"; F=1; kill -9 $MP
  else
    echo "  daemon-exit: ok"
    # A clean unmount (its final commit worked) exits with status 0.
    wait $MP; local rc=$?
    if [ $rc = 0 ]; then echo "  daemon-status: ok"; else echo "  daemon-status: FAIL (status $rc)"; F=1; fi
  fi
  MP=
  for i in $(seq 20); do mountpoint -q $R/mnt || break; sleep .5; done
  mountpoint -q $R/mnt && { echo "  mountpoint-gone: FAIL"; exit 1; }; }

seed_flow "$B" $R/store $R/src base main >/dev/null 2>&1 || { echo "  seed: FAIL"; exit 1; }
# The branch of this host and its target now.
BR=$($B --json root list $R/store | jq -r '[.refs[] | select(.kind == "branch")][0].name')
target(){ $B --json root list $R/store | jq -r --arg n "$BR" '.refs[] | select(.name == $n) | .target'; }
echo "  branch: $BR"
step branch-name 5 test -n "$BR"
step tag-clone 10 $B root clone $R/store "$BR" --kind tag --name v1

# A tag mounts read-only.
mount_bg $R/tag.log --root v1
step tag-read 10 cmp $R/src/a.txt $R/mnt/a.txt
step tag-write-refused 10 bash -c "! bash -c 'echo x > $R/mnt/new.txt' 2>$R/tag-write.err && grep -q 'Read-only file system' $R/tag-write.err"
echo "  tag-write-error: $(cat $R/tag-write.err 2>/dev/null)"
step tag-no-file 5 test ! -e $R/mnt/new.txt
unmount_wait
step tag-line 5 grep -q 'tag, read-only' $R/tag.log

# A temp mount of the commit of the branch of the host.
H=$(target)
echo "  commit: $H"
step main-hash 5 bash -c "[[ '$H' =~ ^[0-9a-f]{66}$ ]]"
mount_bg $R/temp.log --commit $H --temp
step temp-write 10 bash -c "echo hi > $R/mnt/t.txt"
step temp-read 10 bash -c "[ \"\$(cat $R/mnt/t.txt)\" = hi ]"
unmount_wait
L=$(grep -cE '^temp branch [0-9a-f-]{36} removed; final commit [0-9a-f]{66}$' $R/temp.log)
echo "  temp-line: $(grep -m1 '^temp branch' $R/temp.log)"
if [ "$L" = 1 ]; then echo "  temp-line-once: ok"; else echo "  temp-line-once: FAIL ($L lines)"; F=1; fi
# Only the mount daemon prints its pack sync lines on stderr.
step pack-lines 5 grep -q '\[pack\]' $R/temp.log
step final-commit-new 5 bash -c "! grep -q 'final commit $H\$' $R/temp.log"
step no-temp-ref 10 bash -c "[ \$($B --json root list $R/store | jq '[.refs[] | select(.kind == \"temp\")] | length') = 0 ]"
step main-unchanged 10 bash -c "[ \"\$($B --json root list $R/store | jq -r --arg n '$BR' '.refs[] | select(.name == \$n) | .target')\" = '$H' ]"

# Live root commit and root create on a writable mount of the host branch.
mount_bg $R/live.log
step live-write 10 bash -c "echo live > $R/mnt/live.txt"
H2=$(timeout -s KILL 15 $B root commit $R/store -m live 2>$R/live-commit.err)
echo "  live-commit: $H2 $(cat $R/live-commit.err)"
step live-hash 5 bash -c "[[ '$H2' =~ ^[0-9a-f]{66}$ ]] && [ '$H2' != '$H' ]"
step live-list 15 bash -c "[ \"\$($B --json root list $R/store | jq -r --arg n '$BR' '.refs[] | select(.name == \$n) | .target')\" = '$H2' ]"
step live-create 15 bash -c "$B root create $R/store --name live2 && $B --json root list $R/store | jq -e '[.refs[] | select(.name == \"live2\")] | length == 1'"
unmount_wait
step live-log 10 bash -c "$B root log $R/store '$BR' | head -n 1 | grep -q ' live\$'"
step live2-kept 10 bash -c "$B --json root list $R/store | jq -e '[.refs[] | select(.name == \"live2\")] | length == 1'"
# `root set` is refused: the properties of a ref are written once.
step set-refused 10 bash -c "! $B root set $R/store '$BR' note x 2>$R/set.err && grep -q 'not supported on this store' $R/set.err"
step ctl-clean 5 bash -c "[ -z \"\$(ls -A $R/store/ctl | grep -v -e '^server.lock\$' -e '^mounted.lock\$')\" ]"
exit $F
