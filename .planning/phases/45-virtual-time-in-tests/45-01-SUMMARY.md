---
phase: 45-virtual-time-in-tests
plan: 01
subsystem: storage-engine, slicefs, chunk-store
tags: [clock, virtual-time, manual-clock, stop-signal, VT-01]
requires: []
provides:
  - Clock::slice, Clock::track, LoopTrack, TICK
  - storage_engine::ManualClock (re-exported as slicefs::ManualClock)
  - StopSignal::with_clock, track, clock; LoopGuard
  - App::clock() public; ChunkStore::clock()
affects: [45-02 (defaults only), 45-03 to 45-11]
key-files:
  created:
    - crates/storage-engine/src/manual_clock.rs
    - crates/storage-engine/tests/manual_clock.rs
  modified:
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/lib.rs
    - crates/slicefs/src/stop.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/tests/clock_contract.rs
    - crates/chunk-store/src/engine.rs
requirements: [VT-01]
status: complete
commits: 8
plan_head_before: ade20ff1f64c0aa93917d58cabfb354d4ea78383
plan_head_after: 7a6646ebe55a9cba52fc214d5e15016d87e828ac
actuals:
  tokens: 0
  tasks: 3
  commits: 8
---

# Phase 45 Plan 01: Clock core Summary

A `ManualClock` that wakes sleepers and condvar waits when a test advances it, and that waits (real time, capped) for each woken loop to come back before it moves on; `StopSignal` waits on a clock; `App::clock()` and `ChunkStore::clock()` are public.

PR: #416 (into `develop`; body says it must merge after #411). Branch `feature/45-01-clock-core`, head `7a6646ebe55a9cba52fc214d5e15016d87e828ac`.
Crash gate: `crash.yml` mode=both rounds=50, run id **48493376020**, head SHA `7a6646ebe55a9cba52fc214d5e15016d87e828ac` (dispatched once after the last push; not waited for; result not known at the time of this SUMMARY).

`actuals.tokens` is 0 because it was not measured (no chars/4 count over the diff was made).

## Commits (in order)

| Hash | Message |
| ---- | ------- |
| cd3a5852 | feat(45-01): ManualClock with advance and a blocking sleep, and Clock::slice |
| 1a396ddc | test(45-01): a StopSignal loop wakes on a ManualClock advance |
| b8ff93ff | feat(45-01): StopSignal waits on its clock |
| 85ff8f1a | test(45-01): ManualClock settles each woken loop before it moves on |
| 5380c6de | feat(45-01): ManualClock settles woken loops, drive and run_for, real-time caps |
| 85cbc7c8 | test(45-01): the clock of App is the clock of its stores |
| c56bcdba | feat(45-01): App::clock is public; ManualClock re-exported; ChunkStore::clock |
| 7a6646eb | test(45-01): read the clock once for each turn of the slice wait test |

## Red evidence

