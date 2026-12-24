# Project Research Summary

**Project:** SliceFS, milestone v2.10 "Writes do not fail under load" (#170, #655, #422, #734)
**Domain:** Write path of a Rust FUSE dedup file system: waits, limits and retries between a write request and the pack store
**Researched:** 2026-12-22 (files dated 2026-12-22 and 2026-12-23)
**Confidence:** MEDIUM overall. The code map is HIGH. The cause of the S7 failures is still unproven. Two possible data-loss bugs are unverified.

## Executive Summary

v2.10 needs no new technology: no crate, no tool and no store-format change (format 11 stays frozen). All four issues share one root cause. A wait has a fixed time counted from its start, and at the limit it turns into EIO or `Busy`. Mature systems (Linux dirty throttling, ZFS write delay, NFS `hard`) make the writer sleep, size the sleep by dirty bytes, and have no "busy" errno. POSIX has none for `write`, `close` or `fsync` either.

**Owner decision, settled:** every wait ends. A wait ends with an error only after a set time with NO progress from the store. This is the stall limit, default 60 s, equal to the existing `STORE_BUSY_RETRY_MAX`, on the injected `Clock`. Fixed wall-clock limits on a store that still makes progress go away. This replaces FEATURES.md's "no time bound" wording and #422's "with a time limit" wording. ARCHITECTURE.md already designs for it.

The recommended approach (ARCHITECTURE.md) is one pure primitive, `Stall`, a no-progress detector. It comes with a store-wide progress count (`Core.done`, +1 per upload end) that every waiter reads. The layers are fixed in this order:
1. The waiters above the engine, so they stop giving a false EIO to a slow but live holder.
2. The engine slot wait (#734).
3. Release, replay and commit (#422).

#655 (step fallback) is independent and can run in parallel with step 3.

The main risks:
- **Stacked limits.** Each limit is justified by the one below it. Removing the 10 s engine limit alone makes the 15 s `STEP_WAIT` rule fire for the wrong reason.
- **Release retry.** A retry that wraps the release handler is a silent no-op.
- **Replay.** It may lose data silently today.
- **S7 cause.** The cause of the S7 EIO is unproven, so Phase 1 must measure before any fix claims to cure it.

## Where the research files disagree (and which side wins)

| Topic | Disagreement | Resolution |
|---|---|---|
| Where the 45.6 s commit went | FEATURES.md names the commit gate wait (`gate_shared_bounded`, 120 s) as a strong EIO candidate. ARCHITECTURE.md guessed slot waits under the exclusive gate (LOW). | **Measured evidence wins.** The S7 line shows `commit_gate_wait_max_ms=467.1`, `commit_hold_max_ms=182.8`, `commit_total_max_ms=45634.0` (old tree `1a0c354`). About 45 s was therefore in the post-gate finish: `cs.sync()` twice, the journal sync and `commit_branch` (`finish_inner`, `store.rs:1262-1412`). It was not the gate and not the cut. Drop the "gate held 45 s" story. Drop the "put-light exclusive gate" phase unless Phase 1 shows slot waits under the gate on current code. |
| Evidence age | The S7 run used old code, before the v2.5 engine and PR #278. Several comments still cite the removed `STORE_WAIT`. | Every EIO cause must be found again on the current tree. No cause is HIGH yet. |
| Fallback shape for #655 | ARCHITECTURE.md picks option A: run the step with the cell lock held after K drops. PITFALLS.md (P7) says never hold the cell lock across I/O on a request path, and prefers a single-publisher token. ARCHITECTURE.md shows a token alone is not enough, because flush and fsync never wait for the token and repeated flush installs are the real source of repeated drops. | Choose A: locked step, default K=3, rare path. Spike first with a test that a reader of the same file and a queued commit are not blocked beyond the stall limit. If the spike fails, use PITFALLS' token plus a flush exclusion. |
| Timer commit retry | ARCHITECTURE.md adds `commit_retrying` for the timer too. STACK.md and PITFALLS.md (P12) say the timer already retries at its 30 s interval. | Add no loop for the timer. Retry only `root commit`, the commit after replay and the final commit. |
| `CreditGate` | ARCHITECTURE.md adds it. STACK.md says the 124 MiB dirty peak is explained by design (soft budget, per-file hard cap of 38 MiB x 4) and is not a bug. | Make it conditional on Phase 1 evidence (owner decision 2). Do not build it before it is needed. |
| `REQUEST_MAX` and the pool margin | FEATURES.md asks what replaces `REQUEST_MAX`. ARCHITECTURE.md makes it a sliding deadline and restates the pool bound as `SUBMIT_WAIT > 3 x stall_limit`. | Follow ARCHITECTURE.md. It matches the settled owner decision. |
| Hand-back lever to the mount | PITFALLS.md (P1, P2, P10) wants a way to give the thread and gate back during a long engine wait. ARCHITECTURE.md has it as `slot_yield` (10 s). | Same idea. Whether to keep a 10 s number is owner decision 3. |

## Key Findings

### Recommended Stack (STACK.md: code map, no new technology)

No new dependency. Every fix changes existing code.

- **Three kinds of wait end in EIO.** Only the engine slot wait (`Error::Busy`) sets the busy mark that the retry layers read. The step waits (`STEP_WAIT` 15 s, `STEP_WAIT_MAX` 120 s, `STEP_TRIES` 16) and the request deadline (`REQUEST_MAX` 120 s) return plain EIO that nothing retries.
- **The `STEP_WAIT` no-progress rule is stale (MEDIUM).** Progress moves only at the start of a store put or read. A put that fills a pack runs the upload inline (`writer.rs:1913`), and a disk takes 10 to 40 s per pack in S7. A healthy holder looks silent, so a second writer gets EIO. This is a candidate for the S7 write EIO.
- **#734 is partly done already.** The slot wait is already unlimited for large packs with background uploads and for `wait_for_slots()` callers. #734 makes the third case (many-object packs in a mount) the same, with a stall limit.
- **Release and replay cannot take a plain retry.** `release_logged` takes the handle and lowers `write_handles` before `finalize`. A second call finds no handle and returns Ok.
- **The commit loses the busy type.** It turns a busy error into `MetaError::Corrupted(String)`.
- **Test seams are strong.** They include `ManualClock` plus `drive`, `MemShared::hold_writes`, `test_drop_steps`, `test_set_step_wait`, the `store_busy_tests.rs` rig and `CommitFault`.
  - `STEP_WAIT_MAX` has no test setter.
  - `mark_store_busy_for_test` works in unit tests only.

**Must not change:**
- Store format 11 and the `Op` encoding.
- `FLUSH_STEP` 4 MiB and `FINAL_STEP` 8 MiB, which feed the RSS cap.
- The memory bounds: `seals_in_flight`, the per-file hard cap and `QUEUE_BYTES`.
- Release having no request deadline (PR #408).
- `LeaseLost` being permanent.
- No number is raised to hide a cause.

### Expected Features (FEATURES.md)

**Must have (table stakes):**
- A blocking write waits and never fails when the only cause is contention or a busy store.
- Contention on one file never drops a write: optimistic step, then a fallback that always finishes (#655).
- `flush`, `release`, `fsync`, replay and commit wait on a busy store (#422).
- Memory stays bounded while waiting: dirty budget, parked bytes, upload slots. The parked-queue space wait must stop ending in EIO at the request deadline.
- A wait ends on its event and uses the injected `Clock` (#734).
- A real store error still reaches the caller with an honest errno. `EAGAIN`, `EBUSY` and `ETIMEDOUT` for "busy" are anti-features.
- The operator can see a wait (a log line plus counters) and can end one. SIGKILL does not free a request the daemon already read, and `vendor/fuser` has a TODO for FUSE_INTERRUPT.
- `docs/user/limits.md` is rewritten through `af:plain`.

**Should have (differentiators):**
- A pressure metric in `slicefs report`.
- FUSE_INTERRUPT support (owner call, decision 4).
- A graded ZFS-style delay, only if S7 shows burst stalls after the fixes.

**Defer:**
- Graded delay, until a stall is measured.
- macOS FUSE-T/FSKit long-wait behavior (not researched).
- Part-level progress ticks from the backend, unless Phase 1 shows a real slow-pack case.

### Architecture Approach (ARCHITECTURE.md)

There is one cause (a wait counts from its start, not from its last progress) and one primitive, `storage_engine::Stall`. It is a pure detector, `observe(progress, now) -> bool`, on the injected clock.

- **Progress sources:** `Core.done` (upload ends, store-wide, because `with_progress` is thread-local), the step token's progress, and pool ticks.
- **Busy mark:** it moves into `chunk-store`, so any caller on that thread can ask after an error of any type.
- **Deadline:** `Request::Deadline` becomes sliding.
- **Pool bound:** `SUBMIT_WAIT 200 s > 3 x stall_limit`. Each wait ends at most `stall_limit` after its last progress and ticks the pool when it sees progress.

**Major components:**
1. `Stall`, `Core.done`, `Writer::progress()` and `ChunkStore::progress()`. These are pure additions.
2. Engine `store_in` on `Stall` for all three branches. `Tuning::slot_stall` replaces `slot_wait`. An optional `slot_yield` hand-back is added.
3. Patient waiters: a sliding `Deadline`, `wait_step` on `Stall` (delete `STEP_WAIT_MAX`), park items on `Stall`, and one generic blocking `retry_busy` for replay, harness and commit.
4. `release_detach` (once) plus `finalize_released` (repeatable), parked through `retry_or_park` with no deadline.
5. Whole-commit retry outside the exclusive gate for `root commit`, the post-replay commit and the final commit.
6. `StepPolicy` (`Optimistic`, `Fallback{after}`), injected, with counters `steps_dropped` and `step_fallbacks`.

### Critical Pitfalls (PITFALLS.md, ranked for the roadmap)

1. **Stacked limits (P1).** Removing `slot_wait` alone makes `STEP_WAIT` (15 s, no progress) and the pool abort fire for a live holder. Fix the waiters (Phase 3) before the engine (Phase 4).
2. **A release retry that wraps the handler is a silent no-op (P3).** Split detach from finalize and retry only the finalize. Keep per-inode order and no deadline.
3. **Possible silent data loss in replay (P4).** `Replayer::finish` and the `Truncate` arm do `let _ = handle_release(..)` (`oplog.rs:290-296, 404-410`).
   - `recover_pending` then commits through the metadata store directly (`mount.rs:322-329`), not through the cut that flushes dirty cells.
   - `note_replayed` has already marked the records covered.
   - A failed finalize on a busy store can therefore drop data with no error. Confidence is MEDIUM: read, not run.
   - **Red test first:** a replay whose final release meets a busy store, then check the content after the next mount. If it fails, ship that fix before any retry work.
4. **Possible ZERO manifest digest on a busy metadata put (STACK finding 8).** `NodeWriter::put_with` and `StoreIo::put_with` turn a failed put into `ObjectKey::ZERO` plus a kept error.
   - `overlay_base`, `step_io` and `flush_cell` can install that digest with no busy mark.
   - The kept error fails one later commit, and the commit after it passes.
   - Confidence is MEDIUM.
   - **Red test first:** a Busy in a manifest-page put reaching an installed ZERO digest. If it is real, file it as a separate correctness bug.
5. **The engine wait holds locks and slots (P2, P6, P10, P15).** A put holds the engine slot read lock and possibly the shared gate while it waits. `close()` and lease renewal queue behind it. The one retry thread blocks head-of-line. The global `WINDOW` mutex (`chunk-store/file.rs`) is held across the put.
   - Wake slot waiters on close, on a failed store and on upload error.
   - A waiter on the retry thread must not wait for an event.
   - Drop `WINDOW` before the wait.
   - Add the rank assert to every new wait entry.
6. **A stop signal is not seen during a wait (P13), and a hang is silent (P11).** `is_shut_down` is set after the drains. Set a stop flag at the first signal and at `destroy` entry. Add always-on counters and one long-wait log line.
7. **Tests that encode the old limits (P17).** These must be rewritten, not deleted:
   - `seal.rs:343, 435, 997`
   - `store_busy_tests.rs:82, 343`
   - `lock_free_io.rs:697-715, 875-937`
   - `front_bounded_memory.rs:150-155`
   - `stress_harness.rs:1316-1320`

   Each new test fails before its fix, uses `ManualClock` or events, and keeps `time-inventory.sh --gate` green.

## Implications for Roadmap

There are seven phases. Numbering is relative, and the roadmapper assigns real numbers. Each of Phases 4 to 7 ships a virtual-time test that fails before the change.

### Phase 1: Evidence, counters, red tests
**Rationale:** It settles what actually failed on current code and gives every later phase its cause and its red test. There is no behavior change.
**Delivers:**
- Counters per EIO source: slot Busy, `wait_step` slice vs max, `request::expired`, gate deadline, `STEP_TRIES`, and flusher non-busy errors.
- Gate-hold timers, plus `steps_dropped` and `step_fallbacks` counters (the #655 done-when).
- One S7 rerun on current code: `run.sh harness s7_budget_baseline`, seed `1795492903707110156`, `S7_THREADS=4 S7_FILE_MIB=2048 S7_FLUSHER=1`, `LOG_SYNCS` on, stderr kept.
- A split of `finish_inner` time (`[commit-cut] finish_ms`, `[pack] sync`).
- Red tests: replay loses data on a busy final release (P4), the ZERO digest reaches an install on a busy manifest put (STACK 8), and the stale 15 s rule (a holder in a long inline upload, a second writer gets EIO).

**Addresses:** #170 (causes of the 4 write EIO, the 3 flusher errors and the 45.6 s commit), and the #655 stats.
**Avoids:** P4, P11, P18, and repeating the lost-debug-lines failure of #170.

### Phase 2: Stall primitive and progress sources
**Rationale:** Everything else reads these. The changes are pure additions.
**Delivers:**
- `Stall`, `Core.done`, `Writer::progress()` and `ChunkStore::progress()`.
- The busy mark moved into `chunk-store`.
- `Config::stall_limit` (flag, env, TOML, default 60 s), validated: `SUBMIT_WAIT > 3 x stall_limit`, and waiter limit >= engine limit.
- A stop flag set at the first signal and at `destroy` entry.

**Avoids:** P13, P1 (the progress contract).

### Phase 3: Patient waiters in slicefs (before the engine change)
**Rationale:** With engine waits up to 60 s, today's 15 s no-progress slice gives a false EIO to every waiter of a slow holder.
**Delivers:**
- A sliding `Deadline`.
- `wait_step` on `Stall`, with `STEP_WAIT_MAX` deleted.
- A generic blocking `retry_busy`.
- Park items on `Stall`.
- The gate wait and the parked-queue space wait on a progress count, so they no longer give EIO at `REQUEST_MAX` while the store moves.
- `pool::tick()` where progress is seen.

**Addresses:** the #655 wait case and the #422 stop rule.
**Avoids:** P1, P8, P9, P20.

### Phase 4: Engine slot wait (#734)
**Rationale:** It is one cause with one change point (`writer.rs:1852-1867`). It removes `Busy` for many-object packs at the source and shrinks what #422 must retry.
**Delivers:**
- `store_in` on `Stall` for all three branches, with `slot_stall` replacing `slot_wait`.
- Wake-ups on close, lease loss and upload error.
- `WINDOW` not held across the put.
- Optional `slot_yield` (decision 3).
- The old tests rewritten.
- Tests on a fake backend:
  - Uploads end every 59 s for 10 rounds: no `Busy`.
  - No upload ends: `Busy` at exactly `slot_stall`.
  - Lease lost during a wait.
  - `close()` during a wait.
  - Lease renewal during a wait.

**Answers #734:** the 10 s is not a lease or crash-safety rule. It is an accidental real-time timeout ported from the old store (plan 41-28).
**Avoids:** P1, P2, P6, P10, P15, P19.

### Phase 5: Release, replay, commit (#422)
**Rationale:** It needs the stop rule (Phase 3) and the source busy mark (Phase 2). Release is the largest design item.
**Delivers:**
- The P4 fix first: `finish` and `Truncate` return errors, and `note_replayed` is skipped for a record whose inode could not be finalized.
- `release_detach` plus `finalize_released`, parked through `retry_or_park`.
- Replay `Write`, `Release` and `Flush` on `retry_busy`.
- Whole-commit retry for `root commit`, the post-replay commit and the final commit, outside the exclusive gate, keeping the typed busy error.
- The ZERO-digest fix, if Phase 1 proved it.
- Crash-suite proof for whole-commit retry after a made cut (`crash_inproc/fault.rs`).

**Avoids:** P3, P4, P5, P12, P22.

### Phase 6: Pessimistic step fallback (#655)
**Rationale:** It is independent of Phases 4 and 5 in code and can run in parallel with Phase 5. It needs the Phase 1 counters and Phase 3 for the wait case.
**Delivers:**
- `StepPolicy` injected through `App`/`Config`: key `write.step_fallback = off | <n>`, default 3.
- Locked variants of `to_overlay` and the size read.
- All four `STEP_TRIES` sites handled: `write_in_cell`, `drain_lined_up`, the post-apply loop and `setattr_size_open`.
- Tests with `test_drop_steps` at K = 15, 16, 17 and 1000.
- A test that file B is not blocked while file A falls back.
- A rank-checker and stress-harness (`drop_every`) deadlock test.
- A real-contender test (a writer plus an fsync loop), not hook-only.

**Avoids:** P7, P8, P14, P21.

### Phase 7: Close #170, admission (conditional), docs
**Rationale:** It comes last because it needs the measured causes and a store that waits properly.
**Delivers:**
- An S7 rerun after the fixes.
- The slow-disk check (real or throttled device, Docker volume, build before throttle), by hand and not in CI, recorded in the issue.
- `CreditGate`, only if Phase 1 or this run shows it is needed (decision 2).
- `docs/user/limits.md` rewritten through `af:plain`:
  - It says a wait lasts while the store makes progress.
  - It has a table of what can still fail.
  - It says no errno means "busy".
  - It lists the operator escapes: `umount -f`, the fusectl abort and the stop signal.
- Stale `STORE_WAIT` comments fixed in `fs.rs`, `pool.rs`, `retry.rs` and `lib.rs`.
- A mapping-gate test: no EIO from the busy mark in the write path.
- A by-hand FUSE kernel-timeout check, noted in the docs.

### Phase Ordering Rationale

- Evidence comes first because the S7 run is on old code and no cause is HIGH.
- Primitive, then waiters, then engine. Removing the engine limit before the waiters are patient creates the false-EIO and pool-abort failure (P1).
- Release, replay and commit come after the engine. After #734 the only busy sources left are metadata puts, `background_uploads` off, and other backends.
- #655 runs in parallel because it is a lock-protocol change in `filesystem.rs` with no dependency on the engine.
- Docs come last, once the counters and log lines exist.

### Research Flags

Phases likely needing deeper research or a spike during planning:
- **Phase 1:** the S7 rerun and the `finish_inner` split are the research. The 45.6 s cause is unknown (LOW).
- **Phase 4:** check the backends (`storage/shared.rs`, `storage-s3/shared.rs`) for a hidden wait that the stall rule would hide. Also settle progress granularity (decision 1).
- **Phase 5:** the release retry shape (park vs loop) needs a short design step or spike. Whole-commit retry after a made cut needs crash-suite proof.
- **Phase 6:** a spike of locked step vs token, measuring the effect on a reader and a queued commit.
- **Phase 7:** `CreditGate` semantics (reserve/release, fairness, `--workers 1`) need a design review before code, if it is built at all.

Phases with standard patterns (skip research-phase):
- **Phase 2:** a small pure primitive.
- **Phase 3:** mechanical once the primitive exists, and the rig and tests exist.

## Confidence Assessment

| Area | Confidence | Notes |
|---|---|---|
| Stack (code map) | HIGH | Every line reference was read in the current code. Three hypotheses are marked MEDIUM. No test or build was run. |
| Features | MEDIUM | External claims came through a summarizer and were not re-read from primary pages. macOS behavior was not researched. |
| Architecture | MEDIUM | It follows from the code and nothing is built. Progress granularity (pack end only) and whole-commit retry after a made cut are unproven. |
| Pitfalls | MEDIUM | Code-read items are HIGH or MEDIUM. The FUSE kernel timeout and macOS FSKit items are LOW. |

**Overall confidence:** MEDIUM

### Gaps to Address

- **Cause of the S7 EIO and flusher errors.** The candidates are the stale 15 s rule, busy for over 60 s while a 45 s flush holds the slots, and a non-busy EIO such as the ZERO digest. The Phase 1 run on current code decides it. No claim is HIGH until then.
- **Replay silent loss (P4) and the ZERO digest (STACK 8).** Both need red tests first. If either is real, file a separate bug and fix it before the retry work.
- **Whether the exclusive gate waits for slots on current code.** Phase 1 adds the counter `slot_waits_under_exclusive_gate`. The measured cut is about 183 ms, so assume no until shown.
- **Progress granularity on slow links** (decision 1). One 8-16 MiB pack that needs more than 60 s looks stuck.
- **S3 backend latency.** It was not measured. The final-commit stop timeout (#760) is not changed by this milestone.
- **macOS (FUSE-T/FSKit).** The behavior of a long-unanswered request was not researched. A by-hand check only.
- **Test names in STACK.md.** They were found by reading and not run.

## Owner Decisions Still Open

1. **Progress granularity.** Count only a whole-pack upload end as progress, or add a per-part tick from the backend (S3 multipart parts, chunked local write)? The whole-pack option has a floor of about 130-270 KiB/s at 60 s. The per-part tick means a slow link never looks stuck.
   - Recommendation: whole pack in v2.10, document the 60 s floor, and add part ticks only if Phase 1 shows a real case.
2. **`CreditGate` admission EIO.** May the new admission wait fail with EIO at a true stall, meaning no byte freed and no store progress for the stall limit? Without an error, memory is not bounded by the budget.
   - Recommendation: yes. Build the gate only if Phase 1 evidence needs it, because STACK.md says the 124 MiB peak is bounded by the hard cap by design.
3. **`slot_yield` hand-back (10 s) for `--workers 1`.** Keep a 10 s slot wait that returns `Busy` even while progress is seen, so the park can free the request thread and the shared gate? It is a hand-back, not a failure. Without it, `--workers 1` can block the only reader for up to the stall limit.
   - Recommendation: keep it, set by the mount only, with the engine default off.
4. **FUSE_INTERRUPT support.** Implement it (a change in `vendor/fuser` plus every wait loop) so a signal ends a wait with `EINTR`? Without it, a stuck store leaves an application in D state that SIGKILL does not free.
   - Recommendation: not in v2.10 if decision 5 is yes. Document `umount -f` and the fusectl abort.
5. **Abort for a truly stuck store.** After the stall limit with no progress, should the pool still abort the daemon? This is the existing 200 s watchdog: the log replays and the application sees `ENOTCONN`.
   - Recommendation: yes. Keep it as the only time-based end and make it progress-only, so a wait that merely sleeps does not tick. Keep the bound `SUBMIT_WAIT > 3 x stall_limit`.

## Sources

### Primary (HIGH confidence)
- Repository code at branch `gsd/v2.10-start`, as cited in the four research files:
  - `crates/slicefs/src/{filesystem,handlers,retry,request,pool,flusher,commit_timer,fuse_callbacks,oplog,mount,ctl}.rs`
  - `crates/storage-engine/src/{writer,store,error}.rs`
  - `crates/chunk-store/src/{lib,engine,file,sync}.rs`
  - `crates/metadata/src/{store,store_io,refs}.rs`
- Run evidence: `.planning/milestones/v2.2-phases/21-worker-pool/runs/s7-memory-diagnosis.log` (line 68) and `-NOTES.md`. The numbers are HIGH but the code was old (`1a0c354`).
- Issues #170, #655, #422, #734; `.planning/debug/170-eio-under-load.md`; `.planning/debug/resolved/file-writers-slot-busy.md`.
- Test files: `store_busy_tests.rs`, `lock_free_io.rs`, `stress_harness.rs`, `flusher_tests.rs`, `seal.rs`.

### Secondary (MEDIUM confidence)
- Linux kernel `mm/page-writeback.c`, FUSE docs and `fs/fuse/dev.c`; nfs(5); POSIX `write`, `close` and 2.9.7; OpenZFS transaction delay docs; Intel TSX fallback paths. FEATURES.md read these through a fetch summarizer.

### Tertiary (LOW confidence)
- FUSE request-timeout sysctls (`default_request_timeout`, `max_request_timeout`): units and first kernel version not confirmed.
- The btrfs ticket model and LWN IO-less throttling: search summaries only.
- macOS FUSE-T/FSKit behavior: not researched.

---
*Research completed: 2026-12-22*
*Ready for roadmap: yes*
