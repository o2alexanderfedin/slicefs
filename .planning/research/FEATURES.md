# Feature Research

**Domain:** Write-path behavior of a FUSE dedup filesystem under load, contention and a busy backing store (milestone v2.10 "Writes do not fail under load")
**Researched:** 2026-12-23
**Confidence:** MEDIUM overall. Every external claim was read from the primary page (kernel.org, man7.org, opengroup.org, OpenZFS, libfuse, Intel) through the WebFetch summarizer, which the `classify-confidence` seam rates LOW as a provider (`webfetch`, also with `--verified`); `websearch` cross-checked is MEDIUM. Text in quote marks below is only text that the fetch output itself quoted; other lines are paraphrase. Claims that rest on search summaries only are marked (S). Re-read the primary line before a requirement cites it. The SliceFS code reading comes from the issue texts and targeted greps, not a full audit.

**Research gap:** Linux behavior only. How FUSE-T/FSKit on macOS treats a request that the daemon leaves unanswered for a long time was not researched.

## The one-paragraph answer

Every mature system treats "the writer is faster than the store" as a reason to **make the writer sleep**, and sizes the sleep by **how many dirty bytes exist**, not by how many seconds have passed. Linux sleeps the writer in `balance_dirty_pages()` in slices of at most 200 ms until the dirty count falls. ZFS adds a per-transaction delay (at most 100 ms) that grows as dirty data nears `zfs_dirty_data_max`. NFS defaults to `hard`: "NFS requests are retried indefinitely". The mode that gives `EIO` after a timeout (`soft`) is documented as able to cause "silent data corruption". No mainstream filesystem returns an error whose only cause is "the store is busy". POSIX has no such errno for `write`, `close` or `fsync`.

SliceFS today has **six** time-to-error paths in the write path (code read 2026-12-23):

1. `STEP_TRIES = 16` dropped steps, then EIO.
2. `STEP_WAIT_MAX` 120 s step wait, then EIO.
3. `STORE_BUSY_RETRY_MAX` 60 s busy retry, then EIO.
4. The request deadline `REQUEST_MAX` 120 s. It is **live on every request job** (`fuse_callbacks.rs` enters a `RequestScope` for each job). It ends the step wait, the busy retries, the wait for the shared commit gate (`gate_shared_bounded`) and the wait for space in the parked-request queue, all with EIO.
5. `slot_wait` 10 s, then `Busy`.
6. The pool's 200 s no-progress abort (`SUBMIT_WAIT`, `DRAIN_WAIT`). It ends the whole daemon, not one request, and only when nothing moves.

The gate wait (path 4) is a strong candidate for the #170 EIO: one commit held the gate for 45.6 s while four writers waited on it. v2.10 removes the time-to-error paths and keeps the memory bound. The pool abort needs an owner decision (see "Open decisions").

## Evidence base (how mature systems behave)

