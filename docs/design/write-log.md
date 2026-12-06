# Write log, part 1: durable fsync and replay (#20)

Status: part 1 is done. Part 2 is done for the write path by #98: overlays
replace the full-file buffer (there is no Buffered mode). The re-chunk is a
rebase at the dirty limit and at close, not at commit. See "Overlays (#98,
part 2)".

> Phase 41, plan 41-17: the write log is no longer a set of segment files in
> `segments/`. It is the journal of the branch that the mount writes
> (`storage_engine::BranchLog`, a local file journal for each branch in the
> directory `--local-dir`, default `local/` in the store). The strategies, the
> queue, the 4 MiB buffer rule and the lock rule (LOCK-04) are as below; their
> file layer is `BranchLog::append` and `sync`. A commit is the commit of a
> head record (`metadata::head`, kind `K_HEAD`) to the branch, and it covers the
> journal up to the cut. A cut is a position in the journal, not a new segment;
> the records after it are replayed at the next mount. A journal that another
> machine superseded is set aside and not replayed. The text below that names
> segments, `RootUpdate` or `Cut` describes the old layer.

## Goal

`fsync` returns only when the change is durable. A crash (including power
loss) after `fsync` returns does not lose it. A crash never makes the store
unmountable.

Before part 1, `fsync` synced a WAL that got records only at commit, so the
metadata of a file reached disk only at the next timer commit (30 s by default).

## Model

```
mutating request ──► apply in memory ──► append a log record ──► reply
fsync            ──► sync the log up to now ──► reply
commit           ──► (gate held) write open handles into manifests, write
                     objects, fsync the objects, append RootUpdate, sync
mount            ──► load the last root ──► re-run the records after the
                     last RootUpdate, in order
```

One global log: the existing segment files. A `RootUpdate` record is the
cut. Every record before the last `RootUpdate` is in that root, because a
commit holds the gate exclusively (no request is in flight) and first writes
the content of each open handle into its manifest.

## Records

Frame (segment version 2 added it; this release writes segment version 3,
`SEGMENT_VERSION`, and the frame of `frame_record`):

| Field | Size |
|---|---|
| record type | u8 |
| payload length | u32 LE |
| sequence number (the records of the segment, from 0) | u64 LE |
| payload | n bytes |
| CRC32C over type, length, sequence number, payload | u32 LE |

Replay stops at the first record with a bad CRC, a short read, or a sequence
number that is not the previous one + 1 (a torn tail). The segment is cut there, and
new records go to a new segment.

Record types (one for each mutating request, with the arguments that the
request had, after name and permission checks passed):

create, mknod, mkdir, symlink, link, unlink, rmdir, rename, setattr (all
fields), setxattr, removexattr, write (ino, offset, bytes), and truncate as
part of setattr. Plus the existing RootUpdate and the registry records (RefPut, RefDel).

Open and release are not logged: replay keeps one internal write handle per
inode while it re-runs writes, and finalizes all of them at the end.

## Segment records (format 9)

