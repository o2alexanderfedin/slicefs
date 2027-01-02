# Request handling in a mount

This page tells how a writable mount runs the FUSE requests (FUSE: file system in user space, the kernel interface of SliceFS): the threads,
the time limit of a request, the retry of a request that meets a busy store,
and the commit gate. The code is in `crates/slicefs/src`: `fuse_callbacks.rs`
(the FUSE side), `pool.rs` (the workers), `request.rs` (the deadline),
`retry.rs` (the retry park) and `filesystem.rs` (the gate and the waits).

## The threads

| Thread | What it does |
|---|---|
| `fuser-<i>` | The FUSE reader. It reads each request from the kernel and gives it to a worker. With one worker, it runs the request itself. |
| `slicefs-worker-<k>` | A worker of the pool. It runs one request job at a time. |
| `slicefs-retry-0` | The retry thread. It runs the requests that met a busy store (see "The retry park"). |
| `slicefs-flusher` | It stores the dirty data of quiet files (see [write-log.md](write-log.md#overlays)). |
| `slicefs-commit` | The commit timer. It commits every `--commit-interval` seconds (default 30) when something changed. |
| `collector` | With `--gc-interval SECS` (default 0: off), it runs one round of the engine collector every SECS seconds. It holds no lock of the file system. A store process runs one collector thread for all its roots. The thread starts with the first writable root and stops when the last writable root stops. |
| `slicefs-ctl` | It runs the `root commit` requests of the `ctl/` spool, one at a time (see [store-format.md](store-format.md#the-request-spool)). |
| `lease-renew` | It renews the lease of the branch, or the holds of a reader (see [storage-many-writers.md](storage-many-writers.md#the-mount-and-the-lease)). |

A panic on a request thread (`fuser-`, `slicefs-worker-`, `slicefs-retry-`)
aborts the process at once (`pool::install_abort_hook`). No reply is sent,
and the half-done state is not committed. The next mount replays the write
log, which has only the records of finished requests.

## The worker pool

- The default worker count is half the CPUs, at least 1. The cap is 8 on
  Linux (`DEFAULT_WORKERS_MAX`) and 4 on macOS (`DEFAULT_WORKERS_MAX_MACOS`). `--workers N` sets it. The
  CLI refuses 0 and a value above 65,536 (`WORKERS_LIMIT`).
- With one worker there is no pool: the request runs on the FUSE reader
  thread.
- The queue of the pool is bounded. It has max(2 × workers, 4) slots and at
  most 8 MiB of payload bytes (`QUEUE_BYTES`). One job that is larger is
  admitted when the queue is empty. When the queue is full, the reader waits,
  and the kernel holds the next requests. Thus the memory that waits in the
  queue stays bounded.
- The reader waits for a free slot as long as the workers make progress.
  Progress is any of these: a job ends, a store put or read on a worker, a
  wait of a request that saw the store or the step move, or a write-log
  sync in flight. When
  nothing moves for 200 s (`SUBMIT_WAIT`), the daemon aborts: the workers
  are stuck. After a wait of 10 s, the reader prints one line of warning.
- At unmount the pool runs every queued job and joins the workers. The
  same rule applies: the daemon aborts only after 200 s with no progress
  (`DRAIN_WAIT`).

## The deadline of a request

Each request job runs in one `RequestScope` with one deadline:
`stall_limit` after the job starts (`request_scope` in `fuse_callbacks.rs`).
`stall_limit` is the key `mount.stall_limit` (default 60 s,
`crates/slicefs/src/config.rs`). The time in the queue does not count. The
deadline is a time on the clock of the mount (see [clocks.md](clocks.md)).

The deadline slides. Each wait of the request reads the progress count of
the store (`Patience::check` in `request.rs`). When the count changes, the
wait moves the deadline to `stall_limit` after that time
(`Deadline::extend`). The deadline never moves back. All clones of the
deadline share one time. Thus a request ends at its deadline only after
`stall_limit` with no store progress.

The deadline also keeps the progress count of the store that the request
saw last: the count at the start of the job (`Deadline::seeing`), then
each count that a wait saw. When a wait starts (`Patience::start`), it
compares the count now with that count. Thus progress that comes while no
wait of the request runs (before the first wait, or between two waits)
also moves the deadline. The deadline then moves to `stall_limit` after
the start of that wait, not after the time of the progress. For example,
with progress at 1 s and a first wait at 59 s, the request ends with
`EIO` at 119 s if no more progress comes.

These waits use this rule. Each one ends the request with `EIO` at the
deadline:

- the wait for the commit gate (`gate_shared_bounded`);
- the wait for a step of a file that another thread runs now
  (`CellGuard::wait_step`). For this wait, a progress of the step also
  counts as progress;
- the retries after a busy store (`handlers::retry_busy`);
- the wait of a parked request for room in the retry park
  (`RetryPark::admit`).

A stop ends each of these waits within one second, and the stop adds to no counter. A
stop is the stop flag of the mount: the first `SIGTERM`, `SIGINT` or
`SIGHUP`, or the unmount of this mount. A blocked wait reads the flag at
least one time each second.

After a stop, the engine wait for a free upload slot (`Writer::slot_turn`)
and the upload waits of `Writer::flush` (`Writer::flush_turn`) follow
three rules (Phase 73.1, in place of D-04 of Phase 70, where the stop flag
did not end this wait):

- The default of the engine does not change: a wait in no scope does not
  read the stop flag. The slot wait waits for uploads of its own writer,
  as `Writer::flush` does. Each such upload ends by itself, with success
  or with an error. Thus a caller that is not in a scope waits too long,
  but it never loses data.
- A caller whose data the final commit covers enters the thread scope
  `storage_engine::StopEnds`: the request jobs and the parked attempts of
  a mount (a write, a flush, an fsync and a release), the flusher thread,
  the commit timer thread, the `root commit` request, the locked fallback
  step of a write, and the recovery of a joined root (the replay of its
  write log and the commit after it). In this scope, a set stop flag ends
  the wait at its next turn with `Error::Stopped`. The stop exit counts no
  `slot_wait` and marks no give-up. A request then gets `EIO`, and its
  data is not confirmed. The dirty data of earlier writes stays for the
  final commit. A background step keeps its data dirty and counts no
  error. A stopped recovery keeps the write log and the lease.
  Before a stop, a write, a flush, an fsync or a release in the slot wait
  hands back within 10 s (see [The retry park](#the-retry-park)).
- The final commit after `destroy` runs with the stop flag set. Its thread
  never enters `StopEnds`. The reason: a stopped call is not busy
  (`Error::Stopped` becomes a plain I/O error), so the final try would
  fail at once while uploads still end. The thread enters
  `storage_engine::HandBack` with the bound `min(stall_limit, unmount_limit)`
  (`SliceFsFilesystem::stop_bound`). After a stop, a put or a flush of this
  thread that finds no free slot gives `Busy` at the bound after its first
  wait turn, and the outer final retry decides. Before the stop,
  `Writer::flush` reads no hand-back.

The bound applies only after a stop, and only when `mount.unmount_limit`
is below the stall limit. A program that embeds SliceFS and starts a mount
with `mount::start` sets no unmount limit, so its final commit keeps the
stall limit. `slicefs mount` and the joined mounts of a store process get
the bound.

The commit retry (Phase 71, REL-03). Three commits run on the busy retry
`handlers::retry_busy_with`, on the thread of the caller: `root commit` on a mount
(`commit_timer::commit_retrying`), the commit after the replay of the write
log (`commit_timer::retried_unit`), and the final commit at the unmount.
Each try is one whole commit: the sync before the gate, the cut under the
exclusive gate, and the finish. A try that ends with `MetaError::Busy` is
followed by a new whole commit after a pause on the clock of the mount. The
commit holds no gate between two tries. A dropped `PreparedCommit` gives
its trees back to the next try. The retry goes on while the store makes
progress. When no pack upload of the store ends for `Tuning::slot_stall`,
the commit gives up with `MetaError::Busy`, and the error names the stall
limit. The CLI then exits with code 75. After a stop, the retry of the
final commit uses the bound of the unmount (`SliceFsFilesystem::final_limit`)
in place of `Tuning::slot_stall`, and its error names that limit.

The cut of each try of `root commit` hands back at once when the upload
slots are full (D-15: the hand-back is zero, `Some(Duration::ZERO)` in
`ctl.rs`). The hand-back is the time after which a put that waits for a
slot stops and gives the busy result. The reason for zero: the readers and
the writers of the mount must not wait behind a slot wait under the
exclusive gate. The slot wait occurs in the pause of the retry, when no
gate is held. But writers can fill the upload slots again before each cut.
A cut with a hand-back of zero can then get no slot while the store makes
progress, and the retry does not end. Thus the retry has one slot
reservation (`storage_engine::SlotReservation`, plan 71-16). The first cut
that hands back registers the reservation in the writer. It does this in
the same hold of the slot lock. After that, the next slot that frees stays
free for the commit: a put or a flush of another thread sees one slot
fewer of that kind. The sync before the gate and the cut can use the kept
slot. A made cut releases the reservation. The retry drops the reservation
at each end: success, busy end, stop and error. The close of the front
also ends it. With two slots or more, the other writers keep at least one
slot. With one slot, they wait until the reservation ends. The reservation
adds no wait and no timer. The give-up rule of the stall does not change.
This choice is reversible.

The final commit at the unmount is one unit: the store of the open files,
the final commit and the close. The unit does not stop at the stop flag or
at the shut-down flag. It tries again while the store makes progress. It
gives up when no pack upload ends for its bound. After a stop, the bound
is `mount.unmount_limit` when that is below the stall limit. Else the
bound is `Tuning::slot_stall` with no progress. A give-up keeps the write log and
the lease of the branch. The signal path of a stop is two waits, not one
limit: the unmount wait (`mount.unmount_limit` plus `FORCE_LIMIT`, 2 s),
then the final commit wait. The key does not bound two waits. The close of
the store waits for its upload threads, also for a backend call that never
returns. One backend call has its own bound (`CALL_LIMIT`, 120 s on
S3).

The give-up state (plan 71-18). A wait for uploads gives up when the store makes no progress for the stall limit. Then the store records the activity count of that give-up (`Store::note_give_up`). The activity count (`Store::activity`) is the number of pack writes that returned plus the number of upload ends that the engine counted. A write is progress when it returns, before the engine counts the end of its upload under the slot lock (the gap of #851). Thus a wait that starts in this gap does not end busy, and a write that returns shortly before the stall limit keeps the wait. An engine wait (`Writer::slot_turn`, `Writer::flush_turn`) that starts with that same count ends busy at once, at its stall check. This check comes after three steps: the upload again of a failed pack, the check for a lost lease, and the check for a closing front. A busy retry (`handlers::retry_busy_with`) that starts with that count gives up after its first try. A busy retry that gives up at its stall limit also records the count, because its tries met a busy store. Thus a retry whose tries hand back also puts the store in this state. The first write that returns changes the count, and the state ends. A wait that started before the give-up keeps its own stall. The other waits of a request (the park, a step wait, a gate wait) do not record a give-up, because their stall can come on a store with no upload in flight. They keep their own stall, but their engine waits end at once. At the unmount, when no write log can give the changes back (`no-wal`, or a failed append; `DictMetadataStore::log_can_replay`), the whole final step runs in a scope of `storage_engine::OwnStall`: the finalize of each open file and the final commit wait their own stall limit, or after a stop their own bound of the unmount. Thus, after a stop, the worst case is about (N + 2) times the bound. N is the number of open files that cannot be stored: each of them can use one bound. The commit can use one more bound, and the close one more (D-09 of Phase 73.1). This step is the last chance to keep the changes. With a write log that can replay, the final step follows the rule above, and the log keeps the changes for the next mount. The record is in the own part of the stop flag of the store. Thus the clones of one `Store` share it, and `Store` keeps its fields. The record also holds the identity of the progress counter. Thus it never matches the count of another store. This choice is reversible.

A known effect: the commit of the timer has no retry. Its interval is its
retry. Its cut under the exclusive gate (`commit_cut_begin_with`) has no
hand-back. When the cut needs a free upload slot, it waits until an upload
ends. With no store progress, it waits at most for `Tuning::slot_stall`.
After a stop, the commit timer thread is in `StopEnds`, so this wait ends
at its next turn. The commit gives the stop error, the gate is free, and
the edits stay for the final commit.

Each request gets one deadline, at its start. A second wait in the same
request does not make a new deadline: it moves the same deadline, and
only for progress. Thus one request job with no progress has a known
bound. There are two bounds:

- A write, a flush, an fsync or a release job: `stall_limit`, plus one engine wait
  for a free upload slot that ends at the hand-back of 10 s
  (`retry::SLOT_YIELD`, see [The retry park](#the-retry-park)), plus the
  throttle wait of 0.2 s. With the default, this is 60 + 10 + 0.2 =
  70.2 s.
- A job with no park that puts (a `setattr` with a truncate):
  `stall_limit`, plus one engine wait for a free upload slot that ends at
  the stall limit (`Tuning::slot_stall`; the store of a mount takes it
  from `stall_limit`), plus 0.2 s. With the default, this is 60 + 60 +
  0.2 = 120.2 s. On the system clock, the bound can be up to 1 s more:
  each slice of the slot wait lasts at most 1 s (`SLOT_WAKE`).

Store work and write-log syncs come in addition to these bounds, and they
count as progress. Each progress that a wait sees also tells the pool that
the workers move (`pool::tick`). The 200 s limits of the pool
(`SUBMIT_WAIT`, `DRAIN_WAIT`) stay above both bounds: `check_stall_limit`
allows at most 66 s, so 200 s stays above 3 x `stall_limit`. A program
that embeds SliceFS can set `Tuning::slot_stall` itself. Then the store
keeps that value, also when it is not `stall_limit`. Thus the start of a
mount also checks `slot_stall` (`check_slot_stall`). A value of 0 or a
value above 66 s stops the mount. The error names `Tuning::slot_stall`. When both limits are at most 66 s, the second bound
is at most 66 + 66 + 0.2 + 1 = 133.2 s. A seed and the other commands
have no request pool (the threads that serve the requests of a mount).
Thus they keep a larger value.

The step wait and the gate wait have no upper limit while the store makes
progress. Store progress also comes from work that is not the holder: the
flusher, the commit timer, the writes of other files, and the other mounts
of the store process. Thus a holder that is stuck (for example, on a lock)
keeps its waiters in the wait while the store moves for other work. Each
waiter also tells the pool that the workers move (a tick). Thus the pool
limit of 200 s does not find the stuck holder. This is a known cost
(review WR-01). A tick only when the waited step moves does not prevent
this cost, and it can abort a correct wait. A holder that waits for the
uploads of other work does not move its step. For example, with
`background_uploads` on (the default), a put of a large object that finds
the large upload slots full waits while uploads end. It ends with a busy
error only when no pack upload of the store ends for `Tuning::slot_stall`.
While other writers take the free slots, the step of the holder does not
move, but each upload that ends is store progress. Thus its waiter can
wait longer than 200 s. The gate wait has the same
rule: the holder of the gate is a commit, and the commit waits for the
uploads of the store.

`release` and `releasedir` have no deadline
(`request::without_deadline`). The kernel does not make the process wait
for them, and a release that stops at the deadline would leave the handle
and its write state open. Their wait for the commit gate has a limit: it
ends when the store makes no progress for `stall_limit` (it counts
`gate_deadline`), and it ends at the stop flag (no count). A release whose
gate wait ends does nothing. On a mount, it is a busy attempt, and the
release is parked (see [The retry park](#the-retry-park)). A `releasedir`
whose gate wait ends frees its handle with no gate.

Code that runs with no scope (the flusher, the commit timer, the tests) has
no deadline. A step wait or a busy retry in such code still ends after
`stall_limit` with no store progress. For a step wait or a busy retry in a
request, the deadline and the stall end at the same time, and the deadline
wins: the exit counts `request_deadline`. With no scope, the exit counts
`step_wait` or `busy_limit`. The gate wait counts `gate_deadline`, and the
wait for room in the retry park counts `parked_queue_space`, at both
exits.

## The commit gate

The commit gate is a read-write lock of the file system.

- Each request holds it shared for its whole handler (`serve` in
  `fuse_callbacks.rs`). The reply is sent after the gate and every other
  lock are released.
- A commit holds it exclusively only for the cut: it writes the open write
  handles into their manifests, takes the metadata state and cuts the write
  log. The slow part of the commit (the tree nodes, the syncs, the engine
  commit) runs after the gate is released. Thus requests wait only for the
  cut. See [write-log.md](write-log.md#commit-changes).
- The flusher holds the gate shared for one step of one file only, never
  across a wait.
- A request that waits for the gate stops at its deadline. A commit that
  waits for the gate has no deadline.
- A request that waits for the gate does not pause for a fixed time
  between two tries. It sleeps until one of these events occurs
  (`GateWake` in `filesystem.rs`):
  - An exclusive hold of the gate ends.
  - The store makes progress.
  - The stop flag is set.
  - The stall limit or the deadline comes.

  The end of each exclusive hold (a commit, or the start of a garbage
  collection, GC) wakes all requests that wait. Before a request tries to
  get the gate, it reads the count of ended holds. Thus, when a hold ends
  after the try, the request always wakes. The std `RwLock` (the
  read-write lock of the Rust standard library) lets no new reader in
  while a writer waits. Thus a request can also wait behind a commit that
  only waits for the gate. The end of that commit wakes the request. On
  the clock of a test, one wait thus costs a few clock stops for each
  event, not one stop for each pause (#839). Each stop is one step of the
  test clock. Store progress and the stop flag are read at least one time
  each second, as in the step wait.

## The retry park

A write, a flush, an fsync or a release can meet a busy store: a slow pack seal or a
slow sync. Then the engine wait for a free upload slot ends with a busy
error at the hand-back. The hand-back comes after 10 s
(`retry::SLOT_YIELD`) when the upload slots stay full for that time. The engine reads the hand-back from a thread scope
(`storage_engine::HandBack`). `retry_or_park` enters this scope around the
first attempt and around each parked attempt. A release also has a park
(see below). Only these four requests have a park. They and the cut of
`root commit` hand back. The cut of each try of `root commit` hands back
at once (D-15, see [the commit retry](#the-deadline-of-a-request)). These
other callers have no hand-back: the flusher, a commit of the timer, the
commit after the replay, a `setattr` with a truncate,
the replay of the write log and the seed. Their slot wait ends when a slot is free.
A collector round has no slot wait: its writer has one thread, and that
thread uploads each pack of the round itself.
It ends with a busy error when no pack upload of the store ends for
`Tuning::slot_stall` (60 s; on a mount, the value of `stall_limit`).
After a stop, the flusher, the commit timer and the recovery of a joined
root end this wait at their next turn (`StopEnds`, see above). The final
commit hands back only after a stop, at the bound of the unmount.
A request that hands back is not an error yet, and it is tried again. The
retry does not run on the request thread. With `--workers 1` (the default on
macOS) the request thread is the FUSE reader, and a retry there would stop
the whole mount.

1. The first attempt runs on the request thread.
2. When it ends on a busy store, the request is parked
   (`retry::retry_or_park`). Its reply goes into the park item, and the
   request thread goes on with the next request.
3. The retry thread `slicefs-retry-0` tries the item again after a pause.
   The pause starts at 50 ms (`PAUSE_MIN`) and doubles up to 1 s
   (`PAUSE_MAX`). No lock is held between two attempts. Each attempt takes
   the commit gate for its own span only.
4. The item ends when an attempt does not meet a busy store: the retry
   thread sends the reply. The item ends with `EIO` after `stall_limit`
   with no store progress, or at the deadline of the request. The time
   starts before the first attempt, on the request thread. The retry
   thread checks the item before each attempt and after each busy attempt.
   At a stop, the head item is due at once: it gets one last attempt, and
   if the store is still busy, it ends with `EIO`.

Rules of the park:

- **Order.** Each inode has one queue, first in first out. Only the head
  item of a queue runs. A new request to an inode that has parked items
  waits behind them: it makes its first attempt on the retry thread.
- **Memory.** The payload bytes of the parked items are at most 8 MiB
  (`QUEUE_BYTES`), the same bound as the queue of the pool. A write over the
  bound waits for room while the store makes progress. It fails with `EIO`
  after `stall_limit` with no store progress or at its deadline. A stop
  ends this wait within one second. A flush or an fsync has no payload and is always
  admitted.
- **fsync.** The flush part of an fsync can be parked. The sync of the write
  log then runs on the thread that finished the flush.
- **Unmount.** `destroy` sets the stop flag first. After the drain of the
  pool, `close_and_drain` runs each item until it is done or gives up, then
  joins the retry thread. Because of the stop, each item gets one last
  attempt: an attempt that succeeds sends its reply, and an item on a busy
  store ends with `EIO`. A parked attempt runs in `StopEnds`, so its slot
  wait ends at the stop, and the dirty data stays for the final commit. The
  daemon aborts only after 200 s with no progress (`DRAIN_WAIT`).
- **Release.** A release on a busy store frees its handle once and replies
  `Ok` at once. The kernel does not give the reply of a release to the
  program, so `close(2)` sees no change. The rest of the work (the finalize
  of the file and its `Release` record) is a parked item with no payload
  (weight 0), in the queue of its inode. This item has no deadline, and it
  does not end at the stall limit: each `stall_limit` with no progress
  counts one `busy_limit`, writes one line, and the item stays parked. The
  item ends when the file is stored, at a stop, or at the close of the park.
  A stop or a close gives it one last attempt. At the unmount, the work that
  stays goes into the final commit, or it stays in the write log. No data
  is lost. A release of another handle of the same file waits behind the
  parked item, also with no end at the stall limit. It runs after that
  item, and then it frees its handle.
- **Limit.** The first attempt still runs on the request thread, so it can
  wait up to 10 s for a free upload slot (the hand-back,
  `retry::SLOT_YIELD`) before it is parked. Each parked attempt has the
  same hand-back.

A write that was parked prints the time from the park to the reply as
`busy_wait_ms` in its slow-write line, apart from the `gate_wait_ms` of its
first attempt.

## The waits of a writer over the dirty budget

A write that finds the dirty data of all open files at or above
`--dirty-budget` (default 64 MiB) waits for the flusher before it takes any
lock. The wait is at most 200 ms (`THROTTLE_WAIT`). Then the writer stores a
part of its own file. Thus the memory bound does not depend on this wait.
See [write-log.md](write-log.md#overlays).

## Constants

| Constant | Value | Where |
|---|---|---|
| `STALL_LIMIT_DEFAULT` (`mount.stall_limit`) | 60 s (default; 1 to 66) | `crates/slicefs/src/config.rs` |
| `SUBMIT_WAIT`, `DRAIN_WAIT` | 200 s | `crates/slicefs/src/pool.rs` |
| `DEFAULT_WORKERS_MAX` | 8 | `crates/slicefs/src/pool.rs` |
| `WORKERS_LIMIT` | 65,536 | `crates/slicefs/src/pool.rs` |
| `QUEUE_BYTES` | 8 MiB | `crates/slicefs/src/pool.rs` |
| `PAUSE_MIN`, `PAUSE_MAX` | 50 ms, 1 s | `crates/slicefs/src/retry.rs` |
| `THROTTLE_WAIT` | 200 ms | `crates/slicefs/src/filesystem.rs` |
| `retry::SLOT_YIELD` (the hand-back of a write, a flush, an fsync and a release) | 10 s | `crates/slicefs/src/retry.rs` |
| `Tuning::slot_stall` (the stall limit of the slot wait; a mount sets it from `mount.stall_limit`) | 60 s (default) | `crates/storage-engine/src/store.rs` |
| `UNMOUNT_LIMIT` (`mount.unmount_limit`; after a stop also the bound of the waits of the final commit, when below the stall limit) | 5 s (default) | `crates/slicefs/src/store_host.rs` |
| `FORCE_LIMIT` (the step after the unmount limit) | 2 s | `crates/slicefs/src/store_host.rs` |
