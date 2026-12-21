#!/bin/bash
# The FSKit check of two roots of one store in one process (Phase 60,
# MULTI-01 on macOS, Pitfalls 1 and 1b): mount A (branch main) with
# --backend fskit; it becomes the store process. Mount B (branch b2) joins
# it. Then:
# 1. Process A has two go-nfsv4 children (one FUSE-T server per mount);
#    process B has none and still runs. B printed the mounted line of a
#    FSKit mount.
# 2. A file of random bytes in each mount reads back the same (sha256), and
#    each mount does not show the file of the other.
# 3. `slicefs unmount --store <store> <B>` ends process B with status 0. A
#    still reads its file and takes a new file (the unmount watcher of B
#    ended only the server of B).
# 4. `slicefs unmount --store <store> <A>` ends process A with status 0.
#
# usage: multi-mount.sh
# env:   SLICEFS   slicefs binary (default: target/release/slicefs)
#        WORK      work dir (default: a new temp dir)
# Each run makes a new run folder mm-<pid>-<random> (resolved with pwd -P, so
# no path goes through the /tmp link) with new mount point names in it. Every
# wait has a bound; the bounds add up to 440 s, and the EXIT trap waits up to
# 20 s more (under the 8 min of the CI step). There is no skip result: with no FUSE-T or no FSKit the
# script prints the reason and fails. The last line is
# `RESULT multi-mount-fskit: PASS` or `RESULT multi-mount-fskit: FAIL`.
B=${SLICEFS:-target/release/slicefs}
. "$(dirname "$0")/../docker-linux-test/seed-flow.sh"
export SLICEFS_BRANCH=main
[ -n "$WORK" ] && mkdir -p "$WORK"
BASE=$(cd "${WORK:-$(mktemp -d)}" && pwd -P)
W=$BASE/mm-$$-$RANDOM$RANDOM
MA=$W/a-$RANDOM$RANDOM
MB=$W/b-$RANDOM$RANDOM
mkdir -p "$W/seed" "$MA" "$MB" || { echo "RESULT multi-mount-fskit: FAIL"; exit 1; }
echo "run dir: $W"
echo seed-file > "$W/seed/seed.txt"

fail() { echo "  FAIL: $*"; echo "RESULT multi-mount-fskit: FAIL"; exit 1; }

PA=; PB=
# On each exit: unmount what this script mounted and stop the processes that
# it started (only those).
cleanup() {
  for m in "$MB" "$MA"; do
    mount | grep -q "${m#/private} " && diskutil unmount force "$m" >/dev/null 2>&1
  done
  for p in $PB $PA; do
    for i in $(seq 1 20); do kill -0 "$p" 2>/dev/null || break; sleep 0.5; done
    kill -9 "$p" 2>/dev/null
  done
}
trap cleanup EXIT

# limited <secs> <out> <cmd...>: run with a time limit; returns the exit code
# (124 on a time out).
limited() {
  local t=$1 out=$2 s=$(date +%s); shift 2
  "$@" >"$out" 2>&1 & local p=$!
  while kill -0 $p 2>/dev/null; do
    if [ $(( $(date +%s) - s )) -ge "$t" ]; then kill -9 $p 2>/dev/null; wait $p 2>/dev/null; return 124; fi
    sleep 0.2
  done
  wait $p
}

# mount(8) shows the path without the /private prefix.
mounted() { mount | grep -q "${1#/private} "; }

# wait_mounted <dir> <pid> <log>: wait up to 30 s for the volume.
wait_mounted() {
  local dir=$1 pid=$2 log=$3
  for i in $(seq 1 150); do
    mounted "$dir" && return 0
    kill -0 "$pid" 2>/dev/null || break
    sleep 0.2
  done
  tail -20 "$log"; fail "no volume at $dir in 30 s"
}

# wait_exit <pid> <name>: wait up to 60 s for the end of the process, then
# check that its status is 0.
wait_exit() {
  local pid=$1 name=$2
  for i in $(seq 1 300); do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
  kill -0 "$pid" 2>/dev/null && fail "process $name still runs 60 s after its unmount"
  wait "$pid"; local rc=$?
  [ $rc = 0 ] || fail "process $name ended with status $rc"
  echo "  $name-exit: ok"
}

# servers <pid>: the go-nfsv4 children of the process.
servers() { pgrep -P "$1" go-nfsv4 | wc -l | tr -d ' '; }

sum() { shasum -a 256 < "$1" | cut -d' ' -f1; }

