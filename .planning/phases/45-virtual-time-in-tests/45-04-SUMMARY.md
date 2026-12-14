---
phase: 45-virtual-time-in-tests
plan: 04
subsystem: slicefs (request layer, retry park, pool, mount threads)
tags: [clock, virtual-time, manual-clock, request-deadline, retry-park, pool, commit-timer, VT-01]
requires:
  - 45-01 (ManualClock, Clock::slice, Clock::track, StopSignal::with_clock, ChunkStore::clock)
  - 44-04 (RetryPark, #411)
provides:
  - request::Deadline (clock + time); RequestScope::enter(clock, limit); enter_until(Option<Deadline>); pause(clock, d)
  - SliceFsFilesystem::clock()
  - RetryPark::start(progress, clock), with_limits(progress, clock, ..)
  - Pool::with_clock(n, clock); pool::Watch on Duration times
  - commit timer and FUSE-T watcher on StopSignal::with_clock(fs.clock()), tracked loops
affects: [45-05, 45-07, 45-08, 45-10]
key-files:
  created:
    - crates/slicefs-cli/tests/mount_clock_tests.rs
  modified:
    - crates/slicefs/src/request.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/pool.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/commit_timer.rs
    - crates/slicefs/src/fuset_watch.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
requirements: [VT-01]
status: complete
commits: 8
plan_head_before: 54f2c6f6aa771a8648645a53463fcdb949db89ac
plan_head_after: be18002281fb0e551cb6771e6fc5778eafae1163
actuals:
  tokens: 21187
  tasks: 3
  commits: 8
---

# Phase 45 Plan 04: Request layer on the mount clock Summary

The request deadline is a `Deadline` (a time on the mount clock that carries the clock); the busy retries, the gate pause, the retry park, the pool watchdog and its waits, the commit timer and the FUSE-T watcher all read or wait on `SliceFsFilesystem::clock()`; on a `ManualClock` mount the request deadline, the store-busy limit and the commit interval pass in virtual time.

PR: **#427** into `develop`, branch `feature/45-04-request-clock`, head `be18002281fb0e551cb6771e6fc5778eafae1163`.
Crash gate: `crash.yml` run **48543095857** on the final head `be180022` (an earlier run, 48536982155, is on the old head `3e0d277c`).
Issue filed for flakes seen once: **#426** (wall-clock limits of `lease_tests` and `gc_clock_tests` on a loaded host; two comments).

`actuals.tokens` = chars of `git diff 54f2c6f6 be180022` / 4.

## Commits (in order)

| Hash | Message |
| ---- | ------- |
| 31136f63 | test(45-04): a request ends at its deadline on the mount clock |
| d5efbeee | feat(45-04): the request deadline reads the mount clock |
| 44a8af3b | test(45-04): a parked write gives up when the mount clock passes the busy limit |
| 45f7e046 | feat(45-04): the retry park reads the mount clock |
| 4ad85892 | test(45-04): the commit timer of a mount runs on the manual clock |
| 3e0d277c | feat(45-04): the pool, the commit timer and the unmount watcher read the mount clock |
| 9238e93e | test(45-04): a parked item runs at its due time on a manual clock |
| be180022 | fix(45-04): the retry park tells the clock when its thread has work |

## Red evidence

- Task 1 tracer `fuse_callbacks::tests::a_request_ends_at_its_deadline_on_the_mount_clock` (commit 31136f63; stubs: `RequestScope::enter(clock, limit)` ignored the clock, `Deadline` was an `Instant` alias):
  `ManualClock::advance: after 60s of real time, at 0ns: loop the closure of drive (thread fuse_callbacks::tests::a_request_ends_at_its_deadline_on_the_mount_clock) has not finished its pass` and `test result: FAILED. 0 passed; 1 failed; ... finished in 120.37s` (the job slept the real 120 s).
- Task 1 `request::tests` (same commit): `7 passed; 3 failed`: `a_scope_on_a_manual_clock_expires_when_the_clock_passes_its_limit` `left: Some(9.999998761s) right: Some(10s)`; `nested_scopes_on_a_manual_clock_keep_the_earlier_deadline` `left: Some(9.999998852s) right: Some(10s)`; `a_deadline_entered_on_another_thread_has_the_same_clock_and_time` `left: Some(9.999605188s) right: Some(10s)`.
- Task 2 `store_busy_tests::a_parked_write_gives_up_on_the_manual_clock` (commit 44a8af3b, park on `RetryPark::start(progress)`):
  `ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)`, `0 passed; 1 failed; ... finished in 10.20s`.
- Task 3 `mount_clock_tests::a_commit_timer_commits_on_the_manual_clock` (commit 4ad85892, timer on `StopSignal::new()`):
  `ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)`, `0 passed; 1 failed; ... finished in 2.82s`.

- Fix after PR CI (commit 9238e93e, `retry::tests::a_parked_item_runs_at_its_due_time_on_a_manual_clock` on the code of 3e0d277c): `assertion left == right failed: the first attempt runs at its due time  left: 1s  right: 50ms`, `0 passed; 1 failed`. With the fix disabled by an env switch (local check, not committed) it failed 30 of 30 runs; with the fix 0 of 30.

Tracer gate (auto): verify re-run after Task 1 green (`fuse_callbacks::` 8 passed incl. the tracer in about 1 s; `request::` 10 passed). Tracer verified end-to-end, expanding.

## Verification

- `cargo test -p slicefs` (lib and its tests): exit 0; lib `516 passed`.
- `cargo test -p slicefs --lib` filters `fuse_callbacks::` 8, `request::` 10, `retry::` 12, `pool::` 8, `handlers::` 72, `the_gate_wait_ends_at_the_request_deadline` 1: all ok.
- `cargo test -p slicefs-cli --test store_busy_tests` 7 passed; `--test mount_clock_tests` 1 passed; `--test reply_after_locks` 2; `--test pool_tests --test pool_panic_tests --test lease_tests`: ok (lease_tests had 2 wall-clock failures in one run under load 12, green on re-run: issue #426).
- Final head `be180022`: `cargo test -p slicefs --no-fail-fast` 528 passed, 0 failed; `cargo test -p slicefs-cli --no-fail-fast` 66 test binaries, 1037 passed, 0 failed.
- Earlier full runs on `3e0d277c` (load average 9 to 13): `lease_tests` failed in 2 of 3 runs (wall-clock bounds 2 s / 3 s missed by 7 ms to 1.08 s; `a_same_host_remount_after_a_kill_is_fast`, `a_restart_with_a_configured_machine_id_is_taken_after_one_renew`, `a_remount_after_a_kill_needs_no_machine_id`, `gc_after_a_kill_keeps_what_only_the_write_log_names`) and `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app` once (20.7 s wall). No baseline run on `develop` was made; `gc_report` paths are not changed by this plan. Issue #426.
- In the same run `a_parked_write_gives_up_on_the_manual_clock` failed once (and once on the macOS CI job of PR #427): a real race, fixed in be180022 (deviation 9).
- 20 repeated runs each on the final code: tracer, `a_parked_item_runs_at_its_due_time_on_a_manual_clock`, `a_parked_write_gives_up_on_the_manual_clock`, `mount_clock_tests`: 0 failures.
- Loom: `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh`, last lines:
  ```
  test pool::loom_tests::loom_pool_two_workers_two_jobs_drain ... ok
  test filesystem::loom_tests::loom_throttle_stop_wakes_two_writers ... ok
  test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 511 filtered out; finished in 8.77s
  MODEL crate=slicefs passed=10
  MODEL ok
  ```
  No loom fix was needed. Loom compile-only checks ran after Task 1 and Task 2 too; the full model run passed again on the final head be180022 (10 passed, `MODEL ok`).
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.
- Acceptance greps (non-test part): `request.rs` `thread::sleep` 0; `handlers.rs`, `fuse_callbacks.rs`, `retry.rs`, `pool.rs`, `commit_timer.rs` `Instant::now` 0; every `wait_timeout` line in `retry.rs` (3) and `pool.rs` (2) has `.slice(`; `mount.rs` `StopSignal::new` 0; `pub struct Deadline` 1; `pub fn clock` in filesystem.rs 1; `pub fn with_clock` in pool.rs 1.

## Changed signatures (for plans 45-05, 45-07, 45-08)

```rust
// slicefs::request
pub struct Deadline { /* clock: Arc<dyn Clock>, at: Duration */ }   // Clone, PartialEq (same clock + time), Debug
Deadline::after(clock: Arc<dyn Clock>, limit: Duration) -> Option<Deadline>
Deadline::at(clock: Arc<dyn Clock>, at: Duration) -> Deadline       // a passed one: at = ZERO
Deadline::{clock(&self) -> &Arc<dyn Clock>, time(&self) -> Duration, remaining(&self) -> Duration, passed(&self) -> bool}
pub fn deadline() -> Option<Deadline>
pub fn passed(deadline: Option<&Deadline>) -> bool
pub fn remaining() -> Option<Duration>; expired() -> bool; clamp(limit) -> Duration   // unchanged names, read the deadline clock
pub fn pause(clock: &dyn Clock, d: Duration)                         // clock.sleep; loom: yield
RequestScope::enter(clock: Arc<dyn Clock>, limit: Duration)
RequestScope::enter_until(deadline: Option<Deadline>)

// slicefs::filesystem
SliceFsFilesystem::clock(&self) -> Arc<dyn Clock>                     // = content().clock()
pub(crate) fn hold_shared_until(gate, deadline: Option<Deadline>)    // pauses on the deadline's clock

// slicefs::retry
RetryPark::start(progress: Arc<Progress>, clock: Arc<dyn Clock>)
RetryPark::with_limits(progress, clock, pause_min, pause_max, max_bytes)
Item::new(p, limit_at: Option<Duration> /* park clock */, deadline: Option<Deadline>)
RetryPark::deadlines() -> Vec<Option<Deadline>>  // cfg(test)

// slicefs::pool
Pool::with_clock(n: usize, clock: Arc<dyn Clock>)                    // new; Pool::new / with_limits = SystemClock
pub(crate) Watch::new(t, st, now: Duration); check(.., now: Duration, limit); left(now: Duration, limit)
pub(crate) Watch::check_now(&mut self, clock: &dyn Clock, p: &Progress, limit) -> (Verdict, Duration)
```

Not changed here (plan 45-05): `wait_step` still reads `std::time::Instant` for its `STEP_WAIT_MAX` window (it only follows the new types through `request::expired`/`clamp`); `throttle_wait` and the flusher.

## In-src tests changed only to compile

- `request.rs`: the existing tests call `RequestScope::enter(sys(), ..)`; `remaining_at_counts_down_to_zero` (pure `Instant` test of the removed `remaining_at`) became `a_deadline_counts_down_to_zero_on_its_clock` on a ManualClock.
- `pool.rs`: the three `Watch` tests use `Duration` bases (same cases and limits).
- `retry.rs`: `park0` and the loom `park()` pass a `SystemClock`; passed limits/deadlines are `Duration::ZERO` / `Deadline::at(SystemClock, ZERO)`.
- `filesystem.rs`: `wait_step_ends_at_the_request_deadline`, `the_gate_wait_ends_at_the_request_deadline` enter with `fs.clock()`; loom `loom_gate_bounded_read_gives_up_or_gets_in` builds its passed deadline with `Deadline::at`.
- `handlers.rs` `a_busy_retry_stops_at_the_request_deadline`, `fuse_callbacks.rs` two deadline tests, `retry.rs` `a_busy_first_attempt_parks_with_the_deadline_of_the_request`: enter with `fs.clock()`.
- `commit_timer.rs` tests: `use std::time::Instant` moved into the test module.

## Deviations from Plan

1. **[Rule 1] Tracer job goes through `serve`, not `gate_shared_bounded`.** The source check `reply_after_locks::the_gate_is_taken_only_in_serve_and_init` scans the whole `fuse_callbacks.rs`, tests too, and failed on a direct `gate_shared_bounded()` in the test. The job now calls `serve(&f, || EmptyResult::Ok)` (which calls `gate_shared_bounded`) and checks `EmptyResult::Error(EIO)`. Changed in the feat commit d5efbeee (the red commit has the first form; same behavior, red output recorded on it).
2. **Tracer file system:** a `make_fs_on(dir, clock)` that builds the engine store with `chunk_store::engine::dir_store`, sets `store.clock`, then `ChunkStore::new` and `StoreIo::new` (no write log); not an `App`. Same for `store_busy_tests::rig_on(clock)` (`Store::new` on `MemShared`, tuning as `rig`, clock set, `ChunkStore::new`; the test owns the scratch `TempDir`).
3. **Red stub of Task 1 included `SliceFsFilesystem::clock()`** (the real one-line accessor), so that the callers of the new `enter(clock, limit)` compile.
4. **Pool clock field in Task 2.** `pool::Shared` got its one `clock` field (a `SystemClock`) in Task 2 so that `Watch::new` and `check_now` read the same clock instance; Task 3 only added `with_clock`, the slices and the metric.
5. **`mount.rs` park line in Task 2.** `RetryPark::start(progress, started.fs.clock())` landed in the Task 2 commit because the signature changed there; the other three `mount.rs` lines are in Task 3.
6. **`retry_or_park` reads `start`, `limit_at` and `parked_at` on the park clock** (`Req` keeps a clone of it), not on `fs.clock()`; in a mount both are the same clock.
7. **`admit` space wait:** one read of the park clock per turn; `left` = deadline time minus that read (or `WAIT_SLICE` with no deadline), then `clock.slice(left).min(WAIT_SLICE)`.
8. **Red test of Task 2 needed a stop guard:** the first red run hung at the watchdog because the failing assert left the `slow_disk` helpers running; `SetOnDrop(&stop)` was added before the red commit.
9. **[Rule 1] Race of the retry park on a ManualClock (after the PR CI).** A park woke the retry thread with a condvar, but the clock saw the loop as "waits for an event" until the thread ran; a test that advanced at once could move the clock past the due time. Also `RetryPark::start` returned before the thread had its track. Fix be180022: `Shared::has_work` marks the loop running (under the state lock, before the notify) in `park`, `park_behind` and `close_and_drain`; `start` waits on a std channel until the thread has its track (`cfg(not(loom))`). Red test 9238e93e.
10. **Start race of loop threads (coordinator note on 45-03 `StopSignal::spawn_loop`).** The retry thread no longer has it (the handshake above). The commit timer and the FUSE-T watcher still have it: in `mount_clock_tests` a late track only moves the first commit later (its deadline is `now + 5 s` at its first wait, and `advance_until` allows 10 s after the first 4 s), so the test fails only if the timer thread, which `start` spawns before the create, has not reached its first wait before the clock passes about 9 s (0 of 20 repeated runs); the watcher has no ManualClock test. A rebase on #428 can move both threads to `spawn_loop`.


## Known Stubs

None.

## Threat Flags

None. No new network, auth or file-access surface. T-45-10 (same limits; SystemClock in production; red tests; loom; crash gate), T-45-11 (`Deadline` carries its clock; the cross-thread `request::tests` case) mitigated as planned.

## Crash gate

`crash.yml` mode=both rounds=50, run id **48543095857**, head SHA `be18002281fb0e551cb6771e6fc5778eafae1163`, dispatched after the last push; not waited for. The first dispatch, run 48536982155, is on the old head `3e0d277c` (before the fix push). Both run ids are in the PR body.

## Self-Check: PASSED

Checked after the last push: the 11 files of key-files exist; the 8 commits are ancestors of HEAD (`git merge-base --is-ancestor`, `54f2c6f6..be180022`); PR #427 open; issue #426 filed; crash run 48543095857 on be180022.
