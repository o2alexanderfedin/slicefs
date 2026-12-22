#!/bin/bash
# The named proof test of E1 (R7 of Phase 61, MULTI-03): a GC in another
# process, with another --local-dir, runs beside the hardest uncommitted state
# of two joined roots of one store and keeps every byte. Its lease home has
# none of the lock files of the mounts, so its liveness check of a lease gives
# Unknown and waits `expire` (15 min); the live mounts renew, so their leases
# change and stay. The engine round is the cut.
#
# usage: gc-cut.sh <slicefs-binary>
# env:   GC_STORE        a store with the tag base (default: a new folder
#                        store made with seed_flow)
#        GC_ARGS         global flags for every slicefs call (for example the
#                        S3 flags), split at spaces
#        GC_LOCAL        the --local-dir of the mounts (default: none, the
#                        `local` of a folder store)
#        GC_OTHER_LOCAL  the --local-dir of the gc in the other process (must
#                        differ; default: a new folder of the run)
#        GC_RUN_DIR      the run folder of R8 (SLICEFS_RUN_DIR; default: a new
#                        folder of the run, so no test writes into the state
#                        folder of a user)
#        GC_BOUND        the bound of one gc call in seconds (default 30: a call
#                        that frees something runs two rounds; two rounds took
#                        7 s in Docker (multi-mount.sh, gc-beside-two-roots),
#                        and one round 6.5 s in the Phase 60 review (CR-02);
#                        about twice two such rounds. The S3 step of
#                        two-machine.sh gives its own measured bound)
# In this build the data of a root that did not commit is durable only in its
# write log (an fsync syncs the log); packs reach the store at a commit. So the
# uncommitted durable pack of R7 (a) is made as: A writes p.bin, fsyncs it,
# deletes it and commits; the commit stores the pack, and no commit names its
# data. A later write of the same bytes in B is a sibling hit on that pack.
# Steps (each prints "<name>: ok" or "<name>: FAIL"):
# 0. gc-has-no-liveness-proof: a mount of the branch gc-c writes and fsyncs a
#    file and is killed (kill -9, umount -l). `slicefs gc --grace 0` with
#    GC_OTHER_LOCAL starts in the background; after its dead-lease pass (its
#    line `expiry: ...`) the lease of gc-c is still there and the gc still
#    runs (its round waits `expire` for that lease). `slicefs gc` with the
#    --local-dir of the mounts ends the lease at once (its lock file is free:
#    row 1); then both gc processes exit 0. Thus the gc of step 3 runs with
#    no lock-file proof. No gc is killed (a killed collector would hold the
#    gc state for `expire`).
# 1. A (branch gc-a, --commit-interval 3600, the store process) and B
#    (branch gc-b, joins); a small file in A, committed; a --read-only
#    --follow-interval 0 mount of gc-a and a tag mount of base join.
# 2. (a) a-durable-pack-uncommitted and a-dropped-file: A writes a 16 MiB
#    random file p.bin with fsync, deletes it and commits gc-a; the physical
#    bytes grow by at least 15 MiB, and the head of gc-a has no p.bin.
#    (b) B writes the same bytes with fsync and does not commit (its sibling
#    hit is checked at its commit in step 4). (c) holds: the read-only mount
#    reads the small file, the tag mount reads seed.txt.
# 3. gc-other-process: `slicefs gc --grace 0` with GC_OTHER_LOCAL, three times
#    in a row, each exit 0; gc-keeps-pack: the physical bytes did not drop by
#    15 MiB or more (the pack of B's hit stays).
# 4. b-sibling-hit: the commit of gc-b grows the physical bytes by less than
#    1 MiB (B's data are hits on the pack, not a copy). files-after-gc-cut:
#    gc-a commits; B, the read-only and the tag mount unmount, then A (each
#    process exits 0); each root mounted alone reads its files (sha256: p.bin
#    of B, the small file of A, no p.bin in A), the tag mount reads seed.txt.
#    scrub-after-gc-cut: `slicefs scrub` exits 0.
# 5. gc-frees-dropped-pack: gc-b alone deletes p.bin and commits; then
#    `slicefs gc --grace 0` (at most 5 calls) until the physical bytes are at
#    least 15 MiB below step 4. So the test can see a freed pack.
# Bounds: a mount 60 s, an unmount 30 s, the end of a process 60 s, a commit
# 60 s, a copy 60 s, a stats or root list call 60 s, the expiry line of the
# background gc 60 s, scrub 120 s, a gc call GC_BOUND s. A folder store in
# Docker (61-12): each gc call 1-5 s, the whole script 24 s. The EXIT trap
# ends each recorded pid and runs umount -l on each mount point.
# The last line is "RESULT gc-cut: PASS" or "RESULT gc-cut: FAIL".
. "$(dirname "$0")/seed-flow.sh"
B=$1
R=/tmp/gc-cut; rm -rf "$R"; mkdir -p "$R/src" "$R/a" "$R/b" "$R/c" "$R/ro" "$R/tag" "$R/alone"
read -ra GA <<< "${GC_ARGS:-}"
LOC=(); [ -n "${GC_LOCAL:-}" ] && LOC=(--local-dir "$GC_LOCAL")
OTHER=${GC_OTHER_LOCAL:-$R/other-local}
export SLICEFS_RUN_DIR=${GC_RUN_DIR:-$R/run}
GC_BOUND=${GC_BOUND:-30}
MIB=1048576
T0=$SECONDS
F=0; PA=; PB=; PC=; PR=; PT=; PL=; PG=
trap 'for p in $PG $PL $PT $PR $PB $PA $PC; do kill -9 $p 2>/dev/null; done; for m in alone tag ro b a c; do umount -l "$R/$m" 2>/dev/null; done' EXIT
# SL: slicefs with the flags of the mounts; SLO: with the --local-dir of the
# other process. Arrays, not functions: timeout runs a program.
SL=("$B" "${GA[@]}" "${LOC[@]}")
SLO=("$B" "${GA[@]}" --local-dir "$OTHER")
ok(){ echo "  $1: ok"; }
fail(){ echo "  $1: FAIL"; F=1; }
finish(){ echo "  gc-cut wall time: $((SECONDS - T0)) s"; if [ $F = 0 ]; then echo "RESULT gc-cut: PASS"; else echo "RESULT gc-cut: FAIL"; fi; exit $F; }
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL "$t" "$@" >"$R/$n.log" 2>&1; then ok "$n"; else fail "$n"; tail -n 5 "$R/$n.log"; return 1; fi; }
# mount_bg VAR DIR LOG ARGS...: a mount in the background; its pid goes into VAR.
mount_bg(){ local var=$1 dir=$2 log=$3 i; shift 3
  "${SL[@]}" mount --store "$S" "$@" "$dir" </dev/null >"$log" 2>&1 &
  printf -v "$var" '%s' $!
  for i in $(seq 1 120); do mountpoint -q "$dir" && return 0; kill -0 "${!var}" 2>/dev/null || break; sleep .5; done
  echo "  mount $dir: FAIL (not mounted in 60 s)"; tail -n 5 "$log"; F=1; finish; }
