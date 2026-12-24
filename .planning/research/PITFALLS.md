# Pitfalls Research

**Domain:** SliceFS v2.10 "Writes do not fail under load": replace real-time limits that end in EIO or `Busy` with waits that are bounded in memory (not in time), in a Rust FUSE dedup daemon with a commit gate, per-file cell locks, a write log and a writer lease.
**Researched:** 2026-12-22
**Confidence:** HIGH for items read from the code (paths are repo-relative, line numbers are of `develop` at `78f5d227`). MEDIUM where a conclusion follows from the code but was not run. LOW where marked. Nothing here was run: no build, no test and no Docker run was done for this research.

## Scope

Issues: #170 (S7 EIO and a 45.6 s commit), #655 (write step has no pessimistic fallback), #422 (release, replay and commit do not wait on a busy store), #734 (a put of a pack of many objects gives `Busy` after 10 s).

There is no v2.10 ROADMAP yet. Phases are named by topic. Proposed order (reason: each later topic relies on what the earlier one changes):

- **P-Repro**: counters per EIO site, the virtual-time slow-disk rig, the #170 close-out run.
- **P-Engine**: #734, the engine put wait, and the progress signal that the waits above it need.
- **P-Step**: #655, the fallback of the write step, and the `wait_step` limits.
- **P-Release-Replay-Commit**: #422, release, replay, commit.
- **P-Close**: docs (`docs/user/limits.md`), the gates, the last by-hand run.

## The central finding: the limits are stacked, and each is justified by the one below it

