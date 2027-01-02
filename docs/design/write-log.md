# Write log: durable fsync and replay

The write log keeps the file system requests of a writable mount on the
local disk of the host until a commit has them. This page describes the
write log as it is built.

## Goal

`fsync` returns only when the change is durable. A crash (also a power
loss) after `fsync` returns does not lose the change. After a crash, it is
always possible to mount the store.

## Model

```
mutating request ──► apply in memory ──► append a log record ──► reply
fsync            ──► sync the log up to now ──► reply
commit           ──► (gate held) write open handles into manifests, cut
                     the log; then write the nodes, sync the objects, sync
                     the log, commit the head to the branch
mount            ──► open the branch ──► replay the records that no commit
                     covers ──► commit
```

The write log is the journal of the branch on this host
(`storage_engine::BranchLog`). A host has one journal for each branch that
it writes, in its journal folder. With no `--local-dir`, the journal
folder is `local/` in the store directory. With `--local-dir DIR`, it is a
folder of the store in DIR (one DIR can hold the folders of many stores),
or DIR itself when DIR is the `local/` of the store directory. The journal
of a branch is the directory `<key>.journal`
in that folder. The key is the encoded name of the branch (`key_of`). The
lock of the journal is a flock (a file lock of the kernel) of the file
`<key>.lock` in the same folder.

