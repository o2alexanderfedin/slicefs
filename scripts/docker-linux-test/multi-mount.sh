#!/bin/bash
# Check of several mounts of one store through the Linux kernel (Phase 60,
# MULTI-01), inside the container only. Usage: multi-mount.sh <slicefs-binary>
# 1. Mount A (branch main) is the first mount of the store: its process is the
#    store process. Mount B (branch b2, a clone of the tag base, so B starts
#    with the seed file of base) is a later `slicefs mount` of the same
#    store: it joins the store process. Process A holds at least two
#    /dev/fuse descriptors, process B holds none and still runs.
# 2. A small file and an 8 MiB file of random bytes go into each mount. Each
#    mount reads back its own files (sha256), and does not show the files of
#    the other mount.
# 2b. While A and B run (plan 60-03): `slicefs report` counts 2 mounts; a
#    third mount with --commit-interval 10 (A runs with 30) is refused and
#    names the option; after a root commit of main, a --read-only mount of
#    main joins process A (A holds at least three /dev/fuse links) and shows
#    the files of that commit; `unmount --store` of it ends its process.
# 2c. While A and B run writable (plan 60-04, MULTI-05): a writable mount
#    of main at a third mount point is refused and names the mount point of
#    A; a mount of the tag base joins, reads the seed file and refuses a
#    write; `root commit` with no ref is refused and asks for the ref, and
#    `root commit <store> b2 -m <msg>` commits b2 (root log shows it).
#    new-branch-is-a-ref (plan 61-07, E4): a joined mount of the new branch
#    b9 (no clone first) makes the first commit of b9 at its start; before
#    any timed commit, `root list` shows b9, `root commit <store> b9 -m
#    <msg>` exits 0 and `root log` of b9 shows the message.
#    root-list-mounts (plan 61-08, E2, MULTI-07): with A, B, a joined mount
#    of the tag base and a joined --read-only mount of main, `root list`
#    shows each mount point in the MOUNT column of its ref, and the JSON
#    `mounts` of each ref has the mount points with their access; `schema`
#    is 2, `mounted` of b2 is true and of base false. After the unmount of B
#    (step 3), b2 shows `-` and an empty `mounts` list, and is not `mounted`.
#    report-mounts (plan 61-09, R2, MULTI-08): with A, B and the joined
#    --read-only mount of main, `slicefs report` has `mounts: 3`, the roles
#    first, joined, joined, a `mount.N.workers` line for each, and no path of
#    the run (report-no-path). In 5 (b), the --read-only mount of main alone
#    gives `mounts: 1` and `mount.1.role: alone`.
# 2d. Stored once (plan 60-06): after A commits a 16 MiB file, B writes the
#    same bytes and commits; the pack bytes grow by less than 1 MiB.
# 5 (a). GC beside two written roots (plan 61-01, E1): A writes and commits an
#    8 MiB file, then deletes it and its copy of the 16 MiB file of 2d (B keeps
#    its copy, whose chunks are in packs of A) and commits. `slicefs gc` runs
#    while a writer in B writes ten 1 MiB files: gc exits 0, the writer ends
#    with status 0, every file of A and B reads back (sha256), and `slicefs
#    scrub` exits 0.
# 3. `unmount --store` of B returns while A runs, and ends process B with
#    status 0; A still reads its files and takes a new file. The unmount of
#    A ends process A with status 0.
#    Then ctl/ holds only server.lock and mounted.lock.
# 4. Each root, mounted alone again, has the same files (sha256), also the
#    16 MiB file and the files of the writer of 5 (a) in B.
# 5 (b). A --read-only mount of main alone, then a writable mount of b2 (it
#    becomes the store process): ctl/ still holds the lock of the read-only
#    mount; `slicefs gc` exits 0, and the read-only mount reads its file
#    after it. (c) Two --read-only mounts of main alone: `slicefs gc` exits 0,
#    and both read the file after it.
# 6. A crash of the store process with two roots (plan 61-04, MULTI-04, R6).
#    A (main) and B (b2, joined) run with --commit-interval 0 (no timed
#    commit, so the data stays in the write logs); each gets a 4 MiB file
#    with dd conv=fsync. kill -9 of the store process: client B ends within
#    10 s with a non-zero status and says that the store process ended;
#    umount -l of both mount points. B alone (the new store process) replays
#    the write log of b2 only; `slicefs gc` exits 0 while B runs (it ends the
#    dead lease of main); A joins and replays the write log of main only.
#    Each fsynced file and every file of steps 2 and 5 (a) reads back
#    (sha256), scrub exits 0, and both unmount with status 0.
# 7. The first mount point unmounts alone with no --store (plan 61-05, E3):
#    with A (main) and B (b2, joined) mounted and written, `slicefs unmount
#    <A>` with no --store returns within 15 s (before: 30 s and an error);
#    the store process lives on; B reads its file and takes a new one; then
#    `slicefs unmount <B>` with no --store ends client B and then the store
#    process, both with status 0; ctl/ holds only server.lock and
#    mounted.lock; each root alone again reads its files (sha256).
# 8. Signals with several mounts (plan 61-06, E3, R6). A (main) and B (b2,
#    joined) run with --commit-interval 0 (only a final commit keeps a
#    write) under env --default-signal=INT (a background job ignores SIGINT).
#    For TERM, INT and HUP: a signal to the store process ends client B and
#    the store process with status 0; its log has the line of the signal; no
#    branch keeps a writer; each root alone again replays nothing and reads
#    its file. signal-after-first-ended: after `slicefs unmount <A>`, a
#    signal to the store process names no busy or late mount point and ends
#    B with its final commit. signal-busy-limit (Phase 64, D-01): with
#    mount.unmount_limit 2 s and a process with a file open in B, SIGTERM
#    ends A at once and B after the limit: the log names B on its own line,
#    the store process exits with status 0 in 2 to 10 s, the mount table of
#    this shell has neither mount point right after the exit (no dead mount
#    point: the lazy unmount ran before the exit), no branch keeps a writer,
#    and both roots have their final commit. second-signal-during-limit
#    (D-06): with a limit of 60 s, a second SIGTERM while B waits for its
#    limit exits at once (143); B replays its write log at its next mount.
#    signal-to-joined-client: a signal to client B ends only B; A still
#    reads and writes.
# 9. A mount point with a space, with no --store (review WR-02 of Phase 61).
#    The store mounts at "$R/p $R/q" (a folder "p " in $R, then the path of
#    $R/q under it), a second store at $R/q. `slicefs unmount $R/q` with no
#    --store exits 0 within 15 s and does not wait for the process of the
#    other mount point (before: 30 s and an error); the other mount still
#    runs. `slicefs unmount "$R/p $R/q"` with no --store returns only after
#    its process has exited (before: at once).
# Both mounts start in this shell, so they are in one mount namespace. Every
# wait has a bound; no step waits longer than 60 s. The last line is
# "RESULT multi-mount: PASS" or "RESULT multi-mount: FAIL".
. "$(dirname "$0")/seed-flow.sh"
export SLICEFS_BRANCH=main
B=$1; R=/tmp/multi-mount; rm -rf $R; mkdir -p $R/src $R/a $R/b; echo seed-file > $R/src/seed.txt
F=0; PA=; PB=; PR=; PT=; PR2=; PW=; PH=; PN=
# On each exit (also after a failed step), stop a process that still runs and
# remove its mount.
trap '[ -n "$PN" ] && kill -9 $PN 2>/dev/null; umount -l $R/b9 2>/dev/null; [ -n "$PH" ] && kill -9 $PH 2>/dev/null; [ -n "$PW" ] && kill -9 $PW 2>/dev/null; [ -n "$PR2" ] && kill -9 $PR2 2>/dev/null; umount -l $R/ro2 2>/dev/null; [ -n "$PA" ] && kill -9 $PA 2>/dev/null; [ -n "$PB" ] && kill -9 $PB 2>/dev/null; [ -n "$PR" ] && kill -9 $PR 2>/dev/null; [ -n "$PT" ] && kill -9 $PT 2>/dev/null; umount -l $R/tag 2>/dev/null; umount -l $R/c2 2>/dev/null; umount -l $R/ro 2>/dev/null; umount -l $R/c 2>/dev/null; umount -l $R/b 2>/dev/null; umount -l $R/a 2>/dev/null; umount -l "$R/p $R/q" 2>/dev/null; umount -l $R/q 2>/dev/null' EXIT
step(){ local n=$1 t=$2; shift 2
  if timeout -s KILL $t "$@" >/dev/null 2>&1; then echo "  $n: ok"; else echo "  $n: FAIL"; F=1; fi; }
