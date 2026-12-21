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
  step wait that saw the step move, or a write-log sync in flight. When
  nothing moves for 200 s (`SUBMIT_WAIT`), the daemon aborts: the workers
  are stuck. After a wait of 10 s, the reader prints one line of warning.
- At unmount the pool runs every queued job and joins the workers. The
  same rule applies: the daemon aborts only after 200 s with no progress
  (`DRAIN_WAIT`).

## The deadline of a request

Each request job runs in one `RequestScope` with one deadline: 120 s after
the job starts (`REQUEST_MAX` in `request.rs`). The time in the queue does
not count. The deadline is a time on the clock of the mount (see
[clocks.md](clocks.md)).

These waits read the deadline. At the deadline, each one ends the request
with `EIO`:

- the wait for the commit gate (`gate_shared_bounded`);
- the wait for a step of a file that another thread runs now
  (`CellGuard::wait_step`). Each slice of that wait is 15 s at most, and
  the wait goes on only while the step makes progress;
- the retries after a busy store;
- the wait of a parked request for room in the retry park.

The clock starts one time for each request. A second wait in the same
request does not start it again. Thus the sum of all waits of one request
has a known bound: 120 s, plus one store wait of 10 s (`Tuning::slot_wait`),
plus the throttle wait of 0.2 s, that is 130.2 s, plus store work and
write-log syncs, which count as progress. The 200 s limits of the pool stay
above this sum.

`release` and `releasedir` have no deadline
(`request::without_deadline`). The kernel does not make the process wait
for them, and a release that stops at the deadline would leave the handle
and its write state open.

Code that runs with no scope (the flusher, the commit timer, the tests) has
no deadline.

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

## The retry park

A write, a flush or an fsync can meet a busy store: a slow pack seal or a
slow sync, where a store wait of 10 s (`Tuning::slot_wait`) ends with a busy
error. Such a request is not an error yet, and it is tried again. The retry
does not run on the request thread. With `--workers 1` (the default on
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
   thread sends the reply. After a busy attempt past the deadline of the
   request, or past 60 s from the first attempt (`STORE_BUSY_RETRY_MAX`),
   the item ends with `EIO`.

Rules of the park:

- **Order.** Each inode has one queue, first in first out. Only the head
  item of a queue runs. A new request to an inode that has parked items
  waits behind them: it makes its first attempt on the retry thread.
- **Memory.** The payload bytes of the parked items are at most 8 MiB
  (`QUEUE_BYTES`), the same bound as the queue of the pool. A write over the
  bound waits for room until its deadline, then fails with `EIO`. A flush
  or an fsync has no payload and is always admitted.
- **fsync.** The flush part of an fsync can be parked. The sync of the write
  log then runs on the thread that finished the flush.
- **Unmount.** After the drain of the pool, `close_and_drain` runs each
  item until it is done or gives up, then joins the retry thread. The daemon
  aborts only after 200 s with no progress (`DRAIN_WAIT`).
- **Limit.** The first attempt still runs on the request thread, so it can
  wait one store wait of 10 s before it is parked.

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
| `REQUEST_MAX` | 120 s | `crates/slicefs/src/request.rs` |
| `SUBMIT_WAIT`, `DRAIN_WAIT` | 200 s | `crates/slicefs/src/pool.rs` |
| `DEFAULT_WORKERS_MAX` | 8 | `crates/slicefs/src/pool.rs` |
| `WORKERS_LIMIT` | 65,536 | `crates/slicefs/src/pool.rs` |
| `QUEUE_BYTES` | 8 MiB | `crates/slicefs/src/pool.rs` |
| `PAUSE_MIN`, `PAUSE_MAX` | 50 ms, 1 s | `crates/slicefs/src/retry.rs` |
| `STORE_BUSY_RETRY_MAX` | 60 s | `crates/slicefs/src/filesystem.rs` |
| step wait slice, step wait max | 15 s, 120 s | `STEP_WAIT`, `STEP_WAIT_MAX` in `crates/slicefs/src/filesystem.rs` |
| `THROTTLE_WAIT` | 200 ms | `crates/slicefs/src/filesystem.rs` |
| `Tuning::slot_wait` | 10 s | `crates/storage-engine/src/store.rs` |