A writable mount writes one branch: `--branch NAME`, or else the branch of
the host (its name). The mount opens the branch with its writer lease (the
claim of the branch in the store) and its journal (`open_branch_io_with`). A live writer of the same branch makes
the open fail with `BranchBusy`. The lease and the takeover of a branch
after a crash are in
[storage-many-writers.md](storage-many-writers.md#the-journal-of-a-machine).

The journal has a note: the id of the journal and the ids of the writers
that used it, at most 16 (`WRITERS`). When the last writer of the branch is
not in that list, another machine wrote the branch in the time between.
Then the records must not go onto the branch. The open sets the journal aside
as `<key>.aside-<n>` and starts a new one. The mount prints where the old
journal is (`set_aside_message`).

A commit covers the journal up to a position, the cut. The engine commit
keeps the id of the journal and that position, and a replay starts after
it.

## Records

The journal is one append file, `journal`, in the journal directory
(`storage::FileJournal`). It starts with 20 bytes:

| Field | Size |
|---|---|
| magic `slfsjrn1` | 8 bytes |
| floor: the position of the first record | u64 LE |
| CRC32C over the magic and the floor | u32 LE |

LE is little-endian, and CRC32C is a checksum. The records come after
the start. Each record has a head of 16 bytes and its data:

| Field | Size |
|---|---|
| CRC32C over the length, the position and the data | u32 LE |
| data length | u32 LE |
| position | u64 LE |
| data | at most 16 MiB (`MAX_RECORD`) |

- The positions have no gap. An open cuts the file at the first record that
  is not whole or not correct (a bad CRC, a short read, a wrong position),
  then syncs the file. A crash can leave such a record only after the last
  sync.
- A failed write cuts the part of the record that is there. After a failed
  sync, each call that changes the journal fails until the next open.
- `drop_before` copies the records that stay to `journal.new`, syncs it and
  renames it to `journal`.

The data of a journal record starts with one byte of the branch log:
`NOTE` (0) or `RECORD` (1). A note holds the id of the journal and the
writers. A commit writes the note again before it drops the records before
the cut, so the note is never dropped.

The data of a `RECORD` is one record of the write log: a type byte, then
the payload. This release writes one type: 0x10, an `Op` (a file system
request). A replay refuses every other type and an empty record. It never
skips a record.

The payload of an `Op` is one `Record` of `crates/slicefs/src/oplog.rs`:
the time that the request used, and the request with its arguments. The
requests are create, mkdir, mknod, symlink, link, unlink, rmdir, rename,
setattr (all fields; a truncate is a setattr of the size), setxattr,
removexattr, write (ino, offset, bytes), truncate (`open` with `O_TRUNC`),
the release of a write handle, and the flush or fsync of a write handle. A
create, mkdir, mknod or symlink keeps the inode number that it got.

## Replay

A writable mount opens its branch, then reads the journal
(`read_branch_state`). It counts the `Op` records that no commit covers.
When there are some, `mount::recover_pending` runs before the mount
continues:

1. Load the head of the branch.
2. Re-run each record through the same code as the FUSE request
   (`oplog::replay_log`; FUSE is the kernel interface of the file system). The
   replay reads the journal one record at a time: it applies each record
   before it reads the next, so its memory does not grow with the log. A create takes the inode number that it logged, and the clock of
   the request is frozen at the logged time.
3. Release the replay handles, commit, and sync the log. The commit covers
   the records that the replay read. It always commits, also when no record
   applied, so the log is closed.
4. Print the `Replayed` line on stdout, then read the branch again.

A record that does not apply stops the mount with an error that names its
place, its kind, the errno and the record: `write log record <n> (<kind>)
did not replay: errno <e>: <record>`. The record names the inode. A write
shows the length of its bytes, not the bytes. Thus no record is lost
without an error.
A write, a truncate, a setattr or an xattr change of an inode that is gone
(the replay reclaimed it) is a skipped record, not an error. Only an inode
that is not there (`MetaError::NotFound`, errno `ENOENT`) is "gone". A store read error
of the inode (errno `EIO`) is not: it stops the mount (#846 review, CR-02
and WR-03). Before this fix, any read error counted as a gone inode, and
the record was dropped.
A truncate whose store work meets a busy store waits while the store
makes progress, and the replay tries the record again (Phase 71, R3-B1).
The same is true for a write, a size change and a release. For example, the open of a truncate with
`O_TRUNC` puts the empty manifest page of the file. The record stops the
mount only when the store makes no progress for the stall limit
(`mount.stall_limit`). Then the journal and the lease stay, and the mount
exits with code 75. A truncate of an inode that is there, whose open with
`O_TRUNC` fails for another reason, does not apply, and it stops the mount
at once (#847). In v2.9.2, a busy store also stopped the mount at the first
busy result.
After a replay or commit error, the journal stays as it was, for the next
start. The lease of the branch stays in the store too, as after a crash
([#849](https://github.com/o2alexanderfedin/slicefs/issues/849)). The error
of the mount start says this. If the error does not clear
up, each later mount stops at the same record. No command can mount such
a branch for writes now ([#848](https://github.com/o2alexanderfedin/slicefs/issues/848)).

A store that this release can only read (the store header has a
ro_compat flag, a read-only compatibility flag, that this release does not
know) is not replayed. A write log with requests refuses that mount.

### The recovery by `root commit`

`slicefs root commit` and `slicefs root keep` run the same recovery on a
branch that no mount holds (`recover_pending_log`). The recovery opens the
branch with its lease, so a writer of the branch (a mount on this host or
on another host) makes it fail with `BranchBusy`. It uses the settings of a
mount with no options: the per-op write log, the default zstd level and the
default dirty-data limits.

- `root commit` recovers the branch of this host. The recovery commit gets
  the message of the command only when the command commits that branch.
- `root keep` recovers a temporary branch, then keeps it as a branch.

Both print the `Replayed` line on stderr, because their stdout can be one
JSON line.

### The temporary branch at the stop

`mount --commit <hash> --temp` makes a temporary branch from the ref whose
history has the commit. Its end time is 24 hours after the start
(`TEMP_TTL_SECS`). At the stop, `Started::stop` drops the file system (the
writer gives the lease back), then calls `finish_temp`.

- After a clean unmount (the shutdown ran and its final commit worked,
  `final_commit_ok`), `finish_temp` deletes the temporary branch and gives
  `TempEnd::Removed` with the final commit. The mount prints
  `temp branch <id> removed; final commit <hash>` (one JSON line with
  `--json`).
- In every other case the branch stays (`TempEnd::Kept`), with a note on
  stderr. Its write log stays on this host. `root keep` replays it, commits
  it and keeps the commit as a branch. The expiry pass removes the
  temporary branch when its end time is over.

The tests are in `temp_branch_tests.rs`:
`a_clean_unmount_deletes_the_temp_branch_and_prints_its_line`,
`a_temp_mount_that_did_not_shut_down_keeps_its_branch`,
`a_temp_mount_that_stopped_with_no_shutdown_is_removed_by_the_sweep` and
`root_keep_keeps_the_write_log_of_a_crashed_temp_mount`.

## Strategies

`--wal-strategy` selects how the log writes and syncs its records:

| Strategy | A crash of the daemon keeps | A power loss keeps |
|---|---|---|
| `per-op` (default) | each completed request | the requests up to the last fsync or commit |
| `flush-on-fsync` | all records but at most the last 4 MiB | the requests up to the last fsync or commit |
| `periodic` | as `flush-on-fsync` | the requests up to the last fsync, commit or timer sync |
| `no-wal` | the last commit | the last commit |

- `per-op`: each request record goes into the journal at once (a write
  with no disk sync), before the request replies.
- `flush-on-fsync` and `periodic`: the records stay in RAM. When they pass
  4 MiB (`BUFFER_CAP_BYTES`), they go into the journal with no sync, and
  the RAM is empty again. After a crash with no fsync, these modes can lose
  up to the last 4 MiB of records. Then a file can come back shorter: a
  correct first part of the data that was written.
- `periodic`: a timer thread, `slicefs-wal-sync`, also writes and syncs the
  records every 5 s. Drop and shutdown stop the thread.
- `no-wal`: `PerOpWal::without_ops` drops each `Op` record. A crash loses
  the requests since the last commit.

A request logs in two steps: `append` under the locks of its apply (memory
only: a copy and a log sequence number), then `write_out` after it
released them and before it replies. No `BranchLog` call runs while a lock
of the rank `Rank::Store` is held.

## fsync

- `fsync` writes the manifest of the file (as `flush` does), then syncs the
  write log (`handle_fsync`). `fsyncdir` syncs the write log.
- The sync writes the records that RAM holds into the journal, then syncs
  the journal file (`sync_data`). No lock of the log is held across the
  disk sync.
- There is no group sync: each fsync makes its own sync call.
- After a failed write or sync of the log, every fsync fails with `EIO`
  until the next commit. A journal whose sync failed stays broken until the
  next open.
- When the flush part of an fsync meets a busy store, the request is parked
  and tried again on the retry thread. The sync of the log then runs on that
  thread, before the reply. See
  [request-handling.md](request-handling.md#the-retry-park).

## Commit changes

A commit has two halves (`commit_cut`):

1. Under the commit gate, held exclusively (no request runs; see
   [request-handling.md](request-handling.md#the-commit-gate)): write the
   streamed part of each open write handle into its manifest (an ended
   clone, as fsync does). An overlay is not hashed. Then
   `begin_commit_with` takes the metadata state and cuts the log: the
   records so far go into the journal, and the cut is the position of the
   last one. Then the bytes that are only in RAM (out-of-order writes that
   wait, and the extents of an overlay) are logged again after the cut, in
   `Write` records of at most 1 MiB (`RELOG_PIECE`).
2. With the gate released (requests run again): write the nodes of the
   tree and the commit object, then sync the objects. Then `commit_head`
   syncs the journal (the records after the cut must be durable first) and
   commits the head to the branch with `ChunkStore::commit_branch`. The
   head is an object of the kind `K_COMMIT`. The engine commit covers the
   records up to the cut, and `BranchLog::commit` drops them from the
   journal.

A crash before the head commit leaves the old head and the whole log, and
the next mount replays it. The records after the cut then change nothing
on the old head.

Each commit of a mount writes the line
`[commit-cut] finish_ms=<ms> commit=<hash> parent=<hash>` to stderr. The
commit timer commits every 30 s by default (`--commit-interval`), and the
unmount makes a final commit.

Before the unmount stores the first open file, it writes out the log and
syncs it. A store on a busy store can wait one stall limit, and a stop
that kills the process in that wait keeps the records of a buffered log
(`flush-on-fsync`, `periodic`).

On a busy store, the unmount first tries again while the store makes
progress (Phase 71). The store of the open files and the final commit are
one unit, and the unit tries again also after the stop signal. The result
in the table comes only when the store makes no progress for the stall
limit (`mount.stall_limit`), or at an error that is not busy.

The unmount may not store the bytes of an open file (for example, when
the store is busy: no pack upload ends for the stall limit). The result
depends on the log (#846):

| Log | What the unmount does | What stays |
|---|---|---|
| `per-op`, `flush-on-fsync`, `periodic`, and no append of the log failed | It makes no final commit. That commit would cover the records of the file, but the bytes of the file are in no commit. It writes out the log, syncs it, and stops at the first file that fails. | All changes since the last commit. The next mount replays the log. The other open files also wait for that replay: each more store of a file can wait one more stall limit (after a stop, one more `mount.unmount_limit` when that is less) and gives nothing. |
| `no-wal` (the log keeps no request records), or an earlier append of the log failed (the log has a hole until the next commit) | It stores the other open files, then makes the final commit of all that is stored. A commit is the only way to keep the changes. | All changes, except the bytes of the files that were not stored. Those bytes are lost. A read of such a file can fail with an I/O error (errno 5). |

In the first row, the mount exits with code 75 when the store was busy,
and with code 1 for another error. In the second row, bytes are lost, and
the mount exits with code 1. The error names the inode and
the errno of each file that was not stored, and it says what stays. It
says that the next mount replays the log only when that is true.

When the log stays for the next mount (the first row, or a final commit
that fails), the lease of the branch also stays in the store, as after a
crash ([#849](https://github.com/o2alexanderfedin/slicefs/issues/849)). The
next mount on this machine with the same journal folder proves that the old
writer is dead. Thus it takes the branch at once and replays the log. A
mount with another journal folder (another machine, or another
`--local-dir`) waits until the lease expires, or it needs
`--force-takeover`. The lease is a fence: when such a mount takes the
branch and commits first, the next mount on this machine does not replay
the log on the new head. The last writer of the branch is not in the
journal, so the open sets the journal aside. Then the changes in the log
are not on the branch, and no command puts them back. Before #849 the
unmount gave the lease back, so another writer could take the branch at
once. The fence is the same as after a crash: `slicefs gc` on this machine
with the same journal folder proves the writer dead and ends the lease
(it does not replay the log). After that, another writer can take the
branch at once again. A lease that is not proved dead ends after
`expire`, and then the other writer takes the branch.

## Overlays

Some writes switch the handle from a stream to an overlay (`to_overlay`).
A write can come after the end of the stream. Such a write waits in the
reorder window (64 MiB of writes that wait, `REORDER_WINDOW`) when it does
not overlap a write that waits and when it fits in the window. A write
more than 64 MiB after the end of the stream is a sparse write: the stream
gets the gap as zeros. These writes switch the handle:
- a write before the end of the stream,
- a write over a write that waits,
- a write that does not fit in the window,
- a write to a file that has stored content when the stream is empty.

A size change that is not a pure extension also switches the handle. No
code reads the whole file into RAM.

- The base is a content root that the manifest of the inode names. At the
  switch, the base goes into the manifest at once.
- Extents hold the bytes written since the base: a sparse map from offset
  to bytes. A read merges the base, zeros and the extents. A truncate or an
  extend changes only the sizes and the extents. An extent grows by at most
  1/8 of its length (`GROW_DIV`), so its capacity stays near the written
  bytes.
- Dirty limit (`DIRTY_LIMIT`, 32 MiB for each open file, `--dirty-limit`;
  dirty bytes are bytes in RAM that are not stored yet): when the RAM of the
  extents passes it, the write that passed it runs one
  rebase step before it returns. A step frees `REBASE_STEP` (1 MiB), or
  the cost that the write added if that is more. The flusher thread also
  does steps on quiet files (files with no new write), in the budget of all
  open files (`DIRTY_BUDGET`,
  64 MiB, `--dirty-budget`). A release stores the rest in steps of at most
  8 MiB (`FINAL_STEP`).
- A rebase stores the base and the extents as a new root through the
  splice (a store of a new root that reuses the chunks of the old root). It
  cuts again only the chunks near the extents and reuses the
  other chunks. The new root goes into the manifest, and a clean overlay
  starts on it. The test hook `test_last_rebase_bytes()` gives the bytes
  that the last splice cut again, not the file size.
- Commit: the cut takes only descriptors under the gate. After the cut,
  for each overlay it logs a `Setattr` to `visible` if the base was cut
  off, a `Setattr` to the size if the size changed, then the extents in
  `Write` records of at most 1 MiB. It copies, logs and drops each piece
  before the next. So a commit logs again only the bytes changed since the
  last rebase: at most the dirty limit plus one write.
- Fsync and commit do no rebase. An fsync syncs the log, and
  the extents are durable through their `Write` records.
- Replay needs no other record. A `Write` on a file with content switches
  the replay handle to an overlay on the root in the manifest. The
  `Setattr` records put back the zeros past `visible`.
- The collector of a mount (`--gc-interval`) runs in its own thread with
  its own engine store and takes no lock of the file system. How the
  engine keeps the objects of a live writer is in
  [storage-many-writers.md](storage-many-writers.md#collect).

## Cost

Each write is written two times: to the log, and at commit into the store.
This is the price of a durable fsync with no commit for each fsync. With
overlays, bytes that are written again before a rebase are stored once, at
the rebase.

## Tests

- `crates/storage/src/journal.rs`: the unit tests of the journal file, for
  example `a_cut_at_any_byte_leaves_the_whole_records_before_it`.
- `write_log_replay_tests.rs`: a write, an fsync, a crash and a remount
  give the same content. For example `files_written_and_fsynced_survive_a_crash`,
  `directories_renames_links_and_unlinks_replay`,
  `a_torn_last_record_does_not_stop_the_mount`,
  `a_crash_between_the_cut_and_the_root_replays` and
  `a_rename_with_no_sync_after_it_is_lost_with_a_buffered_log`.
- `fsync_tests.rs`: `test_fsync_crash_durability`.

Overlay tests:
- `overlay::tests`: `overlay_reads_match_a_vec_model`,
  `a_growing_extent_does_not_double_its_capacity`.
- Library tests in `filesystem.rs`: `an_overlay_rebases_when_it_crosses_the_dirty_limit`,
  `a_commit_relogs_an_overlay_in_pieces_of_at_most_1_mib`,
  `a_switch_that_moves_pending_writes_over_the_limit_rebases_at_once`.
- `memory_bound_tests.rs`: `an_open_file_uses_memory_bounded_by_the_dirty_limit_not_the_file_size`
  (an allocator that counts, with files of 16 MiB and 48 MiB).
- `write_path_tests.rs`: `a_rebase_rechunks_only_near_the_change`,
  `a_small_change_adds_only_the_changed_chunks`,
  `an_extend_without_a_handle_rechunks_little`.
- `write_log_replay_tests.rs`: `a_commit_relogs_only_the_bytes_changed_since_the_last_rebase`,
  `an_overlay_replays_after_a_crash_with_each_log_mode`,
  `an_overlay_with_more_than_64_mib_of_relog_replays`.
- `fsync_tests.rs`: `commit_and_fsync_do_not_rebase_an_open_overlay`.
- By hand: `scripts/docker-linux-test/run.sh bigwrite 1024 4096` (a memory
  cap); `run.sh verify` checks that a large copy does not switch to an
  overlay.

## Crash tests

This part has a random crash test and a soak (a long run with no crash)
of a live mount, on Linux in Docker. It also has an in-process crash suite
with no mount. The parts:
- `crates/slicefs-cli/examples/crash_load/`: the load and the check tool
  (`crash_load`). It keeps an exact model of each subtree.
- `scripts/docker-linux-test/crash.sh`: the driver in the container.
- `scripts/docker-linux-test/crash-host.sh`: the driver on the host. It
  sets the seed and starts the containers.
- `run.sh crash kill`, `run.sh crash stop` and `run.sh soak`: the cases of
  `scripts/docker-linux-test/run.sh` that start `crash-host.sh`.
- `crates/slicefs-cli/tests/crash_inproc/`: the in-process suite (the test
  target `crash_inproc`). It has two hosts in one process, a fault backend
  and a manual clock. See "The in-process suite".
- `.github/workflows/crash.yml`: the CI jobs.

### The in-process suite

The test target `crash_inproc` of `slicefs-cli` is a crash test with no
mount and no Docker. The two hosts are in one process and use one
`ManualClock` (a clock that moves only when the test moves it). Thus the
wait for the end of a lease takes no real time.

A round:
1. Host A opens the store through a fault backend (a test wrapper around
   the store). It runs a load of 16 to 40 operations from the generator of
   `crash_load`. During the load, the test moves the clock in 3 to 5 steps
   of 6 s. Thus the commit timer (each 5.5 s) and the lease renewal (each
   5 s) run.
2. Host A halts at the stop that the seed selects. A halted call waits on
   the clock and makes no more store calls.
3. Host B opens the same store with a copy of the journal folder of A. It
   gets the branch only after the lease of A ends (60 s of virtual time).
   Then it replays the write log and runs GC.
4. The check of `crash_load` runs on the tree of B in the crashed mode.

The stop class of a seed is the seed modulo 6:

| Class | Where host A halts |
|---|---|
| `any` | at the n-th call that changes the store |
| `pack-write` | at the n-th pack write |
| `commit-swap` | at the n-th branch swap of the commit thread |
| `renew-swap` | at the n-th branch swap of the lease renewal thread |
| `after-op` | after operation k of the load |
| `end` | after the last operation |

The settings (environment variables):

| Setting | Default | Use |
|---|---|---|
| `SLICEFS_CRASH_SEEDS` | 6 | The round count of the test `crash_rounds` (1 to 1000). |
| `SLICEFS_CRASH_SEED` | - | The seed of the test `one_seed` (16 hex digits). It replays one round. |

```
cargo test -p slicefs-cli --test crash_inproc
SLICEFS_CRASH_SEEDS=18 scripts/docker-linux-test/run.sh crash-inproc --exact crash_rounds --nocapture
SLICEFS_CRASH_SEED=<16 hex> cargo test -p slicefs-cli --test crash_inproc -- --exact one_seed --nocapture
```

Each failed round prints its seed and the command that replays it.

The control round `a_live_host_a_keeps_the_branch_busy_for_host_b`: host A
stays alive and renews its lease. The open of host B must fail with a busy
error before the lease ends. After that, A must still write and commit.
Thus a takeover of a live host makes the suite fail.

In CI, the step "In-process crash suite (VT-04)" of the linux and the
macos job of `ci.yml` runs `crash_rounds` with 18 seeds on each PR.
`cargo test --workspace` runs the whole target with the default count.

The suite does not cover these cases:
- a stop between a journal append and its sync;
- a torn journal tail;
- the loss of bytes that only the cache of the OS held;
- real file descriptors and the FUSE connection at a kill.

`crash.yml` covers them with a real `kill -9` and a `docker kill`. For torn
tails, there is also `crates/storage-engine/tests/branch_log_faults.rs`.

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
  paths (the code that stores one copy of equal data) run.
- Each process writes a journal of its operations outside the mount, on
  the work volume. It syncs the journal before each operation starts
  (`S <k>`) and after each fsync reply (`F <k>`). After an operation
  returns, it adds `D <k>` with no sync. A failed operation gives
  `E <k> <errno>`, and the process stops.
- Each process writes at most CRASH_RATE_KIB KiB per second (default
  1024). The rate limit starts with 8 MiB, so the first seconds are fast.

### The ref actor

In the kill and the stop mode, a ref actor (`crash_load refs`, a process
that runs ref and pin commands) runs beside the load. The soak has no ref actor.

- The commands: `slicefs root create`, `root clone` (a branch, or a tag with
  `--kind tag`; the source is the mounted branch, `t0` or a ref of the
  actor), `root delete` (a branch or a tag of the actor), `root commit`
  (half of them with `--snapshot --name`), `pin add --ref <branch>`,
  `pin add <hash>` (the target of `t0` or of a tag of the actor) and
  `pin rm` (a pin of the actor). The mounted branch is the branch of the
  host. Only `root commit` goes through the `ctl/` spool of the mount. The
  other commands change one engine value and run in the client.
- The draw: seven classes (create, clone, delete, commit, snapshot, pin
  add, pin rm), each with the same weight among the classes that are
  allowed now.
- The bound: at most 16 refs of its own. At the bound it draws only
  `root delete` or `pin rm`. Its names are `r<R>-<k>` (round R, command
  k), and `c<R>-<k>` for the tag of a snapshot.
- The journal: outside the mount, and each record is synced.
  `S <k> <label> <args>` before a command. `D <k> <values>` after exit 0:
  the ID and the target of a new ref, the ID of a removed ref, the commit
  hash, or the commit hash and the tag ID of a snapshot.
  `E <k> <status> <text>` after a failure; then the actor stops.
- The model (`refs.model`) has one line `<ref ID> <name> <kind> <target>`
  for each ref of the actor that the check of the last round found. It also
  has one line `maybe <kind> <name>` for each tag or pin that no check found
  yet. Such a tag or pin comes from a command that was in progress at an
  earlier crash.
- The freeze before the kill (kill mode): just before `kill -9` of the
  daemon, the driver sends SIGSTOP to the process group of the actor
  (`freeze_actor` in `crash.sh`). It then waits until each process of the
  group is stopped (`T`) or a zombie (`Z`) in `/proc/<pid>/stat`, because
  a process in a system call stops only when the call returns. A group
  that does not stop within 2 s ends the round with `HANG step=refs-freeze`.
  So no command of the actor starts or continues after the kill.
- The stop before the remount (kill mode): after the load processes end,
  the driver kills the frozen process group. The actor must end with
  status 137 (that kill). In the stop mode, the actor ends with the
  container.
- The daemon check: before each command the actor reads
  `/proc/<pid>/stat` of the daemon. When the daemon is gone, the actor
  stops with status 3. It also stops with status 3 after a `Gone` text,
  and with status 1 after any other error.
- The kill on sight (kill mode, `kill=sight`, half of the rounds by the
  round seed): after the kill time, `crash_load watch` reads `ctl/` of the
  store every 200 microseconds. It looks for an `<id>.running` file (a
  request that runs now) of one command class, `want=`. The sight rounds of
  a run take the classes `commit` and `snapshot` in turn. The class
  depends only on the base seed and the round, so `CRASH_ONLY=R` gives
  the same class. When `watch` prints the label of the request, the
  driver sends `kill -9` at once. At the limit of 20 s, the kill is a time
  kill (`kill=sight-limit`).
- `live=`: `yes` when the copy of the crashed store has a `ctl/*.running`
  file, so the kill came during a request. `liveop=` is the label of that
  request (`crash_load live`).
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
  so a crash can stop it after some pieces. The check takes the length of
  that part from the real file and then compares the whole folder.
- So every change before the last fsync reply is there. There is no file,
  size or byte that the process did not make.
- "Equal" means: the same paths, each with the same type, and for files
  the same size and the same bytes. Modes and times are not compared.
- An `E` record is correct after a crash only with ENOTCONN or
  ECONNABORTED (the mount went away).
- The clean check (the soak) needs the state after the last operation:
  no `E` record, a `D` record for hi, and the model of hi.
- Why lo works: an fsync syncs the whole log up to the call (see
  "fsync"). So after an fsync reply, every earlier change of that process
  is durable, metadata included.
- A cut last journal record: a crash can stop the journal write in the
  middle of a line. In a crashed check, a last record with no line end
  counts as absent, and the check prints a line that starts with
  `NOTE p<I>:`. This is expected and is not a failure. A clean check
  refuses a cut record (exit status 2).

The rules of the refs (`crash_load refs-check`, after the clean unmount):

1. A ref with a `D` for `create`, `clone`, `clone-tag`, `snapshot`,
   `pin-ref` or `pin-hash` is in `root list` with the printed ID, the name
   of the `S` record, its kind and the printed target, when no later
   command of the round removed it. A `pin-hash` printed the hash that it
   asked for.
2. A ref with a `D` for `delete` or `pin-rm` is not in `root list`, and the
   `D` names the ID that the command asked for.
3. The one command in progress (an `S` with no `D` or `E`, or an `S` with an
   `E` that has a `Gone` text) possibly ran, or possibly did not run.
   If that command makes a tag or a pin and `root list` does not show it,
   the tag or pin can come in a later round. Before the create-once swap,
   the writer saved the tag in the `committing` field of its lease. A later
   end of the dead lease makes the tag (`finish_tag`). In the crash run, the
   offline `gc` after the ref check does this. The check keeps the tag or
   pin as a `maybe` line until `root list` shows it with that name and kind.
4. A `root commit` with a `D` printed a commit hash H. The driver copies
   the crashed store before the remount, and the rule reads `root log` of
   the mounted branch in that copy. The rule passes only when H is the
   target of the branch at the crash or an ancestor of it: H is in the
   chain, or H is the pruned parent (a parent that is not in the store)
   at its end, or the parent links of
   `mount.log` lead from that pruned parent to H. Each commit of a mount
   logs its link (`[commit-cut] ... commit=<hash> parent=<hash>`), so the
   log continues the chain past a parent that a GC (garbage collection)
   freed (`linked=`
   counts the commits that passed this way). The rule fails when the
   target of the branch before the command (in the `S` record) is on the
   way back to H (the branch went back, and the acknowledged commit is
   lost), and when the chain or the links end before H.
5. An `E` is correct only with one of the two texts of a mount that ended
   (`ended before it answered request`, `are gone with no answer`). Any
   other `E` fails the round.
6. `slicefs root log` reads every ref of `root list`.
7. One tag or pin of the actor (by the round seed), when one exists, mounts
   read-only and `ls -A` lists its root (`ro=ok`; `ro=-` when the actor
   has no tag or pin).
8. `slicefs scrub` exits 0 with `Status : clean`.
9. The tag `t0`, which the setup makes, is there with its first target.

Also: each ref of the actor from earlier rounds is still there with its
kind and target, unless the round removed it, and there is no ref with an
actor name that the actor did not make (a ref with the name and kind of a
`maybe` line counts as made by the actor).

### A round

1. The load: mount the store, start the load processes and the ref actor
   (not in the soak). The actor pauses 200 to 1000 ms between two
   commands.
2. The crash, at the kill time of the round, or after it on sight of a
   live request (see "The ref actor"). Just before the kill, the driver
   freezes the ref actor; after the load ends, it kills that group. In
   the stop mode, `docker kill` stops the actor with the container.
3. A copy of the store as the crash left it (`crashed`), and a scratch
   copy of it for the commit rule (`crashed-check`; `root log` can write
   lock files, so `crashed` stays as the crash left it).
4. The remount. The lease of the dead daemon proves it dead (the same
   kernel and the same lock file), so the remount takes the branch at once
   with no force option. It replays the log.
5. The mount root must hold only the folders `p0` to `p<P-1>`. Then the
   check of each folder.
6. A clean unmount, then the ref check (`crash_load refs-check`) on the
   unmounted store, with the chain of the branch from the scratch copy.
   Then the driver removes the scratch copy.
7. The read-only mount of one tag or pin of the actor (`ro=`).
8. `slicefs scrub` (exit 0 and `Status : clean`) and `slicefs stats`.
9. An offline `slicefs gc`, only in a round that passed so far.

The store and the models stay from one round to the next. So later rounds
run on a store that went through earlier crashes.

The kill time of a round is random between 3 and 75 s (CRASH_KILL_MAX_MS
sets the top). So some rounds crash after a timed commit (every 30 s). The
test mounts give no `--gc-interval`, so no collector runs in a mount.

### The modes

- `kill`: `kill -9` of the daemon. The load processes then see a cut
  connection. One container runs all rounds.
- `stop`: `docker kill` of the whole container. Every process ends at
  once, and the mount namespace goes away. A new container remounts and
  checks, then starts the load of the next round. So each round has its
  own wait of 45 s before the first mount (see `run.sh`).
- What neither mode tests: Docker shares the kernel of the host. The
  page cache of the disk below the store survives both modes. So neither mode is
  a power loss.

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
6. The daemon VmHWM (the peak RAM of the process).

The VmHWM is read until the daemon exits, so the last commit at the
unmount is counted. The cap is CRASH_CAP_MIB (default 512 MiB). A cycle
above the cap fails. If the last cycle is more than 10 % above the first,
the log has a NOTE line (a leak sign). That does not fail the run. The
soak has no offline gc. It refuses CRASH_ONLY and CRASH_PLANT (exit
status 2).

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
| `SLICEFS_CARGO_VOL` | `slicefs-cargo` | The cargo volume of the downloaded crates (or a host folder), as in `run.sh`. |

A real run does not set `CRASH_PLANT` or `CRASH_KILL_MAX_MS`. The host
sets `CRASH_REV`, `CRASH_CODE` and `CRASH_DIRTY` itself (the revision, the
hash of the tested code and whether it has changes that are not
committed). It also sets `CRASH_KEEP` for its own use. `CARGO_INCREMENTAL`
and `CARGO_BUILD_JOBS` go to the cargo build in the container as they
are.

The run uses the release build. It builds the daemon and `crash_load` in
two cargo calls, so the features of the test dependencies do not reach the
daemon. It uses the default workers and the default commit interval. All
containers have the same host name, so each mount writes the same branch.

Exit status: 0 PASS; 1 FAIL, HANG or VOID; 2 a setup error (a bad
setting, a failed build, or a crash container that runs already).

### Results

CI run 48209823886 of `crash.yml` (by hand, mode `both`, 50 rounds) on
commit `7ddf1be4`, which is in `develop`. The store had format 10, and the
runner had 4 CPUs:

| Run | Rounds | Result | Time | `live=yes` |
|---|---|---|---|---|
| `crash kill` | 50 | PASS | 2184 s | 31 of 50 (`commit` 15, `snapshot` 16) |
| `crash stop` | 50 | PASS | 4424 s | - (no kill on sight) |

So a round takes about 44 s in the kill mode and about 88 s in the stop
mode (each round has its own container and its own wait of 45 s). Add the
time of the build. The logs of the jobs of the run show these lines.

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
with the options of `run.sh`, copy `store-crashed` to a new folder (so the
kept files stay as they are), and mount the copy with `--force-takeover`.
The lease proves a writer dead only with the boot id and the device and
inode of its lock file. A copy has other lock files, so the lease gives no
proof, and with no force option the mount waits for the end of the lease.
The mount replays the log. Then run
`crash_load check` on each folder in the crashed mode, with the kept
journal (`p<I>.journal`) and the kept model (`p<I>.model-in`).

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
  `format: <N>`: the store format that `slicefs stats` prints. The run
  stops when the format is not 10.
- A round line: `round <R>/<N> seed= kill_after_ms= kill= want= ops=
  fsynced= matched= refs= live= liveop= ro= commits= gcs= remount_s=
  scrub= stats= gc= store_mib= time= result=`. `matched=` gives k for each
  process, with `+m` when the first part of a write matched. `kill=` is
  `time`, `sight` or `sight-limit`, and `want=` is the class of a sight
  round (the kill mode only). `refs=<D>/<S>` gives the `D` and `S` counts
  of the journal of the ref actor. `live=yes` when the kill came during a
  ctl request, and `liveop=` is the label of that request. `ro=` is `ok`,
  `bad` or `-` (the read-only mount of a tag or pin of the actor).
- The ref check prints `refs-check: pass d= s= inflight= refs= linked= maybe=`
  (`inflight=` is the label of the command in progress or `-`; `refs=` is the
  count of all refs; `linked=` counts the commits that passed through the
  links of `mount.log`, past a pruned parent; `maybe=` is the count of
  `maybe` lines in the new model), or one `refs-check: FAIL
  <reason>` line for each rule that does not hold.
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

CI uploads `CRASH_OUT` as an artifact of each job.

### When it runs

- By hand, with the commands above.
- `.github/workflows/crash.yml` runs the kill and the stop mode (50 rounds
  each) on a push to `main` or to a branch named `ci/<anything>`. There is
  no path filter: a push that only creates a `ci/` branch also starts a
  run.
- A push to a branch named `ci/soak/<anything>` runs only the soak
  (2 hours, a random seed).
- Each night (02:17 UTC) it runs both modes on `develop`. CI runs a
  schedule only from the copy of the workflow on `main`, and that copy
  checks out `develop`.
- By hand in Actions ("Run workflow"): the mode (both, kill, stop or soak),
  the rounds (1 to 50), the seed and the soak hours (1 to 5).
- `crash.yml` does not run on PRs. The in-process suite runs in `ci.yml`
  on each PR, thus it is part of `gh pr checks`. A `crash.yml` run on a PR
  head is optional and does not gate the merge (owner decision
  2026-12-10). The nightly run on `develop` is the safety check. Before the
  real release, a `crash.yml` run on `develop` must pass: `release.yml`
  checks it with `scripts/release/crash-gate.sh`. The soak runs only by
  hand or from a `ci/soak/` branch.
- The CI jobs build the daemon and `crash_load` in a step before the test,
  so the 600 s wait of the stop mode does not include a build with no
  cache.

## Write-log RAM

The bounds of the RAM that the write log uses:

- `per-op`: a record stays in RAM only from its `append` to its
  `write_out`, before the request replies.
- `no-wal`: no request record is kept.
- `flush-on-fsync` and `periodic`: at most about 4 MiB of held records
  (`BUFFER_CAP_BYTES`), not all bytes written since the last fsync.
- A journal record has at most 16 MiB (`MAX_RECORD`). `drop_before` copies
  the records that stay in pieces of 64 KiB (`WINDOW`).
- The replay holds one record at a time, and the mount counts the
  requests that wait for the replay with no copy of them.
- The relog of a commit (the records that it logs again after the cut)
  copies one piece of at most 1 MiB at a time.
- The extents of an overlay stay near the dirty limit of the file
  (`DIRTY_LIMIT`), and the dirty bytes of all open files near the budget
  (`DIRTY_BUDGET`). See "Overlays".

In all modes, fsync, fsyncdir and a commit sync the journal. `periodic`
also syncs it on its timer. A power loss loses the records after the last
sync in every mode.

`verify-phases.sh` has a control in Docker: a rename with no sync after
it, then `kill -9` of the daemon, in `flush-on-fsync` mode. The rename is
lost there. In `per-op` mode the rename is kept.
