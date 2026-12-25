# Phase 69: Patient waiters in the mount - Research

**Researched:** 2026-12-25
**Domain:** Rust, FUSE file system (slicefs): waits in the mount move from fixed limits to the Phase 68 `Stall` rule
**Confidence:** HIGH for what the code does today (file:line below). MEDIUM for the designs (nothing is built). LOW only where marked.
**Branch read:** `gsd/phase-69-waiters` (= origin/develop with Phases 67, 68 and #837). No source was changed.

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions
- [Design] "the milestone research design (ARCHITECTURE.md component table and section 'Phase C'): sliding `Deadline` with a shared atomic `at` and `extend()`; `wait_step` input = step token progress + `content.progress()`; one `retry_busy` that starts its `Stall` before the first attempt, sleeps with `request::pause` on the mount clock and holds no lock while it sleeps; park items hold a `Stall` instead of `limit_at`"
- [Limit] "only `mount.stall_limit` (default 60 s) with no progress; the fixed limits that these waits used (`STEP_WAIT_MAX`, the step slice rule, `limit_at`, the 60 s busy limit window, the fixed gate deadline) go away or become `Stall`" (no limit is raised; a fixed limit is replaced by a progress rule)
- [Counters] "each counter keeps counting at the exit that replaces its old exit (`step_wait`, `request_deadline`, `gate_deadline`, `parked_queue_space`, `busy_limit` now count the stall exit of that wait); the JSON keys do not change"
- [Wake] "each wait that blocks on a condvar or a pause gets a wake source when a stop flag is set (for example a `notify_all` on the waited condvar, or a cap on the wait slice so the flag is read within one short slice); tests on the manual clock show the end at once"
- [Failed start] "`Started::stop` also sets the own stop flag of that mount"
- [User text] remove "no wait uses it yet" from `--help`, `docs/user/config.md` and `docs/user/commands.md` (regenerated); say what `mount.stall_limit` now does, in plain ASD-STE100 English; the full user page about waits stays Phase 73
- [Tests] owner rule 2026-12-25: tests at every level for every change: unit (manual clock, edge cases, seeded where useful), integration (real `Store`/`ChunkStore`/file system), regression (each test written first and red on the old code), end to end (a mount or CLI round trip with a slow upload simulated, read back), and a mutation check (deliberate breaks of each new wait rule fail a test)
- Phase boundary: the engine slot wait does not change here (Phase 70). Release, replay-release and the whole-commit retry are Phase 71; this phase builds the shared blocking busy-retry that Phase 71 uses.

### Claude's Discretion
- Rust names of the new helpers, provided that the public names and JSON keys stay.
- Where `pool::tick()` is called, provided that every wait that sees progress ticks it.

### Deferred Ideas (OUT OF SCOPE)
- Phase 70: the engine slot wait on `Stall`, and how the final commit waits after `destroy` with the stop flag set.
- Phase 71: release, replay-release and the whole-commit retry on the shared busy-retry; the busy mark on the `Corrupted(String)` path of `metadata`.
- Issue #838 (freed packs still named in the head list).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| WAIT-01 | A writer that waits for another writer's step gets no EIO while the store makes progress, also when one pack upload takes longer than 15 s. `STEP_WAIT_MAX` is removed. | `CellGuard::wait_step` redesign on `Patience` (sections "Design 3", "Wait inventory" row 1); tests T-W1 |
| WAIT-02 | The request deadline, the commit-gate wait and the parked-queue space wait do not end in EIO while the store makes progress. | Sliding `Deadline` (Design 1), `Patience` (Design 2), gate wait (Design 4), park (Design 5); tests T-W2..T-W4 |
| WAIT-03 | Replay, commit and the test harness use one blocking busy-retry on `Stall`. The pool watchdog sees progress from these waits. | `retry_busy` (Design 6); caller scope split between this phase and Phase 71 (Open Question 1); tick tests T-P |
</phase_requirements>

## Summary

Every wait that this phase moves has the same defect: its time runs from its own start, not from the last progress of the store. The waits are: `CellGuard::wait_step` (`STEP_WAIT` 15 s slice, `STEP_WAIT_MAX` 120 s), the request deadline (`REQUEST_MAX` 120 s, fixed), the commit-gate poll (`hold_shared_until`), the parked-queue space wait (`RetryPark::admit`), the park item limit (`limit_at`, 60 s from the first attempt), and the two blocking busy-retry loops (`handle_write_retrying`, `busy_retrying`, 60 s window cut by the request deadline). Phase 68 delivered `Stall`, `StopFlag`, `ChunkStore::progress()` and `mount.stall_limit`, but no wait reads them, and the limit does not yet reach the file system.

The design is one small type, `Patience`, in `request.rs`: a `Stall` over store progress, the (now sliding) request `Deadline`, the stop flag and the clock. Each of the five wait sites asks it one question per turn and gets `Wait`, `Stalled`, `Deadline` or `Stopped`. A change of progress restarts the stall, extends the deadline and ticks the pool watchdog. The two blocking primitives that cannot see a stop flag today (`SyncWait::wait_on`, `request::pause` -> `ManualClock::sleep`) get a cancel check inside their own loop; a check in the outer loop does not run with no clock advance. This is the main design finding (see "Stop wake per wait").

**Primary recommendation:** Build `Patience` + a cancellable `SyncWait::wait_on_until` + `request::pause_watch` first (pure units), inject `stall_limit` into the file system through a `HostPlaces::stall_limit()` default method (App overrides it from `Config`; no `StartArgs` zero-value trap), then move the five waits one per plan, each with a red-first test on the old code. Do not wire production commit callers in this phase (Phase 71 owns that); build `retry_busy` generic and typed so Phase 71 reuses it.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| No-progress rule (`Stall`, `StopFlag`, progress count) | storage-engine (done in Phase 68) | chunk-store (`ChunkStore::progress()`, `stop_flag()`) | Pure, on the injected `Clock` |
| `Patience` (stall + sliding deadline + stop + tick) | slicefs `request.rs` | pool (`tick`) | Knows request scope and the pool; the five waits are all in slicefs |
| Cancellable condvar wait / pause | chunk-store `sync.rs` (`SyncWait`), slicefs `request::pause_watch` | storage-engine `SliceScope` | `SyncWait` already owns the slice loop |
| `stall_limit` value to the file system | slicefs composition root (`App`/`HostPlaces`) | `mount.rs` start, `mount_target` recovery | DI rule: no globals |
| Blocking busy-retry (`retry_busy`) | slicefs `handlers.rs` | replay (`oplog.rs`), harness | Callers have their own thread and no reply |
| Park retry (items on `Patience`) | slicefs `retry.rs` | `fuse_callbacks.rs` | Reply from the retry thread |
| Counters | storage-engine `BusyCounters` (keys unchanged) | slicefs `stats.rs` | Public JSON contract |

## Standard Stack

No new package. All parts exist in the workspace: `storage_engine::{Stall, StallVerdict, StopFlag, ManualClock, SliceScope}` (Phase 68), `chunk_store::sync::SyncWait`, `slicefs::{request, pool, retry, handlers}`.

### Package Legitimacy Audit

No external package is installed by this phase. `Cargo.lock` and `crates/*/Cargo.toml` must stay equal to the base (same check as Phases 67 and 68: `git diff --quiet <base> -- Cargo.lock crates/*/Cargo.toml`).

**Packages removed due to [SLOP] verdict:** none. **Packages flagged [SUS]:** none.

### Constants that this phase deletes or changes (quoted from the file)

[VERIFIED: crates/slicefs/src/filesystem.rs:280-297]
```rust
const STEP_WAIT: Duration = Duration::from_secs(15);
const STEP_WAIT_MAX: Duration = Duration::from_secs(120);
const STEP_TRIES: usize = 16;
pub const STORE_BUSY_RETRY_MAX: Duration = Duration::from_secs(60);
```
[VERIFIED: crates/slicefs/src/request.rs:31] `pub const REQUEST_MAX: Duration = Duration::from_secs(120);`
[VERIFIED: crates/slicefs/src/retry.rs:68-73]
```rust
pub const PAUSE_MIN: Duration = Duration::from_millis(50);
pub const PAUSE_MAX: Duration = Duration::from_secs(1);
const WAIT_SLICE: Duration = Duration::from_secs(1);
```
[VERIFIED: crates/slicefs/src/pool.rs:47,52,61,64] `SUBMIT_WAIT` 200 s, `DRAIN_WAIT` 200 s, `QUEUE_BYTES` = `8 << 20`, `WAIT_SLICE` 1 s.
[VERIFIED: crates/slicefs/src/config.rs:233,239] `pub const STALL_LIMIT_DEFAULT: Duration = Duration::from_secs(60);` and `pub const STALL_LIMIT_MAX: u64 = (crate::pool::SUBMIT_WAIT.as_secs() - 1) / 3;` (= 66).
[VERIFIED: crates/storage-engine/src/store.rs:29,567] `pub const TICK: Duration = Duration::from_millis(5);` and `pub progress: Arc<AtomicU64>,` (a test can clone this Arc before `ChunkStore::new` and bump it: a progress source with no real upload).

Deleted by this phase: `STEP_WAIT`, `STEP_WAIT_MAX`, `STORE_BUSY_RETRY_MAX` (pub; only `filesystem.rs` uses it), `REQUEST_MAX` (pub via `slicefs_cli::request`; imported by `store_busy_tests.rs:37`, `fuse_callbacks.rs:27`, `retry.rs:1068`), `SliceFsFilesystem::store_busy_limit`, `test_set_store_busy_limit`, `test_set_step_wait`, the `step_wait_ms` and `store_busy_limit_ms` fields. `STEP_TRIES` (4 sites) and `THROTTLE_WAIT` stay.

### Counter keys (must not change)

[VERIFIED: crates/storage-engine/src/busy.rs:30-38] `BusyCounters { slot_wait, step_wait, step_tries, request_deadline, gate_deadline, parked_queue_space, busy_limit }` (all `AtomicU64`). [VERIFIED: crates/slicefs/src/stats.rs:163-171] `BusySources` has the same seven `u64` keys; `LiveStats { busy_sources }`. The doc comment of `BusyCounters` (busy.rs:15-16, 24-25) says "after `STEP_WAIT_MAX`" and "the store-busy limit (60 s)": it must be rewritten (keys stay).

## Architecture Patterns

### System Architecture Diagram

```
 request job (pool worker, or the FUSE reader with --workers 1)
   RequestScope::enter(clock, stall_limit)  ── Deadline { at: Arc<AtomicU64>, limit }   (shared by clones)
   │
   ├─ throttle_write (<=200 ms, no EIO, not in scope)
   ├─ serve(): gate_shared_bounded ── Patience loop (try_read, pause_watch 1..10 ms) ──► EIO + gate_deadline
   │       └─ handler ── write_in_cell ── CellGuard::wait_step ── Patience + SyncWait::wait_on_until ──► EIO + step_wait / request_deadline
   │                       └─ content.put … engine slot wait (10 s, unchanged) ──► Busy (busy mark)
   └─ Busy ──► retry_or_park ── Item { Patience } ──► RetryPark
                  admit (space wait)  ── Patience each turn ──► give_up + parked_queue_space
                  retry_loop (thread slicefs-retry-0): Step::Busy ── Patience.check ──► give_up + busy_limit / request_deadline

 other callers (no park, own thread)
   replay Op::Flush, handle_fsync, S7 harness write ── retry_busy ── Patience + pause_watch ──► GiveUp::{Stalled,Deadline,Stopped,ShutDown}

 every Patience turn:  stop? ──► Stopped (counts nothing)
                       progress changed? ──► Stall restarts, Deadline.extend(now+limit), pool::tick()
                       deadline passed? ──► Deadline      stall.observe? ──► Stalled
 sources:  content.progress() (+1 per pack upload end, Store.progress)   content.stop_flag()   content.clock()
```

### Recommended structure of the change

```
crates/chunk-store/src/sync.rs      SyncWait::wait_on_until(clock, limit, cancel) -> WaitEnd {Done, TimedOut, Cancelled}
crates/slicefs/src/request.rs       Deadline (shared atomic, extend), Patience, Verdict, pause_watch; REQUEST_MAX removed
crates/slicefs/src/filesystem.rs    stall_limit field + hook; CellGuard.patience cfg; wait_step; hold_shared_until/gate_shared_bounded
crates/slicefs/src/retry.rs         Item { patience }, admit, retry_loop, retry_or_park first attempt
crates/slicefs/src/handlers.rs      retry_busy<T> + typed GiveUp; handle_write_retrying/busy_retrying thin wrappers
crates/slicefs/src/app.rs           HostPlaces::stall_limit() (default STALL_LIMIT_DEFAULT; App reads Config)
crates/slicefs/src/mount.rs         fs.set_stall_limit in start_in and recover_pending; Started::stop sets own stop flag
```

### Wait inventory today (file:line, clock, how it reaches progress and stop flag)

| # | Wait | Where | Fixed limit today | Clock | Reaches `content.progress()` / `StopFlag` today | Phase 69 |
|---|------|-------|-------------------|-------|-----------------------------------------------|----------|
| 1 | `CellGuard::wait_step` | filesystem.rs:724-762; slices of `token.done.wait_on(&*clock, slice)` (sync.rs `SyncWait::wait_on`) | slice `step_wait` 15 s (`test_set_step_wait`), `STEP_WAIT_MAX` 120 s, request deadline | `request::deadline().clock` else `ctl.clock` (mount clock) | Token progress only (`token.progress`, thread-local `with_progress`); no content progress, no stop. `CellGuard` has `ctl: &FlushCtl` (clock, `busy_sources`) but no `content` | Move: `Patience` over `(token id, token progress, content.progress())` |
| 2 | Request deadline | request.rs:31-80 (`Deadline { clock, at: Duration }`, not shared); `RequestScope::enter(clock, REQUEST_MAX)` at fuse_callbacks.rs:102 (`MountedFs::run`) and :297 (`write_job`) | `REQUEST_MAX` 120 s from job start | `Deadline.clock` (mount clock) | No | Move: `at` becomes `Arc<AtomicU64>`, `extend()`, `limit` field; length = `stall_limit` |
| 3 | Commit-gate wait | filesystem.rs:2481 `gate_shared_bounded`, :2606 `hold_shared_until` (poll `try_read`, `request::pause` 1 ms doubling to 10 ms) | request deadline only | `deadline.clock()` | No | Move: `Patience` per poll turn; `pause_watch` |
| 4 | Parked-queue space wait | retry.rs:279 `RetryPark::admit` (condvar `space.wait_timeout(.., scope.slice(left).min(WAIT_SLICE))`) | `item.deadline` (request deadline) | park clock `s.clock` | No | Move: `Patience` per turn |
| 5 | Park item limit | retry.rs:121 `Item.limit_at`, :541 `over(&*s.clock, head.limit_at)`, :700 `limit_at = start + fs.store_busy_limit()`, :732 first attempt | 60 s (`STORE_BUSY_RETRY_MAX`) + deadline | park clock | No | Move: `Item.patience` replaces `limit_at` |
| 6 | Blocking busy-retry | handlers.rs:565 `handle_write_retrying`, :621 `busy_retrying` (pause `request::pause(&*clock, pause.min(limit - waited))`, 50 ms doubling to 1 s) | window 60 s cut by `request::clamp` | `fs.clock()` | No (checks `fs.is_shut_down()`) | Merge into `retry_busy` |
| 7 | Throttle | filesystem.rs:2547 `throttle_wait`, `THROTTLE_WAIT` 200 ms, `THROTTLE_SLICE` 50 ms | 200 ms then pay | `ctl.clock` | `flags.stop` / `running` | **Out of scope** (see below) |
| 8 | Commit timer, ctl commit, replay Write/Release | commit_timer.rs:91-155, ctl.rs:610, oplog.rs:412,425 | none (timer retries next tick) | | | **Phase 71** |

**Throttle (row 7): out of scope.** It never ends in EIO (the writer pays and goes on), it ends by itself in 0.2 s, and it has its own stop exit (`flags.stop`, `running`). The research "Phase G / admission" is not a phase of v2.10: ROADMAP.md lists Phases 67-73 only. `THROTTLE_WAIT` stays; it needs no tick (0.2 s). [CITED: filesystem.rs:188,2547-2590; ROADMAP.md:297-301]

## Design 1: sliding `Deadline`

[CITED: request.rs:36-80] today `Deadline { clock: Arc<dyn Clock>, at: Duration }`, `Clone`, `after(clock, limit)`, `at(clock, at)`, `time()`, `remaining()`, `passed()`, `earlier()`.

- `at` becomes `Arc<AtomicU64>` (nanoseconds). Clones share it, so the park item, the retry thread and the request thread see one deadline. Add `limit: Duration` (set by `after`; `at()` sets `ZERO`, so the test constructor "a deadline that has passed" still works and `extend` keeps it passed).
- `extend(&self, now)`: `at.fetch_max(now + limit)`. Never moves back.
- `RequestScope::enter(clock, limit)` signature stays; callers pass `fs.stall_limit()` instead of `REQUEST_MAX` (2 production sites: fuse_callbacks.rs:102, :297).
- `request::progress()` (extends the deadline of this thread's scope) is optional: `Patience` holds a clone of the deadline and calls `extend` itself.
- `PartialEq` compares same clock and equal loaded time; keep.
- Nested scopes: `RequestScope::enter_until` keeps the earlier of two deadlines (`earlier`). Production has no nested scope (the pool job at :102 and `write_job` at :297 are separate paths: `write` calls `write_job` directly, fuse_callbacks.rs:863,869). `extend` acts on the effective deadline only; a nested inner scope that is later dropped gives back an outer deadline that was not extended. Only tests nest. Record this in a code comment.

**Length of the sliding window = `stall_limit`** (see Assumption A1): the effective no-progress limit of a request drops from 120 s to 60 s by default. This is what CONTEXT [Limit] and criterion 2 ask ("with no progress, each ends at the stall limit").

**Who observes progress for a wait that only polls (the gate loop):** the poll loop itself. Each turn calls `Patience::check`, which reads `content.progress()`. So the gate wait extends the deadline and ticks the pool when an upload ends while the request waits for the gate.

## Design 2: `Patience` (one rule for five waits)

```rust
// crates/slicefs/src/request.rs (name is discretion)
pub(crate) struct Patience {
    content: Content,            // progress(), stop_flag(), clock()
    stall: Stall,                // storage_engine::Stall
    deadline: Option<Deadline>,  // shared, sliding
    epoch: u64,                  // local counter for "any change of the watched key"
}
pub(crate) enum Verdict { Wait, Stalled, Deadline, Stopped }
impl Patience {
    pub(crate) fn start(content: &Content, limit: Duration, deadline: Option<Deadline>) -> Patience; // before the first attempt
    /// One turn. Order: stop flag; progress change (restart stall, deadline.extend(now), pool::tick());
    /// deadline passed -> Deadline; stall.observe -> Stalled; else Wait.
    pub(crate) fn check(&mut self, extra: u64) -> Verdict;   // `extra`: wait_step key part, else 0
    pub(crate) fn left(&self) -> Duration;                   // min(stall.left, deadline.remaining)
}
```

Rules (each is a mutation target, see Validation):
1. Stop flag first, as `Stall::check` does ([VERIFIED: crates/storage-engine/src/stall.rs:55-60] "The stop flag wins over the time: when it is set, the answer is `Stopped` and the count is not read").
2. A change of the key restarts the stall **before** the limit compare (as `Stall::observe`: "A change of the count (any change, not only an increase) starts the time again at `now`").
3. Progress seen -> `deadline.extend(now)` and `pool::tick()`. `tick()` is a no-op off a pool or retry thread ([CITED: pool.rs:201-206]), so the tick test must run inside `pool::with_current_progress(&progress, ..)` and read `Progress::read()` (a `(ticks, store_ticks, uninterruptible)` triple, as `retry.rs` `close_and_drain` uses).
4. Tie: the deadline wins over the stall limit (the 67-04 attribution rule, busy.rs:27-28: "When one condition tests both the deadline and the limit, the deadline wins"). So a wait inside a request scope that stalls at the same instant counts `request_deadline`; a wait with no scope counts its own counter (`step_wait`, `busy_limit`, `gate_deadline`, `parked_queue_space`).
5. `Stopped` counts nothing (67-04 precedent: "A shutdown exit counts nothing").
6. `wait_step` key (advisor point 8): the key is `(identity of the token's progress Arc, token.progress, content.progress())` compared as a tuple, **not a sum**. A sum aliases when a new token starts at 0 while the content count went up by the same amount. A new token (another holder) counts as progress of the cell. Implement as `epoch += 1` when the tuple changes and feed `epoch` to `Stall::observe`.
7. Loom: `Item::new(.., None)` models pass no `Patience`; under `cfg(loom)` the verdict is `Wait` (as `retry.rs` `over`/`passed` are false under loom: `!cfg!(loom) && ..`).

## Stop wake per wait (the design finding)

The test that matters is "the stop flag is set while the thread is blocked, the clock does not move, the wait returns". A check in the outer loop is not enough where the blocking primitive does not hand control back.

| Wait | Blocking primitive | Hands control back with no clock advance? | Design | Test shape that discriminates |
|------|--------------------|-------------------------------------------|--------|-------------------------------|
| `wait_step` | `SyncWait::wait_on` (chunk-store/src/sync.rs, `loop` with `wait_for(&mut d, scope.slice(left))`) loops inside itself until `done` or `limit` of the **clock**. On `ManualClock` it wakes each `TICK` (5 ms real) but loops again; on `SystemClock` `slice` = `left`. | **No**, on both clocks | New `SyncWait::wait_on_until(clock, limit, cancel: &dyn Fn() -> bool) -> WaitEnd`: call `cancel()` at each turn of the inner loop; cap the real slice with `.min(WAKE)` (1 s, as `pool.rs`/`retry.rs` `WAIT_SLICE`) so a `SystemClock` thread reads the flag at least once a second. `cancel` = `stop.is_set() \|\| watched key changed`. Keep `.slice(` on the `wait_for` line (time-inventory gate). | Writer blocked in `wait_step` (token held; event: `fs.test_step_waiters() == 1`), then `fs.stop_flag().stop_own()`; assert `Err(EIO)`, `manual.now()` unchanged, snapshot unchanged |
| gate poll | `request::pause` -> `clock.sleep(d)` -> `ManualClock::sleep` wakes **only on an advance** | **No** | `request::pause_watch(nap: &SyncWait, clock, d, cancel) -> bool` built on `wait_on_until` with a per-wait `SyncWait::default()` that is never `done` (one allocation per wait, not per poll). Under `cfg(loom)` keep `yield_now`. | Reader blocked in `gate_shared_bounded` behind an exclusive holder (event: `manual.next_deadline().is_some()` for the slice record), then stop; assert `Err(EIO)`, rank stack empty, clock unchanged |
| `retry_busy` | same `request::pause` | **No** | same `pause_watch`; `cancel` = stop. Check order: attempt first, then (after a busy result) `Patience::check`; a stop gives up after the attempt, never before the first one. | Attempt returns busy; thread blocked in the pause; stop; `GiveUp::Stopped`, clock unchanged. Second shape: stop set before entry -> exactly one attempt |
| `admit` | `space.wait_timeout(st, scope.slice(left).min(WAIT_SLICE))`; control returns to the loop at each slice (`TICK` on manual, <= 1 s real) | **Yes** (the loop re-enters) | Add `Patience::check` at the top of each turn; `Stopped` -> `Err(st)` (give up, count nothing) | Park full; request thread blocked in `admit` (event: `space_waits` test counter); stop; item gives up; clock unchanged |
| `retry_loop` (park thread) | `wake.wait_timeout(st, scope.slice(left).min(WAIT_SLICE))`, but `pick` returns only **due** heads | Wakes yes; acts **no** (head not due) | Add the stop flag to `Shared` (from `Patience`/the content of `start_for_fs`); when stopped, `pick` treats every head as due (as `cfg!(loom)` already does) and the busy exit gives up. One last attempt runs first: an attempt that succeeds completes. | Item parked with its due time in the future; stop; item given up with no advance |

Real-clock bound: with the 1 s cap, a stop is seen within 1 s on `SystemClock`; `ManualClock` tests see it within a `TICK`. This is polling, not a limit: no exit depends on it. An exact wake (a `StopFlag` that notifies registered condvars) is bigger and is a Phase 70 option together with the `Core.slot` notify (Assumption A3).

## Trace of `destroy` with the stop flag set (advisor point 2)

[CITED: fuse_callbacks.rs:366-406; filesystem.rs:4291-4300, 6381-6414]. Order: `stop_own()` -> `pool.drain_and_join(DRAIN_WAIT)` -> `park.close_and_drain(DRAIN_WAIT)` -> `shutdown()` (`shut_down = true`, `stop_flusher`, `stop_ctl`, `gate_shared()` unbounded, `test_destroy`).

| Path in destroy | Phase 69 wait on it? | Obeys the flag? | Result / counter |
|-----------------|---------------------|-----------------|------------------|
| Queued request jobs in the pool drain | yes (`wait_step`, gate, `retry_busy` inside handlers, `retry_or_park` first attempt) | yes, all five | `EIO` to that job, no counter. The kernel is gone; a write that was not acked is not applied (busy errors come before the apply and the log record). Faster drain. |
| Parked items in `close_and_drain` | yes (retry thread, `admit`) | yes | one last attempt; busy -> give up with EIO, no counter. A parked flush/fsync that gives up leaves the cell dirty; `test_destroy` stores it. |
| `shutdown()` -> `gate_shared()` | no (plain `hold_shared`, no `Patience`) | n/a | unchanged |
| `test_destroy` -> `finalize_locked` -> `destroy_steps` -> `flush_cell(FlushIo::Locked)` | **no** (`wait_step` is called only from `finalize_steps` :2329, `cap_step` :3252, `write_in_cell` :3910, :3949 and `setattr` :5118; none runs here: pool joined, flusher stopped) | n/a | The final flush has **no busy retry today** and none is added here. A final commit on a busy store still fails as today; Phase 70 and 71 decide how the final commit waits ("Deferred" in CONTEXT). |
| `handle_flush` / `handle_fsync` (`busy_retrying`) | only from a parked attempt or a job | yes | as above |
| Release (`finalize_steps` -> `wait_step`, request with `without_deadline`) during the 5 s `unmount_limit` window after the process flag is set | yes | yes: `wait_step` returns EIO at once if a step (for example the flusher's) is in flight | the release fails, the cell stays dirty, the final `finalize_locked` stores it (data safe). Effect: the process flag set at the first signal also ends request waits of all mounts of the process during the `unmount_limit` window (Assumption A7). |

So **no Phase 69 wait runs on the destroy thread after the drains**, and the "final flush loses its busy retry" fear does not apply: it has none today.

## Design 3: `wait_step` (WAIT-01)

Replace the slice loop with:
```
let mut p = Patience::start(content, stall_limit, request::deadline());
while let Some(token) = self.stepping.clone() {
    match p.check(key_of(&token)) { Stopped => return Err(EIO) /* no count */,
        Deadline => { request_deadline += 1; return Err(EIO) }, Stalled => { step_wait += 1; return Err(EIO) }, Wait => {} }
    let ended = self.unlocked(|| token.done.wait_on_until(&*clock, p.left(), &|| stop.is_set() || key_of(&token) != seen));
    if ended == Done { continue }   // loop sees the next token or none
}
```
- The cell is unlocked during the wait (`self.unlocked`), as today. `FlushCtl::new` (filesystem.rs:1639, 8612) needs no change if `content` and `stall_limit` come from the file system through `lock_cell`: add to `CellGuard` a `patience: &'a PatienceCfg` { `content: &'a Content`, `limit: Duration` } built in `lock_cell` (the only construction site, filesystem.rs:2194; 20 call sites of `lock_cell` unchanged). Replace the `step_wait: Duration` field.
- Clock: keep "deadline clock else `ctl.clock`" (same clock in a mount).
- `Waiting::enter(&ctl.step_waiters)` (test event `test_step_waiters`) stays.
- WAIT-01 numbers on a manual clock: holder's step in flight, `content.progress()` bumped at 40 s (the "upload takes 40 s"): the waiter waits, no EIO, finishes after the step ends. No bump: EIO at `stall_limit` after the last key change, counter `step_wait` +1 (no scope) or `request_deadline` +1 (scope; deadline wins the tie).

## Design 4: commit-gate wait

`hold_shared_until(gate, deadline: Option<Deadline>)` becomes `hold_shared_until(gate, patience: Option<&mut Patience>)`. Loop: `try_read`; on `WouldBlock`: `Rank::Gate` entry stays on the stack; `check`; `pause_watch` with the existing 1 ms doubling to 10 ms pause (capped to `p.left()`). `Deadline | Stalled` -> `None` (the rank entry is removed again) -> `gate_deadline += 1` (one counter for both, as the key means "the commit-gate wait ended at its limit"); `Stopped` -> `None`, no count. A gate that is free at the first ask costs no pause and no check (unchanged).
- Loom: `loom_gate_bounded_read_gives_up_or_gets_in` (filesystem.rs:8573) builds `Deadline::at(clock, ZERO)`; it must build a `Patience` with a passed deadline instead (or keep a small `hold_shared_until` overload that takes a `Deadline`). Run `scripts/safety/model.sh`.
- `reply_after_locks.rs` greps lines with `gate_shared(` / `gate_shared_bounded(` ([CITED: slicefs-cli/tests/reply_after_locks.rs:65]): add no new gate call site.
- Cost on a manual clock (Assumption A8): the poll pauses 1..10 ms, so `advance` stops at each pause deadline: about 6000 stops per 60 s of virtual time. Measure in the first test; if slow, the gate test may use a smaller `stall_limit` (the ratio 59/60 is what the test shows).

## Design 5: park (items, `admit`, retry thread, first attempt)

- `Item.limit_at: Option<Duration>` (retry.rs:121) and `Item::new(p, limit_at, deadline)` (:131) become `Item::new(p, patience: Option<Patience>)` (the deadline is inside). Callers to change: retry.rs tests (`Item::new` at ~1030, 1059, helper `item()`, loom `model()` at :1317), `retry_or_park` (:713). `deadlines()` test helper (:370ish) reads `i.deadline`.
- `retry_or_park` (:686): `Patience::start(content, fs.stall_limit(), request::deadline())` **before** the first attempt; after a busy first attempt call `check` (progress during the attempt keeps it alive); `Stalled|Deadline` -> done(r) with the counters of 67-04 (`busy_limit` for stall, `request_deadline` for deadline); `Stopped` -> done(r), no count. The log line "waits and tries again for up to {} s" (:753) must change: it prints `store_busy_limit()`; print "while the store makes progress".
- `admit` (:279): a `Patience` turn at the top of each loop; `Stalled|Deadline` -> `parked_queue_space += 1`, `Err(st)`; `Stopped` -> `Err(st)`, no count; `closed` stays no count. `left` = `p.left()` (not `d.time() - now`).
- `retry_loop` busy exit (:541): `p.check()` replaces `over(limit_at)` and `passed(deadline)`; keep one count per exit (deadline first). Pause: `head.due = now + min(head.pause, p.left())` so the exit is exact at the limit (else it can be late by up to `PAUSE_MAX` = 1 s).
- The park reads `content.progress()` through the item's `Patience` (it owns a `Content` clone). `RetryPark::start/with_limits/start_for_fs` signatures need no new parameter. Test fakes build a `Patience` from a test fs or pass `None`.
- `Req` holds `fs: Arc<SliceFsFilesystem>`; `attempt()` clears and takes the busy mark as today.

## Design 6: `retry_busy` (WAIT-03)

```rust
pub(crate) enum GiveUp { Stalled, Deadline, Stopped, ShutDown }
pub(crate) enum Retried<T> { Done(T), GaveUp { last: T, why: GiveUp, waited: Duration } }
pub(crate) fn retry_busy<T>(fs: &SliceFsFilesystem, what: &str, attempt: impl FnMut() -> T, failed: impl Fn(&T) -> bool) -> Retried<T>
```
- Starts `Patience` **before** the first attempt. Loop: `clear_store_busy(); r = attempt(); if !(failed(&r) && take_store_busy()) { return Done(r) }`; then `check` (Stopped/ShutDown/Deadline/Stalled -> `GaveUp`); `fs.count_store_busy_retry()`; first-time log line; `debug_assert!(rank::held().is_empty())` (as handlers.rs:583-587); `pause_watch(.., min(pause, p.left()))`; pause doubles to `retry::PAUSE_MAX`.
- Counters: `Deadline` -> `request_deadline`, `Stalled` -> `busy_limit`, `Stopped`/`ShutDown` -> nothing.
- **"Typed busy error"** = `Retried::GaveUp { why }` (and `GiveUp`). `Retry::is_eio` (`WriteResult`, `EmptyResult` only, retry.rs:`impl Retry`) does not fit a `MetaError` result; that is why `failed` is a closure: a commit uses `|r| r.is_err()`. Phase 71 maps `GaveUp{Stalled}` to the typed busy error instead of `Corrupted(..)`.
- Thin wrappers keep the public names: `handle_write_retrying(fs, attempt) -> WriteResult` and `busy_retrying(fs, what, attempt) -> EmptyResult` return `last` (EIO) on `GaveUp`, so `stress_harness.rs:2400`, `store_busy_tests.rs:137`, `handle_flush` (handlers.rs:344) and oplog.rs:418 compile unchanged.
- **Which callers switch in this phase** (advisor point 4). Today only these call the two loops: `handle_flush` (so replay `Op::Flush` at oplog.rs:418 and `handle_fsync`), `stress_harness.rs:2400`, `store_busy_tests.rs:137`, `follow_tests.rs:395`. Commit calls neither ([CITED: commit_timer.rs:91-155, ctl.rs:610, mount.rs:1490,4518]); replay `Op::Write` (oplog.rs:412), `Op::Release`/`Truncate` (:425,:432) and `Replayer::finish` have no retry. Phase 69: the generic function plus these callers; **also** wrap the S7 harness commit (`commit_loop_every`, stress_harness.rs:998-1017, `timed_commit`) in `retry_busy` with `failed = Result::is_err` so "commit and harness" are covered with no production change; add a commit-shaped unit test. Phase 71 (REL-02/REL-03, ARCHITECTURE "Phase E"): replay Write/Release/finish, `commit_timer`, ctl `root commit`, the commit after replay and the final commit (these need the "outside the exclusive gate" and crash-suite proof). See Open Question 1.
- Replay (Pitfall 5): replay runs at mount start before request threads; `retry_busy` obeys the **process** stop flag (the store's `StopFlag` came from the `App`), so a signal during a replay that waits ends it with a named error and keeps the log (`bad("flush")`); `fs.is_shut_down()` is not set yet. [CITED: PITFALLS.md:105-122]

## `stall_limit` plumbing (advisor point 3)

- **Verified:** `config` in `start_in` (mount.rs ~1392 `let mut config = build_mount_options(..)`) is the **fuser** `Config` (`use fuser::{Config, MountOption, SessionACL, SessionStop}` at mount.rs:32), not `crate::Config`. `Started.config` is the same fuser type. [CITED: mount.rs:32,1392,925] `start_in` has `app: &A` with `A: MountServices` (= `StoreOpener + HostPlaces + Hashers + CollectorService`), and the slicefs `Config` is reachable only as `MountOptions.config` (mount.rs:815-845) or `App::config()`.
- **Trap:** `StartArgs` derives `Default` and is built with `..StartArgs::default()` at about 30 sites ([CITED: mount.rs:3176..5367]). A plain `Duration` field would be `ZERO` there, and every wait would stall at once. Do not add one. (An `Option<Duration>` with `None` = default would be safe but still needs a second path for `MountJoiner::args_of`.)
- **Prescribed:** add `fn stall_limit(&self) -> Duration { crate::config::STALL_LIMIT_DEFAULT }` to `HostPlaces` (the pattern of `file_sync()`, app.rs:55-57); `impl HostPlaces for App` returns `mount::stall_limit(&self.inner.config)` (the crate-private function at mount.rs:2097 that reads `Config.mount.stall_limit`). Every joined root of a store process shares the `App`, so the "store-wide option" rule (a different value is refused) already makes the value the same. Test doubles that implement `HostPlaces` (mount.rs:4114, unmount.rs:1205, open.rs:569) get the default.
- **Injection points** (each lacks limit, progress or stop flag today):
  1. `SliceFsFilesystem::new` (filesystem.rs:1591): new field `stall_limit_ms: AtomicU64` = `STALL_LIMIT_DEFAULT`; `set_stall_limit(&self, Duration)` (production, like `set_dirty_config`, filesystem.rs:1665) and `test_set_stall_limit` (replaces `test_set_step_wait` and `test_set_store_busy_limit`).
  2. `start_in`: next to `fs.set_dirty_config(&args.dirty)` (mount.rs:1460) call `fs.set_stall_limit(app.stall_limit())`.
  3. `recover_pending` (mount.rs:299-330) builds its own `SliceFsFilesystem::new` and replays: add `stall_limit: Duration` to `mount_target::RecoverOpts` (constructed at mount.rs:1334, :4684, rehash.rs:719, roots.rs:428, :702; each has `app`) and call `fs.set_stall_limit`. Replay `Op::Flush` is the only retried replay record in this phase.
  4. `CellGuard` (filesystem.rs:2194): `patience` cfg with `&self.content` and the limit.
  5. `RequestScope::enter(clock, fs.stall_limit())` at fuse_callbacks.rs:102 and :297 (needs `pub(crate) fn stall_limit(&self)` on the fs).
  6. `retry_or_park` and `retry_busy` read `fs.stall_limit()`.
  `FlushCtl::new` (filesystem.rs:1639, 8612) and `RetryPark::start*` need no new parameter.
- **`Started::stop` (failed start):** [CITED: mount.rs:1679-1750] `stop(self)` does not set the own flag; add `fs.stop_flag().stop_own();` first (before `fs.stop_ctl()`). It is idempotent after a clean destroy. A failed `start_in` before `Started` exists leaves no wait to end. The tar hook already does this (mount.rs:2082).

## Pool watchdog (advisor point 9)

[VERIFIED: pool.rs:44-47] the doc says `request::REQUEST_MAX` 120 s + one store wait of 10 s (`STORE_WAIT`) + the 0.2 s throttle wait = 130.2 s; rewrite it.

Worst chain of one request job with **no** tick (no progress ever seen): the shared sliding deadline caps all waits at `stall_limit` after the last extension; then one in-flight store call that began before it (the engine slot wait, 10 s in Phase 69, `stall_limit` in Phase 70) and the throttle: 60 + 10 + 0.2 = **70.2 s** now, and 60 + 60 + 0.2 = 120.2 s after Phase 70. Both are below `SUBMIT_WAIT` 200 s; `check_stall_limit` (3 x) keeps the conservative bound. With progress seen, each `Patience` turn ticks (`pool::tick()` only counts on a pool worker or the retry thread, which `with_current_progress` marks). The retry thread also ticks after each attempt (`run_attempt`, retry.rs:473). `--workers 1`: no pool, no watchdog; ticks are no-ops. Tests: run `Patience` inside `pool::with_current_progress(&progress, ..)`, read `progress.read().0`; assert +1 when the key changes and +0 when it does not.

## Counter mapping at each exit (JSON keys unchanged)

| Exit | Counter | Rule |
|------|---------|------|
| `wait_step`: deadline passed | `request_deadline` | deadline first |
| `wait_step`: stall | `step_wait` | message "no progress for stall_limit" |
| gate wait: deadline or stall | `gate_deadline` | one key for both |
| `admit`: deadline or stall | `parked_queue_space` | `closed` and stop count nothing |
| `retry_busy`, retry thread, first attempt: deadline | `request_deadline` | deadline first |
| same: stall | `busy_limit` | |
| any wait: stop flag, `is_shut_down` | none | shutdown-only exit counts nothing |
| `slot_wait`, `step_tries` | unchanged (engine, Phase 70; STEP_TRIES, Phase 72) | |

## Tests that encode the old limits (rewrite, do not delete) and tests that do not change

| File:line | Test | Change |
|-----------|------|--------|
| filesystem.rs:6485 | `wait_step_ends_at_the_request_deadline` | drop `test_set_step_wait(3600 s)`; deadline exit still `request_deadline` +1 each; "a new token does not restart the clock" stays |
| filesystem.rs:6519 | `wait_step_ends_at_the_deadline_of_the_manual_clock` | drop `test_set_step_wait`; scope of 10 s < stall 60 s so the deadline fires first; same asserts |
| filesystem.rs:6564 | `wait_step_ends_at_step_wait_max_and_counts_step_wait` | **rewrite**: keys change every slice for 5 rounds (past 120 s) with no EIO, then stop: EIO exactly `stall_limit` after the last change, `step_wait` +1; rename (no `STEP_WAIT_MAX`) |
| filesystem.rs:6602 | `the_gate_wait_ends_at_the_request_deadline` | deadline `ZERO` semantics stay (`gate_deadline` +1); add progress and stall tests |
| filesystem.rs:8573 | `loom_gate_bounded_read_gives_up_or_gets_in` | new argument type for `hold_shared_until` |
| fuse_callbacks.rs:1350-1383 | `a_request_ends_at_its_deadline_on_the_mount_clock` | uses `REQUEST_MAX`; rewrite on `fs.stall_limit()` (`>= limit`, drive limit `limit + 60 s`) |
| store_host.rs:1146 | gate EIO with `RequestScope::enter(.., ZERO)` | keep the `enter(clock, limit)` signature; no edit |
| retry.rs:891 | `an_item_gives_up_when_its_limit_has_passed` | `Item::new(.., Some(Duration::ZERO), ..)` -> `Patience`; one count each (`busy_limit`, `request_deadline`) |
| retry.rs:960 | `a_park_over_the_bound_ends_at_its_deadline_with_give_up` | `Patience`; `parked_queue_space` 1 |
| retry.rs:1084,1128,1177,1068/1089 | first-attempt tests, `REQUEST_MAX` import | `test_set_store_busy_limit(ZERO)` -> `test_set_stall_limit(ZERO)`; `REQUEST_MAX` -> `fs.stall_limit()` |
| retry.rs:1317 (loom `model`) and :1330 `park()` | `Item::new(.., None, None)` | `Item::new(p, None)`; run `model.sh` |
| handlers.rs:978-1200 | `busy_retrying` / `handle_write_retrying` tests (limit 30 ms at 1009, `ZERO` at 1054, 10 s at 1161/1179/1196; `RequestScope` at 1024, 1162, 1181, 1197) | same cases on `test_set_stall_limit`; add tests of `retry_busy` (typed result, tick, stop, Stall started before the first attempt) |
| store_busy_tests.rs:349 | `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` (`test_set_store_busy_limit`, STORE_WAIT 150 ms) | stall limit; no upload ends while the disk is held, so EIO at `stall_limit`; `busy_limit` +1 |
| store_busy_tests.rs:817-860 | `a_parked_write_gives_up_on_the_manual_clock` (`REQUEST_MAX` scope at :835, limit 2 s at :822) | scope on `fs.stall_limit()`; hook limit 2 s |
| store_busy_tests.rs:135 | `request_write` helper | unchanged (wrapper kept); `REQUEST_MAX` import (:37) removed |
| lock_free_io.rs:893-937 | `a_writer_waits_for_a_step_while_it_makes_progress` | **rewrite**: `test_set_stall_limit(200 ms)`; progress case unchanged; no-progress case: EIO at the stall limit, `step_wait` +1; add the 40 s and 59 s rounds on a store progress bump |
| lock_free_io.rs:970 | `a_panic_in_a_step_clears_the_step_token` | `test_set_step_wait` -> `test_set_stall_limit` |
| stress_harness.rs:2400 | S7 write via `handle_write_retrying` | compiles unchanged; commit loop wrapped (:998-1017) |

**Not changed in this phase (do not invent edits):** `storage-engine/tests/seal.rs` (the `slot_wait` tests at :343, :435, :997 are the engine, Phase 70); `chunk-store/tests/front_bounded_memory.rs:149-153` (`slot_wait = ZERO`, Phase 70); `lock_free_io.rs:697` `sixteen_dropped_stream_steps_give_eio` (`STEP_TRIES`, Phase 72); `stress_harness.rs:1330` (asserts virtual time under `slot_wait`, Phase 70); mount.rs `a_busy_store_at_the_last_release_of_a_replay_loses_no_data` (replay release is Phase 71; re-run it, it must stay green); `store_busy_tests.rs` `a_commit_that_meets_a_busy_store_keeps_the_busy_mark` (Phase 68).

## Test design per level (owner rule "tests at every level")

Stall limit is the default 60 s in the criterion tests (virtual time).

**Unit (ManualClock, red first on the old code)**
- `request.rs`: `Deadline::extend` shared by clones; never moves back; `Deadline::at(.., ZERO)` stays passed after `extend`.
- `Patience`: verdict order (stop, progress, deadline, stall); exact limit (`limit - 1 ns` Wait, `limit` Stalled); key change restarts; deadline wins the tie; tuple key vs a sum (two tokens); `pool::tick` inside `with_current_progress`.
- `SyncWait::wait_on_until` (chunk-store `sync.rs` tests): `Done`, `TimedOut`, `Cancelled` with no advance; `pause_watch` same.
- T-W1 `wait_step`: progress bump at 40 s -> no EIO, finishes; no bump -> EIO at 60 s, `step_wait` +1. Bump source: clone `store.progress` (`Arc<AtomicU64>`, store.rs:567) before `ChunkStore::new` (`fs_on` helper at filesystem.rs:6502 shows the shape).
- T-W2 rounds: progress every 59 s for 5 rounds (past 120 s): `wait_step`, gate wait, `admit`, park item, `retry_busy` each do **not** end in EIO; then no progress: each ends exactly 60 s later with its counter.
- T-S stop: one test per wait with the "blocked, then stop, clock unchanged" shape from the table (second shape: stop before entry).
- T-P tick: +1 per progress change, 0 without.

**Integration (real `Store`/`ChunkStore`/file system; rig of `store_busy_tests.rs`)**
- The rig `rig()` (store_busy_tests.rs:74-96) uses `MemShared` with `hold_with_no_cap(true)`. `hold_writes(on)` releases **all** held writes at once; it cannot release one. `LargeGate` in `seal.rs:889-905` is the same (a boolean hold). A "finished upload every 59 s" is made by toggling `hold_writes(false)` then `hold_writes(true)` from a tracked thread (each toggle ends the uploads that are held, so `Store.progress` goes up by their number), with helper threads that keep filling packs. If that is flaky, bump the cloned `store.progress` directly; real uploads are then used only in the 40 s case. **Wave 0 gap:** a rig helper that returns the cloned `progress` Arc (`rig_with` already hands the tuning closure; add a field to `Rig`).
- 40 s upload: holder step parked in the push hook (`test_set_push_hook`, as `lock_free_io.rs:893`) while `hold_writes(true)`; waiter writes; `manual.drive` to 40 s; free the disk; assert no EIO, content correct, `busy_sources` snapshot unchanged.
- Park rounds: `write_until_parked` (store_busy_tests.rs:658) with the disk held; every 59 s a toggle; the parked write never gives up; after the disk is free it completes; content read back.

**Regression:** every new test above is written first and must fail on the unchanged code (the old code gives EIO at 15 s, 60 s or 120 s). Record the red output as Phase 67 did (`67-02-EVID04-red.log`).

**End to end:** a real-FUSE slow-backend seam **does not exist**. The FUSE tests (`fuse_mount_tests.rs`) run on the kernel and real time; no test holds an upload for 40 s of virtual time. Closest seam: `mount::start(&app, store, &args, None)` (no FUSE; `mount_clock_tests.rs:60-70` shows the shape) with `AppBuilder::backend(Arc<dyn Backend>)` ([VERIFIED: crates/slicefs/src/app.rs:352-356] "It replaces the backend of the same scheme (default: the directory backend for `""`)") and a `SlowBackend` that wraps `DirBackend` as `crash_inproc/fault.rs:239-300` does, but whose `write_shared` calls `clock.sleep(40 s)` (a clock sleep that `ManualClock::drive` moves). Then drive handlers (`handle_create`, `retry_or_park`) on `Started.fs` and a `RetryPark`, finish, `Started::stop`, restart and read back. This is a spike (MEDIUM): the first plan task should prove that `DirBackend`-wrapping `write_shared` is the upload path of `start`. If not, the integration rig above is the highest seam.

**Mutation check targets** (each break must fail a named test)
1. Keep a `min(120 s)` cap in `wait_step` (old `STEP_WAIT_MAX`) -> 59 s rounds test.
2. `Patience` key as a sum -> two-token test.
3. Remove `Deadline::extend` call -> rounds test (deadline fires at 60 s).
4. Clone `Deadline` by copy (not shared `Arc`) -> park item rounds test.
5. Remove the stop check in each of the five waits -> the five stop tests.
6. Start `Stall` after the first attempt in `retry_busy` -> test: first attempt takes 70 s with no progress and returns busy: must give up at once.
7. Pause not capped by `p.left()` -> exact-limit test (late by up to 1 s).
8. Drop `pool::tick()` -> T-P.
9. Count a stop exit -> snapshot-unchanged asserts.
10. Compare progress `>` instead of `!=` -> `Stall` already asserts `!=` ("A smaller count is also a change").

## Deadlock and starvation (lock ranks)

Order [CITED: ARCHITECTURE.md:248]: `Head 0 < Gate 1 < Rename 2 < Stripe 3 < Cell 4 < Short 5 < Apply 6 < Store 7`.

| Wait | Holds while waiting | Note |
|------|--------------------|------|
| `wait_step` | commit gate shared (the request), nothing else (cell unlocked by `unlocked()`) | The holder of the step also holds the gate shared and needs no new gate. A queued commit blocks only **new** shared holds. No cycle. `SyncWait` mutex is `Rank::Store` (sync.rs `SyncWait::default`), taken after Gate: legal order. |
| gate poll | only its `Rank::Gate` entry | `pause_watch` takes a `Rank::Store` mutex: legal. No lock of the file system is held. |
| `admit` | the park state mutex (raw), released in `wait_timeout` | unchanged |
| `retry_busy` | none (debug assert) | unchanged |
| retry thread | none between attempts | one thread: a blocked attempt delays other parked items (pre-existing, Pitfall 10) |

**Starvation:** a `wait_step` that lasts as long as the store makes progress holds the shared gate that long, so a commit waits (exclusive) and then new requests wait behind it (writer-priority `RwLock` on Linux). Those waits are patient too (gate wait extends while uploads end) and fail only after `stall_limit` with no upload end. Before, `wait_step` held it up to 120 s. This is the intended trade; document it in Phase 73 (DOC-02). `--workers 1`: the reader thread is the only worker; a `wait_step` there has no other-request holder (only the flusher), so it ends when the flusher's step ends; the first attempt can still block the reader up to the engine's 10 s before it parks (unchanged). **Per-file memory bound:** the change adds a few words per wait (`Patience`, `Stall`) and 1 `Option<Patience>` per parked item; no per-file or per-byte growth. The parked payload bound `QUEUE_BYTES` 8 MiB is unchanged; waiting writers hold only their own payload (pool queue bound unchanged).

## Don't Hand-Roll

| Problem | Don't build | Use instead | Why |
|---------|-------------|-------------|-----|
| No-progress rule | a new time compare per wait | `storage_engine::Stall` via `Patience` | One rule; exact boundary tests exist (stall.rs) |
| Stop signal | a new flag or a global | `content.stop_flag()` (`StopFlag`, own + process part) | DI rule; per-mount isolation tested in Phase 68 |
| Condvar wait in slices | a raw `wait_for` | `SyncWait::wait_on_until` / `SliceScope` | `time-inventory.sh --gate` and `ManualClock` need `.slice(` |
| Sleep that a stop can end | `clock.sleep` | `pause_watch` | `ManualClock::sleep` wakes only on an advance |
| Typed busy outcome | a new error enum per caller | `Retried<T>` / `GiveUp` | Phase 71 reuses it for commit and replay |
| Busy mark | a new thread-local | `chunk_store::{mark,clear,take}_store_busy` (Phase 68) | already at the source |

**Key insight:** adding a stop check to the **outer** loop of a wait whose inner primitive does not return is the common mistake; the check must be where the thread blocks.

## Common Pitfalls

1. **Outer-loop-only stop check.** `SyncWait::wait_on` and `ManualClock::sleep` do not return on a flag. How to avoid: cancel closure inside `wait_on_until`; test with "stop while blocked, clock unchanged". Warning sign: a stop test that sets the flag before the wait starts.
2. **Sum key alias in `wait_step`** (token 0 + content N). Use the tuple (A, mutation 2).
3. **Stall started after the first attempt** gives up to one extra `stall_limit` wait. Start it before (mutation 6).
4. **`StartArgs` zero default** for a `Duration` field (30 sites). Use `HostPlaces::stall_limit()`.
5. **Observation late on `SystemClock`:** slice = `left` means one read at the end of the slice; progress seen late restarts the stall from the late read (up to 2 x limit). Cap the real slice at 1 s inside `wait_on_until`; `ManualClock` is exact because the cancel closure sees a key change within a `TICK`.
6. **Pause longer than the time left** ends the wait late by up to `PAUSE_MAX`. `min(pause, p.left())`.
7. **Deadline on a retry thread** must be the shared atomic: a copy gives the park a stale deadline (mutation 4).
8. **Late first wait:** a request that does more than `stall_limit` of non-wait work before its first wait finds an expired deadline (as with 120 s today, lower now). Not new; note it.
9. **Gate-wait manual-clock cost** (A8) and **loom signature changes** (`hold_shared_until`, `Item::new`): run `model.sh`.
10. **`reply_after_locks`** greps gate call sites: add none.
11. **Stale text:** `busy.rs:15-16,24-25`, `pool.rs:43-46`, `request.rs` module doc, filesystem.rs consts docs (:274-297), fuse_callbacks.rs:97-98, retry.rs module doc (:20-29), `docs/design/request-handling.md` (see Docs).

## Code Examples

Cancellable wait (shape; the `.slice(` stays on the `wait_for` line for the time-inventory gate):
```rust
// chunk-store/src/sync.rs, next to SyncWait::wait_on
pub fn wait_on_until(&self, clock: &dyn Clock, limit: Duration, cancel: &dyn Fn() -> bool) -> WaitEnd {
    let scope = SliceScope::new(clock);
    let until = clock.now().saturating_add(limit);
    let mut d = self.0 .0.lock();
    loop {
        if *d { return WaitEnd::Done; }
        if cancel() { return WaitEnd::Cancelled; }
        let left = until.saturating_sub(clock.now());
        if left.is_zero() { return WaitEnd::TimedOut; }
        self.0 .1.wait_for(&mut d, scope.slice(left).min(WAKE));
    }
}
```
Source for the existing loop: [CITED: crates/chunk-store/src/sync.rs:748-762].

Progress bump in a unit test (no real upload):
```rust
let mut store = chunk_store::engine::dir_store(dir.path()).unwrap();
store.clock = manual.clone();
let progress = Arc::clone(&store.progress);          // store.rs:567
let fs = /* as fs_on() */;
progress.fetch_add(1, Ordering::Release);            // "a pack upload ended"
```

## State of the Art

| Old | New | When | Impact |
|-----|-----|------|--------|
| Fixed 15/120 s step slices, 120 s request deadline, 60 s busy window | One progress rule (`Stall`) with `mount.stall_limit` | v2.10, Phases 68-69 | A live holder no longer gives EIO |
| Per-thread `with_progress` only | Store-wide `Store.progress` | Phase 68 | A waiter sees uploads of other threads |

Deprecated: `STEP_WAIT`, `STEP_WAIT_MAX`, `STORE_BUSY_RETRY_MAX`, `REQUEST_MAX`.

## Runtime State Inventory

Omitted: this is not a rename, rebrand or migration. No stored data, service config, OS registration, secret or build artifact carries the removed constants. The Rust public names `STORE_BUSY_RETRY_MAX` and `REQUEST_MAX` are removed; `grep` found them only in slicefs/slicefs-cli code and tests.

## Docs (advisor point 6)

CI docs gates [CITED: .github/workflows/ci.yml:174-179]: `docs-check.py selftest`, `pages docs/user/*.md README.md`, `index`, `facts` for `troubleshooting.md` and `reporting-bugs.md` only, and `commands target/debug/slicefs`. Neither `limits.md` nor `request-handling.md` has a fact table (the two `.facts` files contain no `stall`, `120`, `REQUEST` or `busy` rows), so these edits do not block CI by a facts check; they are still stale truth.
- Must change (CI or contract): `--help` of `--stall-limit` in `crates/slicefs-cli/src/cli.rs:360-369` (remove "In this release, no wait uses this value: SliceFS only checks it and compares it between mounts. A later release uses it as the time with no store progress."), `docs/user/config.md:100`, and the regenerated `docs/user/commands.md:309-318` (`python3 -I scripts/docs-check.py commands --write target/debug/slicefs`, then `commands`). State what the key does now: a wait for the store ends with an error after this time with no pack upload ending; progress of the store restarts the time; one pack upload that ends is one step; a pack that needs more time than the limit looks like no progress; the stop signal ends a wait at once.
- Should change: `docs/user/limits.md:282` ("wait and try again for up to 60 s") is false after this phase; one sentence now, or leave to Phase 73 (Open Question 3). `docs/design/request-handling.md` lines 50-67 (deadline text, "Each slice of that wait is 15 s", the 130.2 s sum), 116-121 (step 4: "past 60 s from the first attempt (`STORE_BUSY_RETRY_MAX`)"), the "Memory" bullet, and the constants table 152-159 (`REQUEST_MAX`, `STORE_BUSY_RETRY_MAX`, `STEP_WAIT`, `STEP_WAIT_MAX`).
- Every page text goes through `af:plain` (owner rule), and `docs-check.py summary` needs a row per changed user page in the af:plain table.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | The sliding request deadline has length `stall_limit` (60 s), so the effective no-progress limit of a request drops from 120 s to 60 s. CONTEXT [Limit] and criterion 2 say "ends at the stall limit"; keeping 120 s would make no exit "at the stall limit" for a deadline-only wait. | Design 1 | A request that waits for the gate behind a commit with no pack end for 60-120 s now gets EIO (`gate_deadline`). Evidence: EVID-02 slowest commit 9.8 s; issue #170 cites 45.6 s. Owner call if a longer window is wanted. |
| A2 | Only a pack-upload end (`Store.progress`) and, for `wait_step`, the step token's own count are "progress". A long commit hold with no pack ending does not extend anything. | Design 2 | Spurious EIO on a slow non-upload operation under the exclusive gate |
| A3 | A 1 s real-time cap on condvar slices (the `WAIT_SLICE` precedent of pool.rs and retry.rs) is acceptable as a stop/progress poll; no exit depends on it. An exact wake needs a notify on stop (Phase 70 option with `Core.slot`). | Stop wake | On a real clock a stop can take up to 1 s to end a wait |
| A4 | A stop gives up **after** one attempt that meets Busy; an attempt that succeeds completes (also at destroy). | Destroy trace | If the owner wants "no attempt after stop", a parked write that could succeed gets EIO at unmount |
| A5 | WAIT-03 "replay, commit and the test harness" is met in this phase by the generic function, `handle_flush` (replay Flush, fsync), the S7 harness write and commit, and a commit-shaped test; production commit and replay Write/Release adoption is Phase 71 (REQUIREMENTS.md:126 says REL-02/REL-03 use it for the new cases). | Design 6 | The verifier may read criterion 3 as "production commit uses it now" |
| A6 | `stall_limit` reaches the fs through a `HostPlaces::stall_limit()` default method plus `RecoverOpts.stall_limit` (not through `StartArgs`). | Plumbing | Naming and place are discretion; the `StartArgs` zero trap is not |
| A7 | The process stop flag (first signal) also ends request waits of all mounts of the process during the 5 s `unmount_limit` window. This follows STALL-04 as written. | Destroy trace | In-flight writes of a mount that is still unmounting can get EIO one window earlier |
| A8 | The gate-wait pause (1-10 ms) makes a 60 s manual-clock test take about 6000 `advance` stops; assumed affordable (under a few seconds); not measured. | Design 4 | Slow tests; fall back to a smaller `stall_limit` in that test |
| A9 | `Deadline::extend` acts on the effective deadline only; nested scopes exist only in tests. | Design 1 | A nested scope in production would give back an unextended outer deadline |
| A10 | A real-FUSE slow-backend seam does not exist; the `SlowBackend` via `AppBuilder::backend` is a spike. | Tests | The "end to end" level may stay at the integration rig |

## Open Questions (RESOLVED)

All five are resolved in 69-CONTEXT.md "Planning decisions" (2026-12-25). They are reversible choices, which the owner delegates to the agent (memory: delegates reversible choices); each is reported to the owner.

1. **WAIT-03 scope vs Phase 71.** What we know: only `handle_flush`, the harness and one test call the two loops; commit calls neither. What is unclear: whether the verifier needs a production commit caller now. Recommendation: A5 (build typed `retry_busy`, wrap harness commit, test commit-shaped); put production commit and replay Write/Release in Phase 71 where the "outside the exclusive gate" design lives. Confirm with the owner when planning. RESOLVED: Planning decision 1.
2. **Deadline window.** `stall_limit` (recommended, A1) or keep a separate 120 s. Owner decision if a 60-120 s commit hold with no pack end is real. RESOLVED: Planning decision 2.
3. **`limits.md:282` now or Phase 73.** One-sentence edit now (recommended, it is false after this phase) or leave it all to DOC-02. RESOLVED: Planning decision 3.
4. **Event wake instead of a 1 s poll.** A notify on progress and stop would remove the poll; it needs the `Core.slot`/upload-end condvar of Phase 70. Not for this phase. RESOLVED: Planning decision 4.
5. **Typed busy error final shape** (`Retried<T>` / `GiveUp`) is research's reading of "typed busy error"; the roadmap text does not define it. RESOLVED: Planning decision 5.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| cargo / rustc | all tests | yes (used by Phases 67-68) | workspace toolchain | none |
| Docker + OrbStack (Linux FUSE tests, coverage) | `scripts/docker-linux-test/run.sh test`, coverage 95.00 | per owner memory (OrbStack in use) | not probed this session | run unit and integration tests on macOS; Linux gate by the verifier |
| python3 | `scripts/docs-check.py` | not probed this session | | none |
| loom via `scripts/safety/model.sh` | gate and park models | existing | | none |

Not probed in this session (no source or shell checks beyond reading); the Phase 68 summaries record these tools as working on this tree.

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | `cargo test` (libtest); CI coverage through `cargo nextest` (`scripts/docker-linux-test/run.sh coverage`, floor 95.00 in `scripts/safety/coverage-floor.txt`) |
| Config file | none; `scripts/docker-linux-test/nextest.toml` for CI |
| Quick run command | `cargo test -p slicefs --lib -- request:: retry:: handlers:: filesystem::tests::wait_step` |
| Full suite command | `scripts/docker-linux-test/run.sh test` |

### Phase Requirements -> Test Map
| Req / criterion | Behavior | Test type | Automated command | File exists? |
|-----------------|----------|-----------|-------------------|--------------|
| WAIT-01 / 1 | step waiter: no EIO at 40 s upload; EIO at `stall_limit` with no progress; `STEP_WAIT_MAX` absent | unit + integration | `cargo test -p slicefs --lib -- filesystem::tests::wait_step`; `cargo test -p slicefs-cli --test lock_free_io -- a_writer_waits_for_a_step`; `! grep -rn STEP_WAIT_MAX crates` | rewrite (Wave 0: stall-limit hook) |
| WAIT-02 / 2 | deadline, gate, `admit`, park item: 59 s rounds no EIO; no progress -> exit at limit with the counter | unit + integration | `cargo test -p slicefs --lib -- request:: retry:: filesystem::tests::the_gate`; `cargo test -p slicefs-cli --test store_busy_tests` | new |
| WAIT-03 / 3 | `retry_busy` waits while uploads end, typed give-up at the limit, ticks the pool; harness commit | unit | `cargo test -p slicefs --lib -- handlers::tests::retry_busy` | new |
| STALL-04 / 4 | stop ends each wait with no clock advance (five tests) | unit | `cargo test -p slicefs --lib -- stop` and `cargo test -p chunk-store --lib -- wait_on_until` | new |
| Plumbing | `stall_limit` reaches fs; failed start sets own flag | unit | `cargo test -p slicefs --lib -- mount::tests::the_stall_limit`; `-- stop_sets_the_own_flag` | new |
| Counters | exit -> counter map, keys unchanged | unit | `cargo test -p slicefs --lib stats::`; `store_busy_tests` snapshot asserts | extend |
| Loom | gate and park models still pass | model | `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | update |
| No fixed wait | no new sleep outside the clock | gate | `bash scripts/time-inventory.sh --gate` | exists |
| Lints | | gate | `RUST_STABLE=stable scripts/safety/clippy.sh` | exists |
| Docs | `--help` = commands.md; pages | gate | `python3 -I scripts/docs-check.py commands target/debug/slicefs`; `pages docs/user/*.md README.md`; `index` | exists |
| No dependency change | | gate | `git diff --quiet <base> -- Cargo.lock crates/*/Cargo.toml` | exists |

### Sampling Rate
- **Per task commit:** the named test of the task, plus `bash scripts/time-inventory.sh --gate` when a test or a wait is added.
- **Per wave merge:** `cargo test -p chunk-store --lib`, `-p slicefs --lib`, `-p slicefs-cli --lib`, `-p slicefs-cli --test store_busy_tests --test lock_free_io --test reply_after_locks`, `scripts/safety/model.sh`, `scripts/safety/clippy.sh`.
- **Phase gate:** `scripts/docker-linux-test/run.sh test` green, coverage 95.00, docs checks, `gh pr checks N` exits 0 (owner rule), and the mutation list run by hand once (each break red).

### Wave 0 Gaps
- [ ] `fs.test_set_stall_limit` (replaces the two old hooks) and `set_stall_limit`.
- [ ] `Rig` field that clones `store.progress` (`store_busy_tests.rs:74`) and the same for `fs_on` (filesystem.rs:6502) and `lock_free_io.rs` `fs_of`.
- [ ] `SyncWait::wait_on_until` + `request::pause_watch` + `Patience` with their unit tests (everything else builds on them).
- [ ] Spike: `SlowBackend` through `AppBuilder::backend` + `mount::start` (A10).
- [ ] Red logs of the new tests on the unchanged tree saved in the phase folder.

## Security Domain

`security_enforcement` is not set to false in `.planning/config.json` (key absent), so it applies.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V5 Input Validation | yes (already done in Phase 68) | `--stall-limit` / env / TOML go through `check_stall_limit` (1..=66). `test_set_stall_limit` takes any `Duration` (tests set `ZERO` on purpose); the production setter is fed only from `Config` |
| V4 Access Control, V2/V3 | no | no new surface |
| V6 Cryptography | no | |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A wait that never ends (hung store) | Denial of service | `Stall` limit + stop flag + pool watchdog (200 s abort) stay |
| Stop flag set by the wrong mount | Tampering | own part per mount (Phase 68 test); process part only from `signal_stop` |
| Retry storm after the change | Denial of service | pauses double to 1 s; no retry count added; at most one extra attempt per pause |

## Sources

### Primary (HIGH: files read in this session)
- `.planning/phases/69-patient-waiters-in-the-mount/69-CONTEXT.md`, `.planning/research/ARCHITECTURE.md`, `SUMMARY.md`, `PITFALLS.md`, `STACK.md` (relevant parts), `REQUIREMENTS.md`, `ROADMAP.md` (Phases 67-73)
- Phase 67 summaries 01-05, Phase 68 summaries 01-04 and `68-CONTEXT.md`
- `crates/storage-engine/src/{stall.rs,busy.rs,store.rs,manual_clock.rs}`, `crates/chunk-store/src/{lib.rs,sync.rs,engine.rs}`
- `crates/slicefs/src/{filesystem.rs,request.rs,retry.rs,handlers.rs,pool.rs,oplog.rs,commit_timer.rs,fuse_callbacks.rs,mount.rs,app.rs,config.rs,stats.rs}`
- tests: `store_busy_tests.rs`, `lock_free_io.rs`, `stress_harness.rs`, `mount_clock_tests.rs`, `crash_inproc/fault.rs`, `seal.rs`, `storage/src/mem_shared.rs`
- `scripts/time-inventory.sh`, `scripts/docs-check.py`, `.github/workflows/ci.yml:170-180`

### Secondary / Tertiary
- None. No web source was needed: the work is internal to the repository. File:line citations marked `[CITED]` were read with shell tools and are line-accurate for the base commit `4a1e0f8b`; values marked `[VERIFIED]` were read with the file viewer this session.

## Metadata

**Confidence breakdown:**
- Wait inventory and file:line: HIGH (read directly)
- Stop-wake design per wait: MEDIUM-HIGH (primitives read; `wait_on_until` not built)
- `Patience` and counter mapping: MEDIUM (design)
- Test seams: MEDIUM (`MemShared` hold is all-or-none; `SlowBackend` is a spike)
- Docs gate: HIGH (workflow read)

**Research date:** 2026-12-25
**Valid until:** 2027-01-24 (30 days; the files change with Phases 70-71)