| System | What happens when writers outpace the store | Failure mode | Source |
|--------|---------------------------------------------|--------------|--------|
| Linux page cache | Above `dirty_background_ratio` background flusher threads start. Above `dirty_ratio` / `dirty_bytes` "a process which is generating disk writes will itself start writing out dirty data". In current kernels the writer is put to sleep in `balance_dirty_pages()`; the source says "Sleep at most 200ms at a time" (`MAX_PAUSE`), and the loop repeats until the dirty count is under the limit. | The function returns `-EAGAIN` only when the caller passes `BDP_ASYNC` (a nonblocking path). A blocking writer gets no error from throttling. | [kernel vm sysctl](https://www.kernel.org/doc/html/latest/admin-guide/sysctl/vm.html), [mm/page-writeback.c](https://raw.githubusercontent.com/torvalds/linux/master/mm/page-writeback.c) |
| Linux, smoothing goal (S) | The IO-less throttling series aims at pauses of about 10-100 ms: no zero-length pauses, none long enough to hurt responsiveness. | n/a | [LWN: IO-less dirty throttling](https://lwn.net/Articles/415838/) (S) |
| OpenZFS | Dirty data is capped by `zfs_dirty_data_max` (default: RAM/10). From `zfs_delay_min_dirty_percent` (default 60) each transaction is delayed by `zfs_delay_scale * (dirty - min) / (max - dirty)`, capped at 100 ms. Delay stays small through about the first three quarters of the range and rises fast near the limit. With another transaction already waiting, the delay is measured from the end of that wait, so it does not depend on the number of writer threads. Adam Leventhal: "As memory filled past a certain point we would start to delay writes proportionally." The old throttle blocked threads for seconds; the new one inserts small, even delays. | Delay. The docs I read describe no error for a busy pool, and I found no text that says a writer is refused at the limit. `ENOSPC` / `EDQUOT` and device errors are general knowledge, not read here. | [Transaction Delay](https://openzfs.github.io/openzfs-docs/Performance%20and%20Tuning/ZFS%20Transaction%20Delay.html), [zfs.4 parameters](https://raw.githubusercontent.com/openzfs/zfs/master/man/man4/zfs.4), [Leventhal, The OpenZFS write throttle](https://ahl.dtrace.org/2014/02/10/the-openzfs-write-throttle/) |
| NFS client | Default (`hard`): "NFS requests are retried indefinitely". `soft`: gives up after the retransmission limit and returns `EIO`; `softerr` returns `ETIMEDOUT`. The page warns "A so-called "soft" timeout can cause silent data corruption in certain cases" and says to use it "only when client responsiveness is more important than data integrity". | `soft` is the only path that turns slowness into `EIO`, and it is opt-in with a warning. | [nfs(5)](https://man7.org/linux/man-pages/man5/nfs.5.html) |
| btrfs (S) | A reservation that cannot be met at once becomes a queued ticket; the writer waits while async flush states (delayed items, delalloc, delayed refs) run. A ticket fails with `ENOSPC` when it cannot be satisfied, or with `EINTR` if the waiter is interrupted. Read only through a search summary: use as an analogy, not as a citation. | `ENOSPC`; `EINTR`. | [fs/btrfs/space-info.c](https://git.zx2c4.com/linux-rng/plain/fs/btrfs/space-info.c) (S) |
| ext4 | Delayed allocation; a write into the page cache goes through the same Linux writeback code. `errors=` (continue, remount-ro, panic) and `data_err=` (ignore, abort) decide what a real data-buffer error does. | Real I/O errors only. | [ext4 admin guide](https://docs.kernel.org/admin-guide/ext4.html) |
| FUSE (kernel side) | `max_background` caps outstanding background requests: "further requests will be blocked until some are completed". `congestion_threshold` makes the kernel delay non-synchronous writeback. A hung daemon is cleared by `umount -f` or by writing the `abort` file in fusectl. **A caller whose request the daemon has already read cannot be killed.** In `request_wait_answer` (`fs/fuse/dev.c`) a signal can end the wait only while the request is not yet in userspace; then the source says "Either request is already in userspace, or it was forced. Wait it out." and uses an uninterruptible `wait_event`. A queued INTERRUPT may be ignored by the daemon, or the daemon may reply to the original request with EINTR (FUSE kernel doc). The optional sysctls `fs.fuse.default_request_timeout` and `max_request_timeout` (default 0, no timeout) abort the whole connection when the daemon does not answer in time. | Blocking, not erroring. But an unanswered request is a **D-state process that `SIGKILL` does not free**. Ways out: the daemon replies (EINTR to an INTERRUPT counts), `umount -f`, the fusectl abort, or the daemon dies. | [FUSE kernel doc](https://www.kernel.org/doc/html/latest/filesystems/fuse/fuse.html), [fs/fuse/dev.c](https://raw.githubusercontent.com/torvalds/linux/master/fs/fuse/dev.c), [fs sysctl](https://docs.kernel.org/admin-guide/sysctl/fs.html) |
| Lock elision (design analogy for #655) | Intel: "Just putting a retry loop around the transaction is not enough", and "there is always a non transactional fallback path to guarantee progress". With a lock as the fallback, taking it aborts the transactions that run in parallel. | n/a | [Intel TSX fallback paths](https://www.intel.com/content/www/us/en/developer/articles/community/tsx-fallback-paths.html) |

## What a POSIX `write`, `close`, `fsync` may return (and what that means for "busy")

| Call | Errnos the standard or Linux names | Is there one for "busy"? | Source |
|------|------------------------------------|--------------------------|--------|
| `write` / `pwrite` | `EAGAIN` (only with `O_NONBLOCK` when the write would wait), `EBADF`, `EFBIG`, `EINTR` ("terminated due to the receipt of a signal, and no data was transferred"), `EIO` (physical I/O error; "may also be returned under implementation-defined conditions"), `ENOSPC`, `ENOBUFS`, `ENXIO`. Linux adds `EDQUOT`. | **No.** A blocking write waits. `EAGAIN` is for nonblocking descriptors. `EBUSY` and `ETIMEDOUT` are not in the list. | [POSIX write](https://pubs.opengroup.org/onlinepubs/9799919799/functions/write.html), [write(2)](https://man7.org/linux/man-pages/man2/write.2.html) |
| `close` | The POSIX list is `EBADF`, `EINPROGRESS`, `EINTR`, `EIO` (and `EINVAL` for `posix_close`). It has no `EAGAIN`. After `EIO` the descriptor is closed. Linux: "Retrying the close() after a failure return is the wrong thing to do." The libfuse `flush` text says use of `flush` to report errors is non-portable "because POSIX does not require [close] to wait for delayed I/O to complete". | **No.** | [POSIX close](https://pubs.opengroup.org/onlinepubs/9799919799/functions/close.html), [close(2)](https://man7.org/linux/man-pages/man2/close.2.html), [libfuse](https://raw.githubusercontent.com/libfuse/libfuse/master/include/fuse_lowlevel.h) |
| `fsync` | `EBADF`, `EINTR`, `EIO`, `ENOSPC`, `EDQUOT`, `EINVAL`, `EROFS`. | **No.** | [fsync(2)](https://man7.org/linux/man-pages/man2/fsync.2.html) |
| Deferred errors | Since Linux 4.13 a write-back error can be reported by a later `write()`, and a later `fsync(2)` always reports it. A successful `write()` does not guarantee that data is on disk. | n/a | [write(2)](https://man7.org/linux/man-pages/man2/write.2.html), [fsync(2)](https://man7.org/linux/man-pages/man2/fsync.2.html) |
| FUSE `release` | "error values are not returned to close() or munmap() which triggered the release". `flush` runs on each `close()`. | An `EIO` from `release` is **invisible to the application**. Its harm is inside the daemon: a handle or a dirty tail that is not finished. The `close()` that can show `EIO` is the one through `flush`. | [libfuse fuse_lowlevel.h](https://raw.githubusercontent.com/libfuse/libfuse/master/include/fuse_lowlevel.h) |
| Atomicity between callers | POSIX 2.9.7: functions that include `read` and `write` "shall be atomic with respect to each other" on file descriptors open to files in the file hierarchy: "each call shall either see all of the specified effects of the other call, or none of them". So the baseline under contention on one file is **serialize and wait**, never fail. (That Linux serializes writers with the inode lock is general knowledge, not read here.) | n/a | [POSIX 2.9.7](https://pubs.opengroup.org/onlinepubs/9799919799/functions/V2_chap02.html) |

**Conclusion on errno.** For contention or a busy store there is no legitimate errno on `write`, `close`/`release` or `fsync`. Anything SliceFS returns for "busy" (`EIO` today, `EAGAIN` or `EBUSY` as a tempting swap) is a lie to the application. The honest choices are: wait, or fail with an errno that names a real cause.

## Facts about SliceFS that shape the requirements (from the repo)

- `vendor/fuser/src/request.rs:147` has `// TODO: handle FUSE_INTERRUPT`. **SliceFS ignores INTERRUPT.** A write that waits in the daemon is therefore a D-state process that a signal does not free (see the FUSE row above). Today's 120 s and 60 s limits are what frees it. Removing them without a replacement turns a busy store into an unkillable application.
- `request.rs` documents `REQUEST_MAX`: the one deadline of a request job, counted once, so that the sum of all its waits has a known bound (130.2 s with one slot wait and the throttle wait). `pool.rs` sets `SUBMIT_WAIT` and `DRAIN_WAIT` (200 s) above that sum. **If `REQUEST_MAX` goes, the margin proof in `pool.rs` goes with it** and the pool watchdog needs a new rule.
- The pool abort is progress-based, not time-based: "A slow daemon that still moves does not abort." Progress is a job that ends, a store put or read on a worker, a step wait that saw the step move, or a `flush_wal` in flight. A wait on a stopped disk has none of these, so the daemon aborts after 200 s; the write log replays at the next mount, and the application then sees `ENOTCONN`.
- `retry.rs` (`retry_or_park`) already parks write, flush and fsync requests under a byte bound (`QUEUE_BYTES`), tries again on one retry thread, and keeps per-inode order. #422 asks to reuse it for release; replay runs before the request threads start, so it cannot use the park.
- The `docs/user/limits.md` "Known issues" entry for #170 states the current promise: wait and try again up to 60 s, then `EIO`.

## Feature Landscape

### Table Stakes (users expect these; a missing one is a bug)

| Feature | Why expected | Complexity | Notes |
|---------|--------------|------------|-------|
| T1. A blocking `write` waits, never fails, when the only cause is contention or a busy store | Linux, ZFS and NFS `hard` do it. POSIX has no errno for it. | MEDIUM | Covers #170, #655, #422 (write path), #734. The wait has a bound on **bytes** (dirty budget, parked bytes, slot count), not on seconds. |
| T2. Contention on one file never drops a write: optimistic step, then a pessimistic fallback that always finishes | The lock-elision rule: speculation needs a guaranteed non-speculative path. POSIX makes calls on one file atomic with respect to each other. | MEDIUM | #655. After K dropped steps the write takes the step with the cell held (or as the only step that may publish). `STEP_TRIES` and `STEP_WAIT_MAX` EIO paths go away. `setattr size` and the stream step share the same code and need the same fallback. |
| T3. `flush`/`close`, `release`, `fsync`, write-log replay and commit treat a busy store as "wait and try again" | `close` has no `EAGAIN`; a `release` error is not shown to the app but leaves work undone; replay and commit are internal and must finish. | MEDIUM | #422. Reuse `retry_or_park` for `release`. `release` and `releasedir` have no request deadline (PR #408) so that they always free their handle; keep that. Replay needs a plain wait loop that ends on an event. |
| T4. Memory stays bounded while waiting | The point of throttling. Linux and ZFS cap dirty data; FUSE caps background requests. | LOW (exists) | Keep `--dirty-budget` (64M), `--dirty-limit`, the parked-request bound, the upload slot count. A waiting writer holds no extra copy. When the parked bound is full the next request **waits for space**; today that wait ends at `REQUEST_MAX` with EIO, and that must change. |
| T5. The writer sleeps smoothly, not in one long stall | One 45.6 s commit that blocks four writers is the anti-pattern (#170). | MEDIUM | Throttle by dirty bytes before the writer takes any lock (v2.2 design). Find why the commit holds the gate so long (cause, not timeout); the v2.2 rule "release the gate before any wait" (spike S5) is the place to look first. |
| T6. A wait ends on the event it waits for (a slot frees, an upload ends, a step ends, the gate opens) and uses the injected `Clock` | No fixed sleeps in tests (project rule). | MEDIUM | #734: a put of a many-object pack waits for an upload to end, as a large pack already does with background uploads. Uploads end with Ok or an error, so the wait ends. |
| T7. A real error still reaches the caller with an honest errno | A store that returns a real error must not be retried as "busy" forever. | LOW | Waiting is for "busy". An upload that **ends with an error** is not busy. What happens to a failed pack (re-upload, as the large-pack wait does now, or return the error) is one decision per code path; each path must be tested (acceptance 10, 12). |
| T8. The operator can see a wait | A wait without a time bound must not be a silent hang. | LOW | One log line when a request starts to wait and one at each long interval (rate-limited). Counters in stats for waits, dropped steps, fallbacks, parked requests (#655 asks for the first two). |
| T9. `docs/user/limits.md` states exactly when a write can still fail and with which errno | #170 and #422 ask for it. | LOW | See "What limits.md must say". |
| T10. An operator has a way to end a wait that works while the daemon is stuck | `SIGKILL` of the application does **not** end a request that the daemon already read (kernel `dev.c`). NFS `hard` mounts came with the same problem and an escape. | LOW-MEDIUM | The escapes that exist now: `umount -f`, the fusectl `abort` file, a stop signal to the daemon (the drain ends; at most `DRAIN_WAIT` with no progress). Document them. Whether SliceFS also honors INTERRUPT (see D3) is an owner call. |

### Differentiators (valuable, not required for the milestone)

| Feature | Value Proposition | Complexity | Notes |
|---------|-------------------|------------|-------|
| D1. Graded delay as dirty data nears the budget (ZFS curve) instead of a hard wait at the budget | Smoother latency; fewer stalls when 4 writers meet the budget together. | MEDIUM | Only if the S7 run shows burst stalls after T1-T3. Defer otherwise ("no work before needed"). |
| D2. Per-store pressure metric (slots in use, bytes parked, longest current wait) in `slicefs report` | An operator sees "waiting on the store" at once. | LOW | Builds on T8 counters. |
| D3. Honor FUSE INTERRUPT: reply `EINTR` to a waiting request when no data was transferred | Makes a long wait killable. Matches POSIX (`EINTR` only when no data was transferred) and the btrfs ticket model. | MEDIUM | The vendored `fuser` has a TODO for it, so this is a change in `vendor/fuser` plus every wait loop. Recommended if the owner picks "no time bound": it replaces what REQUEST_MAX does today (freeing a stuck caller) with an event the user causes. |

### Anti-Features (commonly requested, problematic)

| Anti-Feature | Why requested | Why problematic | Alternative |
|--------------|---------------|-----------------|-------------|
| A1. Raise `slot_wait`, `STEP_WAIT_MAX`, `STORE_BUSY_RETRY_MAX`, `REQUEST_MAX`, `STEP_TRIES` or the pool limits | Quick: the run passes. | A longer timeout moves the cliff; it is `soft` NFS with a bigger number. Breaks the owner rule "cure causes, no longer timeouts". | Remove the time-to-error path; keep the memory bound. |
| A2. Retry loops with no bound on memory or no progress accounting | "Just retry until it works." | Intel: "Just putting a retry loop around the transaction is not enough". An unbounded loop with a payload copy per retry grows memory. | A bounded queue (parked bytes, slots) plus an event-driven wake. Retry only the step, never a copy of the whole request. |
| A3. Unbounded dirty memory ("accept the write, flush later") | Writers never wait. | Violates "no whole file in RAM", the per-file memory bound, and the 320 MiB S7 cap. #170 saw 124 MiB dirty over a 64 MiB budget. | Throttle at the budget (T4). Treat any dirty total above the budget as a bug. |
| A4. Return `EAGAIN`, `EBUSY`, `ETIMEDOUT` or `ENOSPC` for "busy" on a blocking descriptor | Looks more honest than `EIO`. | POSIX and Linux define none of these for busy on a blocking `write`/`close`/`fsync`. `close` has no `EAGAIN`. Programs do not retry them. `ENOSPC` makes a user think a disk is full. | Wait. |
| A5. Swallow the error: report success for a write whose store step failed | Hides EIO in the report. | Silent data loss. | Fail with a real errno; the write log keeps what was acknowledged. |
| A6. A global lock around every write "to be safe" | Ends contention bugs. | Throws away the v2.2 fine-grained lock work and the multi-worker scaling. | Pessimistic fallback only after K dropped steps, only for that file. |
| A7. Fix a symptom in the test (longer watchdog, real `sleep`, more retries in the test) | Green CI. | Hides the cause; breaks the virtual-time rule (#390, `scripts/time-inventory.sh --gate`). | Each fix has a test on the manual clock that fails before the fix. |
| A8. Turn on `fs.fuse.default_request_timeout` as the replacement for the in-daemon limits | One kernel knob. | It aborts the whole connection (all mounts of the store process) for one slow request. | Keep waits in the daemon; leave the sysctl to the operator. |

## What may still fail (and with which errno)

| Condition | errno | Legitimate? | Notes |
|-----------|-------|-------------|-------|
| The store returns a real I/O error (disk error, S3 error after the backend's own retry) | `EIO` | Yes | The error ends an upload or a step. It is not "busy". |
| Disk or bucket full | `ENOSPC` | Yes | Only when the backend reports it. Never for contention. |
| Quota exhausted (backend or host file system) | `EDQUOT` | Yes | SliceFS has no quota of its own; pass the backend value through. |
| File past 1 TiB | `EFBIG` | Yes (exists) | Already in limits.md. |
| Read-only mount; a non-UTF-8 new name | `EROFS`; `EINVAL` | Yes (exist) | Unchanged. |
| Daemon stopped or aborted (the pool watchdog, a panic, `kill -9`) | `ENOTCONN` (from the kernel) | Yes | Already in limits.md. Not a contention result. The write log replays at the next mount. |
| Operator abort (`umount -f`, fusectl abort) | `ENOTCONN` or `EIO` from the kernel | Yes | The operator chose it. |
| A signal during a wait | `EINTR`, only with D3 and only if no data was transferred | Conditional | Today SliceFS ignores INTERRUPT, so this cannot happen. |
| Stop signal while requests wait | `ENOTCONN` or the shutdown error after the drain | Yes, narrow | The drain ends when requests finish or after `DRAIN_WAIT` with no progress. The per-request `REQUEST_MAX` is **not** shutdown-only: it is live in normal operation, and it is one of the paths to remove. |
| Write log cannot be replayed: a record is corrupt or does not apply | Mount error with the record named | Yes (exists) | A busy store at replay must wait, not stop the replay with `bad("write")` / `bad("release")`. |
| Store busy for any time | none | **No** | Wait. |
| 16 dropped steps in a row; a step in flight that makes progress for more than 120 s; a commit that holds the gate for more than 120 s | none | **No** | The fallback finishes the write; the gate wait ends when the gate opens. |

## Testable acceptance behaviors

All tests run on the manual clock or on events. No test waits real time. Each fails on today's code, then passes after its fix. Names are suggestions.

### #655 contention (pessimistic fallback)

1. **Fallback after drops.** A hook drops every optimistic step of one write until the fallback starts. Assert: the write returns the full byte count, the stats show `steps_dropped = K` and `fallbacks = 1`, and the file content equals the expected bytes. Today: EIO after `STEP_TRIES = 16`. Run K at 15, 16, 17 and 1000 to prove there is no count limit left.
2. **Waiting writer behind a live step.** A step in flight advances its progress counter on each slice of the manual clock. Move the clock past `STEP_WAIT_MAX` (and past 10 times that). Assert: the waiting writer is still waiting, then succeeds when the step ends. Today: EIO at 120 s.
3. **Truncate versus writers.** One thread truncates in a loop while N threads write the same file (stress harness with model check). Assert: no write and no `setattr size` returns EIO; the final bytes match some serial order.
4. **Injectability.** The strategy is a trait chosen in `App`/`Config`; a counting fake and the plain (today's) implementation both run the same test (#655 owner rule).
5. **Fallback does not serialize other files.** While file A runs its fallback, a write to file B finishes without waiting for A (guards A6).

### #422 release, replay, commit

6. **Release under a busy store.** All upload slots held by gated uploads; a file with a dirty tail is closed. Assert: `release` frees its handle at once, the tail is parked or kept in the write log, no data is dropped, and when the gate opens the tail reaches the store. Move the manual clock past 60 s and past `REQUEST_MAX` first: still no failure and no EIO log line.
7. **Replay under a busy store.** Make a write log with `Write`, `Release` and `Flush` records. Mount with the store gated busy for longer than 60 s of virtual time. Assert: replay finishes after the gate opens, with the same tree as a replay on a free store. Today: `bad("write")` or `bad("release")` stops it.
8. **Commit under a busy store.** Both the timer commit (`commit_timer.rs`) and `root commit` through `ctl.rs`. Assert: the commit waits, then makes the commit; an acknowledged `root commit` is still an ancestor-or-equal of the branch head (the crash-oracle rule from v2.4). No failed commit-timer round.
9. **Release stays free.** With a busy store and a passed request deadline, `release` and `releasedir` still end (PR #408 property). The retry thread can hold the work; a FUSE worker thread cannot be held.
10. **A real error is not retried as busy.** A gated upload ends with a real store error. Assert: the busy-retry loop does not run for it, and the error reaches the caller through the path that the code path defines (acceptance 12). Prevents "retry forever on any error".

### #734 pack of many objects

11. **Slot wait ends on an upload.** `seals_in_flight = 2`, all slots held by gated uploads, `pack_objects` small. A put of a many-object pack waits; move the clock to 10 s, 100 s, 1 h of virtual time; the put is still waiting and returns no `Busy`. Open one gate; the put returns Ok. The existing tests `a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy` and `a_large_put_gives_busy_after_slot_wait` (`crates/storage-engine/tests/seal.rs`) encode the old rule and must be rewritten, not deleted.
12. **A failed upload and the slot.** One gated upload ends with a store error. The requirement picks one rule, as the large-pack path does (the wait uploads a failed pack again), and the test asserts exactly that rule: the slot is freed, the put either completes after the re-upload or returns the error, and no put returns `Busy`.
13. **Memory bound.** While many putting threads wait, packs in flight never exceed `seals_in_flight`, and held bytes never exceed the pack limit times the slot count. Assert on `slot_waits()` and a peak gauge.
14. **Many threads.** 16 threads put through one `ChunkStore` with all slots held; none returns `Busy` at any virtual time; after release all finish and the store has every object.

### #170 load (the run that started it)

15. **Cause found, in a test.** Replace the unconfirmed guess with the proven source of each EIO and each flusher error. For each, one test on the manual clock that reproduces it. The 45.6 s commit gets a named cause (which wait, which lock, which log sync), and a test that bounds the **work** (calls, bytes), not the seconds.
16. **Gate wait.** A commit holds the gate; N writers wait on `gate_shared_bounded`; move the clock past `REQUEST_MAX`. Assert: no writer gets EIO; all finish after the commit. (This is the likeliest EIO of the S7 run; if the investigation shows otherwise, say which path it was.)
17. **Parked-queue space wait.** Fill the parked-request bound with gated requests; the next request waits for space past `REQUEST_MAX` and then succeeds when space frees.
18. **Dirty bound under 4 writers.** With the flusher on, 4 writers, a gated store: peak dirty bytes never exceed `--dirty-budget`. Today: 124 MiB against 64 MiB in the S7 run.
19. **No EIO, no "did not end in time" under a slow disk.** The Linux Docker S7 run (4 x 2 GiB) with `io.max` at 40 MB/s, then the slow-disk check that #170 still lists as open. Pass rule from the issue: no write and no `fsync` returns EIO, and the daemon log has no "did not end in time" line. A real slow disk (HDD, network disk, busy shared disk) is the open evidence; if only the `io.max` run is done, say so in the close comment.
20. **Fairness.** Four writers on one store: no writer waits more than X times the median of the others (choose X from the S7 data).

### Cross-cutting

21. **Mapping gate.** No `EIO` is produced from the busy mark, `STEP_TRIES`, `STEP_WAIT_MAX`, `REQUEST_MAX` or `Error::Busy` in the write path. A test asserts that every mapping from `Busy` and the busy mark goes to "wait", and only a real error goes to `EIO`.
22. **Pool watchdog.** A wait that only sleeps does not tick `Progress`; a wait that sees a step move does. With a stopped store (no progress) the watchdog aborts after its limit and the write log replays at the next mount (existing behavior, kept by the owner decision below); with a slow store that moves, no abort at any virtual time. Test both on the manual clock.
23. **Time-inventory gate** (`scripts/time-inventory.sh --gate`) stays green: no fixed real wait in the new tests.
24. **Observability.** Counters for steps dropped, fallbacks, parked requests, busy retries, slot waits, and a rate-limited log line while a request waits; a test reads them.
25. **Shutdown during a wait.** A stop signal while a write waits on a gated store: the drain ends, the final commit runs where it can, and the process exits.

## What `docs/user/limits.md` must say

The "Known issues" entry for #170 changes from "wait up to 60 s, then `EIO`" to a promise. Content, in plain STE (the owner rule is that every docs page goes through `af:plain`):

- **A busy store makes a request wait. It does not fail it.** This covers `write`, `close` (`flush`), `release`, `fsync`, replay at mount and commit. The wait has no time limit. Memory stays bounded: `--dirty-budget`, the parked-request bound, and the upload slot count.
- **How you see a wait:** the daemon log has one line when a request starts to wait and a line at each long interval; the counters are in the stats (names fixed by the plan).
- **How you stop a wait.** `SIGKILL` of the application does **not** end a request that the daemon has already read (kernel behavior, not a SliceFS choice). Use `slicefs unmount` (or the stop signal to the daemon), `umount -f`, or the fusectl `abort` file. If the owner picks D3, a signal also ends a wait with `EINTR`.
- **A table of what can still fail:** `EIO` (the store returned a real error; the daemon log names it), `ENOSPC`, `EDQUOT` (the store is full or over its quota), `EFBIG` (1 TiB), `EROFS`, `EINVAL` (new name not UTF-8), `ENOTCONN` (the daemon stopped or its watchdog aborted it). State that **no errno means "busy"**.
- **A disk that stops:** a request waits as long as the disk does not answer. The mount can look hung. If the daemon makes no progress for the watchdog limit it aborts, and the write log replays at the next mount (if the owner keeps the watchdog; see below). A backend with its own I/O timeout (the S3 client) gives a real error, `EIO`.
- **After a failure:** what is safe. A write that returned success is in the write log; `fsync` makes it durable on the host disk (as in "What fsync promises"). An `EIO` from `fsync` says that data may be missing; re-run the work.
- Remove the sentences that put a 60 s limit on retries and the 10 s slot wait. Keep the no-data-loss line for release and commit, change its cause ("the work waits", not "the file stays in memory after a failure").
- Name the dirty-data bound with the real figure after #170 is fixed (peak dirty against the budget, measured).

## Feature Dependencies

```
T4 bounded memory  <──required by──  T1 wait instead of fail
T6 event-driven wait  ──enables──>  T1, #734 fix
T2 pessimistic fallback (#655)  ──independent of──  T3 busy-store retries (#422)
T3 release/replay/commit wait  ──reuses──>  retry_or_park (write/flush/fsync)
T7 real errors still fail  ──must hold with──>  T1, T3 (guard against retry-forever)
REQUEST_MAX removal  ──forces──>  new pool watchdog rule (pool.rs margin proof) and T10/D3 decision
T8 observability  ──required by──>  T9 docs
#170 cause hunt  ──informs──>  all (the S7 EIO may come from the gate wait, #655, #422 or #734)
```

### Dependency Notes

- **#170 first, as an investigation.** The issue says the cause is unconfirmed; PR #278 fixed the Docker 40 MB/s case (background write-log sync). The seed `1795492903707110156` run and the slow-disk check are still open. Re-run with debug lines kept before the other fixes: the gate wait ending at `REQUEST_MAX` fits "one 45.6 s commit plus EIO".
- **`REQUEST_MAX` is the pivot.** It covers four of the six paths and underpins the pool-watchdog margin. Decide its fate once (open decision 1), then #655, #422 and the gate wait follow from it.
- **#734 and #422 share a wait rule:** a slot wait ends on an upload event, never on a clock. Do the storage-engine rule (#734) before the mount rule (#422).
- **#655 is independent** (a lock-protocol change in `filesystem.rs`) and can run in parallel with #734. `setattr size` shares the code; same plan.
- **Docs last:** limits.md can state the final behavior only after counters and log lines exist.

## MVP Definition

### Launch With (v2.10)

- [ ] #170: cause of each EIO and each flusher error found (gate wait first suspect); the 45.6 s commit explained; dirty-bound test; slow-disk check done or its gap written in the close comment.
- [ ] #655: pessimistic fallback for write, `setattr size` and stream steps; no `STEP_TRIES` or `STEP_WAIT_MAX` EIO; stats counters; strategy trait injected through `App`.
- [ ] #422: `release` (parked, no handle leak), replay and commit wait on a busy store; real errors still fail.
- [ ] #734: a put of a many-object pack waits for an upload event; slot bound kept; the old tests rewritten.
- [ ] Owner decision on `REQUEST_MAX`, the pool watchdog and INTERRUPT (below), implemented.
- [ ] `docs/user/limits.md` rewritten as above, through `af:plain`.
- [ ] Mapping gate and observability (acceptance 21, 24).

### Add After Validation (v2.10.x)

- [ ] D1 graded delay curve, only if a measured stall remains.
- [ ] D2 pressure metric in `slicefs report`.

### Future Consideration

- [ ] D3 INTERRUPT support, if the owner does not take it into v2.10.
- [ ] A "busy store" fault in the crash suite (#779 part 2).
- [ ] macOS (FUSE-T/FSKit) behavior for a long-unanswered request.

## Feature Prioritization Matrix

| Feature | User Value | Implementation Cost | Priority |
|---------|------------|---------------------|----------|
| T2 pessimistic fallback (#655) | HIGH | MEDIUM | P1 |
| T3 release/replay/commit wait (#422) | HIGH | MEDIUM | P1 |
| T6 slot wait on event (#734) | HIGH | LOW-MEDIUM | P1 |
| #170 cause hunt, gate wait, dirty bound | HIGH | MEDIUM | P1 |
| T8 observability | MEDIUM | LOW | P1 (docs depend on it) |
| T9 limits.md | MEDIUM | LOW | P1 |
| T10 documented operator escapes | MEDIUM | LOW | P1 |
| D3 INTERRUPT support | MEDIUM | MEDIUM | P2 (owner call) |
| D1 graded delay | LOW-MEDIUM | MEDIUM | P3 |
| D2 pressure metric | LOW | LOW | P3 |

## Open decisions for the requirements step (owner calls, flagged)

1. **What replaces `REQUEST_MAX` and the 60 s limit, and what happens when nothing moves.** Two texts disagree: #422 asks for a wait "with a time limit", while PROJECT.md (v2.10 goal) says "with a bound on memory, not on time". Recommendation: follow PROJECT.md. Then three facts decide the design: (a) with no limit, a stuck store gives an unkillable application, because the kernel waits out a request that the daemon read and SliceFS ignores INTERRUPT; (b) the pool watchdog (`SUBMIT_WAIT`/`DRAIN_WAIT`, 200 s) is progress-based, so it is the existing fail-stop for a store that stops (the daemon aborts, the log replays, the app sees `ENOTCONN`); (c) the margin proof of the watchdog depends on `REQUEST_MAX`. Recommendation: keep the watchdog as the only time-based end, make it progress-only (a wait that merely sleeps does not tick), document `ENOTCONN`, and take D3 so that a user can end a wait. The alternative, wait with no watchdog at all, makes a stopped disk a permanent hang; the alternative of keeping `REQUEST_MAX` as `EIO` is the `soft` mount again.
2. **`O_NONBLOCK` callers.** A nonblocking descriptor may legitimately get `EAGAIN` when a write would wait. FUSE writes to regular files go through the kernel; verify with a test whether the daemon ever sees this before writing anything.
3. **What does `release` owe?** The kernel ignores its error and `close` does not wait for it. The user-visible `close()` `EIO` comes from `flush` (fixed in PR #411). #422's concern that an application "thinks its data is lost" is about `flush`. The requirement should say: `release` frees its handle and hands its dirty tail to the retry path with no loss. Confirm in the code before planning.
4. **Parked bytes at the bound.** Check that the next request waits for space (no deadline) and does not fail; today it ends at the request deadline.

## Competitor / reference feature analysis

| Feature | Linux page cache | OpenZFS | NFS client | Our approach |
|---------|------------------|---------|------------|--------------|
| Slowness policy | Sleep the writer in slices of at most 200 ms until the dirty count falls | Delay each transaction (at most 100 ms), growing with dirty data | `hard`: retry without end (default); `soft`: `EIO` with a corruption warning | Wait, hard-style. No `soft` mode. |
| Bound | Dirty bytes | `zfs_dirty_data_max` | None by default | Dirty budget, parked bytes, upload slots |
| Busy errno | None | None found | `EIO` (soft) / `ETIMEDOUT` (softerr), opt-in | None |
| Operator escape | Kill the process | not researched | not researched | `umount -f`, fusectl abort, stop signal; D3 for signals |
| Contention on one file | not researched in this pass | not researched | not researched | Optimistic step, pessimistic fallback after K drops |

## Sources

- Linux kernel, `vm` sysctl: https://www.kernel.org/doc/html/latest/admin-guide/sysctl/vm.html
- Linux kernel, `mm/page-writeback.c` (`MAX_PAUSE`, `BDP_ASYNC` returns `-EAGAIN`): https://raw.githubusercontent.com/torvalds/linux/master/mm/page-writeback.c
- LWN, IO-less dirty throttling (S): https://lwn.net/Articles/415838/
- Linux kernel, FUSE: https://www.kernel.org/doc/html/latest/filesystems/fuse/fuse.html
- Linux kernel, `fs/fuse/dev.c` (`request_wait_answer`): https://raw.githubusercontent.com/torvalds/linux/master/fs/fuse/dev.c
- Linux kernel, `fs` sysctl (`fuse` request timeouts): https://docs.kernel.org/admin-guide/sysctl/fs.html
- libfuse `fuse_lowlevel.h` (`release`, `flush`): https://raw.githubusercontent.com/libfuse/libfuse/master/include/fuse_lowlevel.h
- OpenZFS transaction delay: https://openzfs.github.io/openzfs-docs/Performance%20and%20Tuning/ZFS%20Transaction%20Delay.html
- OpenZFS `zfs.4`: https://raw.githubusercontent.com/openzfs/zfs/master/man/man4/zfs.4
- Leventhal, "The OpenZFS write throttle": https://ahl.dtrace.org/2014/02/10/the-openzfs-write-throttle/
- nfs(5): https://man7.org/linux/man-pages/man5/nfs.5.html
- POSIX `write`, `close`, 2.9.7: https://pubs.opengroup.org/onlinepubs/9799919799/functions/write.html, https://pubs.opengroup.org/onlinepubs/9799919799/functions/close.html, https://pubs.opengroup.org/onlinepubs/9799919799/functions/V2_chap02.html
- Linux man pages: https://man7.org/linux/man-pages/man2/write.2.html, https://man7.org/linux/man-pages/man2/close.2.html, https://man7.org/linux/man-pages/man2/fsync.2.html
- ext4 admin guide: https://docs.kernel.org/admin-guide/ext4.html
- btrfs `space-info.c` (S): https://git.zx2c4.com/linux-rng/plain/fs/btrfs/space-info.c
- Intel, TSX fallback paths: https://www.intel.com/content/www/us/en/developer/articles/community/tsx-fallback-paths.html
- Project: issues #170, #655, #422, #734 (`gh issue view`); `docs/user/limits.md`; `crates/slicefs/src/filesystem.rs` (`STEP_TRIES`, `STEP_WAIT_MAX`, `STORE_BUSY_RETRY_MAX`, `gate_shared_bounded`), `crates/slicefs/src/request.rs` (`REQUEST_MAX`), `crates/slicefs/src/pool.rs` (`SUBMIT_WAIT`, `DRAIN_WAIT`), `crates/slicefs/src/retry.rs` (`retry_or_park`), `crates/slicefs/src/fuse_callbacks.rs` (`RequestScope::enter`), `vendor/fuser/src/request.rs:147` (INTERRUPT TODO), `crates/storage-engine/src/writer.rs` (`slot_wait`), `crates/storage-engine/tests/seal.rs`.

---
*Feature research for: SliceFS write path under load (v2.10)*
*Researched: 2026-12-23*
