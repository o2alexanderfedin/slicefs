# Phase 70: Engine slot wait (#734) - Context

**Gathered:** 2026-12-25
**Status:** Ready for planning (owner decision O1 answered 2026-12-25: variant A)

<domain>
## Phase Boundary

A put of the engine waits for a free upload slot while the store makes progress. It fails with `Busy` only when no pack upload ends for the stall limit. This also applies on a slow disk or link. The 10 s `slot_wait` goes. This phase changes the engine (`storage-engine`), the front (`chunk-store`) and the start of a mount (`slicefs`). The waits above the engine changed in Phase 69. Release, replay and commit retries are Phase 71.

It delivers:
- ENG-01: one wait loop for the three cases of `Writer::store_in` (the bounded case, background large uploads, `wait_for_slots` backpressure). Each case ends with `Busy` only after `Stall` sees no store progress for the stall limit. Today the bounded case gives `Busy` at 10 s, and the other two cases have no limit.
- ENG-02: a waiting put wakes at an upload end, at an upload failure, at a lost lease and at `close()`. A waiting put does not block lease renewal. The global `WINDOW` lock of `chunk-store/src/file.rs` is not held during a slot wait.
- ENG-03: the mount sets a 10 s hand-back (`slot_yield`) on its writable front. A request whose put waits 10 s gets the busy result, goes to the retry park and frees its thread. The call does not fail: the park tries again while the store makes progress. The engine default has no hand-back.

Out of this phase: the unbounded waits of `Writer::flush` (see Deferred), release, replay and commit retries (Phase 71), the step fallback (Phase 72), the user page about waits (Phase 73), part-level progress ticks (owner decision 2026-12-23: progress is one whole pack).

</domain>

<decisions>
## Implementation Decisions

The owner delegates reversible technical choices. Each item below is **decided (reversible)** unless it says otherwise. One-way doors are in "Owner decisions needed" and are not decided.