# ended PID NAME [SECS]: the process ends within SECS (default 60) s with status 0.
ended(){ local pid=$1 name=$2 secs=${3:-60} t=$SECONDS rc
  while [ $((SECONDS - t)) -lt "$secs" ]; do kill -0 "$pid" 2>/dev/null || break; sleep .5; done
  if kill -0 "$pid" 2>/dev/null; then fail "$name (still running $secs s later)"; kill -9 "$pid"; wait "$pid" 2>/dev/null; return 1; fi
  wait "$pid"; rc=$?
  if [ $rc = 0 ]; then ok "$name"; else fail "$name (status $rc)"; return 1; fi; }
# unmount_end DIR PID NAME: unmount DIR (no --store), then the process ends with status 0.
unmount_end(){ local r=0; step "$3-unmount" 30 "${SL[@]}" unmount "$1" || r=1; ended "$2" "$3-exit" || r=1; return $r; }
# bytes: the physical bytes of the store (all packs). `stats` also walks the
# tree of its branch, so it reads the small branch gc-a, not the branch of the
# host (in two-machine.sh that branch holds the copied tree).
bytes(){ timeout -s KILL 60 "${SL[@]}" --branch gc-a stats --json "$S" </dev/null 2>/dev/null | grep -o '"physical_bytes": *[0-9]*' | grep -o '[0-9]*$'; }
writer_of(){ timeout -s KILL 60 "${SL[@]}" --json root list "$S" </dev/null 2>/dev/null | jq -r --arg n "$1" '.refs[] | select(.name == $n) | .writer'; }
sum(){ sha256sum < "$1" | cut -d' ' -f1; }
# same NAME SRC FILE: FILE reads back the bytes of SRC.
same(){ local want got; want=$(sum "$2"); got=$(timeout -s KILL 30 sha256sum < "$3" | cut -d' ' -f1)
  if [ "$want" = "$got" ]; then ok "$1"; else fail "$1 (want $want got $got)"; return 1; fi; }
