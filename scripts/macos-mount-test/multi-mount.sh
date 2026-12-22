#!/bin/bash
# The FSKit check of several roots of one store in one process (Phase 60,
# MULTI-01 on macOS, Pitfalls 1 and 1b; Phase 61, MULTI-06, R5): mount A
# (branch main) with --backend fskit; it becomes the store process. Mount B
# (branch b2) joins it. The mount point of A holds a space and ends with
# " <mount point of B>" (R5: a suffix of the command line of the FUSE-T
# server of A is the mount point of B). Then:
# 1. Process A has two go-nfsv4 children (one FUSE-T server per mount);
#    process B has none and still runs. B printed the mounted line of a
#    FSKit mount.
# 2. A file of random bytes in each mount reads back the same (sha256), and
#    each mount does not show the file of the other.
# 3. `slicefs unmount --store <store> <B>` ends process B with status 0. A
#    still reads its file and takes a new file, and keeps one server (the
#    unmount watcher of B ended only the server of B, not the server of A
#    whose last argument ends with " <B>").
# 4. `slicefs unmount --store <store> <A>` ends process A with status 0.
# 5. unmount-first-no-store (plan 61-05, E3): A and B on new mount points,
#    a file in each. Both mount points hold a space, and the mount point of
#    A ends with " <mount point of B>" (review WR-02 of Phase 61: the unmount
#    with no --store finds its daemon by the whole argument). `slicefs
#    unmount <A>` with no --store exits 0; A is not mounted and process A
#    still runs; B reads its file and takes a new file; `slicefs unmount <B>`
#    with no --store returns only after process B has exited, and ends
#    process A (after the last mount), both with status 0.
# 6. signal-all (plan 61-06, E3): A and B (--commit-interval 0, so only a
#    final commit keeps a write) on new mount points, a file in each; SIGTERM
#    to process A ends B and A with status 0; the log of A has the line
#    "Signal 15: unmount, then a final commit."; each root mounted alone
#    (on a new mount point) prints no Replayed line and reads its file
#    (sha256).
# 7. signal-after-first-ended (plan 61-06, Pitfall 4): A and B on new mount
#    points; `slicefs unmount <A>` with no --store; SIGTERM to process A ends
#    B and A with status 0, and the log of A names no failed, busy or late
#    unmount.
# 8. signal-busy-limit (Phase 64, D-01, D-09; only in the mode signal-limit):
#    A and B (--commit-interval 0, SLICEFS_MOUNT_UNMOUNT_LIMIT=2 for both: it
#    is a value of the whole store) on new mount points, a file in each; a
#    holder process has its working folder in B and keeps the file of B
#    open. SIGTERM to process A ends B and A with status 0; the time from the
#    signal to the end of A is 2 to 10 s; the log of A has the line
#    "Signal 15: unmount, then a final commit." and exactly one line of a
#    late mount, which names B ("Signal 15: <B> did not unmount in 2 s.");
#    neither mount point is mounted (the forced unmount after the limit
#    removed B); each root mounted alone (on a new mount point) prints no
#    Replayed line and reads its file (sha256).
#
# usage: multi-mount.sh [signal-limit]
#        With no argument: rounds 1-7. With signal-limit: the seed, the clone
#        of b2 and round 8 only.
# env:   SLICEFS   slicefs binary (default: target/release/slicefs)
#        WORK      work dir (default: a new temp dir)
# Each run makes a new run folder mm-<pid>-<random> (resolved with pwd -P, so
# no path goes through the /tmp link) with new mount point names in it. Every
# wait has a bound. The bounds add up to 1400 s: rounds 1-4 440 s (seed 30,
# clone 15, two mounts 60, mounted line 10, two copies 40, two sums 20, two
# unmounts 120, two exits 120, one sum 10, one new file 15), round 5 275 s
# (two mounts 60, two copies 40, two unmounts 30, one sum 10, one new file
# 15, two exits 120), round 6 450 s (two mounts 60, two copies 40, two exits
# 120, and for each root alone a mount 30, a sum 10, an unmount 15 and an
# exit 60), round 7 235 s (two mounts 60, two copies 40, one unmount 15, two
# exits 120). The EXIT trap waits up to 20 s more: 1420 s, 24 min, the
# timeout-minutes of the CI step. The mode signal-limit has its own sum:
# seed 30, clone 15, two mounts 60, two copies 40, the open file of the
# holder 5, two exits 30, and for each root alone a mount 30, a sum 10, an
# unmount 15 and an exit 15 (140): 320 s. The EXIT trap waits up to 20 s more
# (two processes of 10 s each; the holder is ended with no wait): 340 s, the
# 6 min of the CI step "Signal limit check (fskit)". There is no skip result:
# with no FUSE-T or no FSKit the script prints the reason and fails. The last
# line is `RESULT multi-mount-fskit: PASS` or `RESULT multi-mount-fskit: FAIL`
# (mode signal-limit: `RESULT signal-limit-fskit: PASS` or `FAIL`).
case "${1:-}" in
  '') RN=multi-mount-fskit ;;
  signal-limit) RN=signal-limit-fskit ;;
  *) echo "usage: multi-mount.sh [signal-limit]" >&2; exit 2 ;;
