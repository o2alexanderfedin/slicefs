# Phase 70: Engine slot wait (#734) - Research

**Researched:** 2026-12-25 (base `030a3894`, branch `gsd/phase-70-slot-wait`)
**Domain:** Rust concurrency in the storage engine: a condvar wait on a progress rule, lossless wake-ups, lock order, a hand-back to the mount's retry park
**Confidence:** HIGH for what the code does today (each file was read in this session). MEDIUM for the design (it follows from the code and from the Phase 68/69 patterns, but nothing is built yet).

<user_constraints>
## User Constraints (from 70-CONTEXT.md)

The decisions, the discretion, the owner decisions and the deferred ideas below are copied verbatim from `70-CONTEXT.md`. The planner must honor them.

### Locked Decisions

The owner delegates reversible technical choices. Each item below is **decided (reversible)** unless it says otherwise. One-way doors are in "Owner decisions needed" and are not decided.

#### Wait rule
- **D-01 One wait loop for all three cases (decided, reversible).** `store_in` (writer.rs:1886) gets one wait for a full set of slots. The ordinary/small branch, the background-large branch and the `slot_backpressure` branch use it. Each turn, under the `flight` lock, it checks in this order:
  1. a slot is free: go on;
  2. the lease is lost: `Err(LeaseLost)`;
  3. the front closes: `Err(Stopped)`;
  4. `Stall` over `Store::progress` saw no change for `Tuning::slot_stall`: `Err(Busy(slot_stall))`, and +1 on `busy.slot_wait`;
  5. the calling thread is in a hand-back scope (D-10) and the hand-back time since the first wait turn has passed: `Err(Busy(yield))`, +1 on `busy.slot_wait` (D-13), and +1 on the writer count `slot_yields`.
  
  Otherwise the loop waits one slice. The stall check comes before the hand-back check, so a tie goes to the stall. The `Stall` and the hand-back start at the first wait turn of the put. They stay across turns and across a re-upload of a failed pack that the waiter runs itself (it keeps today's `claim` path at writer.rs:2102-2108).
- **D-02 Stall limit (decided, reversible; the field change is O1).** `Tuning::slot_stall: Duration` replaces `Tuning::slot_wait`. The engine default is 60 s. A unit test checks that this default equals `slicefs::config::STALL_LIMIT_DEFAULT`. `App::open_store` (opener.rs:54-79) sets `store.t.slot_stall` from `HostPlaces::stall_limit()` (that is, `mount.stall_limit`) for each store that the `App` opens, as the approved milestone research says ("It feeds `slot_stall`, the park, ..."). Precedence: the rule of `ChunkStore::prepare` (engine.rs:320-345, "a size that the caller changed from the default stays"). When the `Tuning` that the program gave to `AppBuilder::tuning` has a `slot_stall` other than the engine default, that value stays. Else the config value is used. A test rig that sets `slot_stall` in its `Tuning` thus keeps it. The `config.md` text of the key gets one sentence about this.
- **D-03 Progress source (decided, reversible).** The wait reads the store-wide `Store::progress` (STALL-01 makes it the only progress count). It does not read a per-writer count. An upload of another writer of the same `Store` also resets the stall. Each slice blocks at most 1 s of real time (an engine constant, for example `SLOT_WAKE`, equal to `chunk_store::sync::WAKE`). Thus progress of another writer is seen at most 1 s late on the system clock. On a `ManualClock` a slice is already at most `TICK`.
- **D-04 The stop flag is not read by the slot wait (decided, reversible).** The engine slot wait does not read `StopFlag`. This resolves the deferred item of Phases 68 and 69 (68-REVIEW.md:100). The reasons:
  - The final commit after `destroy` runs with the own flag set. A slot wait that ended at the flag would fail it on a full slot list.
  - The slot wait waits for in-flight uploads of this writer, as `flush` does. Those uploads end by themselves, with Ok or an error.
  - On a mount, a write, flush or fsync in the slot wait hands back within 10 s (D-10). The park and the request waits then see the stop (Phase 69). Other callers wait at most until an in-flight upload ends or the stall limit passes.
  
  The design docs must say that STALL-04 ("each wait") does not cover the engine slot wait, and why.

#### Wake-ups (ENG-02)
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

#### Hand-back (ENG-03)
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

#### Counters, errors, API
- **D-13 Counters (decided, reversible).** `busy.slot_wait` counts each `Busy` of the slot wait: the stall exit (D-01 step 4) and the hand-back exit (step 5). This is the Phase 69 rule: "each counter keeps counting at the exit that replaces its old exit". Today each 10 s `Busy` counts here. A request that ends in EIO after a hand-back is thus counted (EVID-01). The JSON key `live.busy_sources.slot_wait` and the label "Slot wait" stay. `Writer::slot_yields()` counts the hand-backs alone, for tests. No new stats key (Deferred). The doc of the counter (busy.rs:13-14) names both exits.
- **D-14 Errors (decided, reversible).** No new `storage_engine::Error` variant: the enum is exhaustive and public. `Busy(d)` carries the limit that ended the wait (`slot_stall` or the hand-back). A close gives `Stopped`. A lost lease gives `LeaseLost`. The doc of `Error::Busy` (error.rs:34-36) and of `chunk_store::timed_out` / `with_progress` (lib.rs:53-56, :138) are rewritten.
- **D-15 Visibility (decided, reversible).** The new engine and front calls that only the workspace crates use are `#[doc(hidden)] pub`: `try_put` (and its `Put` result), `slot_events`, `wait_slot_event`, `SlotWait`, `HandBack`, `set_closing`, `slot_yields`. They are not part of the contract of a program that embeds SliceFS.

#### Tests and gates (owner rules)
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

### Owner decisions needed (one-way doors, NOT decided)
- **O1: The public field `Tuning::slot_wait` goes, and `Tuning::slot_stall` comes.** `Tuning` is public in `storage-engine`. A program that embeds SliceFS reaches it through `slicefs::AppBuilder::tuning` (app.rs:357). If such a program sets `slot_wait`, it does not compile after this change.
  - Recommendation: approve. ENG-01 already says that `slot_wait` is replaced, so this only confirms the API break.
  - Alternative: keep `slot_wait` as a deprecated field that nothing reads, for one release. This is a silent change of behavior for a program that sets it. The compile error is more honest.
  - Until the owner answers, the planner can do all the other work. The rename is one small task at the end of wave 1.

### Already covered by owner decisions (no action, for information)
- After this phase, `wait_for_slots` / `ChunkStore::wait_for_upload_slots` (a seed) gives `Busy` after 60 s with no upload end. Before, it waited for ever. ENG-01 ("all three cases") and the owner decisions of 2026-12-23 ("a no-progress limit"; "progress is a whole finished pack") cover this change. Thus one pack that needs more than 60 s (about 130-270 KiB/s for an 8-16 MiB pack) now fails a seed on a very slow link. This is the documented floor.

### Deferred Ideas (OUT OF SCOPE)
- **Unbounded waits of `Writer::flush`** (writer.rs:2271, and the wait for the uploads of other threads). A hung backend still hangs a flush, a commit and `close()`. A stall rule there needs the commit retry. Phase 71 (REL-03) or Phase 73 ("no fixed-time wait is left") must decide. #760 covers the final-commit stop timeout on `s3://`.
- **A `slot_yields` key in `slicefs stats`.** This is a public JSON addition and is for the owner. Add it in Phase 73 if the owner wants it.
- **`WINDOW` as a process global.** The owner rule is "no globals". This phase adds no global. Moving the window into the `App` (DI) changes the memory bound from one copy for each process to one copy for each `App`. Ask the owner in Phase 73.
- **`set_zstd_level` on a non-branch front** takes `slot.write()` while puts can wait. A renewal can then wait up to the hand-back or the stall. No mount uses this path.
- **`wait_for_slots` is lost on a `set_zstd_level` writer swap** (seen while reading, engine.rs:956-975). No caller does both today.
- **An event wake for the mount waits** (Phase 69 decision 4 keeps a 1 s poll for the stop flag and for progress). Out of scope. This phase only builds the engine wake.
- **Part-level progress ticks** (S3 parts, chunked local write). The owner decided "whole pack" for v2.10.
- **Per-writer progress for the slot wait.** STALL-01 makes progress store-wide. A writer whose own upload is stuck keeps waiting while other writers make progress. The backend call limit (S3 120 s) ends such an upload.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description (REQUIREMENTS.md:34-36) | Research Support |
|----|-------------|------------------|
| ENG-01 | A put of a pack of many objects does not fail with `Busy` while uploads finish, also on a slow disk or link. `slot_wait` (10 s) is replaced by the stall limit for all three cases of `store_in`. | "The three cases today", "Pattern 1: one wait loop", the request bound, "Tests to migrate", test map SC1 |
| ENG-02 | A slot waiter wakes when an upload ends, when an upload fails, when the lease is lost and at `close()`. Lease renewal is not blocked by a waiting put. The global `WINDOW` lock is not held during the wait. | "Wake sources", "Pattern 2: event counter", "Pattern 3: lost lease", "Pattern 4: close", "Pattern 5: WINDOW retry", test map SC2/SC3 |
| ENG-03 | The mount can set a 10 s hand-back (`slot_yield`): the request goes to the retry queue and its thread is freed. The call does not fail. The engine default has no hand-back. | "Pattern 6: hand-back wiring", "The mount request path today", test map SC4 |
</phase_requirements>

## Project Constraints (from CLAUDE.md)

The repository has no `./CLAUDE.md`, and it has no `.claude/skills/`. Both were checked with `ls` this session. The global user file says one thing: "Avoid doing things with little to no value." The owner rules that bind this phase come from the auto-memory and from the task brief. `70-CONTEXT.md` D-16 to D-18 and "Established Patterns" list them:
- Cure causes. Do not raise a timeout. Do not add a retry as a band-aid.
- Use virtual time (`ManualClock`) in tests.
- Write tests at every level and do a mutation check for each change.
- Per-file daemon memory stays bounded.
- Use DI and add no new global.
- Store format 11 is frozen.
- Run the Linux FUSE tests only through `scripts/docker-linux-test/run.sh` with `SLICEFS_TARGET_VOL=slicefs-target-4026934643`.
- Run the three inventory/ledger gates locally.
- Write docs through `af:plain`.
- Never name the company of the build-delivery product.
- Merge only when `gh pr checks N` exits 0 (memory).
- A flake that is seen once gets a fix the same day (memory).

## Summary

The 10 s `slot_wait` is an accidental real-time timeout. It is not a lease or crash rule. Issue #734 asks this question, and the code answers it. The wait drops the `opens` lock. It sleeps on `Core.slot` with only the `flight` lock, and the condvar releases that lock. Renewal does not use the slot. Two of the three cases of `store_in` (background large uploads and `wait_for_slots`) already wait with no limit. The debug record `file-writers-slot-busy.md` calls the 10 s rule "an accidental real-time timeout, not a design rule" for the background case.

The cure is one wait loop on the Phase 68 `Stall`. It ends with `Busy` only when `Store::progress` does not move for `slot_stall` (60 s, from `mount.stall_limit`). The wake-ups need new work. Today only an upload end (ok or error) notifies `Core.slot`:
- A lost lease wakes nobody. The milestone research said that "each upload ends with `LeaseLost`", but `write_pack` never reads the lease (writer.rs:3201-3254). That claim is **refuted**.
- `close()` cannot wake a waiter. `Writer::close` takes `self` by value, so the wake must come from `ChunkStore::close` before `slot.write()`.
- The global `WINDOW` is held across a big-chunk `put`, so other big-chunk writers stop behind a slot wait.

An engine-local event counter under the `flight` lock gives lossless wakes. This is the `GateWake` (#839) pattern. The lock order (`flight` before `held`) means that the lost-lease wake must run after `held` is dropped. The `WINDOW` cure is a "try without waiting, wait outside the lock, try again" loop on the same counter.

The mount keeps a 10 s hand-back (`slot_yield`, owner decision 2026-12-23). The hand-back must belong to the caller that has a park, not to the whole front. Today a large put with `background_uploads` (the default) waits with no limit, so a front-wide 10 s hand-back would give the flusher, release, replay and the commit a new failure. A thread scope (`HandBack`) that `retry_or_park` enters gives the hand-back to a write, a flush and an fsync only. The busy result already parks those three, so their request path changes only in meaning: a hand-back, not a failure. Their bound stays **70.2 s**. A request job with no park that puts (release, a truncate) waits by the stall and has the Phase 69 bound of 120.2 s. Both are below 200 s.

**Primary recommendation:** Build one `SlotWait` (a `Stall`, a hand-back start, a `SliceScope`) with a `Flight.events` counter. Use it in all three `store_in` cases and in a `try_put` + `wait_slot_event` pair for the `WINDOW` path. Wake it from upload end, upload failure, a lost lease (after `held`) and `set_closing`. `retry_or_park` enters `HandBack::enter(park.slot_yield())` (10 s on a mount) around each attempt. Do not read the stop flag in this wait.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Wait for a free upload slot (stall, hand-back) | storage-engine `Writer::store_in` | — | The slots, the `flight` lock and `Core.slot` are engine state (writer.rs:186-213, 348-366) |
| Wake sources (upload end/fail, lease lost, closing) | storage-engine `Core` | chunk-store (`close` sets closing) | The events change engine state. `close` is a front call because `Writer::close` takes `self` |
| Stall limit value | slicefs `App::open_store` (composition root) | storage-engine `Tuning` default | Config (STALL-02), unless the program set `Tuning::slot_stall` itself (the `prepare` precedence rule). The engine has a default for direct users |
| Hand-back value | slicefs `RetryPark` (`slot_yield()`, 10 s on a mount) | storage-engine `HandBack` thread scope | Owner: mount only. Only a caller with a park may hand back (D-10) |
| `WINDOW` not held in a wait | chunk-store `FileWriter::cut` | storage-engine `try_put` / `wait_slot_event` | `WINDOW` is a chunk-store static. The engine gives the no-wait put and the wait |
| Park after a hand-back | slicefs `retry_or_park` | — | Already there (retry.rs:784-849) |
| Busy mark | chunk-store `timed_out` | — | Phase 68 (lib.rs:57) |

## How the slot window works today (base `030a3894`)

### Tuning values
`[VERIFIED: crates/storage-engine/src/store.rs:320-325, :422-432]`, verbatim:
```rust
    pub slot_wait: Duration,
...
            renew: Duration::from_secs(30),
...
            seals_in_flight: 2,
...
            background_uploads: true,
...
            slot_wait: Duration::from_secs(10),
```
`renew_every()` is `self.renew / 2`, that is 15 s `[VERIFIED: store.rs:460-461, "self.renew / 2"]`. `TICK`: `pub const TICK: Duration = Duration::from_millis(5);` `[VERIFIED: store.rs:29]`.

### The three cases of `store_in` (writer.rs:1886-2000)
`[VERIFIED: writer.rs:1903-1958]`, verbatim excerpts:
```rust
        let mut deadline: Option<Duration> = None;
...
                let slots = if large { t.large_slots() } else { t.seals_in_flight };
                if fl.packs.iter().filter(|s| s.large == large).count() >= slots.max(1) {
                    drop(opens);
                    self.slot_waits.fetch_add(1, Ordering::Relaxed);
...
                    let background = large && t.background_uploads;
                    if background || self.slot_backpressure.load(Ordering::Relaxed) {
                        self.wait_slot(fl, large, None)?;
                        continue;
                    }
...
                    let now = self.store.clock.now();
                    let end = *deadline.get_or_insert_with(|| now.saturating_add(t.slot_wait));
                    let left = end.saturating_sub(now);
                    if left.is_zero() {
                        self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
                        return Err(Error::Busy(t.slot_wait));
                    }
                    self.wait_slot(fl, large, Some((&mut waiting, left)))?;
```
| Case | Condition | Today | After this phase |
|------|-----------|-------|------------------|
| 1. Bounded | full slots of a pack of many objects (small/ordinary), or large with `background_uploads` off | `Busy(slot_wait)` 10 s from the first turn, counts `busy.slot_wait` | `Busy(slot_stall)` after `slot_stall` with no `Store::progress` change; hand-back if set |
| 2. Background large | `large && t.background_uploads` | `wait_slot(fl, large, None)`: plain `slot.wait`, no clock, no limit | Same loop as case 1 |
| 3. Backpressure | `self.slot_backpressure` (`wait_for_slots`, a seed) | plain wait, no limit | Same loop as case 1 (the "never gives `Busy`" contract of `wait_for_slots`, writer.rs:1286-1294, changes) |

`wait_slot` `[VERIFIED: writer.rs:2096-2115]` first claims a failed pack of the same kind and uploads it on the waiting thread (`Self::claim`, :2102). It drops the slice scope before the upload ("an upload is work"). Otherwise it waits: `None => drop(self.core.slot.wait(fl)...)` or `self.core.slot.wait_timeout(fl, scope.slice(d))`. On `SystemClock`, `slice(left)` returns `left` itself `[VERIFIED: store.rs:183-191, "fn slice(&self, left: Duration, _: InScope) -> Duration { left }"]`. Thus a waiter on the real clock blocks for the whole time left, unless a notify wakes it.

### What wakes `Core.slot` today
- **Upload end, ok or error.** `[VERIFIED: writer.rs:3158-3191]` `Core::upload` changes `fl.packs` (removes the pack, or marks it `busy = false`) under the `flight` lock. It increments `self.store.progress.fetch_add(1, Ordering::Release);` (:3186) in the same lock. Then it calls `self.slot.notify_all();` (:3189) after the lock is released. The waiter checks `fl.packs` under the same lock, so this wake is lossless today.
- **Panicked upload.** `[VERIFIED: writer.rs:446-466]` `Unwound::drop` does the same (progress +1, `notify_all`).
- **Lost lease: nothing.** `held.lost = true` is set in `sync` (:2380) and `swap` (:2403), under `held` only. No notify happens. `write_pack` `[VERIFIED: writer.rs:3201-3254]` loops `for _ in 0..4` over `write_shared` and never reads `held` or a lease. **This refutes ARCHITECTURE.md "Design 1" ("each upload ends with `LeaseLost`, which wakes the waiters")** `[VERIFIED: read of write_pack this session]`. A waiter today sees a lost lease only at its 10 s `Busy`. After this phase, with no wake, it would see it only at the stall.
- **Close: nothing.** `Writer::close(mut self)` `[VERIFIED: writer.rs:3058]` takes the writer by value, so no waiter can exist on that `Writer` value. The real path is the front. `ChunkStore::close` `[VERIFIED: chunk-store/src/engine.rs:844-868]` flushes under `slot.read()` (:856), then calls `unlock(slot.write()).take()` (:863). `Drop for ChunkStore` calls `slot.write()` (:995), but `drop` has `&mut self`, so no put of that front can wait then. A put in the slot wait holds `slot.read()` (`with_writer`, :501). So the `slot.write()` of `close` waits for the whole slot wait of every waiting put.
- **Stop flag: nothing.** The slot wait does not read `Store::stop` today. D-04 keeps it this way.

### Lease renewal
`ChunkStore::renew` `[VERIFIED: engine.rs:816-827]` → `with_writer(|w| w.renew())`. `Writer::renew` `[VERIFIED: writer.rs:2318-2331]` reads `gc_state`, locks `held`, `sync`, the `state` lock briefly, then `swap`. A waiting put holds no `held` and no `state` lock. It holds only the read side of the front's std `RwLock` (`use std::sync::{Arc, OnceLock, RwLock};`, engine.rs:45). The std docs: "a writer which is waiting to acquire the lock in `write` might or might not block concurrent calls to `read`" `[CITED: https://doc.rust-lang.org/std/sync/struct.RwLock.html]`. So: waiting put (read) → `close` waits on `write` → renewal's `read` can block. That is the real way a waiting put can block renewal. D-07 removes it for `close` by waking the waiters before `slot.write()`. Lock order of the writer `[VERIFIED: writer.rs:269-271]`: "`tag`, then `listing`, then `open`, then `flight` (of `core`), then the thread list of `uploads`, then `held`, then `state`".

### `WINDOW`
`[VERIFIED: crates/chunk-store/src/file.rs:152-163, :336-341]`, verbatim:
```rust
const SHARED_WINDOW_ABOVE: usize = storage_engine::BIG_OBJECT;
...
static WINDOW: Mutex<Vec<u8>> = Mutex::new(Vec::new());
...
            } else {
                let mut win = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
                self.copy_front(&mut win, want);
                let n = profile.first_len(&win);
                (store.put(&win[..n])?, n)
            };
```
`pub const BIG_OBJECT: usize = 1 << 20;` `[VERIFIED: storage-engine/src/pack.rs:131]`. `BLOCK` is `1 << 20` `[VERIFIED: file.rs:150]`. So each chunk window above 1 MiB spans blocks and goes through `WINDOW`. This is every big chunk of a 1/4/16 MiB profile. The put borrows its bytes from `WINDOW`. If the object does not compress, `stored` is the raw slice (`accept_chunk`, writer.rs:1415-1428). So the lock cannot be dropped before `store_in` copies the bytes into the sealed pack, which happens only after a slot is free. The memory bound that `WINDOW` keeps: "Eight writers that cut at the same time would hold eight such copies (up to 16 MiB each); this lock lets one of them hold it" `[VERIFIED: file.rs:157-162]`. `file_writers_memory.rs` guards it (8 writers, 16 MiB chunks, `VmHWM < 512 MiB` on Linux).

### The mount request path today
`retry_or_park` `[VERIFIED: crates/slicefs/src/retry.rs:784-849]` runs the first attempt. When `r.is_eio() && take_store_busy()` holds, it calls `wait.check(NO_PART)` (`Patience`). On `Wait` it parks the item. Callers: `flush_request` (fuse_callbacks.rs:178), `fsync_request` (:235) and `write_job` (:315) `[VERIFIED: grep + read of each call]`. `release` does not park (Phase 71). The busy mark is set in `timed_out` (`mark_store_busy();`, chunk-store lib.rs:57-58) `[VERIFIED]`, and `map_err` maps `E::Busy(wait) => crate::timed_out("a free upload slot of a pack", wait)` `[VERIFIED: engine.rs:229]`. So any `Busy` from the engine (stall or hand-back) parks a write, a flush and an fsync. Nothing in the mount request path needs a new branch. The two other `retry_or_park(` hits in fuse_callbacks.rs (:1518, :1564) are in the tests `destroy_drains_the_park` and `destroy_gives_a_parked_request_on_a_busy_store_one_last_attempt_then_eio` `[VERIFIED: read this session]`. `handlers::handle_flush` (handlers.rs:347-349) is the blocking `busy_retrying` path of replay and the tests, not the FUSE path.

### Where the hand-back can live
- **Not on the front.** Today case 2 (large, `background_uploads` on, the default) waits with no limit for every caller (writer.rs:1941-1945). A front-wide hand-back would give the flusher, release, replay and the commit a new 10 s failure for each big chunk. A large object exists on a front whose profile has chunks of `large_object_min` (1 MiB) or more. `ChunkStore::prepare` (engine.rs:320-345) sizes `max_object` and `pack_bytes` from the profile and leaves `large_object_min` as it is `[VERIFIED: read this session]`. So every big-chunk profile (for example 1/4/16 MiB) has large objects.
- **Not in `App::open_store`.** It serves each open (seed, collector, CLI, mount) `[VERIFIED: opener.rs:54-79]`. That is right for the stall limit (store-wide config) and wrong for the hand-back (mount only).
- **In the caller that has a park.** `retry_or_park` and the park's attempts. A thread scope `HandBack` carries the value to the engine, in the way that the request deadline, the busy mark and `with_progress` already reach their waits.
- `mount.rs:291-297` `recovery_fs` (the write-log recovery) runs no park, so it gets no hand-back. `mount.rs:1452`, `fs.content().set_zstd_level(args.zstd_level);`, is the writable mount start `[VERIFIED]`. A mount front is a branch writer, so `set_zstd_level` returns before `slot.write()` (`if self.on_branch {`, engine.rs:948) `[VERIFIED]`.

## Answer to the question of #734

"Is the 10 s limit a design rule (lease, crash safety) or an accidental real-time timeout?" **Accidental.** The evidence (all read this session):
1. The wait holds no lock that the lease needs. It drops `opens` (writer.rs:1928) and waits on `Core.slot` with `flight` only. Renewal takes `held` (`renew`, :2318-2331) and not `flight`.
2. Two of the three cases have had no limit since #709 and the seed fix (`wait_for_slots`, :1286-1294).
3. `.planning/debug/resolved/file-writers-slot-busy.md`: "the 10 s limit on a wait for background uploads is an accidental real-time timeout, not a design rule". It came from 41-28 (`#170`, a mount signal).
4. A long wait changes only `State::floor`, which keeps more data, never less (`seal`, writer.rs:2035-2045 comment).

The one real effect of a long wait is that the waiting put holds the read side of the front lock, so `close()` and (through the `RwLock` policy) renewal can wait. D-07 cures that.

## Standard Stack

No new crates. This phase uses only code that exists in the workspace:

| Item | Where | Use |
|------|-------|-----|
| `storage_engine::Stall` | stall.rs | The no-progress rule (`observe`, `left`) |
| `Store::progress` (`Arc<AtomicU64>`) | store.rs:562-567 | The store-wide progress count |
| `SliceScope` + `Clock::slice` | store.rs:144-170 | The virtual-time slices of the condvar wait (#431) |
| std `Mutex` / `Condvar` (`lock()` helper) | writer.rs | `flight` and `Core.slot`, unchanged |
| `ManualClock` (`drive`, `advance`, `advance_until`, `next_deadline`) | manual_clock.rs | Tests |

## Package Legitimacy Audit

No package is installed in this phase. **Packages removed:** none. **Packages flagged:** none.

## Architecture Patterns

### System Architecture Diagram

```
 FUSE request (write/flush/fsync)        flusher / commit / release / replay      seed (batch)
        │ gate shared, cell lock                │ (no park)                             │
        ▼                                       ▼                                       ▼
 FileWriter::cut ──big chunk──► [WINDOW retry loop: events→lock WINDOW→try_put→None? drop WINDOW→wait_slot_event]
        │ small chunk                           │                                       │
        ▼                                       ▼                                       ▼
 ChunkStore::put ── with_writer (slot.read) ── Writer::put ── accept_chunk ── store_in(class)
                                                                                 │
                                         slot free? ──yes──► seal / detach ──► upload (this thread or upload thread)
                                                │no                                  │ end ok/err/panic
                                                ▼                                    ▼
                                    SlotWait turn (under flight):           flight: packs, events+1, progress+1
                                      claim failed pack? → upload it                │
                                      lost? → LeaseLost                     notify_all(Core.slot)
                                      closing? → Stopped                             │
                                      Stall(progress) stalled? → Busy(slot_stall) ◄──┘ wakes
                                      hand-back passed? → Busy(yield)
                                      else wait one slice (≤ left, ≤ 1 s real) while events == seen
                                                │ Busy
                                                ▼
                     chunk_store::timed_out → busy mark → retry_or_park → park (write/flush/fsync)
 Wakers: renew/sync/swap set lost ──(after held dropped)──► lock flight, events+1, notify_all
         ChunkStore::close ── set_closing(true) ──────────────► lock flight, events+1, notify_all
```

### Recommended file touch list
```
crates/storage-engine/src/writer.rs   # SlotWait, HandBack scope, Flight.events, Core.lost/closing, store_in loop, try_put, wait_slot_event, set_closing, slot_yields
crates/storage-engine/src/store.rs    # Tuning::slot_stall (O1), docs of large_seals_in_flight/background_uploads
crates/storage-engine/src/error.rs    # doc of Busy
crates/storage-engine/src/busy.rs     # doc of slot_wait counter
crates/chunk-store/src/engine.rs      # close sets/clears closing, try_put/slot_events/wait_slot_event wrappers, docs
crates/chunk-store/src/file.rs        # WINDOW retry loop + unit test
crates/chunk-store/src/lib.rs         # docs of timed_out / with_progress
crates/slicefs/src/opener.rs          # slot_stall from the config (prepare precedence)
crates/slicefs/src/retry.rs           # SLOT_YIELD, RetryPark::slot_yield, HandBack around each attempt, module docs
crates/slicefs/src/pool.rs            # docs (70.2 s and 120.2 s bounds)
docs/...                              # see CONTEXT canonical refs
```

### Pattern 1: one wait loop for the three cases
**What:** Replace the `deadline` variable and the `None` branch of `wait_slot` with one `SlotWait` turn. **When:** each time `store_in` finds a full set of slots.
```rust
// Sketch, not compiled. The names are at the discretion of the planner (CONTEXT).
// Values from Tuning/Store: t.slot_stall (O1), self.store.progress, self.store.clock.
pub struct SlotWait<'c> {
    stall: Option<Stall>,          // started at the first turn
    yield_from: Option<Duration>,  // the first turn, for the hand-back
    scope: Option<SliceScope<'c>>, // ended before any upload or other work
}

// in store_in, under `fl` (flight) after the full check:
let seen = fl.events;              // read under the same lock as the check (GateWake rule)
drop(opens);
self.slot_waits.fetch_add(1, Ordering::Relaxed);
self.wait_turn(&mut wait, fl, large, seen)?;   // Ok(()) = look again
continue;

fn wait_turn(&self, w: &mut SlotWait<'_>, mut fl: MutexGuard<'_, Flight>, large: bool, seen: u64) -> Result<()> {
    if let Some(job) = Self::claim(&mut fl, |s| s.large == large) {   // today's wait_slot rule
        drop(fl);
        drop(w.scope.take());
        return self.upload(job);
    }
    if self.core.lost.load(Ordering::SeqCst) { return Err(Error::LeaseLost); }
    if self.core.closing.load(Ordering::SeqCst) { return Err(Error::Stopped); }
    let t = &self.store.t;
    let now = self.store.clock.now();
    let progress = self.store.progress.load(Ordering::Acquire);
    let stall = w.stall.get_or_insert_with(|| Stall::new(progress, now, t.slot_stall));
    if stall.observe(progress, now) {
        self.store.busy.slot_wait.fetch_add(1, Ordering::Relaxed);
        return Err(Error::Busy(t.slot_stall));
    }
    let mut left = stall.left(now);
    if let Some(y) = self.slot_yield() {
        let from = *w.yield_from.get_or_insert(now);
        let y_left = from.saturating_add(y).saturating_sub(now);
        if y_left.is_zero() {
            self.slot_yields.fetch_add(1, Ordering::Relaxed);
            return Err(Error::Busy(y));
        }
        left = left.min(y_left);
    }
    let scope = w.scope.get_or_insert_with(|| SliceScope::new(&*self.store.clock));
    if fl.events == seen {
        // `.slice(` must stay on this line: time-inventory class `clock`.
        drop(self.core.slot.wait_timeout(fl, scope.slice(left).min(SLOT_WAKE)).unwrap_or_else(|e| e.into_inner()));
    }
    Ok(())
}
```
The stall is checked before the hand-back (a tie goes to the stall). The `Stall` uses `observe`, not `check`, because the stop flag is not read (D-04).

### Pattern 2: the event counter (no lost wake)
**What:** `Flight.events: u64` goes up under `flight` at each event, and `notify_all` runs after the unlock. The waiter compares under the same lock. It is the condvar-predicate rule plus the `GateWake` "read the counter before the check" rule `[VERIFIED: filesystem.rs:2652-2662, 2715-2726 docs of hold_shared_until/GateWake]`.
```rust
impl Core {
    /// An event that can end a slot wait: count it under `flight`, then wake.
    fn wake_slot_waiters(&self) {
        let mut fl = lock(&self.flight);
        fl.events = fl.events.wrapping_add(1);
        drop(fl);
        self.slot.notify_all();
    }
}
// Core::upload (3170-3189) and Unwound::drop: add `fl.events = fl.events.wrapping_add(1);`
// in their existing flight block, next to `progress.fetch_add`.
```

### Pattern 3: the lost lease, after `held`
`held` comes after `flight` in the lock order, so `wake_slot_waiters` must not run under `held`. The order is: set `core.lost` (SeqCst) where `held.lost = true` is set → drop the `held` guard → `wake_slot_waiters()`. One way to do this is a guard:
```rust
struct HeldGuard<'w> { g: Option<MutexGuard<'w, Held>>, core: &'w Core }
impl Drop for HeldGuard<'_> {
    fn drop(&mut self) {
        let lost = self.g.as_ref().is_some_and(|h| h.lost);
        drop(self.g.take());                       // `held` released first
        if lost && !self.core.lost.swap(true, Ordering::SeqCst) {
            self.core.wake_slot_waiters();         // takes `flight` after `held` is free
        }
    }
}
```
A waiter that checked `lost == false` under `flight` and then waits is woken, because the waker takes `flight` after it set the flag. A waiter that checks after that sees the flag.

### Pattern 4: close
```rust
// ChunkStore::close (engine.rs:844-868)
{
    let held = unlock(slot.read());
    match held.as_ref() {
        None => return Ok(()),
        Some(w) => {
            w.set_closing(true);                          // waiting puts return Stopped now
            if !self.is_failed() {
                if let Err(e) = w.flush() { w.set_closing(false); return Err(self.fail(e)); }
            }
        }
    }
}
let Some(w) = unlock(slot.write()).take() else { return Ok(()) };
w.close().map_err(|e| self.fail(e))
// Drop for ChunkStore: no change. `drop(&mut self)` excludes every put of this front.
```
`flush` does not read `closing`. Only a slot wait of a put does (D-07).

### Pattern 5: `WINDOW` retry (file.rs:336-341)
```rust
} else {
    let mut wait = store.slot_wait();                 // one SlotWait for this cut step
    let mut kind_large = true;                        // a big chunk is large on each big-chunk profile
    loop {
        // Required pre-wait: no copy, hash or compression while the slots are full.
        store.wait_while_full(kind_large, &mut wait)?;  // same turn as D-01, with the claim step
        let seen = store.slot_events()?;              // read before the try
        let mut win = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        self.copy_front(&mut win, want);
        let n = profile.first_len(&win);
        match store.try_put(&win[..n])? {
            Put::Stored(id) => break (id, n),
            Put::NoSlot { large } => {
                drop(win);                            // never wait with WINDOW
                kind_large = large;
                store.wait_slot_event(seen, large, &mut wait)?; // Busy / Stopped / LeaseLost end the cut
            }
        }
    }
};
```
`try_put` runs the `put_as` path. Where `store_in` would wait, it returns `NoSlot` and changes nothing: no seal, no `fresh` entry, no pack number. For the large class it decides before `pack::compress` (writer.rs:1410), right after the hash and the hit check. For the other classes the pack-full test needs the stored size, so it decides after the compression. That case is rare in this branch. A hit still returns `Stored(id)`. `wait_slot_event` and `wait_while_full` run the D-01 turn **with the `claim` step**. When a pack of that kind failed its upload, the waiter uploads it again on its own thread, outside `WINDOW`, as `wait_slot` does today (writer.rs:2102-2108). Without this, the failed pack keeps its slot until the stall. The `SliceScope` of each wait call ends when the call returns (copy and hash are work: "Do no other work in the scope", store.rs:136-143).

### Pattern 6: hand-back wiring
```rust
// storage-engine: a thread scope, read by the slot wait (D-10).
thread_local! { static HAND_BACK: Cell<Option<Duration>> = const { Cell::new(None) }; }
#[doc(hidden)]
#[must_use = "the drop of the scope ends the hand-back"]
pub struct HandBack(Option<Duration>);            // the value before this scope
impl HandBack {
    pub fn enter(d: Option<Duration>) -> HandBack { HandBack(HAND_BACK.with(|c| c.replace(d))) }
}
impl Drop for HandBack { fn drop(&mut self) { HAND_BACK.with(|c| c.set(self.0)); } }
pub(crate) fn hand_back() -> Option<Duration> { HAND_BACK.with(Cell::get) }

// slicefs/src/retry.rs: the park owns the value; a mount park has 10 s.
/// The hand-back of a put that waits for a free upload slot (owner decision
/// 2026-12-23): after it the request goes to the retry park.
pub const SLOT_YIELD: Duration = Duration::from_secs(10);
// retry_or_park, around the first attempt:
let r = { let _hb = storage_engine::HandBack::enter(park.slot_yield()); first() };
// the park, around each parked attempt (`Req::attempt`): the same scope.

// slicefs/src/opener.rs, open_store, after `store.t = self.tuning().clone();`
// (the `prepare` rule: a value that the program changed stays):
if store.t.slot_stall == Tuning::default().slot_stall { store.t.slot_stall = self.stall_limit(); }
```
The value `10 s` comes from REQUIREMENTS.md:36 and :87 ("10 s `slot_yield`") `[VERIFIED: REQUIREMENTS.md:36, :87]`. `stall_limit()` is `crate::mount::stall_limit(&self.inner.config)` `[VERIFIED: app.rs:311-313]`, which gives `STALL_LIMIT_DEFAULT` = `Duration::from_secs(60)` when the key is not set `[VERIFIED: mount.rs:2104-2106; config.rs:233]`.

### Anti-Patterns to Avoid
- **Raising `slot_wait`** (for example to 60 s). It is a fixed time from the start, and it fails a live store. Use `Stall`.
- **Taking `flight` under `held`** for the lost-lease wake. This is a lock-order violation (writer.rs:269-277).
- **A sticky closing flag after a failed `close`**. The writer stays usable after a failed close.
- **Reading `StopFlag` in the slot wait**. It fails the final commit after `destroy` (68-REVIEW.md:100).
- **Copying the stored bytes before the wait to free `WINDOW`**. Each waiting writer then holds up to 16 MiB, and the one-copy bound is lost.
- **One `SliceScope` across work**, or a slice computed on another line than `wait_timeout`. The first breaks the #431 rule. The second makes the time-inventory class `unclassified` and fails the gate.
- **A tracked loop (`clock.track`) for the slot wait**. The waiter is a request or a writer thread, not a periodic loop. Keep `SliceScope` as today (#431).

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| No-progress detection | a second timer, a deadline variable | `storage_engine::Stall` | STALL-01: the only time rule. `observe` uses `!=` and `>=` exactly as tested |
| Virtual-time condvar wait | `Clock::sleep` polls, real `wait_timeout` | `SliceScope::slice` on the store clock | #431: the manual clock waits until the thread reads its deadline |
| Busy classification in the mount | a new error type or a flag | the busy mark in `timed_out` + `retry_or_park` | Already wired (Phase 68/69) |
| Progress source | a per-writer counter | `Store::progress` | STALL-01; shared by store clones |

**Key insight:** each part of this wait already exists (`Stall`, `SliceScope`, the progress count, the park, the busy mark). The work is to join them in one loop and to add the three missing wake sources without a lock-order violation.

## Request-bound arithmetic (confirmation asked by the brief)

Inputs: `stall_limit` default `Duration::from_secs(60)` `[VERIFIED: config.rs:233]`. `const THROTTLE_WAIT: Duration = Duration::from_millis(200);` `[VERIFIED: filesystem.rs:189]`. `pub const SUBMIT_WAIT: Duration = Duration::from_secs(200);` `[VERIFIED: pool.rs:51]`. `SLOT_YIELD` = 10 s (REQUIREMENTS.md:36).

| Front | Engine wait of one store call in a request job | Bound of one job with no progress | Below `SUBMIT_WAIT` 200 s? |
|-------|-----------------------------------------------|-----------------------------------|----------------------------|
| Today (`slot_wait` 10 s) | ≤ 10 s | 60 + 10 + 0.2 = **70.2 s** | yes |
| After Phase 70: write, flush, fsync job (hand-back 10 s) | ≤ min(10 s hand-back, 60 s stall) = 10 s | 60 + 10 + 0.2 = **70.2 s** | yes |
| After Phase 70: request job with no park that puts (release, a truncate) | ≤ 60 s (stall), +≤1 s slice lag (D-03) | 60 + 60 + 0.2 = **120.2 s** (+1 s) | yes |

**Result:** the Phase 69 statement "120.2 s after Phase 70" (`docs/design/request-handling.md:99-101`; 69-RESEARCH.md:288; 69-06-SUMMARY.md:77) is true only for a request job with no park. A write, flush or fsync job keeps 70.2 s, because the hand-back ends its engine wait at 10 s. A release job has no request deadline (`request::without_deadline`, Phase 69), so only its waits on `Stall` bound it. The pool docs (pool.rs:43-49) name a constant `STORE_WAIT` that does not exist (`grep -rn "STORE_WAIT\b" crates/slicefs/src` finds only that doc and a doc at filesystem.rs:4400). Correct both docs (D-12) so that they give both bounds. The worst case with no hand-back (121.2 s with the slice lag) is still below 200 s, and `check_stall_limit` keeps `SUBMIT_WAIT > 3 x stall_limit`. A pool worker in a slot wait with progress leaves the wait when an upload of its writer ends (a slot frees). The other workers tick the watchdog when their jobs end.

## Tests to migrate (rewrite, do not delete; D-17)

`grep -rc slot_wait crates/*/tests/*.rs` this session: seal.rs 32, store_busy_tests.rs 4, stress_harness.rs 4, front_bounded_memory.rs 2, patient_waits.rs 1. Lib files: patient_wait_tests.rs:1619, mount.rs:4730-4760.

| Test (file:line) | Old rule it encodes | New form |
|------------------|--------------------|----------|
| seal.rs:356 `a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy` | Busy at `slot_wait` | Busy at exactly `slot_stall` with no progress; `busy.slot_wait` = 1 |
| seal.rs:409 `a_writer_that_waits_for_slots_gives_no_busy` | backpressure never Busy; `!spy.has_sliced(id)` | waits while progress; Busy at the stall with none; the wait **is** on the clock now |
| seal.rs:454 `a_slot_wait_ends_on_the_store_clock` | Busy at 600 s `slot_wait` | the same with `slot_stall` |
| seal.rs:543 `a_put_that_waits_for_a_slot_reads_its_deadline_before_the_clock_goes_on` (#431) | reads its deadline | keep, with `slot_stall` (it guards the slice protocol) |
| seal.rs:1016 `a_large_put_gives_busy_after_slot_wait` | case 1 large | `slot_stall` |
| seal.rs:1393-1460 (background large "past `slot_wait`, no Busy") | case 2 unlimited | waits while progress; Busy at the stall with none |
| front_bounded_memory.rs:153 `slot_wait = ZERO` | proves the batch path never times out | backpressure + stall; the test must see no `Busy` while uploads end (real clock, short run) |
| stress_harness.rs:67, :1436 `Tuning::default().slot_wait` limit | virtual time of the run < slot_wait | compare against `SLOT_YIELD` or `slot_stall` (whichever the rig sets) |
| patient_wait_tests.rs:1619 (`slow_mount`, `slot_wait: 150 ms`) | busy while uploads go on | the mount park gives `SLOT_YIELD` (10 s virtual) to its attempts; the rig drops the tuning override. Tests that call a handler with no park enter `HandBack` themselves |
| mount.rs:4760 `SLOT_WAIT` | busy while helpers hold slots | a short `HandBack` scope around the attempt (or a park with a short `slot_yield`) |
| slicefs-cli/tests/patient_waits.rs:72, store_busy_tests.rs:87 (`store.t.slot_wait = STORE_WAIT`) | busy quickly | `HandBack::enter(Some(STORE_WAIT))` around the attempt, or a park with that `slot_yield` |
| scripts/docker-linux-test/run.sh:29 help (`S7_STORE_WAIT_MS ... store wait of 10 s`) | text only; stress_harness.rs:2521-2523 already ignores it | fix the help text |

## Common Pitfalls

### Pitfall 1: the lost-lease wake under `held`
**What goes wrong:** a deadlock in a debug run, or a rank panic. **Why:** `flight` ranks before `held` (writer.rs:269-271). **How to avoid:** Pattern 3. Wake after the guard drops. **Warning signs:** `lock(&self.core.flight)` inside `sync`/`swap`.

### Pitfall 2: a lost notify for the flags
**What goes wrong:** a waiter sleeps a whole slice after `lost`/`closing` is set. **Why:** the flag is set and `notify_all` is called with no `flight` lock between them. **How to avoid:** every waker takes `flight` and bumps `events` (Pattern 2). The waiter reads `events` in the same `flight` hold as its checks. **Test:** the waiter returns with `manual.now()` unchanged, and a mutation that removes the `events` bump turns the test red.

### Pitfall 3: a sticky closing flag
**What goes wrong:** after a failed `close` (the flush error at engine.rs:858), every later put that has to wait gets `Stopped`. **How to avoid:** clear the flag on that error path (Pattern 4). **Test:** `fail_writes` → close errs → a later put waits and then succeeds.

### Pitfall 4: `try_put` that changes state before it says "no slot"
**What goes wrong:** a lost object or a double object. Examples: `fresh` has an id that no pack holds, or a pack number is taken (`take_num` → `writing`, writer.rs:2125-2131). **How to avoid:** decide "no slot" at the same point as the wait of `store_in`, before `seal`/`detach`/`fresh.insert`. **Test:** a unit test that asserts `state` and `flight` are unchanged after `Ok(None)`.

### Pitfall 5: inventory gates
**What goes wrong:** CI red on `time-inventory --gate` or `storage-inventory --gate`, as in Phase 69 (commit `050c3c2a` "classify the one ask of the gate wait (try_shared) in the storage inventory"). **Why:** a condvar wait is class `clock` only with `.slice(` on its line (time-inventory.sh:65, :117, :1237). A new `try_lock`/`try_*` or a test helper may need a rule. **How to avoid:** run both gates and `fault-ledger.sh --strict` locally before each push.

### Pitfall 6: virtual-time cost of many slices
**What goes wrong:** slow tests. Phase 69 #839 saw "35514 stops for 6 events" (69-VERIFICATION.md:113). **Why:** each slice on the manual clock is at most `TICK` (5 ms real). **How to avoid:** keep the waiter a `SliceScope` waiter (not tracked). Drive tests with event-backed holds (`SlowBackend.event`) and large clock steps. Measure the test time.

### Pitfall 7: the "exactly at the stall limit" check outside `store_in`
**What goes wrong:** in the `WINDOW` loop the scope ends between calls, so the clock can pass the deadline before the next turn (store.rs:136-143). The `Busy` then comes late, not early. **How to avoid:** assert "exactly at the limit" through `store_in`. For the `WINDOW` path, assert "not before the limit, and at most one step after".

### Pitfall 8: a seed on a slow link
**What goes wrong:** `wait_for_slots` writers now get `Busy` when one pack needs more than 60 s. **Why:** this is the owner-approved whole-pack floor. **How to avoid:** document it in `limits.md`. Do not add part ticks (owner decision).

### Pitfall 9: the huge target dir
840k files in `target/debug/deps` make each test binary start in 16 s (memory note). Run `cargo clean` before you suspect a hang. Do not trim by mtime (memory note 2026-12-25).

## Code Examples

The verified excerpts are in "How the slot window works today". The skeletons are in Patterns 1-6. Each value in the skeletons is quoted from the code above, except the new names (the planner's choice) and `SLOT_WAKE = 1 s`, which copies `pub const WAKE: Duration = Duration::from_secs(1);` `[VERIFIED: chunk-store/src/sync.rs:724]`.

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Fixed 10 s `slot_wait` (41-28) | `Stall` on store progress | this phase | No `Busy` while uploads end |
| Background/backpressure waits with no limit (#709, `bc4447a5`) | the same stall rule | this phase | A hung backend ends in `Busy` at the stall, not a hang |
| 1 s poll for the stop flag and progress in mount waits (Phase 69 decision 4) | an event counter for the engine slot wait | this phase (engine only) | Exact wakes for lease/close/upload |

**Deprecated/outdated:**
- ARCHITECTURE.md "Design 1" claim "each upload ends with `LeaseLost`": false at `030a3894` (see above).
- Phase 69 "120.2 s after Phase 70": false for a write, flush or fsync job (70.2 s); true for a request job with no park.
- The ARCHITECTURE line numbers (commit `78f5d227`) are stale. For example, `slot_wait` was at writer.rs:1860 and is now at :1949.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | A `try_put` can return "no slot" with no state change, at the same decision point as the `store_in` wait | Pattern 5, Pitfall 4 | `WINDOW` loop would need a reservation design instead (a ticket counted against the large slots); more code, same tests `[ASSUMED]` |
| A2 | With the required pre-wait, a lost `WINDOW` race costs one copy and one hash of up to 16 MiB (and a compression only below `large_object_min`), which is small next to a 16 MiB pack upload | Pattern 5 | CPU waste with many big-chunk writers; measure with `file_writers_memory` (8 writers); add id reuse if needed `[ASSUMED]` |
| A3 | No embedder sets `Tuning::slot_wait` | O1 | The compile break hits a program that embeds SliceFS; owner to confirm `[ASSUMED]` |
| A4 | A thread scope for the hand-back is acceptable under the owner rule "DI, no globals": the value comes from the park (DI); the scope is per thread, like `request::deadline` and the busy mark | D-10 | If the owner rejects thread scopes, the value must go through every put call (`ChunkStore::put` → `Writer::put` → `store_in`), a larger API change `[ASSUMED]` |
| A5 | The std `RwLock` on macOS and Linux prefers a waiting writer (blocks new readers) | Lease renewal | If not, renewal was never blocked; D-07 is still needed for `close()` to return `[ASSUMED]`; the std docs leave it open `[CITED]` |
| A6 | Under the exclusive gate, a commit cut that now waits for a slot until an upload ends (not `Busy` at 10 s) does not hold the gate much longer in practice | D-10 | Requests wait longer behind a commit on a slow disk. Phase 67 S7 saw no such wait (`busy_slot_wait=0`, `commit_hold_max_ms=181.8`). Phase 71 moves the commit retry outside the gate `[ASSUMED]` |

## Open Questions (RESOLVED)

1. **Should the slot wait read the stop flag?** Resolved: no (D-04). The final commit after `destroy` needs the wait, and the mount hand-back bounds a request at 10 s.
2. **Per-writer or store-wide progress?** Resolved: store-wide (STALL-01, D-03). The residual risk is in Deferred.
3. **Hand-back on the front or on the caller?** Resolved: on the caller that has a park, through a thread scope (D-10). A front-wide value would give a new 10 s failure to the flusher, release, replay and commit for large objects (case 2 has no limit today).
4. **Where does the stall limit come from for non-mount stores?** Resolved: `App::open_store` from `mount.stall_limit` (D-02), as the approved milestone research says.
5. **`WINDOW`: reservation or retry?** Resolved: an event-counter retry (D-08). A reservation needs the class before the cut, and the class is known only after `first_len` on the copied bytes.
6. **Should `Writer::flush` get the stall rule too?** Resolved: not in this phase (Deferred). It needs the commit retry of Phase 71.
7. **The API break of `Tuning::slot_wait`.** RESOLVED: the owner answered O1 on 2026-12-25 (variant A): remove `Tuning::slot_wait`, add `Tuning::slot_stall`; the release notes say that a program that sets `slot_wait` must rename it.
8. **A public `slot_yields` stats key?** Moved to Deferred (owner, Phase 73).

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | build, tests | ✓ (`~/.cargo/bin/cargo`; not on the PATH of this research shell) | — | use `~/.cargo/bin/cargo` |
| Docker (OrbStack) | Linux FUSE + `VmHWM` memory test | ✓ | Docker 29.8.2 | none (memory assert is Linux-only) |
| `gh` | issue reads, merge gate | ✓ (issue 734 read this session) | — | — |
| `scripts/storage-inventory.sh`, `time-inventory.sh`, `fault-ledger.sh` | gates | ✓ (read this session) | — | — |

**Missing dependencies with no fallback:** none.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust built-in test harness (`cargo test`), `ManualClock` virtual time |
| Config file | none per crate; nextest config at `scripts/docker-linux-test/nextest.toml` for the Linux runs |
| Quick run command | `cargo test -p storage-engine --test seal slot` and `cargo test -p chunk-store --lib file::` |
| Full suite command | `cargo test --workspace` locally, then `SLICEFS_TARGET_VOL=slicefs-target-4026934643 scripts/docker-linux-test/run.sh test` (run.sh:69 runs `cargo test -q --workspace` and the fuser lib tests; `cli-test` runs only slicefs-cli files, so it cannot run `file_writers_memory`) |

### Phase Requirements → Test Map
| Req / SC | Behavior | Level | Automated Command | Red on base? | File Exists? |
|--------|----------|-----------|-------------------|--------------|-------------|
| ENG-01 / SC1 | 10 rounds of an upload end every 59 s: no `Busy`, then Ok, for each of the 3 cases | unit | `cargo test -p storage-engine --test seal eng01_` | yes for case 1 (Busy at 10 s); cases 2-3 pass this half | ❌ Wave 0 (new test backend) |
| ENG-01 / SC1 | no upload end: `Busy` at exactly `slot_stall`, `busy.slot_wait` +1, for each case | unit | same | yes: case 1 at 10 s; cases 2-3 never give `Busy` | ❌ |
| ENG-01 | 8 `FileWriter`s, 16 MiB chunks, uploads end every 59 s on a manual clock: no error, read back | integration | `cargo test -p chunk-store --test file_writers_memory` (+ a new manual-clock test) | yes (Busy at 10 s) | partly |
| ENG-01 | memory bound stays (VmHWM < 512 MiB) | integration (Linux) | `run.sh test` in Docker | guard | ✅ file_writers_memory.rs |
| ENG-02 / SC2 | wake at upload end, with no clock move | unit | `cargo test -p storage-engine --test seal eng02_` | no (guard; mutation: drop the `events` bump) | ❌ |
| ENG-02 / SC2 | wake at upload failure (waiter re-uploads), with no clock move | unit | same | no (guard; mutation) | ❌ |
| ENG-02 / SC2 | wake at a lost lease (forced take-over + `renew`) → `LeaseLost`, with no clock move | unit | same | **yes** | ❌ |
| ENG-02 / SC2 | wake at `ChunkStore::close()` → waiter `Stopped` before the holds end; close returns after | unit (chunk-store) | `cargo test -p chunk-store --test front_limits eng02_close` (or a new file) | **yes** | ❌ |
| ENG-02 / SC3 | renewals keep their interval while a put waits through several stall periods with progress | integration | `cargo test -p chunk-store ... eng02_renew` | no: a guard. On the base the put fails at 10 s, so the base cannot show it; the renewal path is not changed. Mutation: take `flight` in `renew` | ❌ |
| ENG-02 / SC3 | `WINDOW.try_lock()` succeeds while a big-chunk cut waits | unit (file.rs) | `cargo test -p chunk-store --lib file::tests::window` | **yes** | ❌ |
| ENG-02 | a failed close clears the flag | unit | chunk-store | new rule (mutation) | ❌ |
| ENG-03 / SC4 | mount: first attempt hands back at 10 s, parks, request thread free, completes after the disk is free, read back after a new mount | e2e | `cargo test -p slicefs --lib patient_wait::e2e_a_write_hands_back` | yes (the rig's 150 ms `slot_wait` goes; on base the hand-back does not exist) | ❌ (rig ✅) |
| ENG-03 / SC4 | engine default: no hand-back through 10 rounds, `slot_yields() == 0` | unit | `cargo test -p storage-engine --test seal eng03_` | yes (Busy at 10 s) | ❌ |
| ENG-03 | the attempts of `retry_or_park` run in a `HandBack` of the park's `slot_yield`; a flusher put, a release and a commit run with none (they wait through 10 rounds with no `Busy`) | unit + integration | `cargo test -p slicefs --lib retry::tests::hand_back` and `patient_wait::eng03_` | new | ❌ |
| D-10 | `HandBack` nests and restores the value before it, also at a panic | unit | `cargo test -p storage-engine --lib hand_back` | new | ❌ |
| D-02 | `Tuning::default().slot_stall == STALL_LIMIT_DEFAULT`; `open_store` sets it from config | unit | `cargo test -p slicefs --lib opener` | new | ❌ |
| D-13 | a hand-back moves no busy counter; a stall moves `slot_wait` once | unit | seal.rs | new | ❌ |

**Mutation checks (one log, as 69-0x-mutations.log):**
- M1: `>=` → `>` in the stall check.
- M2: no reset on progress (pass the first count each turn).
- M3: no `events` bump at upload end.
- M4: no lost-lease wake.
- M5: no closing wake.
- M6: closing not cleared on a failed flush.
- M7: the hand-back ignored.
- M8: the hand-back applied with `None`.
- M9: `WINDOW` held across `wait_slot_event`.
- M10: no `slot_wait` count at the hand-back (D-13 counts both exits).
- M11: the hand-back checked before the stall (tie).
- M12: the stop flag read in the wait (the final-commit test must go red).
- M14: the hand-back read from the front, not from the thread scope (a flusher or release test with large objects goes red).
- M15: no `claim` step in `wait_slot_event` (a failed large pack in the `WINDOW` path: the cut must succeed after the waiter uploads it again).
- M13: no 1 s slice cap. Use a `Spy` clock whose `slice` returns `left`, as `SystemClock` does, so that progress of another writer is seen late.

### Sampling Rate
- **Per task commit:** the quick commands of the crate that changed, plus the three gates (`storage-inventory --gate`, `time-inventory --gate`, `fault-ledger --strict`).
- **Per wave merge:** `cargo test --workspace` locally, plus the Docker Linux `test`.
- **Phase gate:** full suite green, red logs saved (`70-0x-red-*.log`), mutation logs, `gh pr checks N` exits 0.

### Wave 0 Gaps
- [ ] A test backend that holds pack writes by thread name and releases or fails **one** write at a time, as an event (no clock). For example, a `Turnstile` beside `LargeGate` in seal.rs:765-920.
- [ ] A two-writers-on-one-`Store` helper for SC1 (shared `Store::progress`).
- [ ] A big-chunk `FileWriter` unit test seam in `file.rs` (`WINDOW` is a private static, so the test lives in `file.rs`).
- [ ] Red-first logs on base `030a3894` for each "yes" row above.

## Security Domain

`security_enforcement` is not set in `.planning/config.json`, so it is on.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | no | — |
| V5 Input Validation | yes (small) | `mount.stall_limit` stays checked by `check_stall_limit` (1-66 s); `SLOT_YIELD` is a constant |
| V6 Cryptography | no | — |
| V11 Business Logic (resource limits / DoS) | yes | every wait ends (stall rule); memory stays bounded (slots, `WINDOW`) |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A stuck backend pins request threads | Denial of service | the stall rule plus the 10 s hand-back to the park; the pool watchdog (200 s) |
| A waiting put blocks lease renewal → the lease is lost → data of the branch is lost at commit | Denial of service / Tampering | D-07 wakes the waiters before `slot.write()`; a renewal test (SC3) |
| A waiter returns success after `close()` dropped the writer → silent data loss | Repudiation | a waiter returns `Stopped` (D-07) |
| Unbounded memory from many waiters that hold big copies | Denial of service | no copy before the wait; `WINDOW` keeps one copy (D-08) |

## Sources

### Primary (HIGH confidence; read this session)
- crates/storage-engine/src/writer.rs (186-213, 269-277, 348-366, 395-466, 1286-1314, 1386-1428, 1886-2120, 2245-2300, 2318-2410, 3058-3254)
- crates/storage-engine/src/store.rs (29, 40-200, 225-470, 526-575), stall.rs (whole), error.rs (1-60), busy.rs (1-60), pack.rs:131, codecs.rs:80-120
- crates/chunk-store/src/engine.rs (215-235, 470-520, 780-1010), file.rs (140-380), lib.rs (48-142), sync.rs (700-860)
- crates/slicefs/src/retry.rs (1-110, 784-880), fuse_callbacks.rs (170-320, 1505-1575), handlers.rs (335-350, 675-712), mount.rs (280-300), filesystem.rs (189, 2475-2830), mount.rs (120-240, 1060-1110, 1445-1456, 2104-2106), opener.rs (14-110), app.rs (40-80, 290-330), config.rs (230-242), pool.rs (30-60), patient_wait_tests.rs (1478-1935)
- crates/storage-engine/tests/seal.rs (340-600, 765-925), chunk-store/tests/front_bounded_memory.rs (140-160), file_writers_memory.rs (1-60), slicefs-cli/tests/patient_waits.rs (60-80), stress_harness.rs (1425-1445, 2484-2523)
- storage/src/shared.rs (155-157), storage-s3/src/shared.rs (119-140, 233-237), storage-s3/src/lib.rs:61 (`const CALL_LIMIT: Duration = Duration::from_secs(120);`)
- .planning: ROADMAP.md 298-406, REQUIREMENTS.md 1-127, research/ARCHITECTURE.md, SUMMARY.md 260-304, PITFALLS.md (grep), 68-REVIEW.md (grep), 68-RESEARCH.md (grep), 69-CONTEXT.md, 69-RESEARCH.md (grep), 69-VERIFICATION.md (grep), debug/170-eio-under-load.md (grep), debug/resolved/file-writers-slot-busy.md
- docs/user/limits.md 270-295, config.md 108, design/request-handling.md 80-110, clocks.md 92, chunk-store.md 483/512, user/README.md 228
- `gh issue view 734`

### Secondary (MEDIUM)
- Rust std `RwLock` docs (priority policy is OS-dependent): https://doc.rust-lang.org/std/sync/struct.RwLock.html

### Tertiary (LOW)
- none

## Metadata

**Confidence breakdown:**
- Current behavior: HIGH. Each file:line was read this session, and the quotes are verbatim.
- Design: MEDIUM. It follows the Phase 68/69 patterns, and A1/A2 are not built yet.
- Pitfalls: HIGH for lock order, the gates and the test migration. MEDIUM for virtual-time cost.

**Research date:** 2026-12-25
**Valid until:** the next change to `writer.rs` `store_in` / `Core::upload` or `chunk-store` `close`/`cut` (fast-moving milestone; recheck the line numbers at plan time)