fail(){ echo "  $1: FAIL"; F=1; }
finish(){ if [ $F = 0 ]; then echo "RESULT multi-mount: PASS"; else echo "RESULT multi-mount: FAIL"; fi; exit $F; }
# wait_mounted DIR LOG: wait up to 20 s until DIR is a mount point.
wait_mounted(){ local dir=$1 log=$2
  for i in $(seq 1 40); do mountpoint -q "$dir" && return 0; sleep .5; done
  echo "  mount $dir: FAIL (not mounted after 20 s)"; tail "$log"; F=1; finish; }
# wait_exit PID SECONDS NAME: wait until the process ends, then check its status.
wait_exit(){ local pid=$1 secs=$2 name=$3
  for i in $(seq 1 $((secs * 2))); do kill -0 $pid 2>/dev/null || break; sleep .5; done
  if kill -0 $pid 2>/dev/null; then fail "$name-exit (still running $secs s after the unmount)"; kill -9 $pid; return; fi
  echo "  $name-exit: ok"
  wait $pid; local rc=$?
  if [ $rc = 0 ]; then echo "  $name-status: ok"; else fail "$name-status (status $rc)"; fi; }
# wait_gone DIR: wait up to 10 s until DIR is no mount point.
wait_gone(){ for i in $(seq 20); do mountpoint -q "$1" || return 0; sleep .5; done; fail "mountpoint-gone $1"; }
# wait_line NAME LOG LINE: wait up to 5 s until LOG has LINE as a whole line.
# The joined client prints its line after the mount point appears.
wait_line(){ local name=$1 log=$2 line=$3
  for i in $(seq 10); do grep -qx -- "$line" $log && { echo "  $name: ok"; return; }; sleep .5; done
  fail "$name (no line '$line' after 5 s)"; cat $log; }
# no_table_entry NAME DIR...: no line of /proc/self/mountinfo has DIR as its
# mount point (field 5), read once with no wait. `mountpoint -q` is no proof
# here: on a dead FUSE mount its stat fails, so it says "no mount point".
no_table_entry(){ local name=$1 d left=; shift
  for d in "$@"; do awk -v d="$d" '$5 == d { found = 1 } END { exit !found }' /proc/self/mountinfo && left="$left $d"; done
  if [ -z "$left" ]; then echo "  $name: ok"; else fail "$name (still in the mount table:$left)"; grep -F " $R/" /proc/self/mountinfo; fi; }
