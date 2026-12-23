#!/bin/bash
# The power-loss loop of `slicefs rehash SRC DST` (see README.md). Runs in the
# container of run.sh. Usage: powerloss.sh <slicefs-binary>
# PL_TO is the target hash (default sha256). PL_DEADLINE is the time limit of
# the loop in seconds (default 900). PL_ONLY=N runs crash point N only.
set -u
B=$1
# The mounts and rehash use the branch main that the seed flow below makes.
export SLICEFS_BRANCH=main
TO=${PL_TO:-sha256}
DEADLINE=$((SECONDS + ${PL_DEADLINE:-900}))
W=/tmp/pl
LZ_BIN=/opt/lazyfs/lazyfs/build/lazyfs
SHIM=/opt/plshim.so
rm -rf $W; mkdir -p $W/src1/d $W/src2 $W/root $W/mnt $W/smnt $W/pts
die() { echo "POWERLOSS setup failed: $*"; exit 2; }

# --- The source store: one current root, a value shared by two files, about 0.6 MB. It is made on a plain
# directory and copied into the LazyFS root for each point, so its start is durable. The rehash copies
# $W/mnt/src into the new store $W/mnt/dst; both are on LazyFS.
head -c 200000 /dev/urandom > $W/src1/a.bin
cp $W/src1/a.bin $W/src1/b.bin
echo hello > $W/src1/c.txt
head -c 300000 /dev/urandom > $W/src1/d/e.bin
head -c 100000 /dev/urandom > $W/src2/f.bin
echo changed > $W/src2/c.txt
cp -a $W/src1 $W/exp-cur && cp -a $W/src2/. $W/exp-cur/
# The seed flow (scripts/docker-linux-test/seed-flow.sh, inline: this container has
# only /pl): a new store, the tag base, and the branch main.
timeout 60 $B store create $W/base >/dev/null 2>&1 || die "store create"
timeout 60 $B seed $W/base $W/src1 --name base >/dev/null 2>&1 || die "seed 1"
timeout 60 $B root clone $W/base base --name main >/dev/null 2>&1 || die "root clone"