# gc_call NAME ARGS...: one gc call (bound GC_BOUND); prints its time and its lines.
gc_call(){ local n=$1 t=$SECONDS rc; shift
  timeout -s KILL "$GC_BOUND" "$@" gc --grace 0 "$S" </dev/null >"$R/$n.log" 2>&1; rc=$?
  echo "  gc time $n: $((SECONDS - t)) s"
  sed 's/^/    /' "$R/$n.log"
  return $rc; }

if [ -n "${GC_STORE:-}" ]; then
  S=$GC_STORE
else
  S=$R/store; echo seed-file > "$R/src/seed.txt"
  seed_flow "$B" "$S" "$R/src" base - >"$R/seed.log" 2>&1 || { cat "$R/seed.log"; fail seed; finish; }
fi
[ "$OTHER" != "${GC_LOCAL:-}" ] || { fail "GC_OTHER_LOCAL must differ from GC_LOCAL"; finish; }
for br in gc-a gc-b gc-c; do step "clone-$br" 60 "${SL[@]}" root clone "$S" base --name "$br"; done

# 0. The gc of the other process has no lock-file proof of a lease.
mount_bg PC "$R/c" "$R/c.log" --branch gc-c
step c-write 60 dd if=/dev/urandom of="$R/c/c.bin" bs=64k count=4 conv=fsync status=none
kill -9 "$PC"; wait "$PC" 2>/dev/null; PC=; umount -l "$R/c"
tg=$SECONDS
"${SLO[@]}" gc --grace 0 "$S" </dev/null >"$R/gc-other-c.log" 2>&1 &
PG=$!
t=$SECONDS
while [ $((SECONDS - t)) -lt 60 ] && ! grep -q '^expiry' "$R/gc-other-c.log"; do kill -0 "$PG" 2>/dev/null || break; sleep .5; done
w1=$(writer_of gc-c)
kill -0 "$PG" 2>/dev/null && runs=yes || runs=no
gc_call gc-own-c "${SL[@]}" || { rc=$?; fail "gc-own-c (status $rc)"; }
w2=$(writer_of gc-c)
echo "  gc-c writer: after the dead-lease pass of the other --local-dir '$w1' (that gc still runs: $runs), after the gc of the mounts '$w2'"
ended "$PG" gc-other-c-exit "$GC_BOUND"; PG=
echo "  gc time gc-other-c: $((SECONDS - tg)) s"; sed 's/^/    /' "$R/gc-other-c.log"
if grep -q '^expiry' "$R/gc-other-c.log" && [ -n "$w1" ] && [ "$w1" != null ] && [ $runs = yes ] && [ "$w2" = null ]; then ok gc-has-no-liveness-proof; else fail gc-has-no-liveness-proof; fi

# 1. Two joined roots, a read-only mount and a tag mount.
mount_bg PA "$R/a" "$R/a.log" --branch gc-a --commit-interval 3600
mount_bg PB "$R/b" "$R/b.log" --branch gc-b
head -c 1000 /dev/urandom > "$R/small.src"
step a-small 60 cp "$R/small.src" "$R/a/small.bin"
step a-small-commit 60 "${SL[@]}" root commit "$S" gc-a -m small
mount_bg PR "$R/ro" "$R/ro.log" --branch gc-a --read-only --follow-interval 0
mount_bg PT "$R/tag" "$R/tag.log" --root base

# 2 (a). A durable pack that no commit names: A writes, fsyncs, deletes, commits.
dd if=/dev/urandom of="$R/p.src" bs=1M count=16 status=none
N0=$(bytes)
step a-p-write 60 dd if="$R/p.src" of="$R/a/p.bin" bs=1M conv=fsync status=none
step a-p-drop 30 rm "$R/a/p.bin"
step a-drop-commit 60 "${SL[@]}" root commit "$S" gc-a -m dropped
N1=$(bytes)
echo "  bytes: before p.bin $N0, after the commit of A with no p.bin $N1"
if [ -n "$N0" ] && [ -n "$N1" ] && [ $((N1 - N0)) -ge $((15 * MIB)) ]; then ok a-durable-pack-uncommitted; else fail a-durable-pack-uncommitted; fi
if [ ! -e "$R/a/p.bin" ] && [ ! -e "$R/ro/p.bin" ]; then ok a-dropped-file; else fail a-dropped-file; fi
# (b) B writes the same bytes and does not commit: a sibling hit on that pack.
step b-p-write 60 dd if="$R/p.src" of="$R/b/p.bin" bs=1M conv=fsync status=none
# (c) The holds of the read-only and the tag mount.
h=0
same ro-holds "$R/small.src" "$R/ro/small.bin" || h=1
step tag-holds 30 bash -c "[ \"\$(cat '$R/tag/seed.txt')\" = seed-file ]" || h=1
if [ $h = 0 ]; then ok holds; else fail holds; fi