### Wait rule
- **D-01 One wait loop for all three cases (decided, reversible).** `store_in` (writer.rs:1886) gets one wait for a full set of slots. The ordinary/small branch, the background-large branch and the `slot_backpressure` branch use it. Each turn, under the `flight` lock, it checks in this order:
  1. a slot is free: go on;
  2. the lease is lost: `Err(LeaseLost)`;
  3. the front closes: `Err(Stopped)`;
  4. `Stall` over `Store::progress` saw no change for `Tuning::slot_stall`: `Err(Busy(slot_stall))`, and +1 on `busy.slot_wait`;
  5. the calling thread is in a hand-back scope (D-10) and the hand-back time since the first wait turn has passed: `Err(Busy(yield))`, +1 on `busy.slot_wait` (D-13), and +1 on the writer count `slot_yields`.
  
  Otherwise the loop waits one slice. The stall check comes before the hand-back check, so a tie goes to the stall. The `Stall` and the hand-back start at the first wait turn of the put. They stay across turns and across a re-upload of a failed pack that the waiter runs itself (it keeps today's `claim` path at writer.rs:2102-2108).
- **D-02 Stall limit (decided, reversible; the field change is O1, answered: A).** `Tuning::slot_stall: Duration` replaces `Tuning::slot_wait`. The engine default is 60 s. A unit test checks that this default equals `slicefs::config::STALL_LIMIT_DEFAULT`. `App::open_store` (opener.rs:54-79) sets `store.t.slot_stall` from `HostPlaces::stall_limit()` (that is, `mount.stall_limit`) for each store that the `App` opens, as the approved milestone research says ("It feeds `slot_stall`, the park, ..."). Precedence: the rule of `ChunkStore::prepare` (engine.rs:320-345, "a size that the caller changed from the default stays"). When the `Tuning` that the program gave to `AppBuilder::tuning` has a `slot_stall` other than the engine default, that value stays. Else the config value is used. A test rig that sets `slot_stall` in its `Tuning` thus keeps it. The `config.md` text of the key gets one sentence about this.
- **D-03 Progress source (decided, reversible).** The wait reads the store-wide `Store::progress` (STALL-01 makes it the only progress count). It does not read a per-writer count. An upload of another writer of the same `Store` also resets the stall. Each slice blocks at most 1 s of real time (an engine constant, for example `SLOT_WAKE`, equal to `chunk_store::sync::WAKE`). Thus progress of another writer is seen at most 1 s late on the system clock. On a `ManualClock` a slice is already at most `TICK`.
- **D-04 The stop flag is not read by the slot wait (decided, reversible).** The engine slot wait does not read `StopFlag`. This resolves the deferred item of Phases 68 and 69 (68-REVIEW.md:100). The reasons:
  - The final commit after `destroy` runs with the own flag set. A slot wait that ended at the flag would fail it on a full slot list.
  - The slot wait waits for in-flight uploads of this writer, as `flush` does. Those uploads end by themselves, with Ok or an error.
  - On a mount, a write, flush or fsync in the slot wait hands back within 10 s (D-10). The park and the request waits then see the stop (Phase 69). Other callers wait at most until an in-flight upload ends or the stall limit passes.
  
  The design docs must say that STALL-04 ("each wait") does not cover the engine slot wait, and why.

### Wake-ups (ENG-02)
- **D-05 One event counter under the `flight` lock (decided, reversible).** `Flight` gets `events: u64`. It goes up by one, under the `flight` lock, at each event that can change the result of the wait:
  - an upload end with Ok, and with an error (`Core::upload`, writer.rs:3158-3191);
  - a panicked upload (`Unwound::drop`);
  - a lost lease;
  - a change of the closing flag.
  
  `slot.notify_all()` runs after the lock is released. A waiter reads `events` under the same lock in the same turn as its check, and sleeps only while the value has not changed. This is the pattern of `GateWake` (#839): read the counter before the check. It is engine-local, because `GateWake` and `SyncWait` live in crates above the engine. An upload end already changes `fl.packs` under the lock, so it is lossless today. The counter makes the other events lossless too, and it is the seam of the `WINDOW` retry (D-08).
- **D-06 Lost lease (decided, reversible).** `Core` gets `lost: AtomicBool`. It is set at each `held.lost = true` site (writer.rs:2380 and :2403). The lock order is `open`, then `flight`, then `held`. So the wake (lock `flight`, +1 on `events`, unlock, `notify_all`) runs after the `held` guard is dropped, never under it. A small guard around `held`, or one call after each `held` scope that can set `lost`, does this. The planner chooses. The waiter returns `LeaseLost`. Today nothing wakes the waiter at a lost lease: `write_pack` (writer.rs:3201-3254) does not read the lease.
- **D-07 Close (decided, reversible).** `Writer::set_closing(bool)` (`#[doc(hidden)] pub`) sets `Core.closing` and bumps `events`.
  - `ChunkStore::close` (engine.rs:844) sets the flag under its read guard before the flush. If the flush fails, it clears the flag before it returns the error. The writer stays usable after a failed close, so the flag must not stay set.
  - `Drop for ChunkStore` needs no flag. `drop` has `&mut self`, so no put of that front can wait at that time.
  - A waiter that sees the flag returns `Stopped`. Its read guard then goes, and `slot.write()` does not wait behind it.
  - A put that does not wait is not changed. Its race with `close` is as today.
- **D-08 `WINDOW` is not held during a wait (decided, reversible).** The big-chunk branch of `FileWriter::cut` (file.rs:336-341) runs this retry loop:
  1. while the slots of the last-seen kind (at first: large) are full, wait outside `WINDOW` with `wait_slot_event`. This pre-wait is required, not optional. Without it, each lost race repeats the copy and the hash of up to 16 MiB under `WINDOW`, and also the compression for an object below `large_object_min`;
  2. read `slot_events()`;
  3. take `WINDOW`, copy the window, cut it;
  4. call `try_put`. This is an engine put that never waits for a slot. `Ok(Put::NoSlot { large })` means "no free slot of this kind, nothing was stored". For the large class, `try_put` decides this after the hash and the hit check and **before the compression**. For the other classes it decides it where `store_in` decides it (the pack-full test needs the stored size);
  5. on `NoSlot`, drop `WINDOW`, then call `wait_slot_event(seen, large, &mut wait)` outside the lock, then go to step 1.
  
  `wait_slot_event` runs the same turn as D-01, **with the `claim` step**: when a pack of that kind failed its upload, the waiter takes it and uploads it on its own thread (today's `wait_slot`, writer.rs:2102-2108). Without this step a failed pack keeps its slot and the cut ends in `Busy` at the stall. `wait` is one `SlotWait` value for the whole cut step: the stall and the hand-back count from the first wait, as in D-01. The one-copy memory bound of `WINDOW` stays. A skip of the second hash (keep the id of the first try) is optional.
- **D-09 Lease renewal (decided, reversible).** Renewal takes the read side of the std `RwLock` of the front and the `held` lock. A waiting put holds neither, except the read side. The only path by which a waiting put blocks renewal is a writer that waits on `slot.write()` (close, drop, `set_zstd_level`). The std lock may then refuse new readers (the std docs leave the policy to the OS). D-07 removes this for close (drop has no waiter). For a branch front (each mount) `set_zstd_level` returns before `slot.write()`. Its non-branch case stays a known residual (Deferred).

### Hand-back (ENG-03)
- **D-10 The hand-back belongs to a caller that has a park (decided, reversible).** A hand-back on the whole front is wrong. Today a large put with `background_uploads` (the default) waits with no limit. A front-wide 10 s hand-back would fail such a put of the flusher, a release, replay or a commit at 10 s, where it waits today. That is a new failure. So:
  - The engine gets a thread scope, `storage_engine::HandBack::enter(Option<Duration>) -> HandBack` (`#[doc(hidden)] pub`; RAII; the drop restores the value before it; nested scopes work). The slot wait reads it. This is the same kind of thread scope as the request deadline (`request::deadline`), the busy mark and `with_progress`. The caller gives the value, so it is DI, not a global setting.
  - `retry_or_park` (retry.rs:784) enters the scope around `first()`, and the park enters it around each parked attempt. The value comes from the park, `RetryPark::slot_yield()`. The park of a mount (`RetryPark::start_for_fs`) has `Some(SLOT_YIELD)`, with `SLOT_YIELD` = 10 s, a `slicefs` constant.
  - Thus only a write, a flush and an fsync (the three production callers of `retry_or_park`: fuse_callbacks.rs:178, :235, :315) hand back. They hand back in all three cases of `store_in`, and the park takes them (ENG-03).
  - The other callers have no hand-back: the flusher, the commit (timer, ctl, final), release, `setattr` with a truncate, replay, the write-log recovery (`recovery_fs`, mount.rs:291-297, has no park), the seed and the collector. They wait by the stall rule in all three cases. In case 1 that turns today's `Busy` at 10 s into a wait while uploads end. In cases 2 and 3 it turns today's wait with no limit into a wait with the stall limit. No caller gets a new failure.
  - It is not a config key and not a flag (owner decision 2026-12-23: "The 10 s `slot_yield` hand-back is kept, mount only"). The engine default (no scope) is no hand-back.
  - Known effect: the commit cut under the exclusive gate (`commit_cut_begin_with`) now waits for a slot until an upload ends (at most the stall). Before, it failed at 10 s. The S7 run of Phase 67 saw no slot wait in a commit (`busy_slot_wait=0`, `commit_hold_max_ms=181.8`, `.planning/debug/170-eio-under-load.md:151`). Phase 71 (REL-03) owns the commit retry outside the gate.
- **D-11 The mount request path changes only in meaning (decided, reversible).** A busy result of a put already sets the busy mark (`chunk_store::timed_out`, lib.rs:57). `retry_or_park` (retry.rs:784-849) then parks a write, a flush and an fsync. The phase makes the 10 s `Busy` a hand-back, not a failure, and adds it for the large and backpressure cases. The text of retry.rs:41-45 ("Residual limit ... `slot_wait`, 10 s") is rewritten to name the hand-back.
- **D-12 Request bound (decided, reversible).**
  - A write, flush or fsync job with no progress ends within `stall_limit` + one engine wait of at most 10 s (`SLOT_YIELD`) + 0.2 s (`THROTTLE_WAIT`) = **70.2 s**.
  - A request job without a park that puts (release, a truncate) has no hand-back. Its engine wait with no progress ends at the stall, so its bound is 60 + 60 + 0.2 = **120.2 s**, as the Phase 69 docs say.
  - Both are below `SUBMIT_WAIT` (200 s), and `check_stall_limit` keeps `SUBMIT_WAIT > 3 x stall_limit`.
  - Correct `docs/design/request-handling.md:95-101` (it gives 120.2 s for every job) and the doc of `SUBMIT_WAIT` (pool.rs:43-49). That doc names a constant `STORE_WAIT` that does not exist.
  - Each engine slot wait of a pool worker ends when an upload of the writer ends (a slot frees) or at the stall, so a worker that waits sees an end. Other workers tick the pool watchdog when their jobs end.

### Counters, errors, API
- **D-13 Counters (decided, reversible).** `busy.slot_wait` counts each `Busy` of the slot wait: the stall exit (D-01 step 4) and the hand-back exit (step 5). This is the Phase 69 rule: "each counter keeps counting at the exit that replaces its old exit". Today each 10 s `Busy` counts here. A request that ends in EIO after a hand-back is thus counted (EVID-01). The JSON key `live.busy_sources.slot_wait` and the label "Slot wait" stay. `Writer::slot_yields()` counts the hand-backs alone, for tests. No new stats key (Deferred). The doc of the counter (busy.rs:13-14) names both exits.
- **D-14 Errors (decided, reversible).** No new `storage_engine::Error` variant: the enum is exhaustive and public. `Busy(d)` carries the limit that ended the wait (`slot_stall` or the hand-back). A close gives `Stopped`. A lost lease gives `LeaseLost`. The doc of `Error::Busy` (error.rs:34-36) and of `chunk_store::timed_out` / `with_progress` (lib.rs:53-56, :138) are rewritten.
- **D-15 Visibility (decided, reversible).** The new engine and front calls that only the workspace crates use are `#[doc(hidden)] pub`: `try_put` (and its `Put` result), `slot_events`, `wait_slot_event`, `SlotWait`, `HandBack`, `set_closing`, `slot_yields`. They are not part of the contract of a program that embeds SliceFS.

### Tests and gates (owner rules)
- **D-16 Tests at every level (owner rule 2026-12-25).** Each change needs these tests:
  - unit tests on a `ManualClock` and a fake backend that holds, releases and fails single uploads;
  - integration tests on a real `ChunkStore` / `SliceFsFilesystem`;
  - regression tests, each red on the base `030a3894` and saved as a log, where the criterion is red today. Where the code already does the right thing (the wake at an upload end or failure), the test is a guard. Its mutation check proves it;
  - an end-to-end test (`mount::start` plus `SlowBackend`, a slow upload, read back after a new mount);
  - a mutation check for each new rule.
  
  Use virtual time only. Use no real sleeps.
- **D-17 Rewrite the tests that encode the old rule; do not delete them.** See RESEARCH "Tests to migrate". In the mount rigs, a short `slot_wait` means "busy while the uploads go on". Its successor there is a short hand-back (a park with a short `slot_yield`, or `HandBack::enter` in the test), not `slot_stall`.
- **D-18 Gates before each push.** Run these locally, because Phase 69 lost a CI round on the storage inventory:
  - `scripts/storage-inventory.sh --gate`
  - `scripts/time-inventory.sh --gate` (a condvar wait is class `clock` only with `.slice(` on the same line)
  - `scripts/fault-ledger.sh --strict`
  
  Run the Linux FUSE and memory tests only through `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh ...`.

### Claude's Discretion
- Rust names of the new types and calls, if the public names above and the JSON keys stay.
- The exact form of the lost-lease wake after `held` (a guard or a call after each scope).
- Whether `store_in` and `wait_slot_event` share one function or one `SlotWait` type.
- The shape of the test backend (a new `Turnstile` beside `LargeGate` in `seal.rs`, or new release/fail calls on `MemShared`).

### Owner decisions (one-way doors)
- **O1 answered 2026-12-25 by the owner (a direct question): variant A approved.** Remove the public field `Tuning::slot_wait` and add the public field `Tuning::slot_stall`. No deprecated `slot_wait` field stays (variant B, "keep `slot_wait` as a deprecated field whose value is used as `slot_stall`", is not chosen). The release notes must say that a program that embeds SliceFS and sets `Tuning::slot_wait` must rename it to `Tuning::slot_stall`, and that the value now means a no-progress limit, not a fixed time. The plans use the name `slot_stall` directly. The text below is the question as it was asked.
- **O1 (the question): The public field `Tuning::slot_wait` goes, and `Tuning::slot_stall` comes.** `Tuning` is public in `storage-engine`. A program that embeds SliceFS reaches it through `slicefs::AppBuilder::tuning` (app.rs:357). If such a program sets `slot_wait`, it does not compile after this change.
  - Recommendation: approve. ENG-01 already says that `slot_wait` is replaced, so this only confirms the API break.
  - Alternative: keep `slot_wait` as a deprecated field that nothing reads, for one release. This is a silent change of behavior for a program that sets it. The compile error is more honest.
  - Until the owner answers, the planner can do all the other work. The rename is one small task at the end of wave 1.

### Already covered by owner decisions (no action, for information)
- After this phase, `wait_for_slots` / `ChunkStore::wait_for_upload_slots` (a seed) gives `Busy` after 60 s with no upload end. Before, it waited for ever. ENG-01 ("all three cases") and the owner decisions of 2026-12-23 ("a no-progress limit"; "progress is a whole finished pack") cover this change. Thus one pack that needs more than 60 s (about 130-270 KiB/s for an 8-16 MiB pack) now fails a seed on a very slow link. This is the documented floor.

</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements and roadmap
- `.planning/ROADMAP.md` lines 369-379: Phase 70 goal and the 4 success criteria
- `.planning/REQUIREMENTS.md` lines 34-36 (ENG-01..03), 82-88 (owner decisions 2026-12-23), 72-80 (out of scope)
- `gh issue view 734`: the question "design rule or accidental timeout"; the answer is "accidental" (see the research)

### Prior phases
- `.planning/phases/68-stall-primitive-and-progress-sources/68-CONTEXT.md`: `Stall`, `StopFlag`, `Store::progress`, the busy mark
- `.planning/phases/68-stall-primitive-and-progress-sources/68-REVIEW.md:100-101`: the final-commit-after-`destroy` hazard (resolved by D-04)
- `.planning/phases/69-patient-waiters-in-the-mount/69-CONTEXT.md`: planning decision 4 (the event wake is "Phase 70" for the engine only)
- `.planning/phases/69-patient-waiters-in-the-mount/69-RESEARCH.md:288`: the 70.2 s / 120.2 s arithmetic (corrected by D-12)
- `.planning/phases/69-patient-waiters-in-the-mount/69-VERIFICATION.md:133-140`: the test-level matrix to copy
- `.planning/research/ARCHITECTURE.md` "Design 1: #734" (line numbers there are from commit `78f5d227` and are stale) and the "Risks that need a human decision" (item 3, settled by the owner)
- `.planning/research/PITFALLS.md:269-277` (`WINDOW` across the put), :437 (the #734 checklist)
- `.planning/debug/resolved/file-writers-slot-busy.md`: why the background-large wait had no limit (#709)

### Code
- `crates/storage-engine/src/writer.rs`: `store_in` 1886-2000, `wait_slot` 2096-2115, `flush` 2256-2300, `renew` / `sync` / `swap` 2318-2410, `close` 3058-3100, `Core::upload` 3158-3191, `write_pack` 3201-3254, `Flight` 185-213, `Core` 348-366, `Unwound` 439-466, `wait_for_slots` 1292-1294
- `crates/storage-engine/src/store.rs`: `Tuning::slot_wait` 320-325, default 432; `SliceScope` 144-170; `Store::progress` 562-567, `Store::stop` 568-570
- `crates/storage-engine/src/stall.rs`: `Stall`, `StopFlag`
- `crates/storage-engine/src/error.rs:34-36`, `busy.rs:13-14`
- `crates/chunk-store/src/engine.rs`: `map_err` 219-235, `with_writer` 495-504, `wait_for_upload_slots` 791-804, `renew` 816-827, `close` 844-868, `progress` 914-916, `Drop` 991-1006
- `crates/chunk-store/src/file.rs:152-163` (`WINDOW`), 300-345 (`cut`)
- `crates/chunk-store/src/lib.rs:53-62` (`timed_out`, the busy mark)
- `crates/slicefs/src/retry.rs:1-50` (module rules), 784-849 (`retry_or_park`); `fuse_callbacks.rs:178, 235, 315` (write, flush, fsync park)
- `crates/slicefs/src/mount.rs:1452` (the start of a writable mount), :291-297 (`recovery_fs`, no park); `opener.rs:54-79` (`open_store`); `crates/chunk-store/src/engine.rs:320-345` (`prepare`, the precedence rule)
- `crates/slicefs/src/patient_wait_tests.rs:1478-1660` (`SlowBackend`, `slow_mount`, the e2e rig)
- `crates/storage-engine/tests/seal.rs`: the slot tests and `LargeGate` (765-920)

### Docs to change (through `af:plain`)
- `docs/user/limits.md:279-286`, `docs/user/config.md:108`, `docs/design/request-handling.md:90-101`, `docs/design/clocks.md:92`, `docs/design/chunk-store.md:483, 512`, `scripts/docker-linux-test/run.sh:29` (the S7 help line names a 10 s store wait)

</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `storage_engine::Stall` (`check` / `observe` / `left`) and `Store::progress` (Phase 68).
- `SliceScope` and the `ManualClock` slice protocol (#431): the slot wait already waits in slices on the store clock.
- `Writer::wait_for_slots` is a per-writer switch. The hand-back is not (D-10): it is a thread scope, like `request::deadline` and the busy mark.
- The `GateWake` pattern (filesystem.rs:2727-2830, #839) is the model for D-05.
- Test rigs:
  - `seal.rs` (`MemShared::hold_writes`, `LargeGate`, `Spy` clock, `wait_held`, `until`, `watchdog`);
  - `patient_wait_tests.rs` (`SlowBackend`, `slow_mount`, `Helpers`, `script_on`);
  - `slicefs-cli/tests/patient_waits.rs` and `store_busy_tests.rs` (real `ChunkStore` on `MemShared`);
  - `chunk-store/tests/file_writers_memory.rs` (the memory bound of `WINDOW`, VmHWM < 512 MiB on Linux).

### Established Patterns
- Owner rules:
  - cure causes; never raise a timeout and never add a retry as a band-aid;
  - virtual time in tests;
  - DI and no new globals;
  - per-file daemon memory bounded;
  - store format 11 frozen (this phase changes no on-disk byte);
  - every change has tests at every level plus a mutation check;
  - docs in ASD-STE100 through `af:plain`;
  - never name the company of the build-delivery product.
- Lock order of the writer: `tag`, `listing`, `open`, `flight`, `uploads` thread list, `held`, `state` (writer.rs:269-277).

### Integration Points
- The retry park and `retry_or_park` (hand-back), every `App` open (stall limit), `FileWriter::cut` (`WINDOW`), `ChunkStore::close` / `Drop` (closing), the renew thread (`lease.rs` `RenewThread`, through `ChunkStore::renew`).

</code_context>

<specifics>
## Specific Ideas

- SC1 test shape: two writers on one `Store` (one shared progress count). Writer A has its slots held by thread name. Its put P waits. A thread of writer B ends one upload every 59 s for 10 rounds (590 s). P gets no `Busy`. The holds then end and P gives Ok. Run the same test for each of the three cases. The negative test has no upload end: `Busy` at exactly `slot_stall`, and `busy.slot_wait` +1. On the base, P gives `Busy` at 10 s (red).
- SC2 test shape: one test for each wake source (upload end, upload failure, lost lease through a forced take-over and a `renew`, `close()` on another thread). Each test sees the waiter return with `manual.now()` not moved.
- SC3 test shape:
  - a renew loop on the manual clock renews at each `renew_every` while P waits through several stall periods with progress;
  - `close()` returns, with P back first (`Stopped`);
  - a unit test in `file.rs` sees `WINDOW.try_lock()` succeed while a big-chunk cut waits for a large slot.
- SC4 test shape: the e2e rig with the park of the mount (`SLOT_YIELD`). The first attempt of a write hands back at 10 s and parks, also for a big chunk (case 2). The uploads end at 59 s and 118 s. The write completes after the disk is free. A new mount reads it back. An engine-only twin with the default (no hand-back): no `Busy` through 10 rounds, and `slot_yields() == 0`. A flusher put and a release on the same mount get no hand-back.

</specifics>

<deferred>
## Deferred Ideas

- **Unbounded waits of `Writer::flush`** (writer.rs:2271, and the wait for the uploads of other threads). A hung backend still hangs a flush, a commit and `close()`. A stall rule there needs the commit retry. Phase 71 (REL-03) or Phase 73 ("no fixed-time wait is left") must decide. #760 covers the final-commit stop timeout on `s3://`.
- **A `slot_yields` key in `slicefs stats`.** This is a public JSON addition and is for the owner. Add it in Phase 73 if the owner wants it.
- **`WINDOW` as a process global.** The owner rule is "no globals". This phase adds no global. Moving the window into the `App` (DI) changes the memory bound from one copy for each process to one copy for each `App`. Ask the owner in Phase 73.
- **`set_zstd_level` on a non-branch front** takes `slot.write()` while puts can wait. A renewal can then wait up to the hand-back or the stall. No mount uses this path.
- **`wait_for_slots` is lost on a `set_zstd_level` writer swap** (seen while reading, engine.rs:956-975). No caller does both today.
- **An event wake for the mount waits** (Phase 69 decision 4 keeps a 1 s poll for the stop flag and for progress). Out of scope. This phase only builds the engine wake.
- **Part-level progress ticks** (S3 parts, chunked local write). The owner decided "whole pack" for v2.10.
- **Per-writer progress for the slot wait.** STALL-01 makes progress store-wide. A writer whose own upload is stuck keeps waiting while other writers make progress. The backend call limit (S3 120 s) ends such an upload.

</deferred>

---

*Phase: 70-engine-slot-wait-734*
*Context gathered: 2026-12-25*