# same <src> <file> <name>: the file reads back the bytes of src.
same() {
  local want got
  want=$(sum "$1")
  got=$(limited 10 "$W/sum.out" sum "$2" && cat "$W/sum.out")
  [ "$want" = "$got" ] || fail "$3: want $want got $got"
  echo "  $3: ok"
}

{ command -v go-nfsv4 >/dev/null 2>&1 || [ -x /usr/local/bin/go-nfsv4 ]; } || fail "FUSE-T is not installed (no go-nfsv4 on PATH or in /usr/local/bin)"
[ -x "$B" ] || fail "no slicefs binary at $B"

limited 30 "$W/seed.log" seed_flow "$B" "$W/store" "$W/seed" base main || { cat "$W/seed.log"; fail "seed"; }
# b2 is a clone of the tag, so it is a ref before the mount: a branch that a
# mount makes is not a ref until its first commit (#740).
limited 15 "$W/clone.log" "$B" root clone "$W/store" base --name b2 || { cat "$W/clone.log"; fail "clone of b2"; }

# 1. A, then B through the store process of A.
"$B" mount --store "$W/store" --backend fskit "$MA" </dev/null >"$W/a.log" 2>&1 &
PA=$!
wait_mounted "$MA" "$PA" "$W/a.log"
echo "  a-mounted: ok"
SLICEFS_BRANCH=b2 "$B" mount --store "$W/store" --backend fskit "$MB" </dev/null >"$W/b.log" 2>&1 &
PB=$!
wait_mounted "$MB" "$PB" "$W/b.log"
echo "  b-mounted: ok"
# The store process answers B when its watcher sees the volume (one poll of
# the mount table after the volume appears): wait up to 10 s for the line.
line=0
for i in $(seq 1 50); do
  grep -q "^SliceFS mounted at $MB (backend: fskit, fuse-t: " "$W/b.log" && { line=1; break; }
  sleep 0.2
done
[ $line = 1 ] || { cat "$W/b.log"; fail "b-mounted-line"; }
echo "  b-mounted-line: ok"
SA=$(servers "$PA"); SB=$(servers "$PB")
echo "  go-nfsv4 children: process A $SA, process B $SB"
[ "$SA" = 2 ] || fail "a-servers ($SA)"
[ "$SB" = 0 ] || fail "b-servers ($SB)"
kill -0 "$PB" 2>/dev/null || fail "b-runs"
echo "  servers: ok"

# 2. A file of random bytes in each mount.
head -c 1048576 /dev/urandom > "$W/a.src"
head -c 1048576 /dev/urandom > "$W/b.src"
limited 20 "$W/cp-a.log" cp "$W/a.src" "$MA/a.bin" || fail "write in A"
limited 20 "$W/cp-b.log" cp "$W/b.src" "$MB/b.bin" || fail "write in B"
same "$W/a.src" "$MA/a.bin" a-sha
same "$W/b.src" "$MB/b.bin" b-sha
[ ! -e "$MA/b.bin" ] && [ ! -e "$MB/a.bin" ] || fail "a mount shows the file of the other"
echo "  own-files: ok"

# 3. The unmount of B ends only B.
limited 60 "$W/unmount-b.log" "$B" unmount --store "$W/store" "$MB"; rc=$?
[ $rc = 0 ] || { cat "$W/unmount-b.log"; fail "unmount of B: status $rc"; }
wait_exit "$PB" b; PB=
mounted "$MB" && fail "B is still mounted"
kill -0 "$PA" 2>/dev/null || { tail -20 "$W/a.log"; fail "process A ended with the unmount of B"; }
same "$W/a.src" "$MA/a.bin" a-sha-after-b
limited 15 "$W/after.log" bash -c "echo after > '$MA/after.txt' && [ \"\$(cat '$MA/after.txt')\" = after ]" || { tail -20 "$W/a.log"; fail "A takes no new file after the unmount of B"; }
echo "  a-new-file: ok"
SA=$(servers "$PA")
[ "$SA" = 1 ] || fail "a-servers-after-b ($SA)"
echo "  a-servers-after-b: ok"

# 4. The unmount of A.
limited 60 "$W/unmount-a.log" "$B" unmount --store "$W/store" "$MA"; rc=$?
[ $rc = 0 ] || { cat "$W/unmount-a.log"; fail "unmount of A: status $rc"; }
wait_exit "$PA" a; PA=
mounted "$MA" && fail "A is still mounted"
echo "RESULT multi-mount-fskit: PASS"