Today every limit above the engine is sized on the claim "every store wait ends within 10 s". Removing the 10 s limit (#734) breaks the claim, and the limits above it then fire for the wrong reason. This is the cause of most pitfalls below.

| Limit | Where | What it assumes |
|---|---|---|
| `Tuning::slot_wait` 10 s -> `Busy` | `crates/storage-engine/src/store.rs:429`, `writer.rs:1860-1863` | nothing: it is the bottom |
| `STEP_WAIT` 15 s: a waiter gives EIO after a slice in which the step made no progress | `crates/slicefs/src/filesystem.rs:278-284`, `:741` | a holder that is slow but alive moves its progress count, because "every store wait ends within 10 s" (`filesystem.rs:707-710`, `crates/chunk-store/src/lib.rs:107`) |
| `STEP_WAIT_MAX` 120 s, `REQUEST_MAX` 120 s | `filesystem.rs:284`, `request.rs` | independent clocks that end a request with EIO |
| `STORE_BUSY_RETRY_MAX` 60 s | `filesystem.rs:297`, `handlers.rs:598-630` | a `Busy` comes back from the engine, so the retry can release the commit gate between tries |
| `SUBMIT_WAIT` / `DRAIN_WAIT` 200 s: abort the daemon after no progress | `crates/slicefs/src/pool.rs:47-52` | one request ends within 120 + 10 + 0.2 s (`pool.rs:40-47`) |
| The park (`slicefs-retry-0`) | `crates/slicefs/src/retry.rs:36-38` | the first attempt returns `Busy` within one `slot_wait`, so the request thread is freed |

The progress count of a step only moves when a put or read ends, or when a store wait ends (`crates/chunk-store/src/lib.rs:127`, `engine.rs:557,692,709`). Only an upload end wakes a slot waiter (`writer.rs:453`, `:3075`).

## Critical Pitfalls

### Pitfall 1: An unbounded engine wait (#734) makes the layers above it fail for the wrong reason

**What goes wrong:** After #734 a put waits until an upload ends. A writer that waits on the step token (`wait_step`) sees a slice with no progress after 15 s and returns EIO (`filesystem.rs:741`). The holder is not stuck: it waits for a slot. The `STORE_BUSY` park never gets a `Busy` to park on, so the first attempt keeps the request thread (with `--workers 1`, the FUSE reader thread) for the whole wait. At 200 s with no tick the pool aborts the daemon (`pool.rs:47`, `fuse_callbacks.rs:343-364`). So the fix for "EIO from a 10 s limit" turns into "EIO from a 15 s limit" or an abort.

**Why it happens:** The upper limits were sized on the lower one. The note `resolved/file-writers-slot-busy.md` already records the blind spot ("the mount path with large chunks now waits in the engine, holding the write attempt's locks, in place of the #170 Busy retry"). Phase 57 (#709) removed the limit only for large one-entry packs with background uploads, and it did not touch the mount.

**How to avoid:**
- Decide first what the engine wait reports upward. Recommended: the wait calls `note_progress` on each wake (each upload end, and each condvar slice that sees an upload make progress), so `STEP_WAIT`, the pool watch and `DRAIN_WAIT` see a live holder. Without this, do not remove `slot_wait`.
- Make "no progress" mean "no upload ended and no byte moved", not "no store call returned".
- Add a stuck-store signal that is not a timeout: one stats line "waiting for an upload slot for N s, uploads in flight M, oldest upload age" so an operator sees a hung disk (see Pitfall 11).
- Keep the 200 s abort as a no-progress watchdog only. Do not raise it.

**Warning signs:** a test that holds `MemShared::hold_writes` and a second writer that gets EIO at about `STEP_WAIT` of virtual time; `[pool] worker(s) still busy` lines; a mount with `--workers 1` that answers nothing during a slow seal.

**Phase to address:** P-Engine (decide the progress contract), checked again in P-Step.

---

### Pitfall 2: The wait in the engine holds the shared commit gate, so one slow disk stalls the whole mount

**What goes wrong:** Today a mount request that meets `Busy` leaves `serve()`, so no gate is held between two attempts (`fuse_callbacks.rs:117-130`, `retry.rs:5-9`). If the engine waits without a limit inside `serve()`, the request keeps the shared gate for the wait. The commit timer then queues for the exclusive gate (`commit_timer.rs:91-130`), and on Linux a queued writer of the std `RwLock` blocks every new shared request. All requests wait behind one slow upload, also reads of other files. A request that waits for the gate more than `REQUEST_MAX` 120 s gets EIO from `gate_shared_bounded` (`filesystem.rs:2449`), which is a second contention EIO that is not in the issue list.

**Why it happens:** `Busy` was doing two jobs: a signal and a lever that released the gate. #332 and the `commit-sync-26s-stall` note show that the gate is the place where a long wait becomes mount-wide.

**How to avoid:**
- Keep the lever and drop the timer. The wait must be an event wait that can be left: wake on "an upload ended", return "no slot yet" to the caller when the caller asked for a non-blocking attempt, and let the mount release the gate and wait for the same event outside `serve()`.
- Do not model this as "retry every 50 ms to 1 s" (`PAUSE_MIN`/`PAUSE_MAX`). That is the retry band-aid the owner rules out. Use a notification from the slot (a generation counter plus a condvar) that the park thread, or the request, waits on with the gate released.
- Add a loom or manual-clock model: a writer waits for a slot, a commit queues for the exclusive gate, an upload ends. All three end.

**Warning signs:** `gate_wait_ms` of the commit timer grows to the length of the disk stall; `test_exclusive_waiters > 0` while a writer is in a slot wait; reads of an unrelated file stall during a slow seal.

**Phase to address:** P-Engine (design), P-Release-Replay-Commit (the same rule for release, replay and commit).

---

### Pitfall 3: A `release` retry that wraps the handler is a silent no-op that reports success

**What goes wrong:** `release_logged` removes the handle first (`take_handle`, `filesystem.rs:4352`), and `leave` lowers `write_handles` before `finalize` (`filesystem.rs:2223-2227`). A busy store ends `finalize` with an error, and the cell stays dirty with no write handle (documented at `filesystem.rs:2252-2258`). If #422 wraps `handle_release` in `busy_retrying`, the second attempt finds no handle and returns `Ok` at `filesystem.rs:4352`. The data is not stored, and the request says it is done. If the retry re-enters `release_write` for the cell instead, `write_handles` drops a second time (`saturating_sub`) while a new writer may have opened the file in the pause, and the finalize can run for a cell that has a live writer (the guard at `:2262` and `:2291` hides it only if the order of checks stays).

**Why it happens:** the retry pattern of `handle_flush` (`busy_retrying`) is safe because flush has no state that its first attempt consumes. Release consumes the handle.

**How to avoid:**
- Retry only the finalize, not the release: split `release_logged` into (a) free the handle and count (once, never retried) and (b) "finalize this cell" (idempotent, safe to repeat: it looks at the cell state and does nothing when clean).
- Run (b) with the cell lock released between attempts, with no `RequestScope` deadline (`release_request` uses `without_deadline`, `fuse_callbacks.rs:143`), and keep the park keyed by inode so the order with a later write to the same file holds (`retry.rs:10-14`).
- Test: a release on a busy store, then a second open and write of the same file during the wait. Check the final bytes and that `write_handles` is right.

**Warning signs:** a test where release returns `Ok` and the file content after remount is short; `write_handles` below zero in a debug assert.

**Phase to address:** P-Release-Replay-Commit.

---

### Pitfall 4: A failed release during replay is swallowed, and the commit after replay can drop the data

**What goes wrong:** `Replayer::finish` releases every replay handle with `let _ = handlers::handle_release(...)` (`crates/slicefs/src/oplog.rs:290-294`), and the `Truncate` arm does the same. `recover_pending` then commits through the metadata store directly (`meta.begin_commit_with(...)`, `crates/slicefs/src/mount.rs:322-329`), not through the cut of the file system that flushes or relogs dirty cells (`commit_cut_begin_with`, `filesystem.rs:4619`). The local `fs` of `recover_pending` is dropped after the commit. If a finalize failed on a busy store, the cell holds bytes that are in no commit, and `note_replayed` (`oplog.rs:243`) has already told the log that the records are covered. By reading only, this is silent loss, and it is the most serious item of #422. `Write` and `Release` records do stop the replay with `bad("write")` / `bad("release")` (`oplog.rs:386-402`), which keeps the log, so those two arms are safe but fail a mount for contention.

**Why it happens:** the replay is a second user of the request handlers, with its own error policy, and the swallowed error was harmless while a release could not fail on contention in practice.

**How to avoid:**
- First, a red test on the existing hook rig: a replay whose final release meets a busy store. Check the content after the next mount. If it fails, this is a data-loss bug to fix before any retry work.
- Make `finish` return the error (the replay then stops and keeps the log) and make the replay wait for a busy store.
- Treat "a replay handle could not be finalized" as a reason not to call `note_replayed` for the records that touch that inode.

**Warning signs:** `Replayed ... records` line with no error and a file that is shorter after the mount; `finish` never being covered by a failing test (check coverage of the `let _ =` lines).

**Phase to address:** P-Release-Replay-Commit (first task of the phase). Confidence MEDIUM: read, not run.

---

### Pitfall 5: A wait during replay at mount: no flusher, no commit timer, no request threads, and a signal can arrive

**What goes wrong:** Replay runs before the flusher and the commit timer start (`mount.rs:1484-1492`) and before any request thread exists. A wait there cannot depend on any of them. The dirty-budget throttle already pays at once when the flusher is not running (`throttle_wait`, `filesystem.rs:2516`), so a replay that writes many MiB holds them in RAM (memory is the only bound). A wait without a time limit here has three more hazards:
- A stop signal during the start. `unmount_limit` does not cover a mount that is still starting ("ends when its start ends", `mount.rs:1948-1973`, `store_host` stop code). A replay that waits for a stuck disk makes `slicefs unmount` and SIGTERM hang. #760 is the same family.
- The writer lease. `replay_keeps_its_lease` (`mount.rs:4267`) shows the lease is renewed from the branch open on. So a wait of any length does not lose the lease, and also never lets it lapse: a replay stuck for good on a hung disk holds the lease for good. No crash-safety loss (a crash stops the renewals), but a second host cannot take over.
- The wait must read the injected `Clock`, or the `time-inventory.sh --gate` check fails.

**How to avoid:**
- Wait on an event (slot free, upload end), in slices of the injected clock so a stop can end it. Give the replay a stop check (`fs.is_shut_down()` is not set yet; use the store process stop flag) and make it return a named error that keeps the log ("replay interrupted by a stop; the log replays at the next mount").
- Print one line when a replay waits longer than a fixed number of virtual seconds, with the record number, so a hung start is visible (Pitfall 11).
- Reuse `ReplayHook` / `clock.drive` from `replay_keeps_its_lease` for the test. Check that the lease renewals continue and that the collector round does not end the lease.

**Warning signs:** `slicefs mount` prints nothing for minutes; `slicefs unmount` does not return during a start; a test that needs `real time` to see the replay wait.

**Phase to address:** P-Release-Replay-Commit.

---

### Pitfall 6: `close()` and the lease renewal queue behind a put that waits without a limit

**What goes wrong:** `ChunkStore::with_writer` holds the read side of the writer slot for the whole put (`crates/chunk-store/src/engine.rs:495-504`). `close()` needs the write side (`engine.rs:849`). A put that waits for a slot without a limit keeps the read guard, so `close()` (the final commit and unmount) waits for it. A pending writer of a std or `parking_lot` lock can also block new readers, so `renew()` (`engine.rs:802`) and new puts queue behind `close()`. The waiting put wakes only when an upload ends (`writer.rs:3075`). If the upload threads are blocked on the same lock, or an upload ends with an error that nobody retries, the put waits for good. Nothing wakes a slot waiter on `close` or on a failed store (`slot.notify_all` is at `writer.rs:453` and `:3075` only).

**Why it happens:** the limit was also the only exit from the wait. Phase 57 made the wait unbounded only for uploads of the writer's own threads, which always end.

**How to avoid:**
- Add the exit conditions that a limit used to give: wake slot waiters when the writer closes, when the store is failed (lease lost), and when an upload fails; the waiter then returns an error (or `Busy` for a caller that can wait outside).
- Test with a held backend: a put waits, then `close()` is called. Both must end, with no real-time wait.
- Check that the lease renewal does not take the same read guard behind a pending writer; if it does, give renewal its own path.

**Warning signs:** the final commit at unmount does not return after a stop; `renew` errors "lease lost" after a long wait; a thread dump with one thread in `slot.wait` and one in `slot.write()`.

**Phase to address:** P-Engine.

---

### Pitfall 7: The pessimistic fallback of #655 holds the cell lock across store I/O

**What goes wrong:** The fallback that the issue names first, "run the step with the cell locked", turns a per-file conflict into a mount-wide stall whenever a commit queues: the cell lock is held across a put that can wait for a slot, readers of the file (`read` takes the cell lock for the copy), `getattr`, `release` and the commit cut (`commit_cut_begin_with`, which takes cell locks under the exclusive gate) all wait behind it. The locked variants that exist (`rebase_step`, `finalize_locked`) are documented "never on a request path" (`filesystem.rs:3125-3135`).

**Why it happens:** the optimistic design exists to avoid exactly this (D-02: cell unlocked during I/O). The issue text offers "or as the only step that may publish" as the second option, and that one fits the design.

**How to avoid:**
- Use the second option: after K dropped steps the writer takes the step token and marks the cell "fallback in progress", so other writers, size changes and flush wait on the token (they already do, `wait_step`), and the fallback step cannot be dropped by them. The cell lock stays released during I/O.
- The only remaining dropper is an `fsync`/`flush` install of a newer snapshot (the comment at `filesystem.rs:3816-3822` says "at most once"). Make the fallback also exclude that, or let it accept one more drop.
- Count dropped steps and fallbacks in `steps_line` (the issue asks for it) and test with `test_drop_steps` / `test_drop_every` hooks on the manual clock (`filesystem.rs:1789-1794`).

**Warning signs:** `lock-stats` rows with a long hold of the `Cell` rank; a read of a file stalls while a fallback runs; `commit gate_wait_ms` rises with a fallback in the log.

**Phase to address:** P-Step.

---

### Pitfall 8: #655 has more than one EIO site, and the one that production can reach is the wait, not the drop count

**What goes wrong:** `STEP_TRIES` is checked at four places (`filesystem.rs:3123`, `:3816`, `:4001`, `:5023`), plus `FINAL_TRIES` (`:296`) and `REBASE_TRIES` (`:302`). A fix at one site leaves the others. The comment at `:3816-3822` says that only a test hook, the retire of the cell, or one fsync install can drop 16 steps in a row for a stream write. So the reachable contention EIO in production is mostly `wait_step` (no progress in a slice, or `STEP_WAIT_MAX`), and a fallback that only handles dropped steps passes its test and leaves the real bug.

**How to avoid:**
- List every EIO site that contention can reach (this file, the table above, and the park `admit` at `QUEUE_BYTES`, `retry.rs:228-250`, which ends a parked request with EIO at the request deadline) and give each a test or a recorded reason to keep it.
- For `wait_step`: replace "EIO after one slice with no progress" with "wait while the holder is alive". A holder is alive when it is in a counted store wait (Pitfall 1) or when its token is held. EIO only when the holder thread has ended without clearing the token (a bug, so a `debug_assert` and a counter).
- Keep a hard failure for a real I/O error of the store (it is not contention).

**Warning signs:** the done criteria of #655 pass with a forced-drop hook only; `grep STEP_TRIES` shows four unchanged sites; no test where the holder is slow (held backend) and the waiter must not fail.

**Phase to address:** P-Step.

---

### Pitfall 9: Parked and waiting requests hold memory, and the byte bound is itself a timeout path

**What goes wrong:** If writers wait instead of failing, the daemon holds more waiting requests. Three bounds exist and each ends in EIO when it is full: the park (`QUEUE_BYTES` 8 MiB; a request over the bound waits for space and gets EIO at its deadline, `retry.rs:17-20`, `:228-250`), the pool queue (`QUEUE_BYTES`; `submit` blocks the reader thread, then aborts at `SUBMIT_WAIT`), and the dirty budget (`throttle_wait` pays after its limit, `filesystem.rs:2495-2535`). With unbounded waits there is no "give up", so the only protection left is blocking the reader thread. The kernel then queues FUSE requests in its own memory, and with many writers the daemon holds each writer's payload (up to the FUSE max write) until its worker is free.

**How to avoid:**
- Keep the three bounds as back-pressure (block) and remove only their EIO exits that come from contention. A full park must block the submitter (it already can: `admit` waits), but it must not use the request deadline as an exit for write, flush and fsync.
- Do not add a new unbounded queue for waiters. A waiter holds at most its own payload; the count of waiters is bounded by the worker count and `QUEUE_BYTES`.
- Test the bound: N writers with a held disk; check that `park bytes`, `pool queue bytes` and dirty total stay below the bounds, and that the writers end after the disk is freed. Use the existing `a_parked_write_lets_other_requests_run` (`store_busy_tests.rs:545`) as the pattern.

**Warning signs:** RSS grows with the number of waiting writers; `space_waits` in `retry.rs` rises without end; the kernel shows many pending FUSE requests (`/sys/fs/fuse/connections/*/waiting`, Linux).

**Phase to address:** P-Engine (bounds), P-Release-Replay-Commit.

---

### Pitfall 10: Head-of-line blocking on the one retry thread

**What goes wrong:** The park has one thread, `slicefs-retry-0`, and it runs the head item of each inode queue in turn (`retry.rs:36-38`, `:130-140`). If an attempt on that thread can now wait for an event (an engine wait without a limit, or a release finalize that waits), the thread is blocked and every other parked request (other inodes) waits behind it, also when its own file's store call would pass. Also, a first attempt that runs on the request thread and waits without a limit is the "residual limit" of the module header (`retry.rs:38-39`), and it becomes the common case.

**How to avoid:**
- An attempt must never wait for an event on the retry thread. It must try without waiting and return `Busy` with the event to wait on (a slot generation number), and the thread sleeps on a condvar that the slot notifies. Items then wake on events, not on 50 ms to 1 s timers.
- If an attempt must wait (release finalize), give each inode queue its own task, or a small bounded set of retry threads, and keep the loom model of `RetryPark` in sync (`retry.rs` loom models; under loom the pauses and limits are not modeled, so a new wait path needs its own model).

**Warning signs:** a test with two inodes where the second parked write finishes only after the first inode's disk is freed.

**Phase to address:** P-Engine and P-Release-Replay-Commit (shared design); the loom update in whichever phase changes `retry.rs`.

---

### Pitfall 11: An unbounded wait with no signal hides a real hang

**What goes wrong:** The 10 s and 60 s limits also worked as a detector: a stuck disk gave a line and an error. After the change a wedged backend (S3 endpoint down, disk gone) shows as a silent mount. Operators cannot tell "slow" from "stuck". Also, a put that waits for good with a live lease renewal thread is a zombie writer: no other host can take the branch, and nothing in the logs says why. The lost debug lines of #170 are the same failure at the research level: "the run's debug lines were not kept".

**How to avoid:**
- Counters that stay on (not a throwaway patch): per wait site, the count of waits, the longest wait, the number now in progress, and the age of the oldest upload. Print them in the unmount `steps_line` / `pools_line` family, in `slicefs report`, and in the S7 harness result line.
- One log line when a wait passes a virtual-time mark (for example 30 s), once per wait. Not an error, not a limit.
- A distinct errno path for a real backend failure (an upload that returns an error ends the wait with that error, as now). A store that is down must fail the put with the backend error, not wait for good: the upload errors, and the waiter gets it (`writer.rs:3063-3072`).
- State in `docs/user/limits.md` the new rule: writes wait while uploads are in flight; they fail only with a backend error.

**Warning signs:** an S7 or mount run with no output for minutes; no way in the stats to see which wait is long.

**Phase to address:** P-Repro (counters first), P-Close (docs).

---

### Pitfall 12: The commit (#422) waits inside the exclusive gate, and its error is not the one that matters

**What goes wrong:**
- The commit's pre-gate sync (`commit_timer.rs:98-100`) runs without the gate and is where most of a 20+ s stall sat (`commit-sync-26s-stall`, `170-eio-under-load` E6/E7). The work under the exclusive gate (`commit_cut_begin_with`) also does the relog of changed cells (`unpaced`, bounded). A busy-store wait added inside the cut holds every request for its length, and requests then get EIO from `gate_shared_bounded` at 120 s. So a "wait and try again" inside the cut makes contention EIO worse.
- The commit holds the head lock to its end (`hold_head`, `Rank::Head`); the final commit at unmount queues behind a timer commit that waits. And `mount.unmount_limit` does not bound the final commit (#760), so a final commit that waits on a busy store is ended only by the supervisor's kill (crash safety: the log replays at the next mount, which is the existing design).
- The timer commit already retries on the next interval (`commit_timer.rs:155-157` prints `commit failed` and the loop goes on). So for the timer the error is a log line, not data loss. The cases that matter are the final commit (`ok=false`, exit code 1), `root commit`, `snapshot` and the ctl commits (`ctl.rs`).

**How to avoid:**
- Put the wait outside the gate: do the store-heavy work (the pre-gate sync, node puts) before the cut, wait there for a busy store, and keep the cut to memory work. Check with a hook (`Pause::CommitGateWait`, `Pause::CommitGateReleased` exist) that no store call runs between the two.
- For the final commit: wait for the event with the stop-aware slices, print the long-wait line, and leave the exit to the supervisor. Document it next to #760.
- Do not add a retry loop around the timer commit: it already has the interval.

**Warning signs:** `commit-timer ... hold_ms` above a few hundred ms; a test where a queued commit and a held disk make a reader fail with EIO.

**Phase to address:** P-Release-Replay-Commit.

---

### Pitfall 13: A hung stop signal: waits that do not see the unmount

**What goes wrong:** At the first stop signal each mount gets `mount.unmount_limit` (5 s), then the lazy unmount or the force, then the session stop (`mount.rs:1946-1990`, `store_host::signal_stop`). `destroy()` then drains the pool (`DRAIN_WAIT`, abort after 200 s with no progress), drains the retry park, and only then calls `shutdown()`. `is_shut_down()` is set by `shutdown()`, after both drains (`fuse_callbacks.rs:337-372`). So a worker that waits for an event cannot see `is_shut_down` during the drain, `busy_retrying` checks it (`handlers.rs:613`) and it is always false there. A wait that is only left by "the disk answers" keeps the drain waiting. If the disk is the problem, the daemon reaches the 200 s abort (a crash: the log replays at the next mount, no data loss, but not a clean stop).

**How to avoid:**
- Give waits a stop flag that is set at the first signal and at `destroy` entry (before the drain), not at `shutdown`. A waiting release or write then leaves its wait: the write returns EIO (the kernel is gone anyway), the release leaves the cell dirty for the final commit (the existing design for a failed finalize).
- Count the waits as progress for `DRAIN_WAIT` only while the store makes progress (Pitfall 1). A wait with no upload ending is no progress, so the abort stays a real watchdog.
- Test on the manual clock: a stop during a held-disk wait; `destroy` ends; the next mount replays.

**Warning signs:** `[FUSE] destroy: ... worker(s) still busy after 200 s: abort`; a unit test of `destroy` that needs the disk freed to end.

**Phase to address:** P-Engine (the flag), P-Release-Replay-Commit (the release and replay waits use it).

---

### Pitfall 14: Livelock between optimistic steps

**What goes wrong:** Two writers, or a writer and the flusher, each drop the other's step: each publish moves `generation`, the other's check fails (`filesystem.rs:2946`, `:3069`), both redo the I/O. The flusher runs steps on the same cells, and a new fallback (Pitfall 7) can wait on a token that the flusher holds while the flusher waits for the throttle. Livelock shows as steady CPU and store traffic with no byte progress. It is the case that `STEP_TRIES` hid by ending with EIO.

**How to avoid:**
- The fallback must be monotone: once a write has entered it, nothing starts another step of that cell until it ends (token), and the flusher skips a cell that has a fallback in progress (it already skips cells with a step in flight; check this).
- Add a progress invariant to the test: the sum of dropped steps in a run is bounded by (number of competing publishers) x (K + 1). Fail the test on a count above it.
- Keep the counters (dropped steps, fallbacks, longest chain) in `steps_line`.

**Warning signs:** `save_steps` rises while `freed_bytes` does not (`steps_line`, `filesystem.rs:1943`); a stress run with high CPU and no dirty drop.

**Phase to address:** P-Step.

---

### Pitfall 15: A lock cycle through the new waits (cell lock, commit gate, store slot, FUSE threads)

**What goes wrong:** The lock order is checked in debug builds (`Rank`: Head 0, Gate 1, Rename 2, Stripe 3, Cell 4, Short 5, Apply 6, Store, see `crates/chunk-store/src/sync.rs:199-235`). A wait for an upload slot is a wait on a thread, not a lock, so the checker cannot see a cycle through it. Cycles to rule out:
- A thread waits for a slot (holding the cell step token or, after Pitfall 7, the cell lock) while the thread that would end the upload needs that cell or the gate. Uploads of packs of many objects run on the thread of a put (`writer.rs:1831-1836` comment); that thread must never need a lock that a waiting putter holds. Today it does not take the cell lock inside the put; a new fallback must not change that.
- The global `WINDOW` mutex (`crates/chunk-store/src/file.rs:163`) is held across `store.put` of a big chunk, and it is a std `Mutex` outside the rank checker. With an unbounded slot wait, one writer that waits for a slot holds `WINDOW` and every other big-chunk writer waits for the mutex. The note `file-writers-slot-busy` records that this lock hid the slot wait before Phase 57. It is a stall, not a deadlock, unless an upload needs `WINDOW`.
- `with_writer` holds the writer slot read guard during the wait (Pitfall 6).
- `assert_none_at_least(Rank::Store)` at `ChunkStore::sync` and `close` shows which callers must hold no lock above the store rank. A new wait helper must carry the same assert.

**How to avoid:** drop `WINDOW` before the put wait (copy, hash, release the lock, then put), or give it a bounded scope; add the rank assert to every new wait entry; add a loom model (the project has loom models for the pool, park and gate) with writer, commit and upload; run `scripts/docker-linux-test` mutex-deadlock audit pattern (`.planning/debug/resolved/mutex-deadlock-audit.md`).

**Warning signs:** a thread dump with threads in `Mutex::lock(WINDOW)` and `slot.wait`; `lock-stats` shows `WINDOW` hold times in seconds.

**Phase to address:** P-Engine (WINDOW, writer slot), P-Step (cell).

---

### Pitfall 16: The FUSE kernel request timeout, and kernel hung-task messages

**What goes wrong:** A long wait is a long FUSE request. Linux FUSE has an opt-in request timeout (sysctls `fs.fuse.default_request_timeout` and `max_request_timeout`; default 0 = none). If a deployment sets it, a request that waits longer than the value aborts the whole connection (the mount dies). Linux also prints "task blocked for more than 120 seconds" for a process in an uninterruptible wait (the FUSE wait of a normal request is killable, so it is a warning, not a failure). The macOS FSKit path may have its own limits that are not documented here.

**Confidence:** LOW. The kernel facts come from patch discussions found by search (units, seconds or minutes, and the first kernel version were not confirmed, and `fuser` support for a per-mount value was not checked). The macOS FSKit limit was not researched.

**How to avoid:**
- Do not build the design on a kernel timeout. Document that a deployment that sets `fs.fuse.default_request_timeout` must set it above the longest expected store stall, and that a request waiting longer aborts the mount (a crash path: the log replays).
- Add one by-hand check in P-Close: a Linux mount with a held disk for longer than `REQUEST_MAX`, and one FSKit run on macOS. Record the result in the limits page. Do not put it in CI.
- Keep `flush` and `fsync` in mind: the caller waits for them, while `release` does not make the caller wait (the kernel ignores its result, MEDIUM, from general FUSE knowledge, not re-checked here), so a long release wait costs the application nothing but a file that stays dirty longer.

**Phase to address:** P-Close (docs and the by-hand check).

---

### Pitfall 17: Tests that pass only on real time, or flake under load

**What goes wrong:** The project has a clear pattern (`ManualClock`, `drive`, `advance_until`, `SliceScope`, `MemShared::hold_writes`, `store_busy_tests.rs`), and each of these breaks if a new wait is built the wrong way:
- A wait that is not a `SliceScope` slice or a tracked loop is invisible to `ManualClock::advance`. The clock moves while the thread is still on its way to the wait, the deadline is missed, and the test passes or fails by thread timing (#489, #490, #492, #588 were all of this kind). The `settle_cap` / `sleep_cap` of 60 s real time are only hang guards.
- A wait for an event (a condvar notified by an upload end) does not need the clock at all. A test then needs an event hook ("the writer is now in the wait"), not a sleep. Add a counter such as `slot_waits` (exists: `Writer::slot_waits`) and a "now waiting" gauge, and wait on them with an event poll, which `time-inventory.sh --gate` accepts, not a fixed `sleep`.
- `scripts/time-inventory.sh --gate` fails on each fixed wait in a test in the crates it reads. `chunk-store` is outside its scope (`.planning/PROJECT.md`, Current State), so a new wait there is not checked; the rule still holds by review.
- The test that encodes today's behavior must change with the fix: `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` (`store_busy_tests.rs:343`) asserts EIO at the busy limit, and `a_write_waits_for_a_busy_store_and_succeeds` frees the disk "when the file system has tried a write again twice" (an event that counts retries, which will not exist after the change). Rewrite them to free the disk on an event of the new wait.
- The stress harness asserts that the run's virtual time stays below `slot_wait` (`stress_harness.rs:1316-1322`) and says `S7_STORE_WAIT_MS is ignored: the engine front has no store wait` (`:2313`). Both encode the old limit.
- A red-before test is the owner rule: write each test against the code before the fix, run it, record that it failed for the right reason (a mutation of the fix, as in the `commit-sync-26s-stall` note).
- Coverage floor 95.00: a fallback path that is reachable only by a hook still needs the hook test; do not leave new branches uncovered.
- Loom: `RetryPark` runs under loom with no time (`over()` is false), so a new wait in `retry.rs` needs a model of its own.

**How to avoid:** build each new wait on one of two shapes only: (1) a condvar wait in `SliceScope` slices of the injected clock, or (2) an event wait with a "waiting now" gauge. Never `Condvar::wait` plain without a gauge and never a real-time `sleep`. Run the new test 50+ times under CPU load in Docker (`scripts/docker-linux-test/run.sh`, parallel nextest) before merge, as the flake rule asks.

**Warning signs:** a test with `thread::sleep`; a test that reads `Instant::now()` to decide; a pass that depends on `--test-threads`.

**Phase to address:** all phases; first set up in P-Repro (the rig and the gauge).

---

### Pitfall 18: Reproducing #170: the seed is not the trigger; the disk rate is

**What goes wrong:** The note `.planning/debug/170-eio-under-load.md` (status `awaiting_human_verify`) already found the cause and a fix (PR #278: a write-behind of the write log, `crates/metadata` `wal_write_behind_tests.rs`). The issue stays open for a check on a slow Linux disk, for the 45.6 s value, and for the other timeouts that end in EIO. Repeating the seed `1795492903707110156` on a fast disk does not reproduce anything (E1 and E5 passed with it). Facts from the note:
- E2 (`docker run --device-write-bps /dev/vdb:40mb`, 4 x 512 MiB, same seed) failed on every run before the fix and passed after it.
- Confounds that gave wrong numbers: a cargo rebuild inside the throttled container (E6 to E8), host load average 35 to 40, overlayfs (`sync_file_range` does nothing there; use a Docker volume; the kernel-probe test must run under `CARGO_TARGET_TMPDIR`).
- Not explained: the 45.6 s itself (23 s seen), the 5.7 s put waits at low dirty bytes, a disk that stops for more than 10 s.
- The debug lines were lost because they were a temporary patch (`DBG170`).
- The in-process `harness` mode of `run.sh` (`run.sh:130-148`) has no way to set the disk rate; the cgroup limit was added by hand.

**How to avoid:**
- CI gate (fast, deterministic, no seed needed): the virtual-time rig of `store_busy_tests.rs` (`MemShared::hold_writes`, `ManualClock`, small packs, `drive`). It reproduces "a slow disk holds every upload" exactly, in milliseconds of real time. Add the cases: a held disk for much longer than 10 s of virtual time with 4 writers, commit queued, release, flush, fsync; all must end with success after the disk is freed.
- By-hand run (not a gate, not in CI): E2 as a script in `scripts/docker-linux-test/` (build unthrottled in a volume, `sync`, then run throttled with no rebuild), with the cgroup `--device-write-bps` set from an env var, the seed and sizes printed first, the always-on counters (Pitfall 11) dumped at the end, and the host load recorded. Run it once before and once after the engine change. Record the result in the issue. This closes the "slow disk check" that #170 still lists as open.
- Do not chase the 45.6 s with a longer run. Use the counters to see the longest commit phase (pre-gate sync, cut, install-root fsync) in each run; the note shows the install-root segment fsync behind a write-back burst as the mechanism (23 s observed).
- Keep the stall-aware watchdog of the harness (`stall_watchdog`, no progress) as the only real-time guard.

**Warning signs:** a "repro" that passes on a quiet disk; numbers from a run that rebuilt inside the throttled container; a gate that needs a 2 GiB write.

**Phase to address:** P-Repro (first phase; it also gives the red tests for the others).

## Moderate Pitfalls

### Pitfall 19: Crash safety of the writer lease if a put waits for good

**What goes wrong:** Safety is not at risk: the lease is renewed by its own thread, the objects are durable only after `flush`, and a crash stops the renewals (the lease expires, `replay_keeps_its_lease`, the crash suite). A put that waits for good does not lose data, because nothing is acknowledged until `flush`. The note `file-writers-slot-busy` found that `slot_wait` was "an accidental real-time timeout, not lease or crash safety", which answers the question in #734. The residual risk is liveness (Pitfall 11) and a wait that outlives the lease when the renewal thread is blocked (Pitfall 6).

**How to avoid:** answer #734's question in the issue with that note, add a test that a lease renewal and a collector round run while a put waits (the manual clock: `advance` past `expire` while the disk is held), and keep the slot count as the memory bound.

**Phase to address:** P-Engine.

### Pitfall 20: The unlisted contention EIOs

**What goes wrong:** Beside the four issues: `gate_shared_bounded` (EIO at the request deadline), the park `admit` (EIO at the deadline), `throttle_wait` (pays, no EIO), `wait_step` (EIO), the 60 s `STORE_BUSY_RETRY_MAX`, the 120 s `REQUEST_MAX`. The milestone goal ("do not return EIO or `Busy` only because of contention") covers all of them. If #422's text "wait (with a time limit)" is followed, the goal fails; if the goal is followed, the issue text is not met. **This needs an owner decision before planning**: the recommendation is the goal (no time limit; a no-progress watchdog and a stuck-store line instead), and to update the issue text.

**How to avoid:** write the inventory (Pitfall 8) in the first phase and have the owner mark each item "stays", "goes" or "becomes a no-progress watchdog".

**Phase to address:** P-Repro (inventory and the owner decision), P-Close (docs).

### Pitfall 21: A debug-only or hook-only fallback is dead code in production

**What goes wrong:** The drop count is reached in production only by a rare fsync race. A fallback tested only with `test_drop_steps` is covered but never run live. `test_*` hooks are `pub` methods on the file system, so they can drift from the real path.

**How to avoid:** also test with a real contender (a second writer plus an fsync loop, on the real clock for a bounded number of operations, not a sleep) in the stress harness; the harness has `STRESS_*` modes and a seed.

**Phase to address:** P-Step.

### Pitfall 22: A release error is invisible to the application, so the wrong thing gets tested

**What goes wrong:** #422 says "a `close` that gets EIO can make an application think its data is lost". The kernel does not pass the result of FUSE `release` to `close(2)`; `flush` does (MEDIUM, general FUSE behavior, not re-verified). The real effect of a failed release is a cell that stays dirty with no handle (`filesystem.rs:2252-2258`) until a commit cut or the final commit flushes it. A test that checks only the errno of release proves little; check the content after the wait and after remount.

**Phase to address:** P-Release-Replay-Commit.

## Minor Pitfalls

### Pitfall 23: Docs and gates that go stale

**What goes wrong:** `docs/user/limits.md` states "all upload slots stay busy for 10 s; write, flush, fsync try again up to 60 s, then EIO" (text from PR #411). The text, the `--help` check in CI (docs under `docs/user` are checked), and the `af:plain` rule (every docs page goes through it) all apply. The docs edit of Phase 66 did not go through af:plain (v2.9 audit debt).

**How to avoid:** change the page in the same phase as the code; run af:plain on it; keep the claim narrow ("fails only with a backend error").

**Phase to address:** P-Close.

### Pitfall 24: Raising a constant instead of removing a cause

**What goes wrong:** The shortest "fix" is a larger `slot_wait`, `STEP_TRIES` or `STORE_BUSY_RETRY_MAX`. Owner rule: no. The `file-writers-slot-busy` note shows that a longer limit only moves the failure. Check each diff for a changed number.

**Phase to address:** every phase (review rule).

### Pitfall 25: A flake seen once

**What goes wrong:** Flakes #683, #659, #665, #764 are open. A new test that flakes once gets a fix or an issue the same day (owner rule). Plan time for it.

**Phase to address:** every phase.

## Technical Debt Patterns

| Shortcut | Immediate Benefit | Long-term Cost | When Acceptable |
|---|---|---|---|
| Wrap `handle_release` in `busy_retrying` | 5 lines, matches `flush` | Silent no-op success (Pitfall 3) | Never |
| Fallback with the cell lock held across I/O | Simple, cannot drop | Mount-wide stall under a queued commit (Pitfall 7) | Never on a request path |
| Remove `slot_wait` and change nothing above it | Closes #734 in one line | EIO at `STEP_WAIT`, pool abort (Pitfall 1) | Never |
| Keep the 120 s `REQUEST_MAX` EIO for writes | No change to pool math | Contention EIO stays; goal not met | Only with an owner decision, recorded |
| A poll loop (50 ms to 1 s) for slot-free | Reuses `PAUSE_MIN` / `PAUSE_MAX` | A timer retry: the band-aid the owner rules out; head-of-line blocking | Never; use a notification |
| Test with `thread::sleep` to see the wait | Fast to write | Flake; fails the time-inventory gate | Never |
| Throwaway debug patch for the repro | Quick | The lines are lost again (#170) | Never; add counters |

## Integration Gotchas

| Integration | Common Mistake | Correct Approach |
|---|---|---|
| Docker / OrbStack disk limits | Throttle with a rebuild inside the container; run on overlayfs | Build first in a volume, `sync`, then run throttled; use a volume path (`CARGO_TARGET_TMPDIR`) |
| `run.sh harness` | Expect the disk rate to be settable | It is not; add an env var for `--device-write-bps` in a new script, by hand only |
| FUSE-T / FSKit (macOS) | Assume the Linux kernel behavior | Run one by-hand check; Linux FUSE tests only through `scripts/docker-linux-test/run.sh` |
| `ManualClock` | A plain `Condvar::wait` in new code | `SliceScope` slices, or an event with a gauge |
| Coverage job | New branches reachable only on a slow disk | Cover with the `MemShared` hold rig; floor 95.00 |

## Performance Traps

| Trap | Symptoms | Prevention | When It Breaks |
|---|---|---|---|
| Waiters hold payload bytes | RSS grows with waiting writers | Bounds of Pitfall 9; test the bound | Many writers on a held disk |
| Wake-all on every upload end | CPU on a many-thread put (`notify_all`) | Wake by generation; measure with `slot_waits` | Dozens of putting threads |
| `WINDOW` across the put | Big-chunk writers serialize | Release before the wait | 16 MiB chunks, 2 large slots |
| Fallback relog under the gate | Longer `hold_ms` | Keep `unpaced`; no I/O under the gate | Commit with large dirty overlay |

## Security Mistakes

| Mistake | Risk | Prevention |
|---|---|---|
| A hung unmount leaves a mount point and a lease | A user cannot remount; a second host cannot take over | Pitfall 13 and 19 |
| Long-wait lines that include file paths | Paths in a report that users post | Use inode and record numbers in the lines; `slicefs report` takes no paths already |

## UX Pitfalls

| Pitfall | User Impact | Better Approach |
|---|---|---|
| A write that blocks with no sign | The user thinks the mount is dead | One line on stderr and a stats row after a long wait (Pitfall 11) |
| `close` gives EIO for contention | The user thinks data is lost | Wait; fail only with a backend error |
| Stop that does not end | The user kills the process | Pitfall 13 |

## "Looks Done But Isn't" Checklist

- [ ] **#734:** the progress count moves during the wait (Pitfall 1), `close` and failed store wake the wait (Pitfall 6), and `WINDOW` is not held across it (Pitfall 15).
- [ ] **#655:** every `STEP_TRIES` site and `wait_step` are handled; the fallback does not hold the cell lock; counters are in `steps_line`.
- [ ] **#422 release:** handle freed once, finalize retried, order kept by inode, no deadline added.
- [ ] **#422 replay:** `finish` and `Truncate` do not swallow errors; a stop ends the wait; the lease line is checked.
- [ ] **#422 commit:** no store wait inside the exclusive gate; the final commit waits stop-aware.
- [ ] **#170:** counters stay on; the by-hand slow-disk run is recorded in the issue; the CI gate is the virtual-time rig.
- [ ] Each test fails before the fix (record how), uses no fixed real wait, and ran under load 50+ times.
- [ ] `time-inventory.sh --gate`, coverage floor 95.00, loom models, `docs/user/limits.md` through af:plain.
- [ ] No constant was raised; no retry loop was added.

## Recovery Strategies

| Pitfall | Recovery Cost | Recovery Steps |
|---|---|---|
| Release no-op (3) | MEDIUM | Revert to the split design; data in the log replays at the next mount |
| Gate stall from an engine wait (2) | MEDIUM | Return `Busy` with an event for the mount path; keep the engine wait for batch writers (`wait_for_slots`) |
| Silent replay loss (4) | HIGH if shipped | Ship the red test first; the fix is small, the repair of a user store is not possible |
| Pool abort in the field (1, 13) | LOW | The abort is a crash; the log replays; fix the progress tick |
| Flaky new test (17) | LOW | Same-day fix or issue |

## Pitfall-to-Phase Mapping

| Pitfall | Prevention Phase | Verification |
|---|---|---|
| 1 Stacked limits, progress | P-Engine | Test: held disk, second writer waits past `STEP_WAIT`, no EIO; pool does not abort |
| 2 Gate held by the wait | P-Engine, P-Release-Replay-Commit | Model: writer in slot wait, commit queued, upload ends; all end |
| 3 Release no-op | P-Release-Replay-Commit | Test: release on a busy store, reopen, write; content right |
| 4 Swallowed replay release | P-Release-Replay-Commit (first) | Red test: replay with a busy final release; content after remount |
| 5 Replay wait at mount | P-Release-Replay-Commit | `ReplayHook` test: long wait, lease kept, stop ends it |
| 6 `close` and renew behind a put | P-Engine | Test: put waits, `close` called, both end |
| 7 Cell lock across I/O | P-Step | Review rule plus a test that a reader is not blocked during a fallback |
| 8 Other EIO sites | P-Repro (inventory), P-Step | Each site has a test or a recorded reason |
| 9 Memory while waiting | P-Engine | Byte bounds hold with N waiting writers |
| 10 One retry thread | P-Engine, P-Release-Replay-Commit | Test: two inodes, one disk held for one of them |
| 11 Silent hang | P-Repro, P-Close | Counters in stats; long-wait line test |
| 12 Commit waits | P-Release-Replay-Commit | Hook test: no store call between the two gate pauses |
| 13 Stop during wait | P-Engine, P-Release-Replay-Commit | `destroy` ends on a held disk |
| 14 Livelock | P-Step | Bound on dropped steps in a stress run |
| 15 Lock cycles | P-Engine, P-Step | Loom model; rank assert on new waits |
| 16 Kernel timeout | P-Close | By-hand run recorded; docs line |
| 17 Test flake | all | `--gate`; 50+ runs under load |
| 18 #170 repro | P-Repro | Rig test in CI; by-hand E2 script result in the issue |
| 19 Lease | P-Engine | Manual-clock test: renewal runs during a wait |
| 20 Unlisted EIOs, owner decision | P-Repro | Inventory signed off by the owner |

## Sources

- Code read (HIGH): `crates/slicefs/src/filesystem.rs` (limits `:278-302`, `wait_step` `:699-745`, `finalize` `:2222-2340`, `release_logged` `:4333`, `throttle_wait` `:2495`), `crates/slicefs/src/handlers.rs` (`busy_retrying` `:598`, `handle_release` `:329`), `crates/slicefs/src/retry.rs`, `crates/slicefs/src/pool.rs`, `crates/slicefs/src/request.rs`, `crates/slicefs/src/fuse_callbacks.rs` (`serve`, `release_request`, `destroy`), `crates/slicefs/src/oplog.rs`, `crates/slicefs/src/mount.rs`, `crates/slicefs/src/commit_timer.rs`, `crates/storage-engine/src/writer.rs` (`store_in` `:1795-1900`, `wait_slot` `:1993`, `upload` `:3049`), `crates/storage-engine/src/store.rs`, `crates/storage-engine/src/manual_clock.rs`, `crates/chunk-store/src/engine.rs`, `crates/chunk-store/src/lib.rs`, `crates/chunk-store/src/file.rs`, `crates/chunk-store/src/sync.rs`, `crates/slicefs-cli/tests/store_busy_tests.rs`, `crates/slicefs-cli/tests/stress_harness.rs`, `scripts/docker-linux-test/run.sh`, `scripts/time-inventory.sh`.
- Project notes (HIGH): `.planning/debug/170-eio-under-load.md`, `.planning/debug/commit-sync-26s-stall.md`, `.planning/debug/resolved/file-writers-slot-busy.md`, `.planning/PROJECT.md`; issues #170, #655, #422, #734 (`gh issue view`).
- Linux FUSE request timeout (LOW): kernel patch discussions on `default_request_timeout` and `max_request_timeout` (https://lwn.net/Articles/998308/, https://patchwork.kernel.org/project/linux-fsdevel/cover/20250122215528.1270478-1-joannelkoong@gmail.com/mbox). Units and first kernel version not confirmed.
- Not verified: macOS FSKit / FUSE-T request limits; the kernel's handling of the `release` result (general FUSE knowledge).

---
*Pitfalls research for: SliceFS v2.10 "Writes do not fail under load"*
*Researched: 2026-12-22*