# 3. GC in another process with another --local-dir, three rounds.
g=0
for i in 1 2 3; do gc_call "gc-other-$i" "${SLO[@]}" || { rc=$?; g=1; echo "  gc-other-$i: status $rc"; }; done
if [ $g = 0 ]; then ok gc-other-process; else fail gc-other-process; fi
N3=$(bytes)
echo "  bytes: after the gc rounds $N3"
if [ -n "$N3" ] && [ -n "$N1" ] && [ $((N1 - N3)) -lt $((15 * MIB)) ]; then ok gc-keeps-pack; else fail gc-keeps-pack; fi

# 4. B commits (a hit, not a copy), A commits, unmount, each root alone, scrub.
step b-commit 60 "${SL[@]}" root commit "$S" gc-b -m after-gc
N4b=$(bytes)
echo "  bytes: after the commit of B $N4b"
if [ -n "$N4b" ] && [ -n "$N3" ] && [ $((N4b - N3)) -lt "$MIB" ]; then ok "b-sibling-hit (growth $((N4b - N3)) bytes)"; else fail "b-sibling-hit (before '$N3', after '$N4b')"; fi
step a-commit 60 "${SL[@]}" root commit "$S" gc-a -m after-gc
h=0
unmount_end "$R/b" "$PB" b || h=1; PB=
unmount_end "$R/ro" "$PR" ro || h=1; PR=
unmount_end "$R/tag" "$PT" tag || h=1; PT=
unmount_end "$R/a" "$PA" a || h=1; PA=
mount_bg PL "$R/alone" "$R/alone-b.log" --branch gc-b
same b-p-after-gc-cut "$R/p.src" "$R/alone/p.bin" || h=1
unmount_end "$R/alone" "$PL" alone-b || h=1; PL=
mount_bg PL "$R/alone" "$R/alone-a.log" --branch gc-a
same a-small-after-gc-cut "$R/small.src" "$R/alone/small.bin" || h=1
step a-no-p 10 test ! -e "$R/alone/p.bin" || h=1
unmount_end "$R/alone" "$PL" alone-a || h=1; PL=
mount_bg PL "$R/alone" "$R/alone-tag.log" --root base
step tag-after-gc-cut 30 bash -c "[ \"\$(cat '$R/alone/seed.txt')\" = seed-file ]" || h=1
unmount_end "$R/alone" "$PL" alone-tag || h=1; PL=
if [ $h = 0 ]; then ok files-after-gc-cut; else fail files-after-gc-cut; fi
step scrub-after-gc-cut 120 "${SL[@]}" scrub "$S"
N4=$(bytes)

# 5. The test sees a freed pack: gc-b drops p.bin, then GC frees it.
mount_bg PL "$R/alone" "$R/drop-b.log" --branch gc-b
step b-drop 30 rm "$R/alone/p.bin"
step b-drop-commit 60 "${SL[@]}" root commit "$S" gc-b -m dropped
unmount_end "$R/alone" "$PL" drop-b; PL=
N5=$N4
for i in 1 2 3 4 5; do
  gc_call "gc-free-$i" "${SL[@]}" || { rc=$?; echo "  gc-free-$i: status $rc"; }
  N5=$(bytes)
  [ -n "$N4" ] && [ -n "$N5" ] && [ $((N4 - N5)) -ge $((15 * MIB)) ] && break
done
echo "  bytes: after step 4 $N4, after the last gc $N5"
if [ -n "$N4" ] && [ -n "$N5" ] && [ $((N4 - N5)) -ge $((15 * MIB)) ]; then ok "gc-frees-dropped-pack (freed $((N4 - N5)) bytes)"; else fail gc-frees-dropped-pack; fi
finish