The design of commits, refs and the registry is in
[registry.md](registry.md). The byte layouts of the `RootUpdate`, `RefPut`
and `RefDel` payloads are in
[store-format.md](store-format.md#rootupdate-record).

| Type | Name | Payload |
|---|---|---|
| 0x02 | RootUpdate | owner ref ID, head commit key, tree root key, registry checkpoint |
| 0x04 | Cut | the segment and record count that a commit cut |
| 0x05 | RefPut | one registry entry |
| 0x06 | RefDel | the ID of the removed ref |
| 0x10 | Op | one request (the opaque bytes of the write log) |
| 0xFF | EOF | none |

Type 0x03 (the old snapshot record) is retired. It is an unknown type like any
other, so a record of that type with a good CRC is a hard error and the store
is refused; it is never skipped.

The seed of a rotation is one `RootUpdate`: the head commit, the tree root
and the whole registry checkpoint. A commit writes it as the first record of
a new segment and then deletes every segment with a lower ID, so the first
segment of the log always starts with the whole registry. With a cut
(`install_root`), the new segment is the root segment; its ID is between the
segment before the cut and the segment that the cut started, and that last
segment stays. With no cut (`rotate`), the new segment is the next segment
of the log. `RefPut` and `RefDel` are synced on their own, under every
`--wal-strategy`, and a replay applies the ones after the last checkpoint on
top of it. A later `RootUpdate` replaces the whole registry. The segment
compactor is gone: each commit deletes the segments before its root, so no
tool compacts segments.

### The owner of the log

A request record has no owner field. The owner of the log is the owner of the
last `RootUpdate` before the request records. The owner changes only through
a `RootUpdate`. A mount of a ref that does not own the head writes one switch
`RootUpdate` (with `write_switch_segment`) for this ref before it creates its
write log. The switch record holds the commit of the ref, the tree of that
commit and the registry. A crash after the first request of the mount then
replays the requests onto the tree of the mounted ref.

`write_switch_segment` removes every older segment, so the switch never runs
while the log has request records. `recover_pending_log` makes sure of that: a
mount start replays the log onto its owner and commits it before it resolves
the ref to open (see "Replay"). The log is then empty when the switch runs.
`refuse_foreign_log` and `switch_head` stay as two guards: each refuses a switch
while the log has records, and writes nothing.

The switch leaves the old head behind. When no ref names that head (the head
owner is NIL, the registry is not empty and no ref has the head commit as its
target), `rescue_detached_head` first keeps it as a temp ref with an end time of
24 hours. It runs after the check of the log and before the switch, and the
switch record holds the registry with the new ref. A store with no refs gets no
such ref. When the clock is behind the high-water time of the registry (the
same test as the expiry pass), the rescue ref gets no `expires`: an end time
from that clock can already be over when the clock is correct again. The ref is
not the owner after the switch and no process holds its lock, so the sweep of a
later start with a clock that is not behind gives it its end time (step 9).

`mount --commit <hash> --temp` (TMP-01) opens a new temp ref. `make_temp_ref`
makes it after the rescue and before the switch: one `put_ref` (protocol C
checks the commit and, when the head and the refs do not name it, its whole
closure) through `open_offline` with the lock of the mount, then a new scan. The
switch record then names the temp ref as the owner, so the log of the mount
belongs to it. No GC runs at that time: the mount holds the exclusive store
lock, and its online GC thread and its request server start after the root
lock. A crash after the `RefPut` and
before the switch leaves a temp ref with no owner and no end time. The sweep at
the next writable mount start with a clock that is not behind gives it one (step
9 of "The order of a mount start").

At the stop of a temp mount, `Started::stop` calls `finish_temp` after it drops
the file system and before it releases the root lock and the store lock.
`finish_temp` first scans the store and reads the kind of the ref. When `root
set <ref> kind branch` made the ref a branch while it was mounted (the request
server of the mount ran it), the ref stays: no switch record, no removal, and
the root lock file stays. This occurs at a clean unmount and after a crash,
because the check comes before the shutdown check (`TempEnd::Promoted`; tests
`promoted_while_mounted_stays` and `promoted_then_crash_stays`). Else, when
the file system was shut down and its final commit worked (a clean unmount:
`destroy` made the final commit, shut down the write log and closed the chunk
store; `final_commit_ok` keeps the result of that commit), the scan shows no write
log, and the head is the temp ref at the final commit, `finish_temp` writes one
switch `RootUpdate` with `write_switch_segment`. Its owner is the default
branch, and its registry checkpoint leaves the temp ref out. It does not use
`del_ref`, which refuses the owner ref. A detach (owner NIL) would leave a head
that no ref names, and the next mount would keep it as a new temp ref. In all
other cases the temp ref stays, and the next mount replays its log onto it and
commits. Then the sweep of the next writable mount start with a clock that is
not behind gives it an end time.
The mount process prints `temp branch <id> removed; final commit <hash>` (one JSON
line with `--json`). The tests in `temp_branch_tests.rs` are
`temp_mount_cleans_up`, `a_temp_mount_with_no_write_cleans_up`,
`a_temp_mount_that_did_not_shut_down_keeps_its_ref` and
`a_failed_final_commit_keeps_the_temp_ref`. The last one shows why the shutdown
flag alone is not enough: under `no-wal` a failed final commit leaves no write
log, and the head is still the temp ref at its last commit that worked, so the
scan and the head check pass.

## Replay

1. Load the last root.
2. Read the records after the last RootUpdate.
3. Re-run each one through the same code as the FUSE request. Inode numbers
   come out the same: allocation is deterministic from `next_ino` in the
   root plus the same sequence of requests.
4. Finalize the replay handles, commit, and start the mount.

A record that fails on replay (it cannot fail if the order is the same) stops
the mount with an error that names the position of the record in the write
log (`write log record <n>`, in `oplog::replay_stream`), so that nothing is
lost silently.

### The order of a mount start

The log belongs to the owner of the last `RootUpdate`, so the replay runs before
the mount chooses its ref. The steps of `start`, in order:

1. Take the store lock and `mount.lock`, then scan the segments.
2. When the scan shows a write log, `recover_pending_log` replays it onto the
   tree of its owner and commits. It uses the settings of the mount: the write
   hash, the zstd level, the dirty-data limits and the write-log mode. It always
   commits, so the log is closed. Then the start scans again. Nothing before
   this step removes or cuts the log. `recover_pending_log` prints nothing: it
   returns the `Replayed` line, and the mount prints it on stdout.
3. Resolve the ref to open (`--root`, or the default branch). For `--commit
   <hash> --temp` there is no ref yet: step 6 makes it. A store with no refs
   refuses `--commit --temp` before step 2.
4. If the ref is a tag or a pin, the mount is read-only and skips steps 5 to 9.
   It opens the chunk store read-only and loads the tree of the commit of that
   ref. It makes no temp ref, no switch record and no write log, and the head
   stays with its owner. The locks of step 1 stay held.
5. If the head belongs to no ref, keep it as a temp ref (the rescue above).
6. For `--commit <hash> --temp`, make the temp ref at `<hash>`
   (`make_temp_ref`) and scan again.
7. Write the switch record, when the ref is not the owner of the head.
8. Create the new write log and open the file system.
9. Run the expiry pass, then `sweep_temp_refs` with the same time (TMP-02).
   The sweep gives `expires` = now + 24 h to each temp ref that is not the
   owner, has no `expires` value (also no bad one) and whose lock no process
   holds: one synced `RefPut` for each ref, which the next commit folds. So a
   temp ref of a crashed mount gets its end time after step 2 committed its
   log onto it. The end time is not set when the temp ref is made: a mount
   that runs longer than 24 h and then crashes would find that time over, and
   the pass would remove the ref with its committed writes. When the pass
   reports `clock_behind`, the sweep does not run: an end time from a clock
   that is behind can already be over when the clock is correct again (for
   example a device with no RTC that mounts before NTP sets its clock). The
   refs keep no `expires`, and the sweep of a later start with a clock that is
   not behind gives the full 24 h. `max(now, high_water)` is not a correct
   base: the high-water time is the last time the store was used, not the real
   time.
10. Start the threads: the flusher, the online GC and the commit timer (a
    writable mount only), then, last, the request thread of the root and pin
    commands (also a tag or pin mount). The request server has two parts. Right
    after the root lock of the ref (after step 8; for a tag or pin mount, after
    step 4), the start makes `ctl/` (mode 0700) or sets its mode (a `ctl/` of
    another user refuses the mount), removes every file in it except a regular
    `server.lock`, and takes `ctl/server.lock`. A refusal
    there leaves no thread. In this step only the thread starts. A client sends
    a request only when it sees the server lock, and the thread claims requests
    only after this step, so no request reaches the steps before the root lock.

A crash at each step leaves a store that the next start handles. Before step 2
ends, the log is intact and the next start replays it again. After the commit of
step 2 the log is empty and the head is the owner. A temp file of a switch that
did not end is ignored by every scan and is removed by the next switch. After
step 7 the head belongs to the new ref and its log is empty. The tests in
`mount_roots_tests.rs` run each case: `crash_on_b_then_mount_a_replays_onto_b`,
`crash_matrix`, `a_detached_head_with_a_log_is_replayed_then_kept`,
`crash_after_the_recovery_commit`, `a_torn_switch_leaves_the_old_head`,
`crash_right_after_the_switch`, `an_offline_ref_beside_a_log_then_mount_another_ref`
and `the_switch_runs_under_no_wal`. The tag cases are `a_tag_mounts_read_only`
and `a_tag_mount_replays_a_crash_log_first`. The temp cases are in
`temp_branch_tests.rs`: `temp_mount_writes_to_a_new_temp_branch`,
`a_temp_mount_writes_its_switch_first` and
`a_temp_mount_of_a_detached_head_keeps_the_rescue_ref`. The sweep cases are
`crashed_temp_is_replayed_then_gets_a_ttl`, `orphan_temp_gets_a_ttl`,
`the_sweep_leaves_held_and_timed_refs`, `ended_temp_is_reaped_unless_held` and
`a_crashed_temp_can_be_promoted_before_the_next_mount`. The cases of a clock
that is behind are `a_clock_behind_gives_no_end_time_to_a_left_temp_ref` and
`a_clock_behind_gives_the_rescue_ref_no_end_time`.

### The recovery by `root commit`

`slicefs root commit` on a store that no mount holds runs the same recovery
(`recover_pending_log`) under the exclusive store lock. It uses the settings
of a mount with no options: a write log per operation, the zstd level of the
`--compression` default, the default dirty-data limits and the write hash that
the store records. The recovery commit gets the message of the command only
when the log belongs to the ref of the command; a log of another ref is
committed with no message. `root commit` prints the `Replayed` line on stderr,
because its stdout can be one JSON line. With no log, no ref that has
reached its end time and no `--snapshot`, `root commit` does not open the
store to write, so it writes no segment and no root record.

## fsync and group sync

- `fsync` waits until `durable_lsn >= current_lsn` at the time of the call.
- Version 1: the caller syncs. Version 2: one flusher thread; concurrent
  `fsync` calls share a sync (needs more than one FUSE thread, #22).
  Version 2 is not built yet: there is no WAL flusher thread. The caller
  syncs with no WAL lock held (`sync_current`), and a sync with no new
  bytes does nothing.
- macOS: `F_FULLFSYNC` (plain `fsync` does not flush the drive cache). This
  is configurable; measure both on the Boost tree first.

## Write-behind (#170)

The log gets the bytes of every write request, and it syncs only at fsync
and commit. Before the write-behind, the kernel kept up to about 1 GiB of
them dirty in the page cache, then wrote them back in one burst. On a slow
disk every other sync waited behind that burst (a pack sync, a seal, the
commit syncs), and so did the record writes of the log. In Docker with a
40 MB/s disk limit (S7, 4 writers x 512 MiB) a burst of 1047 MiB took 26 s. The 10 s store wait ended in a busy
error (the write retry of #170), and the 10 s wait of the log for a record
write ended in `write log append failed`, so the next `fsync` gave `EIO`.
With the request records off (`WalConfig::NoWal`) the same run had no
stall: the pack bytes are already synced every 8 MiB (`KEEP_LIMIT`).

The write-behind bounds the unsynced bytes of a segment
(`segment::writer`):

- After a record write, with no lock held: when `BEHIND_START` (8 MiB) of
  record bytes are not covered by a background sync and none runs, a
  background sync starts (`sync_data` in a `wal-sync` thread). It covers
  the file up to its end at that time.
- When one runs and `BEHIND_CAP` (24 MiB) are not covered by a finished
  one, the write-out of a request waits for it, once, at most
  `BEHIND_WAIT` (2 s), then goes on. So a writer goes at the speed of the
  disk, and no burst forms. The 2 s are in the time bound of one request
  (`pool::SUBMIT_WAIT`, 192.4 s).
- An fsync, a cut and an install do not wait (they sync the file anyway).
  The relog of a commit under its exclusive gate runs inside `unpaced`: no
  background sync starts and nothing waits there (on btrfs a sync holds the
  inode lock, so the record writes of the relog would wait for it). The
  relog is at most the dirty budget; the next write-out starts its sync.
- Linux only. The background sync uses a second open of the segment file,
  not a clone of the writer's handle. On Linux a writeback error stays
  visible to every open file description of the file, so the `fsync` of
  the log still sees it, and the result of the background sync is not
  used. Other systems have no write-behind.
- The promise of each `--wal-strategy` mode does not change: a record can be
  durable earlier, never later.

With a first form of the write-behind (the relog paced too, a 10 s wait)
and the same 40 MB/s limit, on a quiet host, the most dirty and writeback
bytes were 48 MiB (1047 before), the slowest write 1.1 s (26.5 s before),
and no store wait and no log wait ended in an error. On a fast disk the
4 x 2048 MiB run with that form was not slower. The numbers below are of
the final form.

The cost: every byte of the log now reaches the disk. Before, a segment
that a commit deleted before the kernel wrote it back cost no disk write.
One run of each, same limit and sizes, on a host under load (so the times
vary): with a commit every 30 s the run took 218 s instead of 189 s (on a
quiet host 156 s both); with a commit every 5 s, 249 s instead of 246 s.
In the same runs no store wait and no log wait ended in an error (before:
7 and 3 with 30 s commits), the slowest write fell from 20.4 s to 7.6 s
(30 s commits) and from 16.9 s to 3.2 s (5 s commits), and the longest
commit from 23.1 s to 21.4 s and from 21.6 s to 9.5 s. The cost under a
light load is not measured.

The write-out of a request that waits `WRITE_WAIT` (10 s) for the record
write of another thread loses nothing: its record stays queued (or held),
and the next write-out, fsync or commit writes it
(`wal::is_write_wait`). Before, that timeout counted as a failure of the
log, so every fsync failed with `EIO` until the next commit: the fsync
`EIO` of the 40 MB/s run. A failed write or sync of the log still fails
every later fsync until the next commit.

## Commit changes

1. Under the gate: write the content of each open stream into its manifest
   (an ended clone, as fsync does). An overlay is not hashed: its base is
   already in the manifest, and its extents are logged again after the cut
   (see "Overlays").
2. Write all objects, then fsync them (or the pack file, after #8).
3. Append RootUpdate and sync the log. Only then may GC delete objects that
   the old root used.
4. Start a new segment; delete the segments before the cut.

## Overlays (#98, part 2)

A write that does not continue a stream (an out-of-order write past the
reorder window, a write to a file with content, a truncate that is not a
pure extension) switches the handle to an overlay. No code reads the whole
file into RAM.

- The base is a content root that the manifest of the inode names. At the
  switch, the base is installed in the manifest at once, and the inode size
  is stamped. So the base is a GC root through the manifest, and online GC
  also adds the base of each open overlay to its roots.
- Extents hold the bytes written since the base: a sparse map from offset to
  bytes. A read merges the base, zeros and the extents. A truncate or an
  extend changes only the sizes and the extents. An extent grows by at most
  1/8 of its length, so its capacity stays near the written bytes.
- Dirty limit (`DIRTY_LIMIT`, per open file): when the RAM of the extents
  passes it, the write that passed it runs one bounded rebase step
  (`REBASE_STEP`, or the cost that the write added) before it returns. The
  flusher thread (Phase 20) also steps quiet files. A
  rebase also runs at release and at unmount. A size change of a file with
  no write handle uses the same splice. A rebase stores base plus extents
  as a new root through the splice (see the chunk-store note): it cuts again
  only the chunks near the extents and reuses the other chunks and whole
  old nodes by ID. The new
  root is installed in the manifest, and a clean overlay starts on it. The
  test hook `test_last_rebase_bytes()` gives the bytes that the last splice
  cut again, not the file size.
- Commit: the cut takes descriptors only under the gate. After the
  commit, for each overlay it logs a `Setattr` to `visible` if the base was
  cut off (shrunk), a `Setattr` to the size if the size changed, then the
  extents in `Write` records of at most 1 MiB each. Each piece is copied,
  logged and dropped before the next. So a commit logs again only the bytes
  changed since the last rebase: at most the dirty limit plus one write.
  This also fixes #93: the old Buffered mode logged the full
  file again at each commit.
- No rebase at fsync. An fsync syncs the log; the extents are
  durable through their `Write` records. A commit does not rebase either.
- Replay needs no new record. A `Write` on a file with content switches the
  replay handle to an overlay on the root in the manifest. The `Setattr`
  records put back the zeros past `visible`.
- GC: a rebase runs inside a FUSE callback (a write at the limit, release,
  unmount; a size change with no write handle splices in its setattr), or
  in a step of the flusher thread. That callback holds the commit gate
  shared, as every callback does (and as the flusher step does), and
  `gc_start` takes the gate exclusively. So online GC
  cannot start while a rebase is in flight, and its mark sees the new root.
- BUFR-03 reading: the commit gate is never held exclusively (`commit_cut`,
  `gc_start`) for a hash of file content. A rebase holds the gate shared. On
  random data the splice cuts again only near the change, so the hold is
  short. On long repeating non-zero data, canonical chunking (no forced
  cut) can make the splice cut again up to the end of the file. Then a
  timed commit or a GC start waits until that callback ends. Memory stays
  fixed in that case.

The Docker numbers (1 GiB and 4 GiB random writes under one memory cap) are
in the chunk-store note, under "Splice (#98)".

Follow-up issues (not in #98):
- One memory limit for all open files (done in Phase 20: `--dirty-budget`).
  The dirty limit is per open file.
- The RAM of the flush-on-fsync and periodic log modes, which keep records
  in RAM until a sync, and the RAM of the pending records that replay
  loads.

## Cost

Each write is written twice: to the log, and at commit into the store. This
is the price of a durable fsync without a commit per fsync. With overlays,
bytes that are overwritten before a rebase are stored once, at the rebase.

## Tests

1. Write, fsync, `kill -9`, remount with `--commit-interval 0`: content is
   the same. Also for create, rename, unlink, setattr, xattr.
2. Unit test: `fsync` syncs the log (count real syncs).
3. A torn last record (cut the file in the middle of a record, and also
   flip a byte): the mount works and has every record before it.
4. Replay twice gives the same state (no record is applied twice after the
   replay commit).
5. Boost round trip on NFS: speed against today, with plain fsync and with
   `F_FULLFSYNC`.

Overlay tests (#98):
- `overlay::tests`: `overlay_reads_match_a_vec_model`,
  `a_growing_extent_does_not_double_its_capacity`.
- Lib tests in `filesystem.rs`: `an_overlay_rebases_when_it_crosses_the_dirty_limit`,
  `a_commit_relogs_an_overlay_in_pieces_of_at_most_1_mib`,
  `a_switch_that_moves_pending_writes_over_the_limit_rebases_at_once`.
- `memory_bound_tests.rs`: `an_open_file_uses_memory_bounded_by_the_dirty_limit_not_the_file_size`
  (a counting allocator, 16 MiB and 48 MiB files).
- `write_path_tests.rs`: `a_rebase_rechunks_only_near_the_change`,
  `a_small_change_adds_only_the_changed_chunks`,
  `an_extend_without_a_handle_rechunks_little`.
- `write_log_replay_tests.rs`: `a_commit_relogs_only_the_bytes_changed_since_the_last_rebase`,
  `an_overlay_replays_after_a_crash_with_each_log_mode`,
  `an_overlay_with_more_than_64_mib_of_relog_replays`.
- `fsync_tests.rs`: `commit_and_fsync_do_not_rebase_an_open_overlay`.
- Docker, by hand: `scripts/docker-linux-test/run.sh bigwrite 1024 4096`
  (memory cap); `run.sh verify` checks that a large copy does not switch to
  an overlay.

## Crash tests

Phase 28 (CRSH-01 to CRSH-04, #157). A random crash test and a soak of a
live mount, on Linux in Docker. Phase 36 (OPS-02) added the ref actor. The
crash runs in "Results" below used a store of format 9; the soak run there
used an older store format (before format 9).

The parts:
- `crates/slicefs-cli/examples/crash_load/`: the load and the check tool
  (`crash_load`). It keeps an exact model of each subtree.
- `scripts/docker-linux-test/crash.sh`: the driver in the container.
- `scripts/docker-linux-test/crash-host.sh`: the driver on the host. It
  sets the seed and starts the containers.
- `run.sh crash kill`, `run.sh crash stop` and `run.sh soak`: the cases of
  `scripts/docker-linux-test/run.sh` that start `crash-host.sh`.
- `.github/workflows/crash.yml`: the CI jobs.

### The load

- CRASH_PROCS processes (default 4) run at the same time. Each process
  has its own folder `p<I>` on the mount and changes only that folder.
- The operations: create, write in place, append, truncate, rename, unlink,
  mkdir, rmdir, fsync of a file and fsync of a folder. Only operations
  that are valid in the model are drawn. After 20 operations with no
  fsync, the next operation is an fsync.
- Write sizes go from 1 byte to 4 MiB, and a file grows to at most 8 MiB.
  So small files and files of many chunks are both in the load.
- The bytes of a write come from a tag. 30 % of the writes use one of 16
  tags that all processes share, so files share content and the dedup
  paths run.
- Each operation is one call on the mount that changes the tree, or one
  sync.
- Each process writes a journal of its operations outside the mount, on
  the work volume of Docker. It syncs the journal before each operation
  starts (`S <k>`) and after each fsync reply (`F <k>`). After an
  operation returns, it adds `D <k>` with no sync. A failed operation
  gives `E <k> <errno>`, and the process stops.
- Each process writes at most CRASH_RATE_KIB KiB per second (default
  1024). The rate limit starts with 8 MiB, so the first seconds are fast.

### The ref actor

Phase 36 (OPS-02). In the kill and the stop mode, a ref actor
(`crash_load refs`) runs beside the load. The soak has no ref actor.

- The commands: `slicefs root create`, `root clone` (a branch, or a tag with
  `--kind tag`; the source is `main`, `t0` or a ref of the actor),
  `root delete` (a branch or a tag of the actor), `root commit -m r<R>-<k>`
  (half of them with `--snapshot --name c<R>-<k>`), `pin add --ref main`,
  `pin add <hash>` (the target of `t0` or of a tag of the actor) and `pin rm`
  (a pin of the actor). The store is mounted, so each command goes through
  the `ctl/` spool of the mount.
- The draw: seven classes (create, clone, delete, commit, snapshot, pin
  add, pin rm), each with the same weight among the classes that are
  allowed now. The actor draws only commands that the mount accepts: it
  never deletes `main` or `t0`, never pins a hash that no ref names (that
  pin is refused during a GC), and never commits a tag or a pin (`root
  commit` has no REF, so it commits the mounted ref, `main`).
- The bound: at most 16 refs of its own. At the bound it draws only
  `root delete` or `pin rm`. Its names are `r<R>-<k>` (round R, command
  k), and `c<R>-<k>` for the tag of a snapshot.
- The journal: outside the mount, and each record is synced.
  `S <k> <label> <args>` before a command. `D <k> <values>` after exit 0:
  the ID and the target of a new ref, the ID of a removed ref, the commit
  hash, or the commit hash and the tag ID of a snapshot.
  `E <k> <status> <text>` after a failure; then the actor stops. The `S`
  record of a commit has the target of `main` before the command (from
  `root log`, which takes no lock and sends no request; `-` when it does
  not read).
- The model (`refs.model`): one line `<ref ID> <name> <kind> <target>` for
  each ref of the actor that the check of the last round found.
- The freeze before the kill (kill mode; review WR-02): just before
  `kill -9` of the daemon, the driver sends SIGSTOP to the process group of
  the actor (`freeze_actor` in `crash.sh`). It then waits until each
  process of the group is stopped (`T`) or a zombie (`Z`) in
  `/proc/<pid>/stat`, because a process in a system call stops only when
  the call returns. A group that does not stop within 2 s ends the round
  with `HANG step=refs-freeze`. So no command of the actor starts or goes
  on after the kill: a command that found the store lock of the dead
  mount free would run offline on the crashed store (an offline `root
  commit` replays and commits the write log) before the copy and the
  remount. The kill on sight freezes the actor too, before its kill. The
  command in flight then has an `S` record and no end.
- The stop before the remount (kill mode): after the load processes end,
  the driver kills the frozen process group (SIGKILL; it never sends
  SIGCONT, which would let the command run offline). The actor must end
  with status 137 (that kill); an actor that ended before the freeze (the
  daemon was gone before the kill, or a command failed) fails the round.
  In the stop mode, the actor ends with the container. A stop round in
  which the actor ends before the stop fails.
- The daemon check: before each command the actor also reads
  `/proc/<pid>/stat` of the daemon. A daemon that `kill -9` ended is a
  zombie until the driver reaps it, so `kill -0` is not enough. When the
  daemon is gone, the actor stops with status 3. It also stops with status
  3 after a `Gone` text, and with status 1 after any other error. This
  check alone has a race: a kill between the check and the start of the
  command lets the command run offline. The freeze closes that race.
- The kill on sight (kill mode, `kill=sight`, half of the rounds by the
  round seed): after the kill time, `crash_load watch` reads `ctl/` of the
  store every 200 microseconds. It looks for an `<id>.running` file (a
  request that runs now) of one command class, `want=`. The sight rounds of
  a run take the classes in turn: clone, commit, snapshot, pin-add,
  pin-rm. The class depends only on the base seed and the round, so
  `CRASH_ONLY=R` gives the same class. When `watch` prints the label of the
  request, the driver sends `kill -9` at once. At the limit of 20 s, the kill
  is a time kill (`kill=sight-limit`).
- `live=`: `yes` when the copy of the crashed store has a `ctl/*.running`
  file, so the kill came during a request. `liveop=` is the label of that
  request (`crash_load live`): `create`, `clone`, `clone-tag`, `delete`,
  `commit`, `snapshot`, `pin-ref`, `pin-hash` or `pin-rm`.
- The run rule: a kill-mode run of 10 or more rounds with no `live=yes`
  round fails (`RESULT crash-kill: FAIL reason=no round killed the daemon
  during a live request`). A `CRASH_ONLY` run is not counted. At the end, a
  kill-mode run prints `live rounds=<n> of <N> ops=<label>=<count>,...` and
  one `NOTE class <class>: no live kill in this run` line for each class
  that no round caught.

### The check rule

- lo is the last operation with an fsync reply in the journal (`F`).
  hi is the last operation that started (`S`).
- After a crash, each folder must be equal to the model after some
  operation k, with lo <= k <= hi.
- One other state is also correct: the first part of the write of
  operation hi, when hi > lo. The kernel sends a large write in pieces,
  so a crash can stop it after some pieces. The check takes the length of that part
  from the real file and then compares the whole folder.
- So every change before the last fsync reply is there. There is no file,
  size or byte that the process did not make.
- "Equal" means: the same paths, each with the same type, and for files
  the same size and the same bytes. Modes and times are not compared.
- An `E` record is correct after a crash only with ENOTCONN or
  ECONNABORTED (the mount went away).
- The clean check (the soak) needs the state after the last operation:
  no `E` record, a `D` record for hi, and the model of hi.
- Why lo works: an fsync syncs the whole log up to the call (see "fsync
  and group sync"). So after an fsync reply, every earlier change of that
  process is durable, metadata included.
- A cut last journal record: a crash can stop the journal write in the
  middle of a line. In a crashed check, a last record with no line end
  counts as absent, and the check prints a line that starts with
  `NOTE p<I>:`. This is expected and is not a failure. A cut `E` record
  loses its errno, so the check treats that operation as in flight. The
  `ops=` and `fsynced=` fields of the round line also skip a cut record.
  A clean check refuses a cut record (exit status 2).
- The branch of the first part of a write is seen in live rounds: in the
  50-round runs of 2026-11-29 on GitHub (an older store format), two
  rounds of the kill mode and two rounds of the stop mode matched a `+m`
  value in `matched=`. The runs of 2026-12-01 (see "Results") had no `+m`
  round.

The rules of the refs (`crash_load refs-check`, after the clean unmount;
CONTEXT [Oracle] of Phase 36):

1. A ref with a `D` for `create`, `clone`, `clone-tag`, `snapshot`,
   `pin-ref` or `pin-hash` is in `root list` with the printed ID, the name
   of the `S` record, its kind (branch, tag or pin) and the printed target,
   when no later command of the round removed it. A `pin-hash` printed the
   hash that it asked for.
2. A ref with a `D` for `delete` or `pin-rm` is not in `root list`, and the
   `D` names the ID that the command asked for.
3. The one command in flight (an `S` with no `D` or `E`, or an `S` with an
   `E` that has a `Gone` text) can have run or not. Its ref (by its name)
   can be there or not.
4. A `root commit` with a `D` printed a commit hash H. The driver copies
   the crashed store before the remount (the remount and the unmount make
   newer commits), and the rule reads `root log` of `main` in that copy.
   The rule passes only when it shows that H is the target of `main` at
   the crash or an ancestor of it: H is in the chain, or H is the pruned
   parent at its end, or the parent links of `mount.log` lead from that
   pruned parent to H. A parent is weak, so a GC frees a commit that
   `main` moved past, and the walk in the store ends at the first pruned
   parent. Each commit of a mount logs its link (`[commit-cut]
   finish_ms=<ms> commit=<hash> parent=<hash>`; `parent=-` when the commit
   wrote no commit object), so the log carries the chain on past the
   pruned parent (`linked=` counts the commits that passed this way). The
   rule fails when the target of `main` before the command (in the `S`
   record) is in the chain or on the links before H (`main` went back, and
   the acknowledged commit is lost), and when the chain or the links end
   before H. A snapshot also gives a tag at H (rule 1), and that tag keeps
   H whole.
   Phase 36 review WR-01: before this rule, any chain that ended at a
   pruned parent passed (`weak=`), so a crash that took `main` back past an
   acknowledged commit could pass.
5. An `E` is correct only with one of the two texts of a mount that ended
   (`ended before it answered request`, `are gone with no answer`). Any
   other `E` fails the round.
6. `slicefs root log` reads every ref of `root list`.
7. One tag or pin of the actor (by the round seed), when one exists, mounts
   read-only (`slicefs mount --root <ID>`) and `ls -A` lists its root
   (`ro=ok`; `ro=-` when the actor has no tag or pin).
8. `slicefs scrub` exits 0 with `Status : clean`. Scrub verifies the
   objects of every ref.
9. The tag `t0`, which the setup makes, is there with its first target.

Also: each ref of the actor from earlier rounds is still there with its
kind and target, unless the round removed it, and there is no ref with an
actor name that the actor did not make.

### A round

1. The load: mount the store, start the load processes and the ref actor
   (see "The ref actor"; not in the soak). The actor pauses 200 to 1000 ms
   between two commands.
2. The crash, at the kill time of the round. In half of the kill-mode
   rounds (`kill=sight`, from the round seed), the kill comes after the
   kill time, on sight of a live request of the class `want=` (see "The
   ref actor"; at the limit of 20 s it is a time kill,
   `kill=sight-limit`). Just before the kill, the driver freezes the ref
   actor (SIGSTOP of its process group, see "The ref actor"); after the
   load ends, it kills that group. So no command of the actor runs
   offline beside the copy and the remount. In the stop mode, `docker
   kill` stops the actor with the container.
3. A copy of the store as the crash left it (`crashed`), and a scratch
   copy of it for the commit rule (`crashed-check`; `root log` can write
   lock files, so `crashed` stays as the crash left it). `live=yes` when
   the copy has a `ctl/*.running` file: the kill came during a request.
   `liveop=` is the label of that request.
4. The remount. It replays the log.
5. The mount root must hold only the folders `p0` to `p<P-1>`. Then the
   check of each folder.
6. A clean unmount, then the ref check (`crash_load refs-check`) on the
   unmounted store, with the chain of `main` from the scratch copy (rules
   1 to 6 and 9 of the refs in "The check rule"). Then the driver removes
   the scratch copy.
7. The read-only mount of one tag or pin of the actor (rule 7 of the
   refs, `ro=`).
8. `slicefs scrub` (exit 0 and `Status : clean`) and `slicefs stats`.
9. An offline `slicefs gc`.

The store and the models carry over from round to round. So later rounds
run on a store that has been through earlier crashes.

The kill time of a round is random between 3 and 75 s (CRASH_KILL_MAX_MS
sets the top). So some rounds crash after a timed commit (every 30 s) or
after an online GC (every 60 s).

### The modes

- `kill`: `kill -9` of the daemon. The load processes then see a cut
  connection. One container runs all rounds.
- `stop`: `docker kill` of the whole container. Every process ends at
  once, and the mount namespace goes away. A new container remounts and
  checks, then starts the load of the next round. So each round has its
  own wait of 45 s before the first mount (see `run.sh`).
- What neither mode tests: Docker shares the kernel of the host. The
  page cache of the backing disk survives both modes. So neither mode is
  a power loss. A power loss test of a live mount is not part of this
  test.

Each round has one result:
- PASS: every check passed.
- FAIL: a check failed, or a process or a step failed.
- HANG: a step went over its time limit (`step=<name>`). Each step of a
  round has a limit of 60 s. In the soak, the clean stop and the
  unmount have 120 s each. In the stop mode, the host waits at most 600 s
  for the load start of each container.
- VOID: there was no real crash under load. A process had no fsync reply
  before the crash (`fsynced` 0), or there were fewer than 10 operations
  in all. In the soak, a process made no operation in a cycle.

Only PASS counts as a pass. The run stops at the first round that is not
PASS.

### The soak

The soak runs the same load on one store for SOAK_SECS (default 7200), in
cycles of SOAK_CYCLE_SECS (default 600). Each cycle:

1. Mount and load.
2. A clean stop: a stop file. Each process ends at an operation boundary.
3. The clean check of each folder.
4. A clean unmount.
5. `slicefs scrub` and `slicefs stats`.
6. The daemon VmHWM.

The VmHWM is read until the daemon exits, so the last commit at the
unmount is counted. The cap is CRASH_CAP_MIB (default 512 MiB, the rule of
`verify-phases.sh`). A cycle above the cap fails. If the last cycle is more
than 10 % above the first, the log has a NOTE line (a leak sign). That
does not fail the run. The soak has no offline gc; the
online GC runs. It refuses CRASH_ONLY and CRASH_PLANT (exit status 2).

### How to run

One run at a time per work volume. `crash-host.sh` refuses to start
(exit status 2) while a container with a name that starts with
`slicefs-crash-` runs.

```
scripts/docker-linux-test/run.sh crash kill
scripts/docker-linux-test/run.sh crash stop
scripts/docker-linux-test/run.sh soak
```

The settings (environment variables) that `crash-host.sh` reads:

| Setting | Default | Use |
|---|---|---|
| `CRASH_SEED` | random | The base seed: 16 hex digits (0-9, a-f). The seed of each round comes from it. |
| `CRASH_ROUNDS` | 50 | The rounds of the kill and the stop mode. |
| `CRASH_ONLY` | - | Run round R alone, on a fresh store. |
| `CRASH_PROCS` | 4 | The load processes. |
| `CRASH_RATE_KIB` | 1024 | The write rate of each process, in KiB per second. |
| `CRASH_KILL_MAX_MS` | 75000 | Test control: the top of the kill time, in ms. Only for short smoke runs. |
| `CRASH_PLANT` | - | Test control: `R` puts a file that no process made into round R. The run must fail. |
| `CRASH_OUT` | `target/crash-out` | The host folder for the logs and the kept files. |
| `CRASH_WORK_VOL` | `slicefs-crash-work` | The Docker volume (or a host folder) for the store and the journals. |
| `SOAK_SECS` | 7200 | The soak: the run time in seconds. |
| `SOAK_CYCLE_SECS` | 600 | The soak: the time of one cycle in seconds. |
| `CRASH_CAP_MIB` | 512 | The soak: the VmHWM cap of the daemon in MiB. |
| `SLICEFS_TARGET_VOL` | `slicefs-target` | The cargo target volume (or a host folder), as in `run.sh`. |
| `SLICEFS_CARGO_VOL` | `slicefs-cargo` | The cargo registry volume (or a host folder), as in `run.sh`. |

A real run does not set `CRASH_PLANT` or `CRASH_KILL_MAX_MS`. The host
sets `CRASH_REV`, `CRASH_CODE` and `CRASH_DIRTY` itself (the revision, the
hash of the tested code and whether it has changes that are not
committed). It also sets `CRASH_KEEP` for its own use. `CARGO_INCREMENTAL`
and `CARGO_BUILD_JOBS` go to the cargo build in the container as they
are.

The run uses the release build. It builds the daemon and `crash_load` in
two cargo calls, so the features of the test dependencies do not reach the
daemon. It uses the default workers and the default commit interval.

Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error (a bad
setting, a failed build, or a crash container that runs already).

The time of each run, from the runs in "Results" (`RESULT ... time=`):
`crash kill` 41 s per round, `crash stop` 75 s per round (each round has
its own container and its own wait of 45 s), the soak 121 min for 2 hours.
Add the build and the first wait of 45 s. A cold build takes longer.

### Results

The runs of 2026-12-01, on a Mac with OrbStack (Docker, Linux kernel
7.2.12-orbstack, 32 CPUs, 8 workers by default), base seed
`3604000000000001`, store format 9, with the ref actor:

| Run | Rounds | Result | Time | `live=yes` |
|---|---|---|---|---|
| `crash kill` | 20 | PASS | 813 s | 8 of 20 |
| `crash stop` | 5 | PASS | 374 s | - (no kill on sight) |

- `crash kill`: 10 rounds were sight rounds. 8 of them killed the daemon
  during a live request of the class `want=`; in 2 rounds (`want=pin-add`
  and `want=snapshot`) no request of that class came within 20 s
  (`kill=sight-limit`). The live requests: `clone` 1, `clone-tag` 1,
  `commit` 2, `snapshot` 1, `pin-hash` 1, `pin-rm` 2. So each command class
  was killed live at least once. Every round had `scrub=clean`; 19 rounds
  had `ro=ok` (round 1 had no tag or pin of the actor, `ro=-`). In 3 rounds
  (the 3 rounds with an online GC, `gcs=1`), 27 acknowledged commits passed
  the old commit rule only at a pruned parent (`weak=12`, `9` and `6`); in
  the other 17 rounds, `weak=0`. The old rule did not prove these 27
  commits (review WR-01); see the run after the fix below.
- `crash stop`: every round had `scrub=clean`, `refs=` from 19/20 to
  28/28, and `ro=ok` in 4 of 5 rounds (round 1: `ro=-`); `weak=0` in each
  round. This run used the build before the fix of `root log` below; that
  fix changes only how `root log` reads a parent.
- The first kill run of 2026-12-01, on the build before that fix, failed
  in round 2: `root log` of `main` stopped at a parent commit with "is in
  the store but does not read". A GC frees objects one at a time, so it can
  free the chunk of a dead parent commit and keep its manifest node.
  `root log` now reads such a parent as pruned.
- CI (`crash.yml`) runs 50 rounds of each mode on a push to `main` or to a
  `ci/` branch (see "When it runs").

The run after the fixes of review WR-01 (the commit rule with the links of
`mount.log`) and WR-02 (the freeze of the actor), 2026-12-02, same host,
base seed `f86766be31cedd42`, build `0831989` (`dirty=no`): `crash kill`,
10 rounds, PASS, 527 s, `live=yes` in 6 of 10 rounds (`clone` 2, `commit`
1, `pin-ref` 1, `pin-rm` 1, `snapshot` 1). Every round had `scrub=clean`
and `ro=ok`. In the 4 rounds with an online GC (`gcs=1`), 28 acknowledged
commits passed through the links of the log past a pruned parent
(`linked=10`, `9`, `1` and `8`); in the other 6 rounds, `linked=0`. No
round ended with `refs-freeze`.

A second run on the build with all fixes of the review (WR-03 changed
`root log`, which the oracle uses), build `63a86a2` (`dirty=no`), base
seed `a10f5df42380af49`: `crash kill`, 10 rounds, PASS, 451 s, `live=yes`
in 5 of 10 rounds (`clone-tag`, `commit`, `pin-ref`, `pin-rm`, `snapshot`,
1 each), `scrub=clean` and `ro=ok` in every round, `linked=9` in the one
round with an online GC.

The soak run of 2026-11-29 on a GitHub `ubuntu-latest` runner used an older
store format (before format 9) and no ref actor: 2 hours, 12 cycles,
7231 s, PASS (CI run 46304713880), VmHWM 68 to 88 MiB, cap 512 MiB.

### How to re-run one round

1. Take the base seed from the first line of the log
   (`base_seed=<seed>`).
2. Run `CRASH_SEED=<seed> CRASH_ONLY=<R> scripts/docker-linux-test/run.sh crash kill`
   (or `crash stop`).

This runs the same seed and the same kill time of round R, but on a fresh
store. So the start state is not the same as in the full run (the log has
a NOTE line about this).

For a failed round, use the kept files. `failed-r<R>/store-crashed/` is the
store as the crash left it. To replay it, start a shell in the test image
with the options of `run.sh` and the output folder at `/out`:

```
docker run --rm -it --device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined \
  -v "$PWD":/src:ro -v slicefs-target:/target -v "$PWD/target/crash-out":/out \
  slicefs-fusetest unshare -m --propagation private bash
```

In the shell, wait until the container is 45 s old (see `run.sh`). Copy
`/out/failed-r<R>/store-crashed` to a new folder, so the kept files stay
as they are, and mount the copy with `/target/release/slicefs mount
--store <copy> --force-takeover <mount point> &` (the daemon runs in the
background; the daemon of the crash is dead. But a copy has other lock files,
so it is row 3 of the liveness proof. With no force option, the mount waits for
`expire`. So the option takes the branch at once). The mount replays the log. Then check each
folder with the kept files:

```
/target/release/examples/crash_load check --root <mount point>/p<I> \
  --journal /out/failed-r<R>/p<I>.journal --model-in /out/failed-r<R>/p<I>.model-in \
  --model-out /tmp/p<I>.model.out --mode crashed
```

### Where the logs go

`CRASH_OUT` (default `target/crash-out` in the repo):
- `crash-kill-<seed>.log`, `crash-stop-<seed>.log`, `soak-<seed>.log`: the
  run log.
- `failed-r<R>/` (a failed round) or `failed-c<C>/` (a failed soak cycle):
  `store-crashed/` (the store before the remount; not in the soak),
  `store/` (the store after the check), `p<I>.journal`, `p<I>.model-in`,
  `p<I>.run.out`, `mount.log`, `check.out`, `scrub.out`, `stats.out`,
  `gc.out`, `load-ended` (the stop mode)
  and `hwm.last` (the soak), `refs.journal`, `refs.model`, `refs.out`,
  `refs-check.out`, `t0.target` and `ro.out` (the ref actor, the ref check
  and the read-only mount).
  Only the files that the round made are there.
- `containers/r<R>.log`: the stop mode keeps the log of each round
  container.

The run log:
- The header: `crash-test mode= base_seed= rounds= only= procs= rate_kib=
  kill_ms= plant= build=release rev= code= dirty=`. The soak
  header has `soak_secs=`, `cycle_secs=`, `cycles=` and `cap_mib=` in place
  of the round fields.
- `env kernel= cpus= workers= commit_interval= gc_interval=` and
  `format:` (line 1 of the store FORMAT file).
- A round line: `round <R>/<N> seed= kill_after_ms= kill= want= ops=
  fsynced= matched= refs= live= liveop= ro= commits= gcs= remount_s=
  scrub= stats= gc= store_mib= time= result=`. `matched=` gives k for each
  process, with `+m` when the first part of a write matched. `kill=` is
  `time`, `sight` or `sight-limit`, and `want=` is the class of a sight
  round (the kill mode only). `refs=<D>/<S>` gives the `D` and `S` counts
  of the journal of the ref actor. `live=yes` when the kill came during a
  ctl request, and `liveop=` is the label of that request. `ro=` is `ok`,
  `bad` or `-` (the read-only mount of a tag or pin of the actor).
- The ref check prints `refs-check: pass d= s= inflight= refs= linked=`
  (`inflight=` is the label of the command in flight or `-`; `refs=` is the
  count of all refs; `linked=` counts the commits that passed through the
  links of `mount.log`, past a pruned parent), or one `refs-check: FAIL
  <reason>` line for each rule that does not hold. Runs before the fix of
  review WR-01 printed `weak=`: the commits that passed only at a pruned
  parent, with no proof.
- The soak: a `steps cycle=<C> ...` line with the step times in ms, a
  `cycle <C>/<n> ... vmhwm_mib= store_mib= ... result=` line, and at the
  end `vmhwm cycles=<v1,...> first= last= max= cap=`.
- The end: the `stats:` lines of the last round, in the kill mode the
  `live rounds=<n> of <N> ops=<label>=<count>,...` line and a `NOTE class
  <class>: no live kill in this run` line for each class that no round
  caught, then `RESULT crash-<mode>: PASS rounds=<N> time=<s>s` (or `FAIL
  round=<R> reason=<text>`, or in the kill mode `FAIL reason=no round
  killed the daemon during a live request`). The soak ends with `RESULT
  soak: ...`.

CI uploads `CRASH_OUT` as an artifact of each job. The accepted logs of
Phase 28 are in `.planning/phases/28-crash-and-soak-tests/runs/crash/`
(the 50-round kill and stop runs) and `runs/soak/` (the 2-hour soak). The
logs of the runs of 2026-12-01 ("Results") are in
`.planning/phases/36-rehash-crash-tests-and-docs/runs/36-04/`.

### When it runs

- By hand, with the commands above.
- `.github/workflows/crash.yml` runs the kill and the stop mode (50 rounds
  each) on a push to `main` or to a branch named `ci/<anything>`. There is
  no path filter: a push that only creates a `ci/` branch also starts a
  run.
- A push to a branch named `ci/soak/<anything>` runs only the soak
  (2 hours, a random seed).
- Each night it runs both modes on `develop`. GitHub runs a schedule only
  from the copy of the workflow on `main`, and that copy checks out
  `develop`. Until a release puts `crash.yml` on `main`, there is no
  nightly run and no "Run workflow" button.
- By hand in Actions ("Run workflow"): the mode (both, kill, stop or soak),
  the rounds (1 to 50), the seed and the soak hours (1 to 5).
- Not on PRs. The soak runs only by hand or from a `ci/soak/` branch.
- The CI jobs build the daemon and `crash_load` in a step before the test,
  so the 600 s wait of the stop mode does not include a cold build. The
  step limits of 60 s come from a host with 32 CPUs; a CI runner is
  slower.

## Open points from review (to resolve before code)

1. The cut: one cut function on `SliceFsFilesystem` for every commit (timer,
   GC start, unmount). Handles with pending (RAM-only) bytes or
   with an overlay are not flushed under the gate: the cut records, per such
   inode, the LSN from which its write/truncate records must be replayed
   (idempotent in order), and segments are kept back to the lowest such LSN.
2. Determinism: log the clock times the code took (create, `touch_dir`) and
   the inode number each create returned; replay with the logged time and
   assert the inode. `open` with `O_TRUNC` is a truncate record. Unlink of an
   open file: later writes to it are skipped on replay. Append a record only
   after the apply succeeded; no logging during replay.
3. Every caller of `load_store_from_segments` (gc, stats, scrub) must replay
   first or refuse. (A segment compactor that once kept only RootUpdate and
   the registry records is gone.)
4. Tests to add: differential (live state against replayed state, with times,
   over random sequences incl. two handles on one inode, O_TRUNC, unlink while
   open, rename over, out-of-order and sparse writes); sync order (cut the
   active segment to its last synced length, then replay); a log-size commit
   trigger (also with `--commit-interval 0`); measure the cost of fsyncing
   each object before pack files exist.

## Implementation plan (part 1)

Done on `feat/write-log`:
- Segment frame v2: seq + CRC32C per record; the reader stops at a torn tail.
- `WalEntry::Op` / `SegmentEntry::Op` (opaque bytes, type 0x10);
  `load_store_with_log` returns the op records after the last RootUpdate;
  `DictMetadataStore::log_op`; PerOp syncs only non-Op records.

Next:
1. `slicefs-cli/src/oplog.rs`: `Op` enum (create, mkdir, mknod, symlink,
   link, unlink, rmdir, rename, setattr, setxattr, removexattr, write,
   truncate), binary encoding, a time per record. A thread-local clock freeze
   in `now_pair()` for the duration of each logged request (all times of one
   request are equal and replayable). Log in `handlers.rs` after success; no
   logging while replaying.
2. Replay at mount: one replay handle per inode; a write to a reclaimed inode
   is skipped; at the end release all replay handles and commit.
3. The cut: before every commit (timer, GC start, unmount) flush each open
   handle into its manifest (settle pending, Streaming: ended clone; an
   overlay keeps its base and logs its extents again, see "Overlays"). The
   commit timer then needs `Weak<SliceFsFilesystem>`.
4. Rotation at commit: RootUpdate (with the registry checkpoint) into a new segment,
   sync, delete older segments (the log is one segment: root, registry,
   ops). So no dead op records stay on disk.
5. Tests: differential (live state against replayed state), kill -9 with
   `--commit-interval 0` in the Linux harness, sync order, torn tail.

## Write-log RAM (#98)

Rules for the RAM that the write log uses, and for what a crash keeps. The
number of disk syncs is the same in all modes as before.

- **per-op** (default): after each operation record, the writer flushes its
  buffer into the segment file (one `write()` into the kernel, no disk
  sync). Root and registry records are synced at once. Thus a completed
  request survives a crash of the daemon (kill -9, panic, OOM kill). fsync,
  fsyncdir or a commit makes it survive a power loss.
- **flush-on-fsync** and **periodic**: the records stay in RAM until fsync,
  fsyncdir or a commit writes and syncs them. When the held records pass
  4 MiB (`BUFFER_CAP_BYTES`), they are written to the segment file with no
  disk sync, and the RAM is emptied. Thus these modes use at most about
  4 MiB of RAM for the log, not all bytes written since the last fsync.
- **periodic**: a timer thread also writes and syncs the held records every
  `interval_secs` (5 s from the CLI). Drop and shutdown stop the thread.
- After a crash with no fsync, flush-on-fsync and periodic can lose up to
  the last 4 MiB of records. A file can then come back shorter than it was
  written: a correct first part of the data (for example 4 MiB of a 6 MiB
  file). Before #98, such a file did not come back at all.
- A power loss loses the records after the last sync in every mode.
- If a write or sync of the log fails in flush-on-fsync or periodic mode (at
  the cap, at fsync, or in the timer thread), the failure stays: every later
  fsync fails until the next commit starts a new segment.

Cost (measured in the spike, in-process, no FUSE): no change for writes of
4 KiB or more, because such records already went past the 8 KiB write
buffer. For many small files, about 8 % more CPU; for 64-byte writes, about
6 µs per request.

Docker check (`verify-phases.sh`, Phase 05c): the main steps run in per-op
mode. The control (a rename with no sync after it, then kill -9) runs in
flush-on-fsync mode, where the rename is still lost; per-op now keeps it.