# fuse_fds PID: the count of /dev/fuse links in /proc/PID/fd.
fuse_fds(){ local n=0 l; for f in /proc/$1/fd/*; do l=$(readlink "$f" 2>/dev/null) && [ "$l" = /dev/fuse ] && n=$((n + 1)); done; echo $n; }
sum(){ sha256sum < "$1" | cut -d' ' -f1; }

seed_flow "$B" $R/store $R/src base main >/dev/null 2>&1 || { echo "  seed: FAIL"; F=1; finish; }

# 1. A, then B through the store process of A.
$B mount --store $R/store $R/a </dev/null > $R/a.log 2>&1 &
PA=$!
wait_mounted $R/a $R/a.log
step clone-b2 15 $B root clone $R/store base --name b2
SLICEFS_BRANCH=b2 $B mount --store $R/store $R/b </dev/null > $R/b.log 2>&1 &
PB=$!
wait_mounted $R/b $R/b.log
FA=$(fuse_fds $PA); FB=$(fuse_fds $PB)
echo "  fuse fds: process A $FA, process B $FB"
if [ "$FA" -ge 2 ]; then echo "  a-fuse-fds: ok"; else fail "a-fuse-fds ($FA)"; fi
if [ "$FB" = 0 ]; then echo "  b-fuse-fds: ok"; else fail "b-fuse-fds ($FB)"; fi
if kill -0 $PB 2>/dev/null; then echo "  b-runs: ok"; else fail b-runs; fi
wait_line b-joined-line $R/b.log "SliceFS mounted at $R/b"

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
wait_line ro-joined-line $R/ro.log "SliceFS mounted at $R/ro"
want=$(sum $R/a-small.src); got=$(timeout -s KILL 20 sha256sum < $R/ro/small-a.bin | cut -d' ' -f1)
if [ "$want" = "$got" ]; then echo "  ro-shows-a-commit: ok"; else fail "ro-shows-a-commit (want $want got $got)"; fi
step ro-no-write 5 bash -c "! touch $R/ro/new.txt 2>/dev/null"
step ro-unmount-store 15 $B unmount --store $R/store $R/ro
wait_exit $PR 10 ro; PR=
wait_gone $R/ro

# 2c. MULTI-05 and the commit routing (plan 60-04).
mkdir -p $R/c2 $R/tag
SLICEFS_BRANCH=main timeout -s KILL 30 $B mount --store $R/store $R/c2 </dev/null > $R/c2.log 2>&1; rc=$?
if [ $rc = 1 ] && grep -q "root main is already mounted writable at $R/a by the store process of this store" $R/c2.log; then echo "  second-writable-main-refused: ok"; else fail "second-writable-main-refused (status $rc)"; cat $R/c2.log; fi
step c2-not-mounted 5 bash -c "! mountpoint -q $R/c2"
$B mount --store $R/store --root base $R/tag </dev/null > $R/tag.log 2>&1 &
PT=$!
wait_mounted $R/tag $R/tag.log
step tag-reads-seed 10 bash -c "[ \"\$(cat $R/tag/seed.txt)\" = seed-file ]"
if touch $R/tag/new.txt 2> $R/tag-write.err; then fail "tag-write-refused (the write worked)"; elif grep -q "Read-only file system" $R/tag-write.err; then echo "  tag-write-refused: ok"; else fail "tag-write-refused ($(cat $R/tag-write.err))"; fi
step tag-unmount-store 15 $B unmount --store $R/store $R/tag
wait_exit $PT 10 tag; PT=
wait_gone $R/tag
timeout -s KILL 20 $B root commit $R/store -m no-ref </dev/null > $R/commit-noref.log 2>&1; rc=$?
if [ $rc = 1 ] && grep -q "several roots of $R/store are mounted; give the ref: slicefs root commit $R/store REF" $R/commit-noref.log; then echo "  commit-no-ref-refused: ok"; else fail "commit-no-ref-refused (status $rc)"; cat $R/commit-noref.log; fi
if timeout -s KILL 20 $B root commit $R/store b2 -m commit-of-b2 </dev/null > $R/commit-b2.log 2>&1; then echo "  commit-b2: ok"; else fail commit-b2; cat $R/commit-b2.log; fi
if timeout -s KILL 20 $B root log $R/store b2 </dev/null 2>&1 | grep -q commit-of-b2; then echo "  log-b2: ok"; else fail log-b2; fi
# E4 (plan 61-07): a mount of a new branch makes its first commit at once.
# All three steps run right after the mount, long before the first timed
# commit (30 s).
mkdir -p $R/b9
SLICEFS_BRANCH=b9 $B mount --store $R/store $R/b9 </dev/null > $R/b9.log 2>&1 &
PN=$!
wait_mounted $R/b9 $R/b9.log
if timeout -s KILL 20 $B root list $R/store </dev/null 2>&1 | awk '$2 == "branch" && $3 == "b9" { n++ } END { exit n != 1 }'; then echo "  new-branch-is-a-ref: ok"; else fail new-branch-is-a-ref; timeout -s KILL 20 $B root list $R/store </dev/null 2>&1; fi
step b9-write 10 bash -c "echo b9-file > $R/b9/b9.txt"
if timeout -s KILL 20 $B root commit $R/store b9 -m first-request </dev/null > $R/commit-b9.log 2>&1; then echo "  new-branch-commit: ok"; else fail new-branch-commit; cat $R/commit-b9.log; fi
if timeout -s KILL 20 $B root log $R/store b9 </dev/null 2>&1 | grep -q first-request; then echo "  new-branch-log: ok"; else fail new-branch-log; fi
step b9-unmount-store 15 $B unmount --store $R/store $R/b9
wait_exit $PN 10 b9; PN=
wait_gone $R/b9
# E2 (plan 61-08): the MOUNT column and the JSON key `mounts` of root list.
$B mount --store $R/store --root base $R/tag </dev/null > $R/tag2.log 2>&1 &
PT=$!
wait_mounted $R/tag $R/tag2.log
$B mount --store $R/store --read-only --follow-interval 0 $R/ro </dev/null > $R/ro2.log 2>&1 &
PR=$!
wait_mounted $R/ro $R/ro2.log
timeout -s KILL 20 $B root list $R/store </dev/null > $R/list.txt 2>&1; rc=$?
timeout -s KILL 20 $B --json root list $R/store </dev/null > $R/list.json 2> $R/list-json.err; rcj=$?
cat $R/list.txt
# mount_cell NAME: the MOUNT cell of the row whose NAME is NAME (the text
# from the start of the header word MOUNT to the start of PROPS).
mount_cell(){ awk -v name="$1" 'NR == 1 { s = index($0, "  MOUNT") + 2; e = index($0, "  PROPS") + 2 } NR > 1 && $3 == name { c = substr($0, s, e - s); sub(/ +$/, "", c); print c }' $R/list.txt; }
if [ $rc = 0 ] && [ "$(mount_cell main)" = "$R/a, $R/ro" ] && [ "$(mount_cell b2)" = "$R/b" ] && [ "$(mount_cell base)" = "$R/tag" ]; then echo "  root-list-mounts: ok"; else fail "root-list-mounts (status $rc; main '$(mount_cell main)', b2 '$(mount_cell b2)', base '$(mount_cell base)')"; fi
mounts_of(){ jq -c --arg n "$1" '[.refs[] | select(.name == $n) | .mounts[] | [.mountpoint, .access]]' $R/list.json; }
mounted_of(){ jq -r --arg n "$1" '.refs[] | select(.name == $n) | .mounted' $R/list.json; }
if [ $rcj = 0 ] && [ "$(jq .schema $R/list.json)" = 2 ] \
  && [ "$(mounts_of main)" = "[[\"$R/a\",\"read-write\"],[\"$R/ro\",\"read-only\"]]" ] \
  && [ "$(mounts_of base)" = "[[\"$R/tag\",\"read-only\"]]" ] \
  && [ "$(mounted_of b2)" = true ] && [ "$(mounted_of base)" = false ]; then echo "  root-list-mounts-json: ok"; else fail "root-list-mounts-json (status $rcj; main $(mounts_of main), base $(mounts_of base), b2 mounted $(mounted_of b2))"; cat $R/list-json.err; fi
jq -c '.refs[] | {name, mounted, mounts}' $R/list.json
step list-tag-unmount 15 $B unmount --store $R/store $R/tag
wait_exit $PT 10 list-tag; PT=
wait_gone $R/tag
# R2 (plan 61-09): one report entry for each mount, with its role, no path.
timeout -s KILL 60 $B report $R/store </dev/null > $R/report3.txt 2>&1; rc=$?
roles=$(grep -E '^mount\.[0-9]+\.role: ' $R/report3.txt | sed 's/^.*: //' | sort | tr '\n' ' ')
nworkers=$(grep -cE '^mount\.[0-9]+\.workers: [0-9]+$' $R/report3.txt)
if [ $rc = 0 ] && grep -qx 'mounts: 3' $R/report3.txt && [ "$roles" = "first joined joined " ] && [ "$nworkers" = 3 ]; then echo "  report-mounts: ok"; else fail "report-mounts (status $rc; roles '$roles', workers lines $nworkers)"; grep -E '^mount' $R/report3.txt; fi
if [ $rc = 0 ] && ! grep -qF "$R" $R/report3.txt; then echo "  report-no-path: ok"; else fail "report-no-path"; grep -F "$R" $R/report3.txt; fi
grep -E '^mounts|^mount\.[0-9]+\.(recorded|role|ref_kind|access|workers|workers_from):' $R/report3.txt
step list-ro-unmount 15 $B unmount --store $R/store $R/ro
wait_exit $PR 10 list-ro; PR=
wait_gone $R/ro

# 2d. Stored once (plan 60-06, MULTI-01, D4(c)): A writes a 16 MiB file of
# random bytes and commits it, so its data is durable; B then writes the same
# bytes and commits. The pack bytes of the store grow by less than 1 MiB at B
# (B's tree nodes only): each chunk of B is a hit on a pack of A. A file that
# is only in the memory of A (no commit, no fsync) can still be stored two
# times; a later GC drops the copy. The bytes come from `slicefs stats --json`
# (the exact field physical_bytes); one call first shows that stats runs
# while the mounts run.
bytes(){ timeout -s KILL 60 $B stats --json $R/store </dev/null 2>/dev/null | grep -o '"physical_bytes": *[0-9]*' | grep -o '[0-9]*$'; }
step stats-while-mounted 60 $B stats --json $R/store
step same-a 30 bash -c "dd if=/dev/urandom of=$R/same.src bs=1M count=16 status=none && cp $R/same.src $R/a/same.bin"
step same-a-commit 30 bash -c "$B root commit $R/store main -m same-in-a > /dev/null"
N1=$(bytes)
step same-b 30 cp $R/same.src $R/b/same.bin
step same-b-commit 30 bash -c "$B root commit $R/store b2 -m same-in-b > /dev/null"
N2=$(bytes)
echo "  stored-once bytes: after A $N1, after B $N2"
if [ -n "$N1" ] && [ -n "$N2" ] && [ $((N2 - N1)) -lt 1048576 ]; then echo "  stored-once: ok (growth $((N2 - N1)) bytes)"; else fail "stored-once (after A '$N1', after B '$N2')"; fi
want=$(sum $R/same.src); got=$(timeout -s KILL 20 sha256sum < $R/b/same.bin | cut -d' ' -f1)
if [ "$want" = "$got" ]; then echo "  same-b-sha: ok"; else fail "same-b-sha"; fi

# gc_runs NAME: `slicefs gc` exits 0 (bound 60 s); the log shows its time.
gc_runs(){ local t0=$SECONDS; timeout -s KILL 60 $B gc $R/store </dev/null > $R/gc-$1.log 2>&1; local rc=$?
  echo "  gc time $1: $((SECONDS - t0)) s"
  if [ $rc = 0 ]; then echo "  $1: ok"; else fail "$1 (status $rc)"; cat $R/gc-$1.log; fi; }
# check_sum NAME SRC FILE: the sha256 of FILE is the sha256 of SRC.
check_sum(){ local want got; want=$(sum $2); got=$(timeout -s KILL 20 sha256sum < $3 | cut -d' ' -f1)
  if [ "$want" = "$got" ]; then return 0; fi; echo "  sha256 $1: want $want got $got"; return 1; }
# check_writes DIR: same.bin and each w-N.bin of B in DIR read back (sha256).
check_writes(){ local bad=0 i
  check_sum b/same.bin $R/same.src $1/same.bin || bad=1
  for i in $(seq 10); do check_sum b/w-$i.bin $R/w-$i.src $1/w-$i.bin || bad=1; done
  return $bad; }

# 5 (a). GC beside two written roots (plan 61-01, E1). (i) Garbage in A: an
# 8 MiB file that A commits and then deletes, and the copy of A of the 16 MiB
# file of 2d (B keeps its copy: its chunks are hits on packs of A).
step junk-a 30 bash -c "dd if=/dev/urandom of=$R/junk.src bs=1M count=8 status=none && cp $R/junk.src $R/a/junk.bin"
step junk-a-commit 30 bash -c "$B root commit $R/store main -m junk-in-a > /dev/null"
step junk-a-delete 10 rm $R/a/junk.bin $R/a/same.bin
step junk-a-delete-commit 30 bash -c "$B root commit $R/store main -m junk-gone > /dev/null"
# (ii) A writer in B (ten files of 1 MiB) runs while `slicefs gc` runs.
timeout -s KILL 60 bash -c "for i in \$(seq 10); do head -c 1048576 /dev/urandom > $R/w-\$i.src && cp $R/w-\$i.src $R/b/w-\$i.bin || exit 1; done" </dev/null > $R/writer.log 2>&1 &
PW=$!
gc_runs gc-beside-two-roots
wait $PW; rc=$?; PW=
if [ $rc = 0 ]; then echo "  writes-during-gc: ok"; else fail "writes-during-gc (status $rc)"; cat $R/writer.log; fi
grep '^gc: ' $R/gc-gc-beside-two-roots.log | sed 's/^/  /'
# (iii) Every file of A and B, and scrub.
check_files a $R/a
check_files b $R/b
if check_writes $R/b; then echo "  files-after-gc: ok"; else fail files-after-gc; fi
step scrub-after-gc 60 $B scrub $R/store

# 3. Unmount B first, with --store: it returns while A runs; A lives on.
step b-unmount-store 15 $B unmount --store $R/store $R/b
wait_exit $PB 10 b; PB=
wait_gone $R/b
# E2 (plan 61-08): after the unmount of B, b2 has no mount point and no writer.
timeout -s KILL 20 $B root list $R/store </dev/null > $R/list.txt 2>&1
timeout -s KILL 20 $B --json root list $R/store </dev/null > $R/list.json 2>/dev/null
if [ "$(mount_cell b2)" = - ] && [ "$(mounts_of b2)" = "[]" ] && [ "$(mounted_of b2)" = false ] && [ "$(mount_cell main)" = "$R/a" ]; then echo "  root-list-after-b: ok"; else fail "root-list-after-b (b2 '$(mount_cell b2)' $(mounts_of b2) $(mounted_of b2), main '$(mount_cell main)')"; cat $R/list.txt; fi
check_files a $R/a
step a-new-file 10 bash -c "echo after > $R/a/after.txt && [ \"\$(cat $R/a/after.txt)\" = after ]"
timeout -s KILL 60 $B gc $R/store </dev/null > $R/gc-one-root.log 2>&1; rc=$?
if [ $rc = 0 ]; then echo "  gc-runs-one-root: ok"; else fail "gc-runs-one-root (status $rc)"; cat $R/gc-one-root.log; fi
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
  [ $m = a ] && step a-no-junk 5 bash -c "[ ! -e $R/a/junk.bin ] && [ ! -e $R/a/same.bin ]"
  if [ $m = b ]; then if check_writes $R/b; then echo "  b-writes-again: ok"; else fail b-writes-again; fi; fi
  step $m-again-unmount 15 $B unmount $R/$m
  wait_exit $P 30 $m-again
  [ $m = a ] && PA= || PB=
  wait_gone $R/$m
done

# 5 (b). A read-only mount alone first, then a writable mount of b2.
mkdir -p $R/ro $R/ro2
$B mount --store $R/store --read-only --follow-interval 0 $R/ro </dev/null > $R/ro-alone.log 2>&1 &
PR=$!
wait_mounted $R/ro $R/ro-alone.log
timeout -s KILL 60 $B report $R/store </dev/null > $R/report-alone.txt 2>&1; rc=$?
if [ $rc = 0 ] && grep -qx 'mounts: 1' $R/report-alone.txt && grep -qx 'mount.1.role: alone' $R/report-alone.txt && ! grep -qF "$R" $R/report-alone.txt; then echo "  report-ro-alone: ok"; else fail "report-ro-alone (status $rc)"; grep -E '^mount' $R/report-alone.txt; fi
SLICEFS_BRANCH=b2 $B mount --store $R/store $R/b </dev/null > $R/b-after-ro.log 2>&1 &
PB=$!
wait_mounted $R/b $R/b-after-ro.log
step ro-alone-lock-kept 5 bash -c "grep -lx '$R/ro' $R/store/ctl/mount-*.lock"
echo "  ctl: $(ls -A $R/store/ctl | tr '\n' ' ')"
gc_runs gc-beside-ro-then-writable
if check_sum ro/small-a.bin $R/a-small.src $R/ro/small-a.bin; then echo "  ro-reads-after-gc: ok"; else fail ro-reads-after-gc; fi
step b-after-ro-unmount 15 $B unmount --store $R/store $R/b
wait_exit $PB 30 b-after-ro; PB=
wait_gone $R/b
step ro-alone-unmount 15 $B unmount --store $R/store $R/ro
wait_exit $PR 30 ro-alone; PR=
wait_gone $R/ro

# 5 (c). Two read-only mounts of main alone.
$B mount --store $R/store --read-only --follow-interval 0 $R/ro </dev/null > $R/ro-1.log 2>&1 &
PR=$!
wait_mounted $R/ro $R/ro-1.log
$B mount --store $R/store --read-only --follow-interval 0 $R/ro2 </dev/null > $R/ro-2.log 2>&1 &
PR2=$!
wait_mounted $R/ro2 $R/ro-2.log
gc_runs gc-beside-two-read-only
for d in ro ro2; do if check_sum $d/small-a.bin $R/a-small.src $R/$d/small-a.bin; then echo "  $d-reads-after-gc: ok"; else fail $d-reads-after-gc; fi; done
step ro-1-unmount 15 $B unmount --store $R/store $R/ro
wait_exit $PR 30 ro-1; PR=
wait_gone $R/ro
step ro-2-unmount 15 $B unmount --store $R/store $R/ro2
wait_exit $PR2 30 ro-2; PR2=
wait_gone $R/ro2
step gc-runs-no-mount 60 $B gc $R/store

# 6. A crash of the store process with two roots (plan 61-04).
$B mount --store $R/store --commit-interval 0 $R/a </dev/null > $R/crash-a.log 2>&1 &
PA=$!
wait_mounted $R/a $R/crash-a.log
SLICEFS_BRANCH=b2 $B mount --store $R/store --commit-interval 0 $R/b </dev/null > $R/crash-b.log 2>&1 &
PB=$!
wait_mounted $R/b $R/crash-b.log
for m in a b; do
  step crash-$m-write 30 bash -c "head -c 4194304 /dev/urandom > $R/crash-$m.src && dd if=$R/crash-$m.src of=$R/$m/crash-$m.bin bs=1M conv=fsync status=none"
done
kill -9 $PA; wait $PA 2>/dev/null; PA=
for i in $(seq 20); do kill -0 $PB 2>/dev/null || break; sleep .5; done
if kill -0 $PB 2>/dev/null; then fail "crash-two-roots (client B still runs 10 s after the kill)"; kill -9 $PB; wait $PB 2>/dev/null
else
  wait $PB; rc=$?
  if [ $rc != 0 ] && grep -q "the store process of $R/store ended before this mount ended; the next mount of this root replays its write log" $R/crash-b.log; then echo "  crash-two-roots: ok"; else fail "crash-two-roots (client B status $rc)"; cat $R/crash-b.log; fi
fi
PB=
umount -l $R/a 2>/dev/null; umount -l $R/b 2>/dev/null
wait_gone $R/a; wait_gone $R/b
# B first, alone: it becomes the store process and replays the log of b2 only.
SLICEFS_BRANCH=b2 $B mount --store $R/store --commit-interval 0 $R/b </dev/null > $R/crash-b-again.log 2>&1 &
PB=$!
wait_mounted $R/b $R/crash-b-again.log
grep '^Replayed ' $R/crash-b-again.log | sed 's/^/  /'
if grep -q '^Replayed [0-9]* request(s) from the write log of the branch b2 (' $R/crash-b-again.log && ! grep -q 'of the branch main (' $R/crash-b-again.log; then echo "  b-replays-own-log: ok"; else fail b-replays-own-log; cat $R/crash-b-again.log; fi
if check_sum b/crash-b.bin $R/crash-b.src $R/b/crash-b.bin; then echo "  crash-b-sha: ok"; else fail crash-b-sha; fi
# A GC between the crash and the remount of A: it ends the dead lease of main.
gc_runs crash-gc-then-a
grep '^gc: ' $R/gc-crash-gc-then-a.log | sed 's/^/  /'
# A joins the store process of B and replays the log of main only.
$B mount --store $R/store --commit-interval 0 $R/a </dev/null > $R/crash-a-again.log 2>&1 &
PA=$!
wait_mounted $R/a $R/crash-a-again.log
wait_line a-joined-again $R/crash-a-again.log "SliceFS mounted at $R/a"
grep '^Replayed ' $R/crash-a-again.log | sed 's/^/  /'
if grep -q '^Replayed [0-9]* request(s) from the write log of the branch main (' $R/crash-a-again.log && ! grep -q 'of the branch b2 (' $R/crash-a-again.log; then echo "  a-replays-own-log: ok"; else fail a-replays-own-log; cat $R/crash-a-again.log; fi
if check_sum a/crash-a.bin $R/crash-a.src $R/a/crash-a.bin; then echo "  crash-a-sha: ok"; else fail crash-a-sha; fi
check_files a $R/a
check_files b $R/b
if check_writes $R/b; then echo "  crash-b-writes: ok"; else fail crash-b-writes; fi
step crash-scrub 60 $B scrub $R/store
step crash-a-unmount 15 $B unmount --store $R/store $R/a
wait_exit $PA 10 crash-a; PA=
wait_gone $R/a
step crash-b-unmount 15 $B unmount --store $R/store $R/b
wait_exit $PB 30 crash-b; PB=
wait_gone $R/b

# 7. The first mount point unmounts alone with no --store (plan 61-05).
$B mount --store $R/store $R/a </dev/null > $R/u-a.log 2>&1 &
PA=$!
wait_mounted $R/a $R/u-a.log
SLICEFS_BRANCH=b2 $B mount --store $R/store $R/b </dev/null > $R/u-b.log 2>&1 &
PB=$!
wait_mounted $R/b $R/u-b.log
for m in a b; do
  step u-$m-write 10 bash -c "head -c 100000 /dev/urandom > $R/u-$m.src && cp $R/u-$m.src $R/$m/u-$m.bin"
done
t0=$SECONDS
if timeout -s KILL 15 $B unmount $R/a </dev/null > $R/u-unmount-a.log 2>&1; then echo "  unmount-first-no-store: ok ($((SECONDS - t0)) s)"; else fail "unmount-first-no-store (after $((SECONDS - t0)) s)"; cat $R/u-unmount-a.log; fi
wait_gone $R/a
if kill -0 $PA 2>/dev/null; then echo "  store-process-lives: ok"; else fail store-process-lives; fi
if check_sum b/u-b.bin $R/u-b.src $R/b/u-b.bin && timeout -s KILL 10 bash -c "echo after-a > $R/b/after-a.txt && [ \"\$(cat $R/b/after-a.txt)\" = after-a ]"; then echo "  b-works-after-a: ok"; else fail b-works-after-a; fi
step unmount-last-no-store 15 $B unmount $R/b
wait_exit $PB 10 u-b; PB=
wait_gone $R/b
for i in $(seq 60); do kill -0 $PA 2>/dev/null || break; sleep .5; done
if kill -0 $PA 2>/dev/null; then fail "store-process-ends-after-last (still running 30 s after the last unmount)"; kill -9 $PA; wait $PA 2>/dev/null
else wait $PA; rc=$?; if [ $rc = 0 ]; then echo "  store-process-ends-after-last: ok"; else fail "store-process-ends-after-last (status $rc)"; fi; fi
PA=
step u-ctl-clean 5 bash -c "[ -z \"\$(ls -A $R/store/ctl | grep -v -e '^server.lock\$' -e '^mounted.lock\$')\" ]"
echo "  ctl: $(ls -A $R/store/ctl | tr '\n' ' ')"
for m in a b; do
  br=main; [ $m = b ] && br=b2
  SLICEFS_BRANCH=$br $B mount --store $R/store $R/$m </dev/null > $R/u-$m-again.log 2>&1 &
  P=$!; [ $m = a ] && PA=$P || PB=$P
  wait_mounted $R/$m $R/u-$m-again.log
  if check_sum $m/u-$m.bin $R/u-$m.src $R/$m/u-$m.bin; then echo "  u-$m-kept: ok"; else fail u-$m-kept; fi
  [ $m = b ] && step u-b-after-a-kept 10 bash -c "[ \"\$(cat $R/b/after-a.txt)\" = after-a ]"
  step u-$m-again-unmount 15 $B unmount $R/$m
  wait_exit $P 30 u-$m-again
  [ $m = a ] && PA= || PB=
  wait_gone $R/$m
done

# 8. Signals with several mounts (plan 61-06).
# sig_mounts TAG: A (main) and B (b2, joined), --commit-interval 0, under
# env --default-signal=INT; logs $R/TAG-a.log and $R/TAG-b.log.
sig_mounts(){
  env --default-signal=INT $B mount --store $R/store --commit-interval 0 $R/a </dev/null > $R/$1-a.log 2>&1 &
  PA=$!
  wait_mounted $R/a $R/$1-a.log
  SLICEFS_BRANCH=b2 env --default-signal=INT $B mount --store $R/store --commit-interval 0 $R/b </dev/null > $R/$1-b.log 2>&1 &
  PB=$!
  wait_mounted $R/b $R/$1-b.log; }
# ended PID SECS NAME [WANT]: the process ends within SECS s with status WANT
# (default 0; "nz": any status but 0).
ended(){ local pid=$1 secs=$2 name=$3 want=${4:-0} i rc
  for i in $(seq $((secs * 2))); do kill -0 $pid 2>/dev/null || break; sleep .5; done
  if kill -0 $pid 2>/dev/null; then fail "$name (still running $secs s later)"; kill -9 $pid; wait $pid 2>/dev/null; return; fi
  wait $pid; rc=$?
  if { [ "$want" = nz ] && [ $rc != 0 ]; } || [ "$rc" = "$want" ]; then echo "  $name: ok"; else fail "$name (status $rc, want $want)"; fi; }
# writers: the count of branches that have a writer (as verify-phases.sh).
writers(){ timeout -s KILL 30 $B --json root list $R/store </dev/null | jq '[.refs[] | select(.kind == "branch" or .kind == "temp") | select(.writer != null)] | length'; }
# alone NAME BRANCH M SRC REPLAY: mount the root BRANCH alone at $R/M; with
# REPLAY=no its log has no Replayed line, with REPLAY=yes a Replayed line of
# BRANCH; $R/M/sig-M.bin reads back as SRC; then unmount it.
alone(){ local name=$1 br=$2 m=$3 src=$4 replay=$5 p
  SLICEFS_BRANCH=$br $B mount --store $R/store $R/$m </dev/null > $R/$name-alone.log 2>&1 &
  p=$!
  wait_mounted $R/$m $R/$name-alone.log
  grep '^Replayed ' $R/$name-alone.log | sed 's/^/  /'
  if [ $replay = no ]; then
    if grep -q '^Replayed ' $R/$name-alone.log; then fail "$name (a Replayed line: no final commit)"; else echo "  $name: ok"; fi
  elif grep -q "^Replayed [0-9]* request(s) from the write log of the branch $br (" $R/$name-alone.log; then echo "  $name: ok"
  else fail "$name (no Replayed line of $br)"; cat $R/$name-alone.log; fi
  if check_sum $m/sig-$m.bin $src $R/$m/sig-$m.bin; then echo "  $name-sha: ok"; else fail $name-sha; fi
  step $name-unmount 15 $B unmount $R/$m
  ended $p 30 $name-exit
  wait_gone $R/$m; }
for SIG in TERM INT HUP; do
  sig_mounts sig-$SIG
  for m in a b; do step signal-$SIG-$m-write 10 bash -c "head -c 300000 /dev/urandom > $R/sig-$SIG-$m.src && cp $R/sig-$SIG-$m.src $R/$m/sig-$m.bin"; done
  kill -$SIG $PA
  ended $PB 30 signal-$SIG-b-exit; PB=
  ended $PA 30 signal-$SIG-a-exit; PA=
  n=$(kill -l $SIG)
  if grep -qx "Signal $n: unmount, then a final commit." $R/sig-$SIG-a.log; then echo "  signal-$SIG-line: ok"; else fail signal-$SIG-line; cat $R/sig-$SIG-a.log; fi
  wait_gone $R/a; wait_gone $R/b
  w=$(writers); if [ "$w" = 0 ]; then echo "  signal-$SIG-no-writer: ok"; else fail "signal-$SIG-no-writer ($w)"; fi
  alone signal-$SIG-final-commits main a $R/sig-$SIG-a.src no
  alone signal-$SIG-final-commits-b b2 b $R/sig-$SIG-b.src no
done
# signal-after-first-ended (R6, Pitfall 4).
sig_mounts sig-first
step first-ended-b-write 10 bash -c "head -c 300000 /dev/urandom > $R/sig-first-b.src && cp $R/sig-first-b.src $R/b/sig-b.bin"
step first-ended-unmount-a 15 $B unmount $R/a
wait_gone $R/a
if kill -0 $PA 2>/dev/null; then echo "  first-ended-store-lives: ok"; else fail first-ended-store-lives; fi
kill -TERM $PA
ended $PB 30 first-ended-b-exit; PB=
ended $PA 30 first-ended-a-exit; PA=
if grep -q 'unmount failed\|are busy\|did not unmount in' $R/sig-first-a.log; then fail signal-after-first-ended; grep 'Signal' $R/sig-first-a.log; else echo "  signal-after-first-ended: ok"; fi
wait_gone $R/b
alone first-ended-b-final b2 b $R/sig-first-b.src no
# hold_b NAME: a process (PH) with its folder in B and a file of B open
# keeps B busy. The signal comes only after the holder wrote its marker, so
# an unmount cannot come before the file is open (WR-03 of the Phase 64
# review); bound 5 s.
hold_b(){
  rm -f $R/held
  (cd $R/b && exec 3<$R/b/sig-b.bin && : > $R/held && exec sleep 60) &
  PH=$!
  for i in $(seq 25); do [ -e $R/held ] && break; sleep .2; done
  if [ -e $R/held ]; then echo "  $1-holder-ready: ok"; else fail "$1-holder-ready (the holder has no open file in B after 5 s)"; fi; }
# signal-busy-limit (Phase 64, D-01, D-09): a process with a file open in B
# keeps B busy; B is stopped after the limit of 2 s.
export SLICEFS_MOUNT_UNMOUNT_LIMIT=2
sig_mounts sig-limit
unset SLICEFS_MOUNT_UNMOUNT_LIMIT
step limit-a-write 10 bash -c "head -c 300000 /dev/urandom > $R/sig-limit-a.src && cp $R/sig-limit-a.src $R/a/sig-a.bin"
step limit-b-write 30 bash -c "head -c 300000 /dev/urandom > $R/sig-limit-b.src && dd if=$R/sig-limit-b.src of=$R/b/sig-b.bin conv=fsync status=none"
hold_b limit
T0=$(date +%s%N)
kill -TERM $PA
ended $PB 20 limit-b-client-exit; PB=
ended $PA 20 limit-a-exit; PA=
MS=$(( ($(date +%s%N) - T0) / 1000000 ))
no_table_entry limit-no-mount-left $R/a $R/b
echo "  limit stop time: $MS ms (signal to the end of A)"
if [ $MS -ge 2000 ] && [ $MS -le 10000 ]; then echo "  limit-stop-time: ok"; else fail "limit-stop-time ($MS ms, want 2000-10000)"; fi
if grep -qx "Signal 15: unmount, then a final commit." $R/sig-limit-a.log; then echo "  limit-signal-line: ok"; else fail limit-signal-line; cat $R/sig-limit-a.log; fi
if grep -qF "Signal 15: $R/b did not unmount in 2 s." $R/sig-limit-a.log; then echo "  signal-busy-limit: ok"; else fail signal-busy-limit; cat $R/sig-limit-a.log; fi
n=$(grep -cF 'did not unmount in' $R/sig-limit-a.log); if [ "$n" = 1 ]; then echo "  limit-one-late-line: ok"; else fail "limit-one-late-line ($n lines)"; fi
wait_gone $R/a; wait_gone $R/b
kill -9 $PH 2>/dev/null; wait $PH 2>/dev/null; PH=
w=$(writers); if [ "$w" = 0 ]; then echo "  limit-no-writer: ok"; else fail "limit-no-writer ($w)"; fi
alone limit-final-commit-a main a $R/sig-limit-a.src no
alone limit-final-commit-b b2 b $R/sig-limit-b.src no
# second-signal-during-limit (D-06): a second signal while B waits for its
# limit of 60 s exits at once, with no final commit.
export SLICEFS_MOUNT_UNMOUNT_LIMIT=60
sig_mounts sig-second
unset SLICEFS_MOUNT_UNMOUNT_LIMIT
step second-b-write 30 bash -c "head -c 300000 /dev/urandom > $R/sig-second-b.src && dd if=$R/sig-second-b.src of=$R/b/sig-b.bin conv=fsync status=none"
hold_b second
kill -TERM $PA
wait_gone $R/a
if kill -0 $PA 2>/dev/null; then echo "  second-store-waits-for-b: ok"; else fail second-store-waits-for-b; fi
kill -TERM $PA
ended $PA 10 second-signal-exits-at-once 143; PA=
kill -9 $PH 2>/dev/null; wait $PH 2>/dev/null; PH=
umount -l $R/b 2>/dev/null
ended $PB 10 second-b-client-ends nz; PB=
wait_gone $R/b
alone second-signal-no-final-commit b2 b $R/sig-second-b.src yes
# signal-to-joined-client: a signal to client B ends only B.
sig_mounts sig-client
kill -TERM $PB
ended $PB 30 signal-to-joined-client; PB=
wait_gone $R/b
if kill -0 $PA 2>/dev/null && timeout -s KILL 10 bash -c "echo after-b > $R/a/after-b.txt && [ \"\$(cat $R/a/after-b.txt)\" = after-b ] && [ -s $R/a/sig-a.bin ]"; then echo "  a-lives-after-b-signal: ok"; else fail a-lives-after-b-signal; fi
step client-a-unmount 15 $B unmount $R/a
ended $PA 30 client-a-exit; PA=
wait_gone $R/a

# 9. A mount point with a space, with no --store (review WR-02 of Phase 61).
SP="$R/p $R/q"
mkdir -p "$SP" $R/q
seed_flow "$B" $R/store2 $R/src base main >/dev/null 2>&1 || { echo "  seed-2: FAIL"; F=1; finish; }
$B mount --store $R/store "$SP" </dev/null > $R/sp-a.log 2>&1 &
PA=$!
wait_mounted "$SP" $R/sp-a.log
$B mount --store $R/store2 $R/q </dev/null > $R/sp-q.log 2>&1 &
PB=$!
wait_mounted $R/q $R/sp-q.log
step space-other-unmount 15 $B unmount $R/q
ended $PB 10 space-other-exit; PB=
wait_gone $R/q
if kill -0 $PA 2>/dev/null && mountpoint -q "$SP"; then echo "  space-mount-lives: ok"; else fail space-mount-lives; fi
step space-unmount 15 $B unmount "$SP"
# The process has exited when the unmount returns: no /proc entry, or a
# zombie (exited, not reaped yet by this shell).
st=$(sed 's/.*) //' /proc/$PA/stat 2>/dev/null | cut -c1)
if [ -z "$st" ] || [ "$st" = Z ]; then echo "  space-unmount-waits: ok"; else fail "space-unmount-waits (state $st)"; fi
ended $PA 10 space-exit; PA=
wait_gone "$SP"
finish