- Task 1, ManualClock: new type, red is "does not compile".
- Task 1, `stop::tests::a_loop_on_a_manual_clock_passes_once_per_period` on the old `wait` (commit 1a396ddc):
  `thread 'stop::tests::a_loop_on_a_manual_clock_passes_once_per_period' panicked at crates/slicefs/src/stop.rs:97:13: no thread waits on the clock for 200ms; next deadline: None` and `test result: FAILED. 1 passed; 1 failed`. (The failure is earlier than the plan text "count stays 0": the old wait never calls `Clock::slice`, so the test's sync on `next_deadline()` fails first.)
- Task 2 (commit 85ff8f1a, stubs: `track` is None, `drive`/`advance_until` unimplemented, `run_for` is one `advance`, advance does not settle loops):
  - `cargo test -p storage-engine --test manual_clock`: `1 passed; 10 failed`. Loop tests fail at `expect("a manual clock tracks")`; `a_thread_that_waits_in_slices_sees_its_deadline_before_the_clock_goes_on` fails with `the clock waited for the thread at its deadline  left: 2s right: 1s`; `advance_until_panics_at_the_limit...` fails with `assertion failed: panic_text(err).contains("100ms")`; `drive_*` fail at the `unimplemented` stub.
  - `cargo test -p slicefs --lib stop::`: `2 passed; 2 failed`: `a_tracked_loop_has_run_its_pass_when_advance_returns` `left: 0 right: 1` ("no event wait: the pass is done at the return"); `a_loop_that_returns_early_ends_its_track` `left: 0 right: 1`.
  - The sleep-cap test was already green at the red commit (sleeper settle and caps landed in Task 1).
- Task 3 (commit 85cbc7c8): new public API; does not compile: `error[E0624]: method clock is private` (`App::clock`) and `error[E0599]: no method named clock found for struct ChunkStore`.

Tracer gate (auto): verify re-run end to end after Task 1 (`cargo test -p storage-engine --lib manual_clock` 7 passed; `cargo test -p slicefs --lib stop::` 2 passed). Tracer verified end-to-end, expanding.

## Verification

- `cargo test -p storage-engine -p slicefs -p chunk-store`: exit 0, all 37 "test result" lines ok.
- `--test manual_clock`: 11 passed; 40 repeated runs plus 36 parallel runs under load: 0 failures. `--test clock_contract`: 5 passed. `stop::`: 4 passed.
- `storage-inventory.sh --self-test` and `--gate`: exit 0 (re-run on the last head).
- `cargo clippy -p storage-engine -p slicefs -p chunk-store --all-targets`: exit 0; no warning in changed lines (existing: `collect.rs:863`, `tests/fork.rs:430`, vendored `fuser`).

## Final public API (for plans 45-02 to 45-11)

Constants: `TICK` = 5 ms (`storage_engine::TICK`); `SLEEP_CAP` = 60 s; `SETTLE_CAP` = 60 s (`storage_engine::{SLEEP_CAP, SETTLE_CAP}`, real time).

```rust
// storage_engine::Clock (new methods have default bodies)
fn slice(&self, left: Duration) -> Duration;                       // default left.min(TICK); SystemClock returns left
fn track(&self, name: &str) -> Option<Box<dyn LoopTrack>>;         // default None
pub trait LoopTrack: Send + Sync { fn waits(&self, deadline: Option<Duration>); fn runs(&self); }

// storage_engine::ManualClock (std only, no feature gate)
ManualClock::new() -> Arc<ManualClock>
ManualClock::with_caps(sleep_cap: Duration, settle_cap: Duration) -> Arc<ManualClock>
fn advance(&self, d: Duration)
fn run_for(&self, total: Duration, step: Duration)
fn drive<T>(&self, step: Duration, limit: Duration, f: impl FnOnce() -> T) -> T
fn advance_until(&self, step: Duration, limit: Duration, cond: impl FnMut() -> bool) -> Duration
fn sleepers(&self) -> usize
fn next_deadline(&self) -> Option<Duration>
// impl Clock: now, sleep (blocks until advanced; panics at sleep_cap naming the thread), slice, track

// slicefs::stop::StopSignal
StopSignal::with_clock(clock: Arc<dyn Clock>) -> Arc<StopSignal>   // new() keeps SystemClock
fn track(&self, name: &str) -> LoopGuard<'_>                       // keep the guard for the life of the loop
fn clock(&self) -> &Arc<dyn Clock>

// slicefs / chunk-store
App::clock(&self) -> Arc<dyn Clock>                                // now pub
ChunkStore::clock(&self) -> Arc<dyn Clock>
slicefs re-exports: Clock, LoopTrack, ManualClock, SystemClock
```

Wait shape (reuse at each condvar site): `deadline = clock.now().checked_add(d)`; loop: check condition; `now = clock.now()` (ONE read per turn); `left = deadline.saturating_sub(now)`; zero means timed out; else `cv.wait_timeout(g, clock.slice(left))` with `.slice(` on the same line; a tracked loop calls `track.waits(Some(deadline))` before the block and `track.runs()` on every return.

Behavior notes for later plans:
- `advance` settles BEFORE its first step too (a loop that was just started and has not reached its first wait holds the clock). A test thread must `track` first, then signal ready, then the test advances.
- `drive`: the pump settles before each step and checks `done` before it advances; on `limit` the clock gets a "failed" message, and the next `sleep`/`slice`/`now` of the closure panics with it (`drive` also panics after `f` returns if the limit had passed). `f` must block only in clock waits.
- A tracked loop in the Running phase is settled only while its thread is in `sleep` or in a live slice wait with a deadline after `now`.

## Deviations from Plan

1. **[Rule 3] Slice records and `next_deadline` landed in Task 1, not Task 2.** The Task 1 stop test needs a way to know that the loop thread is in its wait before the test advances (no tracks yet). `next_deadline()` over live slice records is the sync point. `now()` records the time each thread saw, and `slice` takes its deadline from it (`seen + left`), so a clock move between the thread's read and its `slice` call does not shift the deadline.
2. **`advance` settles before the first step** (not in the plan text): needed so that "advance(3 s) in one call gives exactly 15 passes" holds when the loop thread was just started.
3. **Red stubs for Task 2 included the `LoopTrack` trait and `Clock::track` default** (plan lists them as step 2 of the feat commit) because the red tests must compile.
4. **Test sync in Task 1** uses `next_deadline()` and a yield-spin bounded by a real-time limit (5 s), not an event wait.
5. **Follow-up commit 7a6646eb**: a test fix (two `now()` reads in one turn) that was edited after the red commit and nearly stayed uncommitted; found before the push.

## Open questions / limits

- A slice wait that ends by its condition (not by time) leaves a live slice record for up to 2 ticks (10 ms real). A Running loop with such a stale record counts as settled for that window, so a pump can step once to a stale deadline. `ManualLoop::runs()` clears the record for tracked loops (StopSignal waits), so the window exists only for untracked threads and `drive` closures that use their own condvar waits. Not redesigned here.
- `actuals.tokens` not measured.
- No loom model covers `stop.rs` (as before); loom was not run.

## Known Stubs

None.

## Threat Flags

None. No network, auth or file-access surface added. T-45-01 (caps and tests), T-45-02 (`contract_all` on every clock), T-45-03 (`SystemClock::slice` returns `left`; crash gate dispatched) mitigated as planned.

## Self-Check: PASSED

Files exist, commits are ancestors of HEAD (8 commits from `ade20ff1` to `7a6646eb`), PR #416 exists, crash run 48493376020 dispatched on the head.