# --- LazyFS: unsynced data stays in its cache until fsync; clear-cache drops it.
cat > $W/lazyfs.toml <<EOF
[faults]
fifo_path="$W/faults.fifo"
[cache]
apply_eviction=false
[cache.simple]
custom_size="256mb"
blocks_per_page=1
[filesystem]
log_all_operations=false
logfile=""
EOF
LZ=
lz_up() {
  : > $W/lazyfs.out
  # A wrapper shell, so that the abort of LazyFS at its exit prints no job line.
  bash -c '"$@" </dev/null > '$W'/lazyfs.out 2>&1' lazyfs $LZ_BIN $W/mnt --config-path $W/lazyfs.toml \
    -o allow_other -o modules=subdir -o subdir=$W/root -f 2>/dev/null &
  LZ=$!
  for _ in $(seq 40); do mountpoint -q $W/mnt && [ -p $W/faults.fifo ] && return 0; sleep .25; done
  return 1
}
lz_down() {
  mountpoint -q $W/mnt && { timeout 10 fusermount3 -u $W/mnt 2>/dev/null || timeout 10 fusermount3 -uz $W/mnt; }
  for _ in $(seq 40); do kill -0 $LZ 2>/dev/null || break; sleep .25; done
  kill -0 $LZ 2>/dev/null && { kill -9 $(cat /proc/$LZ/task/*/children) 2>/dev/null; sleep .5; }
  wait $LZ 2>/dev/null
  ! mountpoint -q $W/mnt
}
# The power loss: drop every unsynced byte that LazyFS holds.
lz_clear() {
  local n; n=$(grep -c "cache is cleared" $W/lazyfs.out)
  timeout 5 bash -c "echo lazyfs::clear-cache > $W/faults.fifo" || return 1
  for _ in $(seq 40); do [ "$(grep -c "cache is cleared" $W/lazyfs.out)" -gt "$n" ] && return 0; sleep .25; done
  return 1
}

# --- slicefs mounts, on a copy of the store (a mount writes the store; the
# copy keeps the crashed state for the rerun).
SM=
sm_up() { # <store>
  timeout 60 $B mount --store "$1" $W/smnt </dev/null > $W/smount.log 2>&1 &
  SM=$!
  for _ in $(seq 40); do mountpoint -q $W/smnt && return 0; sleep .25; done
  return 1
}
sm_down() {
  timeout 15 $B unmount $W/smnt >/dev/null 2>&1 || timeout 10 fusermount3 -uz $W/smnt
  for _ in $(seq 40); do kill -0 $SM 2>/dev/null || break; sleep .25; done
  kill -0 $SM 2>/dev/null && kill -9 $SM
  wait $SM 2>/dev/null
  return 0
}
# Files of the current root byte-equal the sources.
files_ok() { # <store>
  local c=$W/chk ok=0
  rm -rf $c; cp -a "$1" $c || return 1
  if sm_up $c; then timeout 60 diff -r $W/exp-cur $W/smnt >/dev/null || ok=1; else ok=1; fi; sm_down
  rm -rf $c
  return $ok
}
scrub_ok() { timeout 60 $B scrub "$1" > $W/scrub.out 2>&1 && grep -q "Status *: clean" $W/scrub.out; }
# Live objects with another hash than the target (dry run, writes nothing).
others() { timeout 60 $B rehash --to $TO --dry-run "$1" 2>/dev/null | sed -n 's/^Objects of another hash: \([0-9]*\),.*/\1/p'; }
# The objects that scrub verifies (the live objects of all refs).
verified() { sed -n 's/^Objects verified *: \([0-9]*\)$/\1/p' $W/scrub.out; }
# The header of a done copy has the target hash: a dry run to that hash is refused.
has_to() { timeout 60 $B rehash --to $TO --dry-run "$1" 2>&1 | grep -q "already has the hash $TO "; }
# The state of the copy <dst> after a crash: none (no store, or no header yet),
# unfinished (refused at open until the same command runs again), done (scrub
# clean), or bad: <text>.
dst_state() {
  local out; out=$(timeout 60 $B scrub "$1" 2>&1)
  if grep -q "Status *: clean" <<<"$out"; then echo "done"
  elif grep -q "is not done: run the same slicefs rehash command again" <<<"$out"; then echo unfinished
  elif grep -qE "store not found|the store header has no node line" <<<"$out"; then echo none
  else echo "bad: $(grep -m1 -i 'error\|status' <<<"$out")"; fi
}
# The store folders that hold objects and refs; the source must keep them byte-equal.
src_same() { local d; for d in pack snap name branch; do diff -r $W/base/$d "$1/$d" >/dev/null || return 1; done; }

# --- The reference runs: the source (the base) and a clean run under the
# shim with no kill, which counts the sync-type calls and makes the copy.
case $(uname -r) in *orbstack*) w=$((45 - SECONDS)); [ $w -le 0 ] || sleep $w;; esac   # FUSE gotcha of Docker, see scripts/docker-linux-test/run.sh
# The current root: the tree of src1 with the changes of src2, written
# through a mount of main (a seed adds a new tag, not a change of the branch).
sm_up $W/base || die "mount of the base"
cp -a $W/src2/. $W/smnt/ || die "write of src2"
sm_down
files_ok $W/base || die "the base store does not give the source files"
OLD_OTHERS=$(others $W/base)
[ "${OLD_OTHERS:-0}" -gt 0 ] || die "no live objects of the old hash (${OLD_OTHERS:-none})"
cp -a $W/base $W/root/src
lz_up || die "LazyFS mount"
PL_LOG=$W/count.log LD_PRELOAD=$SHIM timeout 120 $B rehash --to $TO $W/mnt/src $W/mnt/dst > $W/clean.out 2>&1 || die "clean rehash: $(tail -3 $W/clean.out)"
scrub_ok $W/mnt/dst || die "scrub of the clean copy: $(grep -m1 -i 'status\|error' $W/scrub.out)"
NEW_OBJ=$(verified)
has_to $W/mnt/dst || die "the clean copy does not have the hash $TO"
lz_down || die "LazyFS unmount"
rm -rf $W/root/src $W/root/dst
TOTAL=$(grep -c '^[0-9]' $W/count.log)
POINTS=$((TOTAL + 1))
echo "POWERLOSS setup: source with $OLD_OTHERS live objects of the old hash, clean copy with $NEW_OBJ objects"
echo "POWERLOSS setup: $TOTAL sync-type calls in a clean run, so $POINTS crash points (before each call, and after the last one)"

# --- The loop.
OK=0; FAIL=0; NNONE=0; NUNF=0; NDONE=0; RUN=0
for n in $(seq 1 $POINTS); do
  [ -n "${PL_ONLY:-}" ] && [ "$n" != "$PL_ONLY" ] && continue
  if [ $SECONDS -gt $DEADLINE ]; then echo "POWERLOSS deadline reached before point $n"; FAIL=$((FAIL + 1)); break; fi
  RUN=$((RUN + 1))
  if [ $n -le $TOTAL ]; then
    at=$(awk -v n=$n '$1 == n { sub("/tmp/pl/mnt/?", "", $3); print "before " $2 " " ($3 == "" ? "." : $3) }' $W/count.log)
  else
    at="after the end"
  fi
  why=; dst=-
  rm -rf $W/root/src $W/root/dst; cp -a $W/base $W/root/src
  lz_up || why="LazyFS mount"
  if [ -z "$why" ]; then
    rm -f $W/pts/$n.log
    { PL_KILL_AT=$n PL_LOG=$W/pts/$n.log LD_PRELOAD=$SHIM timeout 120 $B rehash --to $TO $W/mnt/src $W/mnt/dst > $W/pts/$n.out 2>&1; } 2>/dev/null
    rc=$?
    step=$(grep -o '^rehash: [a-z]*' $W/pts/$n.out | tail -1 | cut -d' ' -f2)
    if [ $n -le $TOTAL ]; then
      { [ $rc = 137 ] && grep -qx "KILL $n" $W/pts/$n.log; } || why="the kill did not fire (rc=$rc)"
    else
      [ $rc = 0 ] || why="the run with no kill failed (rc=$rc)"
    fi
  fi
  [ -z "$why" ] && { lz_clear || why="clear-cache"; }
  [ -z "$why" ] && { lz_down || why="LazyFS unmount"; }
  rm -rf $W/crashed; mkdir -p $W/crashed; cp -a $W/root/. $W/crashed/   # the state after the power loss, kept on a failure
  [ -z "$why" ] && { lz_up || why="LazyFS remount"; }
  S=$W/mnt/src; D=$W/mnt/dst
  # After the power loss: the source is as it was, and the copy is absent,
  # unfinished or done.
  if [ -z "$why" ]; then
    src_same $S || why="the source changed"
  fi
  if [ -z "$why" ]; then
    scrub_ok $S || why="scrub of the source after the crash: $(grep -m1 -i 'status\|error' $W/scrub.out)"
  fi
  if [ -z "$why" ]; then
    ot=$(others $S)
    [ "$ot" = "$OLD_OTHERS" ] || why="the source has ${ot:-no} live objects of another hash, not $OLD_OTHERS"
  fi
  [ -z "$why" ] && { files_ok $S || why="files of the source after the crash differ"; }
  if [ -z "$why" ]; then
    dst=$(dst_state $D)
    case $dst in bad:*) why="the copy after the crash: ${dst#bad: }"; dst=bad ;; esac
  fi
  # The same command again finishes the copy.
  if [ -z "$why" ]; then
    timeout 120 $B rehash --to $TO $S $D > $W/pts/$n.rerun 2>&1 || why="rerun failed: $(tail -1 $W/pts/$n.rerun)"
  fi
  if [ -z "$why" ]; then
    scrub_ok $D || why="scrub of the copy after the rerun: $(grep -m1 -i 'status\|error' $W/scrub.out)"
  fi
  if [ -z "$why" ]; then
    k=$(verified)
    [ "$k" = "$NEW_OBJ" ] || why="after the rerun the copy has ${k:-no} objects, a clean run $NEW_OBJ"
    [ -z "$why" ] && ! has_to $D && why="the copy does not have the hash $TO"
    [ -z "$why" ] && [ -e $D/rehash-tmp ] && why="rehash-tmp is left"
    [ -z "$why" ] && ! src_same $S && why="the rerun changed the source"
  fi
  [ -z "$why" ] && { files_ok $D || why="files of the copy after the rerun differ"; }
  lz_down || { [ -z "$why" ] && why="LazyFS unmount at the end"; }
  case $dst in none) NNONE=$((NNONE + 1)) ;; unfinished) NUNF=$((NUNF + 1)) ;; done) NDONE=$((NDONE + 1)) ;; esac
  if [ -z "$why" ]; then
    OK=$((OK + 1)); echo "point $n/$POINTS $at (last step: ${step:-none}): source same, copy=$dst, rerun ok, final ok"
  else
    FAIL=$((FAIL + 1)); echo "point $n/$POINTS $at (last step: ${step:-none}): copy=$dst FAIL: $why"
    mkdir -p $W/failed; cp -a $W/crashed $W/failed/stores-$n 2>/dev/null; cp $W/pts/$n.* $W/failed/ 2>/dev/null
  fi
done
echo "POWERLOSS points=$RUN ok=$OK fail=$FAIL copy_none=$NNONE copy_unfinished=$NUNF copy_done=$NDONE"
[ $FAIL = 0 ] && [ $RUN -gt 0 ]