esac
MODE=${1:-}
B=${SLICEFS:-target/release/slicefs}
. "$(dirname "$0")/../docker-linux-test/seed-flow.sh"
export SLICEFS_BRANCH=main
[ -n "$WORK" ] && mkdir -p "$WORK"
BASE=$(cd "${WORK:-$(mktemp -d)}" && pwd -P)
W=$BASE/mm-$$-$RANDOM$RANDOM
# R5: the mount point of A is "$W/p $MB" (a folder named "p " in the run
# folder, then the path of MB under it), so its last argument ends with
# " $MB". FUSE-T mounts at such a path (checked by hand on 2026-12-21).
MB=$W/q-$RANDOM$RANDOM
MA="$W/p $MB"
MPS=("$MB" "$MA")
mkdir -p "$W/seed" "$MA" "$MB" || { echo "RESULT $RN: FAIL"; exit 1; }
echo "run dir: $W"
echo seed-file > "$W/seed/seed.txt"

fail() { echo "  FAIL: $*"; echo "RESULT $RN: FAIL"; exit 1; }

PA=; PB=; PH=
# On each exit: unmount what this script mounted and stop the processes that
# it started (only those). The holder of round 8 goes first, with no wait, so
# that its open file does not keep a mount busy.
cleanup() {
  [ -n "$PH" ] && kill -9 "$PH" 2>/dev/null
  for m in "${MPS[@]}"; do
    mounted "$m" && diskutil unmount force "$m" >/dev/null 2>&1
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

# mounted <dir>: mount(8) has a line " on <dir> (", with or without the
# /private prefix. The whole path must match: the mount point of A ends with
# the path of B (R5).
mounted() { local p=${1#/private}; mount | grep -qF -e " on $p (" -e " on /private$p ("; }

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

# wait_exit <pid> <name> [secs]: wait up to secs (default 60) for the end of
# the process, then check that its status is 0.
wait_exit() {
  local pid=$1 name=$2 secs=${3:-60}
  for i in $(seq 1 $((secs * 5))); do kill -0 "$pid" 2>/dev/null || break; sleep 0.2; done
  kill -0 "$pid" 2>/dev/null && fail "process $name still runs $secs s after its unmount"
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

# pair <tag> [mount option...]: A (main) and B (b2, joined) on new mount
# points $MA and $MB, logs $W/<tag>-a.log and $W/<tag>-b.log, and a file of
# random bytes in each ($W/<tag>-a.src at $MA/f.bin, the same for B).
pair() {
  local tag=$1; shift
  MA=$W/$tag-a-$RANDOM; MB=$W/$tag-b-$RANDOM
  # Round 5: mount points with a space (WR-02), as rounds 1-4.
  [ "$tag" = u ] && { MB="$W/u-b $RANDOM"; MA="$W/u-p $MB"; }
  MPS+=("$MA" "$MB")
  mkdir -p "$MA" "$MB" || fail "$tag: mount points"
  "$B" mount --store "$W/store" --backend fskit "$@" "$MA" </dev/null >"$W/$tag-a.log" 2>&1 &
  PA=$!
  wait_mounted "$MA" "$PA" "$W/$tag-a.log"
  SLICEFS_BRANCH=b2 "$B" mount --store "$W/store" --backend fskit "$@" "$MB" </dev/null >"$W/$tag-b.log" 2>&1 &
  PB=$!
  wait_mounted "$MB" "$PB" "$W/$tag-b.log"
  for m in a b; do
    local mp=$MA; [ $m = b ] && mp=$MB
    head -c 300000 /dev/urandom > "$W/$tag-$m.src"
    limited 20 "$W/$tag-cp-$m.log" cp "$W/$tag-$m.src" "$mp/f.bin" || fail "$tag: write in $m"
  done
  echo "  $tag-mounted: ok"
}

# ms: the time now in milliseconds (date of macOS has no %N).
ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time * 1000'; }

# 8. signal-busy-limit (Phase 64, D-01): a holder keeps a file of B open, so
# the unmount of B does not work; B is stopped after the limit of 2 s.
signal_busy_limit() {
  export SLICEFS_MOUNT_UNMOUNT_LIMIT=2
  pair busy --commit-interval 0
  unset SLICEFS_MOUNT_UNMOUNT_LIMIT
  rm -f "$W/busy-held"
  (cd "$MB" && exec 3<"$MB/f.bin" && : > "$W/busy-held" && exec sleep 60) &
  PH=$!
  # Wait up to 5 s until the holder has the file open.
  for i in $(seq 1 25); do [ -e "$W/busy-held" ] && break; sleep 0.2; done
  [ -e "$W/busy-held" ] || fail "signal-busy-limit: the holder has no open file in B after 5 s"
  echo "  busy-holder: ok"
  local t0 t1
  t0=$(ms)
  kill -TERM "$PA"
  wait_exit "$PB" busy-b 15; PB=
  wait_exit "$PA" busy-a 15; PA=
  t1=$(ms)
  local took=$((t1 - t0))
  echo "  limit stop time: $took ms (signal to the end of A)"
  [ "$took" -ge 2000 ] && [ "$took" -le 10000 ] || fail "limit-stop-time ($took ms, want 2000-10000)"
  echo "  limit-stop-time: ok"
  grep -qx "Signal 15: unmount, then a final commit." "$W/busy-a.log" || { cat "$W/busy-a.log"; fail "signal-busy-limit: no line of the signal"; }
  echo "  limit-signal-line: ok"
  grep -F "did not unmount in" "$W/busy-a.log" | sed 's/^/  log: /'
  grep -qF "Signal 15: $MB did not unmount in 2 s." "$W/busy-a.log" || { cat "$W/busy-a.log"; fail "signal-busy-limit: no late line of B"; }
  echo "  limit-late-line: ok"
  local n
  n=$(grep -cF "did not unmount in" "$W/busy-a.log")
  [ "$n" = 1 ] || { cat "$W/busy-a.log"; fail "limit-one-late-line ($n lines)"; }
  echo "  limit-one-late-line: ok"
  mounted "$MB" && fail "signal-busy-limit: B is still mounted after the exit"
  mounted "$MA" && fail "signal-busy-limit: A is still mounted after the exit"
  echo "  limit-no-mount-left: ok"
  kill -9 "$PH" 2>/dev/null; wait "$PH" 2>/dev/null; PH=
  local m br mp
  for m in a b; do
    br=main; [ $m = b ] && br=b2
    mp=$W/busy-$m-alone-$RANDOM; MPS+=("$mp")
    mkdir -p "$mp" || fail "signal-busy-limit: mount point"
    SLICEFS_BRANCH=$br "$B" mount --store "$W/store" --backend fskit "$mp" </dev/null >"$W/busy-$m-alone.log" 2>&1 &
    PA=$!
    wait_mounted "$mp" "$PA" "$W/busy-$m-alone.log"
    grep -q '^Replayed ' "$W/busy-$m-alone.log" && { cat "$W/busy-$m-alone.log"; fail "signal-busy-limit: $m replays a write log (no final commit)"; }
    same "$W/busy-$m.src" "$mp/f.bin" busy-$m-final-commit
    limited 15 "$W/busy-$m-unmount.log" "$B" unmount "$mp"; rc=$?
    [ $rc = 0 ] || { cat "$W/busy-$m-unmount.log"; fail "signal-busy-limit: unmount of $m alone: status $rc"; }
    wait_exit "$PA" busy-$m-alone 15; PA=
  done
  echo "  signal-busy-limit: ok"
}

{ command -v go-nfsv4 >/dev/null 2>&1 || [ -x /usr/local/bin/go-nfsv4 ]; } || fail "FUSE-T is not installed (no go-nfsv4 on PATH or in /usr/local/bin)"
[ -x "$B" ] || fail "no slicefs binary at $B"

limited 30 "$W/seed.log" seed_flow "$B" "$W/store" "$W/seed" base main || { cat "$W/seed.log"; fail "seed"; }
# The clone gives b2 the seed of the tag base.
limited 15 "$W/clone.log" "$B" root clone "$W/store" base --name b2 || { cat "$W/clone.log"; fail "clone of b2"; }

if [ "$MODE" = signal-limit ]; then
  signal_busy_limit
  echo "RESULT $RN: PASS"
  exit 0
fi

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

# 5. unmount-first-no-store: the first mount point unmounts alone.
pair u
limited 15 "$W/u-unmount-a.log" "$B" unmount "$MA"; rc=$?
[ $rc = 0 ] || { cat "$W/u-unmount-a.log"; fail "unmount-first-no-store: status $rc"; }
mounted "$MA" && fail "unmount-first-no-store: A is still mounted"
kill -0 "$PA" 2>/dev/null || { tail -20 "$W/u-a.log"; fail "unmount-first-no-store: the store process ended"; }
echo "  unmount-first-no-store: ok"
same "$W/u-b.src" "$MB/f.bin" u-b-sha-after-a
limited 15 "$W/u-after.log" bash -c "echo after-a > '$MB/after-a.txt' && [ \"\$(cat '$MB/after-a.txt')\" = after-a ]" || { tail -20 "$W/u-a.log"; fail "B takes no new file after the unmount of A"; }
echo "  u-b-new-file: ok"
limited 15 "$W/u-unmount-b.log" "$B" unmount "$MB"; rc=$?
[ $rc = 0 ] || { cat "$W/u-unmount-b.log"; fail "unmount-last-no-store: status $rc"; }
# Process B has exited when the unmount returns: no process, or a zombie
# (exited, not reaped yet by this shell).
st=$(ps -o stat= -p "$PB" | tr -d ' ')
[ -z "$st" ] || [ "${st#Z}" != "$st" ] || fail "unmount-last-no-store returned while process B still runs (state $st)"
echo "  unmount-last-no-store-waits: ok"
wait_exit "$PB" u-b; PB=
wait_exit "$PA" u-a-after-last; PA=

# 6. signal-all: SIGTERM to the store process ends every mount, each with a
# final commit.
pair sig --commit-interval 0
kill -TERM "$PA"
wait_exit "$PB" sig-b; PB=
wait_exit "$PA" sig-a; PA=
grep -qx "Signal 15: unmount, then a final commit." "$W/sig-a.log" || { cat "$W/sig-a.log"; fail "signal-all: no line of the signal"; }
for m in a b; do
  br=main; [ $m = b ] && br=b2
  mp=$W/sig-$m-alone-$RANDOM; MPS+=("$mp")
  mkdir -p "$mp" || fail "signal-all: mount point"
  SLICEFS_BRANCH=$br "$B" mount --store "$W/store" --backend fskit "$mp" </dev/null >"$W/sig-$m-alone.log" 2>&1 &
  PA=$!
  wait_mounted "$mp" "$PA" "$W/sig-$m-alone.log"
  grep -q '^Replayed ' "$W/sig-$m-alone.log" && { cat "$W/sig-$m-alone.log"; fail "signal-all: $m replays a write log (no final commit)"; }
  same "$W/sig-$m.src" "$mp/f.bin" sig-$m-final-commit
  limited 15 "$W/sig-$m-unmount.log" "$B" unmount "$mp"; rc=$?
  [ $rc = 0 ] || { cat "$W/sig-$m-unmount.log"; fail "signal-all: unmount of $m alone: status $rc"; }
  wait_exit "$PA" sig-$m-alone; PA=
done
echo "  signal-all: ok"

# 7. signal-after-first-ended: a signal after the first mount point ended.
pair first --commit-interval 0
limited 15 "$W/first-unmount-a.log" "$B" unmount "$MA"; rc=$?
[ $rc = 0 ] || { cat "$W/first-unmount-a.log"; fail "signal-after-first-ended: unmount of A: status $rc"; }
kill -0 "$PA" 2>/dev/null || { tail -20 "$W/first-a.log"; fail "signal-after-first-ended: the store process ended"; }
kill -TERM "$PA"
wait_exit "$PB" first-b; PB=
wait_exit "$PA" first-a; PA=
grep -q 'unmount failed\|are busy\|did not unmount in' "$W/first-a.log" && { grep 'Signal\|unmount' "$W/first-a.log"; fail "signal-after-first-ended: a failed, busy or late unmount"; }
echo "  signal-after-first-ended: ok"
echo "RESULT multi-mount-fskit: PASS"
