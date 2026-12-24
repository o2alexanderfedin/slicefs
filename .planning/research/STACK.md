# Code Paths and Waits (STACK for milestone v2.10 "Writes do not fail under load")

**Domain:** the waits, limits and retries on the write, release, replay, flusher and commit paths of SliceFS (Rust FUSE dedup file system), seen as the "stack" that the four fixes (#170, #655, #422, #734) change
**Researched:** 2026-12-22 (code at branch `gsd/v2.10-start`, head `78f5d227`)
**Mode:** feasibility and map of existing code. No new crate or tool is needed. Every fix is a change of existing code.
**Overall confidence:** HIGH for the map (each line reference was read in the current code). MEDIUM for the three marked hypotheses (cause of the 4 EIO of the S7 run, the swallowed busy in metadata puts, the 15 s no-progress EIO). The S7 run itself used old code (see section 5).

Confidence labels: HIGH = read in the current code or in a run log. MEDIUM = inferred from code, not run. A claim with no label is HIGH.

Paths are relative to `/Users/alexanderfedin/projects/slicefs`. `fs.rs` below means `crates/slicefs/src/filesystem.rs`.

---

## 1. Headline findings

1. **Three different waits end in EIO, and only one of them carries the "busy" mark that the retry layers read.** The engine slot wait (`Error::Busy`, `slot_wait` 10 s) sets the thread-local mark (`note_store_busy`, `fs.rs:348`), so `retry_or_park`, `busy_retrying` and the flusher treat it as "try again". The step waits and counters (`STEP_WAIT` 15 s, `STEP_WAIT_MAX` 120 s, `STEP_TRIES` 16) and the request deadline (120 s) return plain EIO with no mark: nothing tries again. #655 is about the second group, #422 and #734 about the first.
2. **The 15 s "no progress" rule of `wait_step` is stale (MEDIUM, high value).** It ends a wait with EIO after one slice in which the holder's progress count did not move (`fs.rs:741`). The count moves only at the start of a store put or read (`chunk-store/src/engine.rs:557, 692, 709`). The comment at `fs.rs:274-279` still says a "store wait that ended" counts; it does not any more. A put that fills a pack of many objects runs the pack upload inline on the putting thread (`storage-engine/src/writer.rs:1913`), and `store_busy_tests.rs:3-4` says a disk takes "10 to 40 s per pack" in the S7 runs. So a step can be silent for more than 15 s while it is healthy, and a second writer that waits for it gets EIO. This is a candidate for the S7 write EIO and is the "wait case" of #655.
3. **The 45.6 s commit was not the gate and not the cut.** The same run line reports `commit_gate_wait_max_ms=467.1` and `commit_hold_max_ms=182.8` next to `commit_total_max_ms=45634.0` (`.planning/milestones/v2.2-phases/21-worker-pool/runs/s7-memory-diagnosis.log:68`). So about 45 s was spent in the part after the gate is released: `finish_inner` (`crates/metadata/src/store.rs:1262-1412`), which runs `cs.sync()` twice (`:1363` and, through `pre_root_sync`, `:1366-1369`; `fs.rs:1576`), the journal sync and `commit_branch` (`crates/metadata/src/wal/journal.rs:194-208`). `Writer::flush` has no time limit and competes with the putting threads for the two upload slots (`writer.rs:2147-2194`).
4. **That S7 run is on old code.** The run was tree `1a0c354` (plan 21 notes, `s7-memory-diagnosis-NOTES.md:32`), before the v2.5 engine and before PR #278 (write-log background sync). The old chunk store had its own `STORE_WAIT`; it no longer exists. Every comment that still says `STORE_WAIT` is stale (`fs.rs:278, 291, 4133`, `pool.rs:44`). The cause of each EIO and of each flusher error must be found again with a new run (section 5.3).
5. **The slot wait is already unlimited in two cases.** Large one-entry packs with `background_uploads` on (`writer.rs:1852-1856`, default on, `store.rs:425`), and any writer that called `wait_for_slots()` (`writer.rs:1280`; the front calls it as `wait_for_upload_slots`, `chunk-store/src/engine.rs:782`; only `seed.rs:313` does it). The mount does not. #734 is "make the third case, packs of many objects in a mount, the same".
6. **`release` and replay cannot be wrapped in a plain retry.** `release_logged` takes the handle out of the table (`fs.rs:4352`) and `leave` lowers `write_handles` (`fs.rs:2223`) before `finalize` runs. A second call finds no handle and returns Ok with no work. A retry must re-run `finalize` on the cell (the cell stays in the map when its state is dirty, `fs.rs:2262-2264`), not the whole `release`.
7. **The commit loses the type of a busy error.** `finish_inner` and `commit_cut_begin_with` turn a store error into `MetaError::Corrupted(String)` (`store.rs:1337, 1360, 1362, 1363, 1368, 1382`; `fs.rs:4630-4632` gives only "errno 5"). A caller cannot tell "busy" from "failed" any more. #422 needs the check done where the error is still an `io::Error`, or a typed variant.
8. **A busy error can be swallowed by metadata puts (MEDIUM, verify first).** `NodeWriter::put_with` and `StoreIo::put_with` turn a failed put into `ObjectKey::ZERO` plus a kept error (`store_io.rs:181-191, 366-376`; `store.rs:998-1006`). `prepare_manifest` never returns Err (`store.rs:1492-1497`). The callers `overlay_base` (`fs.rs:2998`), `step_io` (`fs.rs:3315`) and `flush_cell` (`fs.rs:4813`) then install a digest that can be ZERO, with no `note_store_busy`. The kept error fails exactly one later commit (`begin_put_sync` takes it, `store.rs:1010-1015`); the commit after it passes. `refs.rs:56-62` skips ZERO links on purpose. A test must show whether a Busy in a manifest-page put can reach an installed ZERO digest. If it can, it is a correctness bug, not only a retry gap.

---

## 2. Map of waits, limits and retries

Columns: **Limit** (value and where), **Clock** (injected `Clock` = `fs.clock()` = the clock of the content store = the `App` clock; `ManualClock` in tests, `SystemClock` in a mount), **Error** (what the wait returns), **Mapped to EIO by**.

### 2.1 Write path (`fs.rs`)

| Item | Limit and where | Clock | Error | Mapped to EIO by |
|------|-----------------|-------|-------|------------------|
| `STEP_WAIT` slice | 15 s, `fs.rs:280`; per-fs value `step_wait_ms` `:1476, :1610`; copied into each `CellGuard` at `lock_cell` `:2170`; test setter `test_set_step_wait` `:1801` | injected: `request::deadline().clock()` else `ctl.clock` (`fs.rs:715`), waited with `token.done.wait_on(&*clock, slice)` `:731` | `Err(EIO)` after a slice in which `token.progress` did not move `:741` | callers pass it up with `?`: `write_in_cell` `:3831, :3870, :3875`; `finalize_steps` `:2297`; `setattr_size_open` `:5027`; reply `Errno::from_i32(e)` `fuse_callbacks.rs:307-309`. No busy mark. |
| `STEP_WAIT_MAX` | 120 s, `fs.rs:284`, read only at `:741`. A const: no test setter. | same as above (`clock.now()` at `:741`) | `Err(EIO)` even while the step makes progress | same as above |
| Request deadline in `wait_step` | `REQUEST_MAX` 120 s, `request.rs:31`; scope entered at `fuse_callbacks.rs:102` (all jobs) and `:269` (write job) | clock of the mount (`Deadline` carries it, `request.rs:27-60`) | `Err(EIO)` at `fs.rs:722` and `:738` | same as above. **Release has no deadline** (`without_deadline`, `fuse_callbacks.rs:143-145`), so only the 15 s and 120 s rules reach it. |
| `STEP_TRIES` | 16 dropped steps in a row, `fs.rs:288`. Sites: `write_in_cell` `:3816` (EIO, nothing applied, line `:3824`); post-apply hard-cap loop `:4001` (only a note, the write stays Ok, `after_err` `:3992`); `drain_lined_up` `:3123` (EIO, but its caller `:3941` only prints it); `setattr_size_open` `:5023` (EIO) | none (a count) | `Err(EIO)` | `write_in_cell` and `setattr_size_open` pass it to the FUSE reply; no busy mark |
| What can drop a step | Phase C of a step is dropped when the cell is retired or the generation moved: `stream_step_in` `:3064-3069`, `to_overlay` `:2939, :2946`, `step_publish` `:3347`. Hook: `forced_drop` `:1978`. | | | |
| `REBASE_TRIES` | 2, `fs.rs:303`, `rebase_cell` `:3178-3185` | none | none: returns Ok, the next write or the flusher tries again | not an error |
| `FINAL_TRIES` | 8 forced drops, `fs.rs:314`; sets `no_drop_hook` `:2300` | none | none | hook only |
| Throttle | `THROTTLE_WAIT` 200 ms `fs.rs:188` (`throttle_wait_ms` `:962, :1022`, setter `:1827`), slice `THROTTLE_SLICE` 50 ms `:193`; body `throttle_wait` `:2495-2541` | `ctl.clock` (flush control block) | none: returns `pay` bool, never an error; after the wait the write pays with its own file (`pay_budget` `:4050`) | not an error |
| Dirty budget (soft) | `DIRTY_BUDGET` 64 MiB `fs.rs:168`; `DIRTY_LIMIT` 32 MiB per file `:148`; `REBASE_STEP` 1 MiB `:153`; `FINAL_STEP` 8 MiB `:158`; `FLUSH_STEP` 4 MiB `:180`; `MIN_DIRTY_BYTES` 4 MiB `:173` | n/a | none. The hard bound of memory is the per-file hard cap, not the budget: `hard_cap_of(limit) = limit + limit/8 + 2 MiB` `:807-809` = 38 MiB at the default, 152 MiB for 4 files. The S7 value of 124 MiB is inside that. | A write at the cap runs `cap_step` `:3875`; a store error there is EIO (marked busy if busy) |
| Busy retry window | `STORE_BUSY_RETRY_MAX` 60 s, `fs.rs:297` (pub); per-fs `store_busy_limit_ms` `:1479, :1611`; getter `:1669`; test setter `test_set_store_busy_limit` `:1663` | `fs.clock()` / park clock | the last EIO is returned unchanged | `retry.rs:704-712` (first attempt), `retry.rs:521-526` (parked item), `handlers.rs:573, :613` |
| Busy mark | thread-local `STORE_BUSY` `fs.rs:338`; `note_store_busy` `:348`; `clear_store_busy` `:362`; `take_store_busy` `:368`. Set at: `end_padded` `:2904`, `overlay_base` `:2985`, `stream_step_in` `:3060`, `step_io` `:3295`. **Not set at** `setattr_size_closed` `:4978` (a truncate of a closed file), nor at any `.map_err(|_| EIO)` of a metadata call (`:2951, :2998, :3315, :3352, :4813, :4836`). | n/a | n/a | n/a |
| Request gate wait | `gate_shared_bounded` `fs.rs:2449-2451`; `hold_shared_until` `:2554-2577` polls `try_read` with a pause of 1 ms doubling to 10 ms on the deadline clock | deadline clock | `None` then `Err(EIO)`; the handler does not run (`fuse_callbacks.rs:126-137`) | `serve` |

The write-path order in one request (`write_job`, `fuse_callbacks.rs:266-318`): `retry_or_park` -> first attempt on the request thread: `throttle_write` (no lock) -> `serve` (commit gate shared) -> `handle_write_admitted` (`handlers.rs:510-531`) -> `write_logged_admitted` -> `write_in_cell` (`fs.rs:3772`). Phase B of a step does its store I/O with the cell unlocked **but still inside the shared commit gate**.

### 2.2 Engine and chunk store (the source of `Busy`)

| Item | Limit and where | Clock | Error | Mapped by |
|------|-----------------|-------|-------|-----------|
| `Tuning::slot_wait` | 10 s default, `storage-engine/src/store.rs:429` (field `:322`). No production setter: the mount uses the default (`grep slot_wait` finds only tests, the default, and docs). | store clock `self.store.clock` (`writer.rs:1859`), waited in slices (`SliceScope`, `writer.rs:2008-2012`): real time with `SystemClock`, virtual with `ManualClock` | `Error::Busy(slot_wait)` `writer.rs:1862-1864` | `chunk-store/src/engine.rs:229` -> `timed_out` (`lib.rs:56-60`, an `Io` of kind `TimedOut` holding `StoreWaitTimeout`); recognised by `is_store_busy` (`lib.rs:86-95`, also through an `io::Error` wrapper) |
| Where `slot_wait` applies | `store_in` `writer.rs:1798-1915`: the deadline is **one per put call** (`:1816`, set at the first turn `:1860`). Applies to a full pack of many objects (`seals_in_flight` 2, `store.rs:422`), and to large packs only when `background_uploads` is off. | | | |
| Unlimited slot waits | `background` large packs, and `slot_backpressure` (`wait_for_slots`), `writer.rs:1852-1856` -> `wait_slot(fl, large, None)` = `core.slot.wait(fl)` `:2005` (a condvar wait with no clock, no tick) | none | none | n/a |
| Inline pack upload | A put that fills a pack of many objects uploads it on its own thread: `return job.map_or(Ok(()), |j| self.upload(j))` `writer.rs:1913`. The upload has no time limit; a failed pack stays in `fl.packs` and the next wait uploads it again (`claim`, `writer.rs:1970-1979, 1993-1999`). | none | the backend error | engine `map_err` |
| `Writer::flush` (`ChunkStore::sync`) | `writer.rs:2147-2194`; waits for every sealed pack with `seq < upto` to be durable; a condvar wait with no clock and no limit (`:2188`). `ChunkStore::sync` takes only the read side of the writer slot (`engine.rs:495-504, 760-775`), so puts go on. | none | the first upload error | engine `map_err` -> commit `Corrupted` |
| `is_failed` | A lost lease sets the front failed for good (`engine.rs:486-491`). Not a contention error. Do not treat it as busy. | | | |
| WAL write wait | `wal::wait_for` / `WriteWaitTimeout` exist only under `#[cfg(test)]` (`metadata/src/wal/mod.rs:240-252`). No production wait of the write log can give a timeout. | | | |

### 2.3 Release

| Step | Where | Error and limit |
|------|-------|-----------------|
| FUSE callback | `fuse_callbacks.rs:533-558`; `release_request` `:143-145` strips the deadline; reply `Errno::EIO` on any Error `:554` | no retry; no deadline |
| Handler | `handlers.rs:329-337`: `release_logged`; any `Err` -> `EmptyResult::Error(EIO)` | the errno is dropped |
| Core | `fs.rs:4333-4356` (take handle `:4352`, `release_write` `:2234`, `leave` `:2222`, `finalize` `:2259`, `finalize_steps` `:2285`) | `finalize_steps` can fail with `wait_step` (`:2297`: 15 s no progress, 120 s), `rebase_unlocked(...)?` (`:2319`, store error, marked busy if busy), `flush_cell(FlushIo::Step)` (`:2323`), `empty_rule` (`:2327`), `stream_step` (`:2317`). |
| After a failure | The cell is not retired when its state is dirty (`fs.rs:2262-2264`, WR-04) and stays in the map with no write handle. The flusher steps such a cell ("a dirty cell with no write handle (a failed last release) is stepped like any other", `fs.rs:4262-4264`). The write log still holds the bytes. No `Release` record is logged (`fs.rs:2242`). | data is not lost; the application sees EIO from `close()` |

### 2.4 Write-log replay (`oplog.rs`, `mount.rs`)

| Record | Where | Retry? |
|--------|-------|--------|
| `Write` | `oplog.rs:378-389` calls `handle_write` (no retry); a failed `handle_open` is counted as "skipped" and the record is dropped `:381-384` | none |
| `Flush` | `oplog.rs:390-396` -> `handle_flush` -> `busy_retrying` (`handlers.rs:343-345, 598-630`) | yes (60 s) |
| `Release` | `oplog.rs:397-403` -> `handle_release` | none; EIO becomes `bad("release")` and stops the replay |
| `Truncate` | `oplog.rs:404-412`: `let _ = handle_release(..)` ignores the error; a failed open is "skipped" | none, and the error is lost |
| End of replay | `Replayer::finish` `oplog.rs:291-296` ignores every release error | none |
| Caller | `mount.rs:301-334` `recover_pending`: a replay error returns "write log replay failed" and the mount does not start (`:315-320`); the commit after the replay (`:323-329`) has no retry either. The journal is unchanged, so the next start tries again. | whole-mount retry by the operator |
| Replay mode | `replay_guard` sets `replaying` (`fs.rs:2138-2142`): no record is logged `:2125`; `write_logged` pays the budget at once (`Admit { pay: true }` `fs.rs:3743`); no flusher runs, so a replayed write pays with its own file steps. Replay runs with no `RequestScope`, so `request::clamp`/`expired` do not cut anything. | |

### 2.5 Flusher (`flusher.rs`, `fs.rs`)

| Item | Where | Behavior |
|------|-------|----------|
| Pass | `flush_pass` `flusher.rs:218-279`; interval `FLUSH_PASS` 100 ms `fs.rs:196` on `ctl.clock` | one step per candidate per pass |
| Step | `flush_step` `fs.rs:4265-4287`: takes the commit gate shared **unbounded** (`gate_shared`, no deadline), locks the cell, `clear_store_busy`, `free_dirty`; skips a cell with a step in flight or a writer at the cap (`:4268`) | never waits for a step token |
| Busy | `Err(_) if take_store_busy()` -> `FlushStep::Busy` (`fs.rs:4282`) -> `flusher.rs:303-314`: counted as `busy`, **not** an error; back-off `note_failed` (`fs.rs:1195-1200`: 100 ms doubling to `FLUSH_RETRY_MAX` 30 s `:204`) | no EIO |
| Failure | any other `Err(e)` -> `FlushStep::Failed(e)` -> `errors` (`flusher.rs:315-326`) = the `flusher_errors` of the S7 line. Sources of a non-busy `Err` from `free_dirty` (`fs.rs:4294-4301`): a store error that `is_store_busy` does not recognise, `stamp_content`/`modify_inode` errors (`fs.rs:4561-4569`), `forced_fail` (`:1971`), and an EIO from `rebase_cell` that has no busy mark (section 1, finding 8). `free_dirty` maps every inner error to plain `EIO` `:4300`. | the cell goes into back-off; the dirty data stays |
| `stuck` | `flusher.rs:276`: a pass that published nothing and had an error or a busy step sets `pass_stuck`, which makes throttled writers stop waiting and pay (`fs.rs:2514-2517`) | |
| Stop | `stop_flusher` `fs.rs:4135-4150` joins the thread; the join waits for at most one step | |

### 2.6 Commit (`commit_timer.rs`, `ctl.rs`, `metadata/src/store.rs`)

| Item | Where | Wait, limit, error |
|------|-------|--------------------|
| Entry points (4) | the timer thread `commit_timer.rs:133-166`; `root commit` `ctl.rs:574-625` (`commit_now` at `:602`); the final commit `test_destroy` `fs.rs:6289-6322` (`self.meta.commit()` `:6312`; false = unclean stop); the commit after replay `mount.rs:323-329` | |
| Pre-gate sync | `let _ = fs.content().sync()` `commit_timer.rs:104`; the error is dropped on purpose (the commit sees it again). Not counted in `total` (`w` is read after it, `:108`). | `Writer::flush`, no limit |
| Gate | `gate.write()` `commit_timer.rs:113` (std `RwLock`, no timeout, no deadline). A queued commit is counted in `test_gate_exclusive_waiters` (`fs.rs:1915-1917`). The comment at `commit_timer.rs:48-55` (#332) says a new shared request can take the gate before the woken writer runs. | the wait is as long as the longest shared holder |
| Cut (gate held exclusive) | `commit_cut_begin_with` `fs.rs:4619-4745`: `flush_cell(FlushIo::Locked)` for **every** cell `:4628` (a store put under the exclusive gate and the cell lock; a store error becomes `Corrupted("cut: flush of open file N failed: errno E")` `:4630-4632`), the re-log of overlay extents in pieces of `RELOG_PIECE` 1 MiB (`fs.rs:127`, loop `:4685-4739`), `begin_commit_with` (`store.rs:1176-1243`, write-log cut) | measured 182.8 ms at most in the S7 row; reported as `hold_ms` |
| Finish (gate released) | `commit_cut_finish_outcome` `fs.rs:4599-4605` -> `finish_inner` `store.rs:1262-1412`: tree applies and node puts (`NodeWriter`, first error kept, `:1337` "commit: node write failed"), `begin_put_sync` (`:1359`, returns the error kept by any earlier hot-path put), `begin_commit_sync` (`:1361`), `cs.sync()` (`:1363`), `pre_root_sync` = `cs.sync()` again (`:1366-1369`, `fs.rs:1576`), `commit_head` (`:1381`; journal `sync` then `commit_branch`, `wal/journal.rs:194-208`) | no time limit; every error is a `MetaError::Corrupted(String)` |
| Retry | the timer logs "commit failed" and tries again at the next interval (`DEFAULT_COMMIT_INTERVAL_SECS` 30, `commit_timer.rs:39`; `:161`). The edits that `p` took are dirty again on an error before the install (`store.rs:1248-1249`). `root commit`, the commit after replay and the final commit do **not** try again. | |
| Log fields | `[commit-timer] committed: gate_wait_ms hold_ms total_ms relog_bytes` (`commit_timer.rs:157-159`); `[commit-cut] begin_ms relog_bytes relog_ms` (`fs.rs:4742`); `[commit-cut] finish_ms=` (`fs.rs:4603`). S7 prints `commit_hold_max_ms`, `commit_total_max_ms`, `commit_gate_wait_max_ms` (`stress_harness.rs:2476`). `chunk_store::LOG_SYNCS` adds `[pack] sync of N bytes took M ms` (`engine.rs:760-773`, `lib.rs:151`). | already there; no new probe is needed for a first run |

### 2.7 The progress watch (a hard constraint for any longer wait)

- `SUBMIT_WAIT` 200 s (`pool.rs:47`) and `DRAIN_WAIT` 200 s (`pool.rs:52`): the daemon calls `process::abort()` when the workers show **no progress** for that time while `submit` waits or while `destroy` drains. Progress = a job ends, a store put or read **starts** on a job thread (`with_current_progress`, `pool.rs:162-185`), `pool::tick()` (`pool.rs:201`; `wait_step` calls it when the step moved, `fs.rs:735-737`; the retry thread calls it after each attempt, `retry.rs:454`), or `uninterruptible` work in flight (`pool.rs:210`).
- The arithmetic in the doc of `SUBMIT_WAIT` (`pool.rs:40-47`) is "120 s request deadline + 10 s store wait + 0.2 s throttle = 130.2 s, margin 69.8 s". A wait with no time limit breaks that sum. It is safe only if each long wait counts as progress, or the abort is what the owner wants for a stuck store.
- The retry park has one thread, `slicefs-retry-0` (`retry.rs:495-545`), so one attempt that blocks (a slot wait of 10 s, or an unlimited one after #734) delays the parked requests of every other inode. The thread name is in `REQUEST_THREADS` (`pool.rs:231`): a panic there aborts the daemon.

---

## 3. From each wait to the FUSE reply

| Request | First attempt | Retry | Last error | Reply |
|---------|---------------|-------|------------|-------|
| `write` | `fuse_callbacks.rs:272-293` | `retry_or_park` (`retry.rs:659-720`): parks only when the result is EIO **and** the busy mark is set (`:700-702`); the retry thread runs `Req::attempt` (`retry.rs:610-618`); gives up after `store_busy_limit` 60 s or the request deadline (`retry.rs:521-526`, `give_up` `:622-633`) | `WriteResult::Error(e)` | `reply.error(Errno::from_i32(e))` `:307-309` (EIO, or EBADF/EFBIG) |
| `flush` | `:162-185` | same | `EmptyResult::Error` | always `Errno::EIO` `:179-182` |
| `fsync` | `:190-220` | same, then `fsync_wal` | | always `Errno::EIO` `:209-216` |
| `release` | `:533-558` | **none** | | always `Errno::EIO` `:552-555` |
| replay | `oplog.rs` | `Flush` only | | mount refuses to start |
| commit (timer) | `commit_timer.rs:158-161` | next interval | | log line only |
| commit (`root commit`) | `ctl.rs:602` | none | | "commit failed: ..." to the operator |
| commit (final) | `fs.rs:6312` | none | | `final_commit_ok` false |
| flusher | `flusher.rs:284-335` | back-off per cell | | counters and a log line; no reply |

Test-only blocking retries that production does **not** use: `handle_write_retrying` (`handlers.rs:558-590`, used by the S7 harness at `stress_harness.rs:2376`) and `busy_retrying` (used by `handle_flush`, so by replay and by `handle_fsync`).

---

## 4. Fix seams, by issue

### #734 slot wait (storage-engine, do it first)

- Change point: `store_in` `writer.rs:1852-1867`. The `Busy` return at `:1862-1864` is the only place that gives `Busy` to the mount. The no-limit branch already exists (`:1853-1856`, flag `slot_backpressure`); #734's question is whether the 10 s is a design rule or an accident. Nothing in `store.rs:315-322` or `error.rs:34-36` ties it to the lease or to crash safety: it is a pure back-pressure bound (the same wait is already unlimited for a seed and for large packs).
- Deadlock check: the waiting put holds no lock (`drop(opens)` `:1839`; `wait_slot` takes `fl` and releases it in the condvar), and every slot holder ends well or with an error (`upload` `writer.rs:3049-3077` notifies `slot` in both cases). The wait for a pack of many objects can therefore have no limit, as for large packs. RAM stays bounded by the slot count.
- Cost of removing the limit (must be handled in the same plan): `wait_slot(None)` uses `core.slot.wait(fl)` with no clock slice and no pool tick (`writer.rs:2005`). Under a `ManualClock` it is invisible to the clock (as `a_writer_that_waits_for_slots_gives_no_busy` shows with `Spy::has_sliced`, `seal.rs:416-425`), and for the daemon it is invisible to the progress watch (section 2.7). Decide explicitly whether a stuck upload should abort after 200 s (today's design for no progress) and make the waiter tick if not.
- Tests that assert the old behavior and must change: `storage-engine/tests/seal.rs:343` (`a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy`), `:435` (`a_slot_wait_ends_on_the_store_clock`), `:997` (`a_large_put_gives_busy_after_slot_wait`, background off), `store_busy_tests.rs` (sets `slot_wait = STORE_WAIT`, `:82`, and `:343` "a store that stays busy ends the write with EIO at the limit"), `chunk-store/tests/front_bounded_memory.rs:150-155`, `stress_harness.rs:1316-1320` (asserts virtual time stays under `slot_wait`), `docs/user/limits.md:273-285`. The template for the new test is `seal.rs:387-430` (`a_writer_that_waits_for_slots_gives_no_busy`).
- After the change `Error::Busy` and `is_store_busy` stay: the `background_uploads`-off path and other backends still need them, and `note_store_busy` is the contract of #422.

### #655 step contention (slicefs `fs.rs`)

- Spec text: after K dropped steps run the step "the pessimistic way" (cell locked, or the only step allowed to publish), and a waiter must not fail while the step makes progress. Counters for dropped steps and fallbacks must be visible in stats (`FlusherStats` is at `fs.rs:1123`, read by `test_flusher_stats` `:1920`).
- Three EIO exits to remove or convert: `STEP_TRIES` in `write_in_cell` `:3816` (and the same count in `setattr_size_open` `:5023`; `drain_lined_up` `:3123` only affects pending entries), the 120 s `STEP_WAIT_MAX` at `:741`, and the no-progress slice at `:741`. The request deadline (`:722, :738`) is a separate bound (REQUEST_MAX 120 s for a non-release request).
- The "one step in flight" token is the lock that a fallback must respect: `run_step` `fs.rs:694-702`, `wait_step` `:712-746`, `StepEnd` `:636-652`. `cap_writers`/`enter_cap` (`:750-763`) already implement "the step of a writer at the cap goes first"; the existing pessimistic locked path for the last release is `finalize_locked`/`rebase_step` (`fs.rs:2406-2430, 3148-3159`, "Only for `test_destroy`"), which holds the cell across I/O. Holding the cell across I/O on a request path is the cost the lock-free design (D-02) avoided; the issue accepts a fallback only after K drops.
- Production sources of a drop that I found (MEDIUM): an install by `flush_cell(FlushIo::Unlocked)` between Phase A and C of `to_overlay` (it moves `last_committed_root`, `fs.rs:2946`, `:4835-4838`), a size change or truncate, and `retired`. Other writers of a stream wait for the token (`:3828-3833`) and overlay writers at the cap wait for it (`:3869-3872`), so a drop in a row needs competing non-writer changes. I did not find a way to reach 16 in a row without a hook or an unusual mix; the forced-drop hook is the seam.
- Fix for the wait case: replace "no progress in one slice" with a check that does not depend on the put-start count. Options (decide in planning): count end-of-put and end-of-upload as progress (change in `chunk-store` `note_progress` callers, and call it in `Core::upload` completion), or count the store clock's wait slices of the holder, or drop the rule and keep only the request deadline (and a bound by memory, not time, for a release). Any option must keep `pool::tick` feeding (`fs.rs:735-737`).
- Tests to change: `lock_free_io.rs:697-715` (`sixteen_dropped_stream_steps_give_eio` asserts EIO) and `lock_free_io.rs:875-937` (`a_writer_waits_for_a_step_while_it_makes_progress` asserts `Err(EIO)` for a step with no progress, line `:937`). Units `fs.rs:6375-6430` (`wait_step_ends_at_the_request_deadline`, `..._manual_clock`) keep the deadline semantics.

### #422 busy store in release, replay, commit (slicefs, metadata)

- **Release**: add the retry inside `fs.rs` around `finalize` (not around `release_logged`). Design constraints: release has no request deadline (`fuse_callbacks.rs:143-145`, PR #408) and must free its handle; the handle and `write_handles` are already gone when the finalize fails, so the retry state is "a cell with `write_handles == 0`, not retired, not clean". Two shapes: (a) loop in `release_write` with `clear_store_busy`/`take_store_busy`, pause with no lock held (the cell guard must be dropped: `request::pause` with a lock held is a debug-assert, `handlers.rs:582-586`), or (b) park the finalize on the retry park with the cell as the item. (b) fits `retry_or_park` (`retry.rs:659`), but the item key is the inode and the first attempt currently runs on the request thread.
- **Replay**: wrap `Write` and `Release` like `Flush` (`oplog.rs:386, :399`). Replay is single-threaded before the requests start, so the blocking `busy_retrying` shape (`handlers.rs:598-630`) is enough; its pause uses `fs.clock()`. Also decide the `Truncate` and `finish()` release errors that are ignored (`oplog.rs:405-410, :291-296`): a busy store there silently loses the finalize of a replayed file.
- **Commit**: the busy information is lost in strings (finding 7). Two places keep a typed error today: `NodeWriter::result()` returns an `io::Error` (`store_io.rs:160-163`) before `finish_inner` wraps it at `store.rs:1337`; `begin_put_sync` returns the kept `io::Error` before `store.rs:1359-1360` wraps it. `chunk_store::is_store_busy` works on an `io::Error` chain (`lib.rs:86-95`). The cut part runs on the thread that took the mark, so `take_store_busy()` is valid right after `commit_cut_begin_with` fails at `fs.rs:4630`. Timer: already retried at the next tick, so the target is `root commit`, the commit after replay and the final commit (`test_destroy`: "false" must stay false only for a real failure).
- The commit holds the exclusive gate while it flushes streams (`fs.rs:4628`); a retry **inside** the cut would hold the gate for the wait. Retry outside the gate: re-run the whole commit (the failed commit leaves its edits dirty, `store.rs:1248-1249`).
- Docs: `docs/user/limits.md:273-285` states "write, flush and fsync wait and try again for up to 60 s, then fail with EIO"; it must change with the fix (docs go through `af:plain`).

### #170 find the cause (diagnosis first)

1. Re-run S7 on current code: `scripts/docker-linux-test/run.sh harness s7_budget_baseline` with `S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1 STRESS_SEED=1795492903707110156` (`run.sh:29, 132-142`; `stress_harness.rs:2283-2310`). Keep stderr: the lines that matter are `[FUSE] ... content store error`, `[FUSE] write: ... N steps in a row were dropped`, `[FLUSH] step of ino=... failed (errno ...)`, `[FUSE] write: the chunk store stayed busy for ...`, `[commit-cut] ... finish_ms=`, `[pack] sync of ...` (turn on `chunk_store::LOG_SYNCS`; the harness does not). `S7_STORE_WAIT_MS` is ignored now (`stress_harness.rs:2308-2314`).
2. The harness commit is `timed_commit` with no retry (`stress_harness.rs:997-1017`), and its write is `handle_write_retrying` (60 s window, no request scope, so no 120 s deadline): in the harness a write EIO means "busy for more than 60 s" or "a non-busy EIO". The FUSE write goes through `retry_or_park` and the extra 120 s deadline.
3. Candidate causes for the 4 write EIO (all MEDIUM, none proven): (a) `STEP_WAIT` no-progress EIO behind a long inline pack upload (finding 2); (b) busy for more than `store_busy_limit` 60 s while a 45 s `Writer::flush` and slow uploads hold both ordinary slots (the 10 s per attempt and the pauses of `handle_write_retrying` add up); (c) a non-busy EIO from a store error that `is_store_busy` does not recognise (e.g. the metadata swallow of finding 8). For the 3 flusher errors only (c) or an `Err` with no busy mark is possible (`fs.rs:4282-4283`).
4. For 45.6 s: the log proves the time was in the finish part (finding 3). The split of `finish_inner` is the next measurement: `[commit-cut] finish_ms` plus `[pack] sync` lines. I did not find a long hold of the commit gate or of a cell lock in the current code that explains it.
5. The 124 MiB is explained by design: the budget is soft (`throttle_write` never fails, `fs.rs:4087-4090`) and the real bound is the hard cap per file (38 MiB x 4 = 152 MiB); `pay_budget` returns Ok when a step is skipped or dropped (`:4065-4072`, `:3180-3184`). It is not a bug by itself; the requirement "a bound on memory, not on time" is met by the hard cap, which makes a writer at the cap wait (`cap_step` `:3197-3208`).

---

## 5. Test seams

### 5.1 Clocks and waits

| Seam | Where | Use |
|------|-------|-----|
| `ManualClock` (`new`, `now`, `advance`, `drive(step, limit, f)`, `advance_until`, `track`, `sleep`) | `storage-engine/src/manual_clock.rs:196-370` | all new tests; `drive` pumps the clock while the calling thread blocks in a clock wait and panics at `limit`; `f` must block only in clock waits |
| `common::manual_app(manual, Tuning)` / `common::watchdog` / `common::new_fs_with_options` | `crates/slicefs-cli/tests/common/mod.rs:71, 78, 154` | build an `App`/fs on a `ManualClock` |
| `store.clock = manual` before `ChunkStore::new` | `store_busy_tests.rs:74-89`, `flusher.rs:414-422`, `seal.rs` (`store(...)`, `gated_store` `:892`) | the engine slot wait, the fs, the park and the flusher then read one clock |
| `SliceScope`/`Clock::slice` | `storage-engine/src/store.rs:52-66, 141-155`; `manual_clock.rs:515` | a condvar wait slices on the clock; **a wait with no slice (`wait_slot(None)`, `Writer::flush`, `commit_timer` `gate.write()`) is not moved by the clock** |
| `Spy` clock | `seal.rs:470-` | asserts whether a thread sliced on the clock |

### 5.2 Fault and hold hooks

| Case | Seam |
|------|------|
| Busy store (slot wait) | `MemShared::hold_writes(true)` / `held_writes` / `hold_with_no_cap(true)` / `fired(Switch::HoldWrites)` (`storage/src/mem_shared.rs:225, 230, 238, 151`), small `Tuning { pack_objects, seals_in_flight, slot_wait, pack_bytes }`. Complete rig: `store_busy_tests.rs:74-89` (`rig()`), `with_slow_disk` `:227-265`, `park_write`/`write_until_parked` `:469-523`, `a_parked_write_gives_up_on_the_manual_clock` `:660-690`. |
| Disk full / pack write error (a real, non-busy error) | `MemShared::set_space_left(Some(0))` (`mem_shared.rs:168`), used in `metadata/src/store.rs:3786-3809` |
| Step dropped | `test_drop_steps(n)` `fs.rs:1789`, `test_drop_every(k)` `:1794`; used at `lock_free_io.rs:404, 550, 706, 808, 1147, 1181`, `flusher_tests.rs:378` |
| Rebase step fails with EIO | `test_fail_steps(n)` `fs.rs:1807` (`forced_fail` `:1971`; used at `lock_free_io.rs:684, 1201, 1215`, `flusher_tests.rs:471, 1354, 1383`) |
| Step in flight and silent | `test_set_push_hook` `fs.rs:1761` (runs in Phase B of a stream step and of `flush_cell`), `test_set_rebase_hook` `:1731` (after the splice), `test_set_read_hook` `:1737`; example of a step that sleeps on the clock with or without puts: `lock_free_io.rs:875-947`. To model "an inline pack upload with no tick", have the hook call `clock.sleep(..)` with no `cs.put`. |
| Step wait slice | `test_set_step_wait(d)` `fs.rs:1801` (used at `lock_free_io.rs:884, 952`). `STEP_WAIT_MAX` has no setter: a test must run 120 s of virtual time (cheap on `drive`), or the fix adds a setter. |
| Busy retry window | `test_set_store_busy_limit(d)` `fs.rs:1663` |
| Throttle | `test_set_throttle_wait(ms)` (`fs.rs:1825-1827`); `test_pause_flusher` `:1816` |
| Park a request at a point | `test_set_pause_hook` `fs.rs:1774` with `Pause::{SizeClaimed, SizeStripeWait, EntryStripeWait, CommitGateWait, CommitGateReleased, ...}` (`fs.rs:388-408`; `CommitGateWait`/`Released` `:404, :407`); `test_set_request_hook` `:1894` |
| Commit queued behind a reader | `exclusive_wait()` `fs.rs:1915`, `test_gate_exclusive_waiters` `:1908`; `commit_timer.rs` tests `:166-` |
| Commit fails at a point | `DictMetadataStore::test_fail_next_commit_at(CommitFault::{BeforeSync, BeforeRoot, AfterApply, AfterInstall, BeforePreRootSync, AfterCommitObject})` `metadata/src/store.rs:100-118, 1025-1028, 1080-1085`. These faults are plain errors (`Corrupted`), not busy; a busy commit test needs a held pack write (`hold_writes`) or a helper that injects a `TimedOut`/`StoreWaitTimeout` error. `StoreIo::test_keep_put_error` (`store_io.rs:340-347`) keeps a put error for the next commit. |
| Busy mark in a unit test | `mark_store_busy_for_test` (`fs.rs:356-359`) is `#[cfg(test)] pub(crate)`: only unit tests inside `crates/slicefs` can use it (`retry.rs`, `handlers.rs:940-993`, `fuse_callbacks.rs:1395-1440`). Integration tests must make the store really busy (the rig above). |
| Flusher on the clock | `flusher.rs:380-411` (advance waits for the first pass; `#489`), `flusher_tests.rs` |
| Replay | `oplog::replay` / `replay_stream` / `replay_log` (`oplog.rs:221-264`), unit tests `oplog.rs:419-554`; `recover_pending` `mount.rs:301` |

### 5.3 Rule for the new tests (from `PROJECT.md`)

"Each fix has a test on virtual time that fails before the fix. No timeout is raised and no retry is added to hide a cause." The gate `scripts/time-inventory.sh --gate` fails a fixed real wait in `slicefs` and `storage-engine` tests (`PROJECT.md:21`). Event waits use `until`/`watchdog`, not `sleep`.

---

## 6. What NOT to change

- **Store format 11 is frozen** (`PROJECT.md:15`). None of the four fixes needs a format change. Do not change the pack layout, the `Op` encoding (`oplog.rs:157-160, 188-191`), the journal records or the metadata key layout. No new `Op` record type: replay of a log written by `v2.6.0` and later must keep working, and a fixture store made by `v2.6.0` is read in CI.
- **Do not raise a timeout or a retry count to hide a cause** (`PROJECT.md:41`; owner rule "cure causes, no longer timeouts"). Replace the rule, do not move the number: `STEP_TRIES`, `STEP_WAIT`, `STEP_WAIT_MAX`, `STORE_BUSY_RETRY_MAX`, `slot_wait`, `REQUEST_MAX`.
- **Memory bound stays**: `seals_in_flight` and `large_slots()` (the RAM bound of the engine, `store.rs:241-259`), the per-file hard cap (`fs.rs:807-809`), `pool::QUEUE_BYTES` (`pool.rs:61`) and the park byte bound (`retry.rs:20-24`). "A bound on memory, not on time" means these stay and the time limits go.
- **Release has no request deadline and must free its handle** (`fuse_callbacks.rs:139-145`, PR #408). A retry in release keeps that. The `releasedir` path is untouched.
- **Do not hold a ranked lock across a pause** (`handlers.rs:582-586`, `debug_assert!(held().is_empty())`). The shared commit gate is taken per attempt (`serve`), never across a wait. A retry of the commit stays outside the exclusive gate.
- **Do not break the progress watch** (`pool.rs:47-52, 80-154`) or the `slicefs-retry-` panic-abort rule (`pool.rs:231`). A longer wait must tick, or the owner must accept the abort.
- **`FLUSH_STEP` 4 MiB and `FINAL_STEP` 8 MiB** are inputs of the RSS cap derivation (`fs.rs:171-180`, `CAP_MIB` 320 in `stress_harness.rs:2295-2299`: "do not change it to fit a later run"). Do not change them.
- **Do not weaken the data guarantees of the write path**: a write that is applied and logged does not fail afterwards (WR-01, `fs.rs:3988-3994`); an `O_APPEND` write must not apply twice (the error comes before the apply, `handlers.rs:548-552`; test `an_append_that_meets_a_busy_store_is_in_the_file_once`, `store_busy_tests.rs:321`).
- **GC and lease behavior**: `LeaseLost` is permanent (`engine.rs:486-491`); do not turn it into a retry. The collector's floor rule (`writer.rs:1937-1943`) depends on pack numbers being in `writing` until the first write ends: an upload retry must keep `Core::upload` as it is (`writer.rs:3049-3077`).
- **Stale comments to fix with the code** (not behavior): `STORE_WAIT` at `fs.rs:278, 291, 4133`, `pool.rs:44`, `retry.rs:38`, `lib.rs:107`, `store_busy_tests.rs:3-4`; the `STEP_WAIT` doc `fs.rs:274-279` ("a store wait of it that ended" is no longer counted); `handlers.rs:542-557` (says the FUSE write job parks; the function is test-only).

---

## 7. Order and dependencies for the roadmap

1. **Diagnosis run for #170** (no code): one S7 run with the seed and the debug lines of section 4. It decides whether finding 2 and finding 8 are real in current code, and which of (a), (b), (c) caused the 4 EIO. Cheap, and it gives the tests of the later phases their cause.
2. **#734** (engine, `writer.rs:1852-1867`, plus the progress question). It removes `Busy` for packs of many objects at the source and shrinks what #422 has to retry (only other backends and `background_uploads` off still give `Busy`). It changes the time arithmetic of `pool.rs:40-47`.
3. **#655** (`fs.rs` step waits and counters), including the stale no-progress rule. Independent of #734 in code, but a test for the wait case needs a silent step, which a held pack write on the engine now also makes.
4. **#422** (release, replay, commit). It depends on the decisions of 2 and 3: after them the only busy sources are the metadata puts and backends with a limit. The typed-busy change at the commit (finding 7) and the swallowed-busy check (finding 8) belong here. The release retry is the largest design item.
5. Docs: `docs/user/limits.md:273-285` and the stale comments, last, through `af:plain`.

**Research flags for planning:**
- #422 release retry shape (loop in `release_write` vs park): needs a short design step; the owner rule "ask for one-way doors" does not apply (reversible), so spike if unclear and report.
- #655 progress definition for `wait_step`: decide with a spike that holds a pack write (`hold_writes`) inside a step on `ManualClock`.
- Finding 8 (ZERO digest): needs a test first; if real it is a separate bug to file.
- #734 progress and abort: owner call on whether a stuck store should still abort after 200 s without progress.

---

## 8. Open questions and gaps

- Which of (a), (b), (c) of section 4 caused the S7 EIO is unknown; the run has no kept debug lines and used old code. No claim about it is HIGH.
- I did not run any test or build (read-only research). Test names above were found by reading; none was run to confirm it passes today.
- I did not trace the S3 backend (`s3://`): an upload there can be slower than a local disk, and the final commit "needs a longer stop timeout" (`PROJECT.md:28`, #760). The slot-wait fix applies to it too, but its latency profile is not measured here.
- Pause granularity: `crate::request::pause` is a clock sleep (`request.rs:137-145`); a release retry loop on the request thread blocks a worker (with `--workers 1` the reader thread). Whether a release may block a worker for long is a design question for #422 (the park exists for that reason, `retry.rs:1-8`).

## Sources

- Code read at the lines cited above (branch `gsd/v2.10-start`): `crates/slicefs/src/{filesystem,handlers,retry,request,pool,flusher,commit_timer,fuse_callbacks,oplog,mount,ctl}.rs`, `crates/storage-engine/src/{writer,store,error}.rs`, `crates/chunk-store/src/{lib,engine}.rs`, `crates/metadata/src/{store,store_io,refs}.rs`, `crates/metadata/src/wal/{mod,journal}.rs`.
- Tests read: `crates/slicefs-cli/tests/{store_busy_tests,lock_free_io,stress_harness,flusher_tests}.rs`, `crates/storage-engine/tests/seal.rs`.
- Issues #170, #655, #422, #734 (`gh issue view`), HIGH.
- Run evidence: `.planning/milestones/v2.2-phases/21-worker-pool/runs/s7-memory-diagnosis.log` (line 68) and `s7-memory-diagnosis-NOTES.md` (lines 32, 75-77), HIGH for the numbers, old code.
