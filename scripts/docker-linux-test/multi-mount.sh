#!/bin/bash
# Check of several mounts of one store through the Linux kernel (Phase 60,
# MULTI-01), inside the container only. Usage: multi-mount.sh <slicefs-binary>
# 1. Mount A (branch main) is the first mount of the store: its process is the
#    store process. Mount B (a new branch b2) is a later `slicefs mount` of the
#    same store: it joins the store process. Process A holds at least two
#    /dev/fuse descriptors, process B holds none and still runs.
# 2. A small file and an 8 MiB file of random bytes go into each mount. Each
#    mount reads back its own files (sha256), and does not show the files of
#    the other mount.
# 2b. While A and B run (plan 60-03): `slicefs report` counts 2 mounts; a
#    third mount with --commit-interval 10 (A runs with 30) is refused and
#    names the option; after a root commit of main, a --read-only mount of
#    main joins process A (A holds at least three /dev/fuse links) and shows
#    the files of that commit; `unmount --store` of it ends its process.
# 3. `unmount --store` of B returns while A runs, and ends process B with
#    status 0; A still reads its files and takes a new file. The unmount of
#    A ends process A with status 0.
#    Then ctl/ holds only server.lock and mounted.lock.
# 4. Each root, mounted alone again, has the same files (sha256).
# Both mounts start in this shell, so they are in one mount namespace. Every
# wait has a bound; no step waits longer than 60 s. The last line is
# "RESULT multi-mount: PASS" or "RESULT multi-mount: FAIL".
. "$(dirname "$0")/seed-flow.sh"
export SLICEFS_BRANCH=main
B=$1; R=/tmp/multi-mount; rm -rf $R; mkdir -p $R/src $R/a $R/b; echo seed-file > $R/src/seed.txt
F=0; PA=; PB=; PR=
# On each exit (also after a failed step), stop a process that still runs and
# remove its mount.
trap '[ -n "$PA" ] && kill -9 $PA 2>/dev/null; [ -n "$PB" ] && kill -9 $PB 2>/dev/null; [ -n "$PR" ] && kill -9 $PR 2>/dev/null; umount -l $R/ro 2>/dev/null; umount -l $R/c 2>/dev/null; umount -l $R/b 2>/dev/null; umount -l $R/a 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
fail(){ echo "  $1: FAIL"; F=1; }
finish(){ if [ $F = 0 ]; then echo "RESULT multi-mount: PASS"; else echo "RESULT multi-mount: FAIL"; fi; exit $F; }
# wait_mounted DIR LOG: wait up to 20 s until DIR is a mount point.
wait_mounted(){ local dir=$1 log=$2
  for i in $(seq 1 40); do mountpoint -q $dir && return 0; sleep .5; done
  echo "  mount $dir: FAIL (not mounted after 20 s)"; tail $log; F=1; finish; }
# wait_exit PID SECONDS NAME: wait until the process ends, then check its status.
wait_exit(){ local pid=$1 secs=$2 name=$3
  for i in $(seq 1 $((secs * 2))); do kill -0 $pid 2>/dev/null || break; sleep .5; done
  if kill -0 $pid 2>/dev/null; then fail "$name-exit (still running $secs s after the unmount)"; kill -9 $pid; return; fi
  echo "  $name-exit: ok"
  wait $pid; local rc=$?
  if [ $rc = 0 ]; then echo "  $name-status: ok"; else fail "$name-status (status $rc)"; fi; }
# wait_gone DIR: wait up to 10 s until DIR is no mount point.
wait_gone(){ for i in $(seq 20); do mountpoint -q $1 || return 0; sleep .5; done; fail "mountpoint-gone $1"; }
# fuse_fds PID: the count of /dev/fuse links in /proc/PID/fd.
fuse_fds(){ local n=0 l; for f in /proc/$1/fd/*; do l=$(readlink "$f" 2>/dev/null) && [ "$l" = /dev/fuse ] && n=$((n + 1)); done; echo $n; }
sum(){ sha256sum < "$1" | cut -d' ' -f1; }

seed_flow "$B" $R/store $R/src base main >/dev/null 2>&1 || { echo "  seed: FAIL"; F=1; finish; }

# 1. A, then B through the store process of A.
$B mount --store $R/store $R/a </dev/null > $R/a.log 2>&1 &
PA=$!
wait_mounted $R/a $R/a.log
SLICEFS_BRANCH=b2 $B mount --store $R/store $R/b </dev/null > $R/b.log 2>&1 &
PB=$!
wait_mounted $R/b $R/b.log
FA=$(fuse_fds $PA); FB=$(fuse_fds $PB)
echo "  fuse fds: process A $FA, process B $FB"
if [ "$FA" -ge 2 ]; then echo "  a-fuse-fds: ok"; else fail "a-fuse-fds ($FA)"; fi
if [ "$FB" = 0 ]; then echo "  b-fuse-fds: ok"; else fail "b-fuse-fds ($FB)"; fi
if kill -0 $PB 2>/dev/null; then echo "  b-runs: ok"; else fail b-runs; fi
step b-joined-line 5 grep -q "^SliceFS mounted at $R/b\$" $R/b.log

# 2. Different files in each mount.
for m in a b; do
  step $m-small 10 bash -c "head -c 1000 /dev/urandom > $R/$m-small.src && cp $R/$m-small.src $R/$m/small-$m.bin"
  step $m-big 30 bash -c "dd if=/dev/urandom of=$R/$m-big.src bs=1M count=8 status=none && cp $R/$m-big.src $R/$m/big-$m.bin"
done
check_files(){ local m=$1 dir=$2
  for f in small big; do
    local want got
    want=$(sum $R/$m-$f.src); got=$(timeout -s KILL 20 sha256sum < $dir/$f-$m.bin | cut -d' ' -f1)
    echo "  sha256 $m/$f: want $want got $got"
    if [ "$want" = "$got" ]; then echo "  $m-$f-sha: ok"; else fail "$m-$f-sha"; fi
  done; }
check_files a $R/a
check_files b $R/b
step a-no-b-files 5 bash -c "[ ! -e $R/a/small-b.bin ] && [ ! -e $R/a/big-b.bin ]"
step b-no-a-files 5 bash -c "[ ! -e $R/b/small-a.bin ] && [ ! -e $R/b/big-a.bin ]"

# 2b. The report, the D3 refusal and a read-only join (plan 60-03).
step report-two-mounts 20 bash -c "$B report $R/store | grep -qx 'mounts: 2'"
mkdir -p $R/c $R/ro
SLICEFS_BRANCH=b3 timeout -s KILL 30 $B mount --store $R/store --commit-interval 10 $R/c </dev/null > $R/c.log 2>&1; rc=$?
if [ $rc = 1 ] && grep -q -- '--commit-interval: the store process has 30, this mount has 10' $R/c.log; then echo "  c-refused-commit-interval: ok"; else fail "c-refused-commit-interval (status $rc)"; cat $R/c.log; fi
step c-not-mounted 5 bash -c "! mountpoint -q $R/c"
step a-commit 20 bash -c "$B root commit $R/store main -m before-ro > /dev/null"
$B mount --store $R/store --read-only --follow-interval 0 $R/ro </dev/null > $R/ro.log 2>&1 &
PR=$!
wait_mounted $R/ro $R/ro.log
FA=$(fuse_fds $PA)
echo "  fuse fds: process A $FA (with the read-only mount)"
if [ "$FA" -ge 3 ]; then echo "  ro-joined-fuse-fds: ok"; else fail "ro-joined-fuse-fds ($FA)"; fi
step ro-joined-line 5 grep -q "^SliceFS mounted at $R/ro\$" $R/ro.log
want=$(sum $R/a-small.src); got=$(timeout -s KILL 20 sha256sum < $R/ro/small-a.bin | cut -d' ' -f1)
if [ "$want" = "$got" ]; then echo "  ro-shows-a-commit: ok"; else fail "ro-shows-a-commit (want $want got $got)"; fi
step ro-no-write 5 bash -c "! touch $R/ro/new.txt 2>/dev/null"
step ro-unmount-store 15 $B unmount --store $R/store $R/ro
wait_exit $PR 10 ro; PR=
wait_gone $R/ro

# 3. Unmount B first, with --store: it returns while A runs; A lives on.
step b-unmount-store 15 $B unmount --store $R/store $R/b
wait_exit $PB 10 b; PB=
wait_gone $R/b
check_files a $R/a
step a-new-file 10 bash -c "echo after > $R/a/after.txt && [ \"\$(cat $R/a/after.txt)\" = after ]"
if kill -0 $PA 2>/dev/null; then echo "  a-runs: ok"; else fail a-runs; fi
step a-unmount 15 $B unmount $R/a
wait_exit $PA 30 a; PA=
wait_gone $R/a
step ctl-clean 5 bash -c "[ -z \"\$(ls -A $R/store/ctl | grep -v -e '^server.lock\$' -e '^mounted.lock\$')\" ]"
echo "  ctl: $(ls -A $R/store/ctl | tr '\n' ' ')"

# 4. Each root alone again.
for m in a b; do
  br=main; [ $m = b ] && br=b2
  SLICEFS_BRANCH=$br $B mount --store $R/store $R/$m </dev/null > $R/$m-again.log 2>&1 &
  P=$!; [ $m = a ] && PA=$P || PB=$P
  wait_mounted $R/$m $R/$m-again.log
  check_files $m $R/$m
  [ $m = a ] && step a-after-kept 10 bash -c "[ \"\$(cat $R/a/after.txt)\" = after ]"
  step $m-again-unmount 15 $B unmount $R/$m
  wait_exit $P 30 $m-again
  [ $m = a ] && PA= || PB=
  wait_gone $R/$m
done
finish
