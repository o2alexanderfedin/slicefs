---
phase: 69-patient-waiters-in-the-mount
plan: 03
subsystem: mount-waits
tags: [stall-limit, sliding-deadline, commit-gate, patience, stop-flag, manual-clock, mutation-check]
status: complete

requires:
  - phase: 69-02
    provides: "request::Patience, Verdict, NO_PART, pause_watch, SyncWait::wait_on_until, fs.stall_limit()"
provides:
  - "request::Deadline with a shared Arc<AtomicU64> time and extend(now) (never back; every clone sees it)"
  - "Patience::check extends the request deadline on each key change, before it reads the deadline"
  - "fuse_callbacks::request_scope(fs): the one scope of a request job, fs.stall_limit() long; REQUEST_MAX is gone from crates/"
  - "hold_shared_until(gate, turn: Option<&mut dyn FnMut(Duration) -> bool>) and gate_shared_bounded on Patience + pause_watch"
  - "SyncWait::wait_on_until gives a manual clock a track and a wake; ManualClock tracks of one thread nest"
  - "patient_wait_tests: real_upload, hold_gate, pub(crate) Rig/rig/Held for the fuse_callbacks test"
affects: [69-04, 69-05, 69-06]

tech-stack:
  added: []
  patterns:
    - "A wait that polls (the gate) gets a turn closure: check Patience, pause with pause_watch, return false to give up"
    - "A short wait on its own condvar gives a manual clock a wake (LoopTrack::on_due) so each clock stop costs no real-time slice"

key-files:
  created:
    - .planning/phases/69-patient-waiters-in-the-mount/69-03-tdd-red.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-03-red-integration.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-03-mutations.log
  modified:
    - crates/slicefs/src/request.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/pool.rs
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/chunk-store/src/sync.rs
    - crates/storage-engine/src/manual_clock.rs

key-decisions:
  - "The no-progress limit of a request is now stall_limit (60 s by default); it was a fixed 120 s from the job start (Planning decision 2; for the PR body)"
  - "The gate turn starts its Patience lazily at the first busy ask: a free gate costs no Patience and no SyncWait"
  - "SyncWait::wait_on_until is a tracked loop with a wake on a manual clock, and nested ManualClock tracks give the outer record back: the cure for a 1-10 ms poll that cost one 5 ms real-time slice per clock stop"

requirements-completed: []

actuals:
  tokens: 21327
  tasks: 3
  commits: 6
plan_head_before: 99e0a84577588bfd7c1c127d2265ca63a9cdab91
plan_head_after: bc7bc65ee2dac95d4cfd9e79defb52ec6929e1e4
commits: 6

duration: 95min
completed: 2026-12-25
---

# Phase 69 Plan 03: The sliding request deadline and the commit-gate wait Summary

**A request job now has one deadline of `stall_limit` that each progress of the store moves on, and the commit-gate wait runs on `Patience`: it waits while uploads end, ends 60 s after the last one with `gate_deadline`, and ends at once at a stop with no count.**

**For the PR body:** the no-progress limit of a request is now `stall_limit` (60 s by default). Before, it was a fixed 120 s from the start of the job.

## Performance

- **Duration:** about 95 min (2026-12-25T09:22Z to about 10:57Z; the last 50 min were the review fix of the nested tracks and the wider test runs)
- **Tasks:** 3 of 3
- **Files:** 9 source files modified, 3 logs created

## Task Commits

1. **Task 1 (tracer): the sliding deadline, length `stall_limit`**: `63d9a8e1`
2. **Task 2: the commit-gate wait on `Patience`**: `b2391631`
3. **Task 3: mutation log**: `35a398d8`
4. **First SUMMARY and state**: `1248eeb0`
5. **Fix: nested `ManualClock` tracks end in any order (serial + hidden stack)**: `ae1aed77`
6. **Mutation rows M17b and M20**: `bc7bc65e`

## What changed

- `Deadline`:
  - The time is an `Arc<AtomicU64>` (nanoseconds), with a new field `limit`.
  - `after` sets the limit. `at` sets it to zero, so a passed test deadline stays passed.
  - `extend(now)` does `fetch_max(now + limit)`. It never moves back, and every clone sees it.
  - A time that does not fit in `u64` nanoseconds gives `None` from `after`, as `Duration::MAX` did before.
  - A code comment records A9: production has no nested scope.
- `Patience::check`:
  - On a key change it calls `extend(now)` before it reads the deadline.
  - So a change that the check sees at the deadline time keeps the request alive. This is the case of the `i02` step test: the waiter sees the 50 s upload at 60 s.
- `REQUEST_MAX` is deleted. `MountedFs::run` and `write_job` enter their scope through `request_scope(fs)`, which uses `fs.stall_limit()`.
- The docs of `SUBMIT_WAIT` and `STORE_BUSY_RETRY_MAX` now give the bound as `stall_limit` + 10 s + 0.2 s = 70.2 s. The module doc of `request.rs` and the doc of `run` describe the sliding deadline.
- `hold_shared_until(gate, turn)`:
  - `None` is `hold_shared`.
  - With a turn, a busy `try_read` calls `turn(pause)`, with the pause at 1 ms doubling to 10 ms. `false` removes the rank entry and gives `None`.
- `gate_shared_bounded`:
  - With no deadline it waits as before (`hold_shared_until(&self.commit_gate, None)`). This is the path of `release` and `releasedir`, which is Phase 71.
  - With a deadline, the turn starts one `Patience` and one `SyncWait` lazily and calls `check(NO_PART)`. It pauses with `pause_watch(.., pause.min(p.left()), stop || changed)`.
  - `Deadline` and `Stalled` count `gate_deadline`. `Stopped` counts nothing.
- The loom model M3b passes `Some(&mut |_| false)`.
- The `dead_code` allows on `Patience::{stopped, clock}`, `NO_PART` and `pause_watch` are removed. The allow on `Patience::deadline` stays, now for Plans 69-04 and 69-05.
- `fuse_callbacks::tests::a_request_ends_at_its_deadline_on_the_mount_clock` now blocks in a step wait, not in the gate. It asserts EIO in `[limit, limit + 1 s]`, `request_deadline` +1 and no `step_wait`. It reuses the rig of `patient_wait_tests` and is `cfg(not(loom))`. `make_fs_on` lost its last user and is removed.

## Verification

| Check | Result |
|-------|--------|
| `cargo test -p slicefs --lib` | 767 passed, 10 ignored (69-02 end: 757 / 13) |
| `cargo test -p slicefs --lib` after the fix `ae1aed77` | 767 passed, 10 ignored |
| `cargo test -p slicefs --tests` (lib + 9 integration binaries, before `ae1aed77`); `--test clock_contract --test slice_waits --test library_commit` after it | all ok |
| `cargo test -p chunk-store` (all targets) | all ok (lib 82 passed) |
| `cargo test -p storage-engine` (all targets, after `ae1aed77`) | 46 binaries ok, 533 passed (lib 155 with the 3 new `manual_clock` tests) |
| `cargo test -p slicefs-cli` with the 20 test binaries that use a manual clock (not `crash_inproc`, not `stress_harness`), after `ae1aed77` | 20 binaries ok, 254 passed |
| `cargo check --workspace --all-targets` | ok |
| `cargo test -p slicefs-cli --lib` | 87 passed |
| `--test store_busy_tests --test lock_free_io --test reply_after_locks --test patient_waits` | 10, 32, 2 passed; patient_waits 1 passed, 2 ignored (69-04, 69-05) |
| `MODEL_CRATES=slicefs ... model.sh` | MODEL ok (11 models, `loom_gate_bounded_read_gives_up_or_gets_in` ok) |
| `MODEL_CRATES=chunk-store ... model.sh` | MODEL ok (`sync.rs` changed) |
| `RUST_STABLE=stable scripts/safety/clippy.sh` (also after `ae1aed77`) | CLIPPY result=ok, UNSAFE result=ok |
| `scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 |
| `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml crates/slicefs/src/config.rs crates/storage-engine/src/store.rs` | exit 0 |
| `! git grep -q -w REQUEST_MAX -- crates` | exit 0 |
| All acceptance greps of Tasks 1-3 | as expected (`extend` 1, `Arc<AtomicU64>` 2, `stall_limit()` in fuse_callbacks 4, `130.2` 0, `Patience::start(` 1, `request::pause(` 0, `pause_watch(` 1, `ignore = "red until 69-03` 0, plain wait 1) |

Owned criterion tests that are green now:
- `w02_a_step_waiter_in_a_request_waits_through_five_rounds`
- `w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last`
- `s04_a_stop_ends_a_gate_wait_at_once`
- the new integration tests `i02_a_step_waiter_in_a_request_waits_while_real_uploads_end` and `i02_the_gate_wait_waits_while_real_uploads_end`

Both `i02` tests were red first, at the fixed 60 s scope (`69-03-red-integration.log`: EIO at 60 s and 61 s).

**Wall time of the w02 gate test (A8):** 1.1 s of real time for 356 s of the clock, after the fix of deviation 1. With the first version of Task 2 it was about 0.6 s of real time per clock second, so the gate holder's 120 s real-time hold ended the test.

Tracer gate after Task 1 (end-of-phase mode, automated verify only): the Task 1 verify and a full `cargo test -p slicefs --lib` passed on the same tree as commit `63d9a8e1`, just before that commit. I did not run the verify again after the commit; Task 2 started next.

## TDD

- **RED (Task 1):** the five `request::tests` (four planned, plus `patience_extends_the_deadline_before_it_reads_it`) did not build: `Deadline` had no `extend` (`69-03-tdd-red.log`). The log line `exit: 101` was added by hand: zsh did not take the `PIPESTATUS` of the run, and cargo exits 101 when a build fails.
- **RED (integration):** both `i02` tests ran on the tree before each change and failed for the old-limit reason.
- **GREEN:** all pass. RED and GREEN of each task are in one commit, as in 69-02. The red evidence is in the logs.

## Mutation check (`69-03-mutations.log`)

| # | Break | Test | Result |
|---|-------|------|--------|
| M11 | no `extend` in `Patience::check` | `w02_the_gate_wait_...` | red (EIO at 60 s) |
| M12 | hand-written `Clone` with a new atomic | `a_deadline_extend_is_seen_by_every_clone` | red (60 s, not 90 s) |
| M13 | `request_scope` enters a fixed 120 s | `a_request_ends_at_its_deadline_on_the_mount_clock` | red (`step_wait` 1, `request_deadline` 0) |
| M14 | the gate turn pauses with `request::pause` | `s04_a_stop_ends_a_gate_wait_at_once` | red ("the wait did not end at the stop") |
| M15 | `gate_deadline` also on `Stopped` | `s04_a_stop_ends_a_gate_wait_at_once` | red ("a stop counts nothing") |
| M16 | `extend` stores `now + limit` | `a_deadline_never_moves_back` | red (70 s, not 90 s) |
| M17 | an inner `ManualClock` track does not keep the outer record | `manual_clock::tests::an_inner_track_gives_the_outer_record_back` | red |
| M18 | `wait_on_until` gives no track and no wake | `w02_the_gate_wait_...` | red (after 120 s of real time: the hold of the gate ended, `Ok` at 194 s) |
| M19 | `check` reads the deadline before it extends it | `patience_extends_the_deadline_before_it_reads_it` | red (`Deadline`, not `Wait`) |
| M17b | (serial version) the outer record is not kept in the hidden stack | `an_inner_track_gives_the_outer_record_back` | red |
| M20 | (serial version) a track that ends out of order leaves its hidden record | `tracks_that_end_out_of_order_leave_no_record` | red (a ghost record at 10 s) |

M14 and M15 hit the same test, and each one fails on its own assert. M17-M20 check the rules of the deviations below. M17 ran on the first version of the nesting; M17b and M20 ran on the serial version (`ae1aed77`). M18 goes red only through the 120 s real-time hold of the gate holder (the test then gets the gate at 194 s), so that row takes 2 minutes. `git status --short -- crates` was empty after each row.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] A slice wait gave the manual clock no wake, so the gate poll was too slow to test**
- **Found during:** Task 2.
- **Issue:** `pause_watch` blocks on its own condvar (`SyncWait`). A `ManualClock` cannot notify that condvar, so at each clock stop `advance` waited for the waiter's real-time slice (`TICK`, 5 ms) to end. A 1-10 ms poll makes about 100 stops for each clock second. The w02 gate test then needed about 0.6 s of real time for each clock second, and the 120 s real-time hold of the gate holder ended before 355 s of the clock. The base `clock.sleep` was woken by the clock (0.2 s for 61 s).
- **Fix:**
  - `SyncWait::wait_on_until` now takes `clock.track(..)`. On a manual clock it gives a wake (`LoopTrack::on_due`, the #490 mechanism of the flusher) that notifies its condvar under its lock, and it says `waits(Some(until))`. The system clock does not track, so production does not change.
  - A track inside the closure of `drive` would replace the record of `drive` and remove it at its end, and then the pump could run ahead. So `ManualClock` tracks of one thread now nest. Each record has a serial. The record of the innermost live track is the record of the thread, and the outer records wait in a hidden stack (`State::hidden`). The end of the innermost track gives the thread the next outer record back. A track that ends out of order removes only its own hidden record, so no ghost loop stays. A change of a hidden track (`waits`, `runs`, `on_due` from another thread) goes to its own record. `end` runs once only, because `DriveEnd` calls it before the drop.
  - No `Clock` method was added: `store.rs` is unchanged (diff gate).
  - New unit tests: `an_inner_track_gives_the_outer_record_back`, `tracks_that_end_out_of_order_leave_no_record` and `a_change_of_a_hidden_track_goes_to_its_own_record`. Mutations M17 and M18.
  - The serial and the hidden stack came in a follow-up commit, after the review of the first version. The first version restored a copied outer record, so an end out of order could leave a ghost loop.
  - **Scope:** this changes a public test helper (`ManualClock`) for all crates. Before, a second track on a thread removed the outer record at its end. It is reversible. The full storage-engine, chunk-store and slicefs suites ran after it, and the slicefs-cli binaries that use a manual clock (see Verification).
- **Not done:** I did not raise the hold, change `LIMIT`/`ROUNDS`/`STEP`, use a smaller stall limit, use longer gate pauses, or go back to `request::pause`.
- **Files:** `crates/chunk-store/src/sync.rs`, `crates/storage-engine/src/manual_clock.rs` (not in `files_modified` of the plan). **Commits:** `b2391631`, `ae1aed77`

**2. [Rule 1 - Bug in a test] `w02_a_step_waiter_in_a_request_waits_through_five_rounds` uses `step_rounds`**
- The 360 s problem of 69-02 deviation 1: the waiter waits in slices, so with `rounds` the pump runs to its slice end before it sees a bump. The script changed. No assert changed. **Commit:** `63d9a8e1`

**3. [Rule 1 - Bug in a test] The gate stop test waits for `next_deadline() == 1 ms`**
- With `pause_watch` the pause is a slice wait, not a sleeper, so `sleepers() >= 1` never comes. The event now is the first 1 ms pause on the clock: the waiter is blocked in it (69-02 note). M14 is red with it. **Commit:** `b2391631`

**4. [Rule 2] One more request test**
- `patience_extends_the_deadline_before_it_reads_it` holds the order in `check` (M19).

**5. [Rule 3] The fuse_callbacks test reuses the rig of `patient_wait_tests`**
- `Rig`, `rig`, `Held` (`start`, `join`, `other`) and `Rig::counters` became `pub(crate)`. The test is `#[cfg(not(loom))]`, because `patient_wait_tests` is not built under loom. After `run` with no pool, the test turns `require_gate` off again on its thread.

## Notes for the later plans

- Not run in this plan: the Linux suite (`scripts/docker-linux-test/run.sh test`), `crash_inproc` and `stress_harness`. The `sync.rs` and `manual_clock.rs` changes touch every tracked loop on a manual clock, so run them at the phase gate.

- `docs/design/request-handling.md:51,152` still names `REQUEST_MAX` (120 s). Plan 69-06 owns that page. The gate of this plan is `-- crates` only.
- `wait_on_until` is now a tracked loop on a manual clock. A test that waits for a slice waiter can read `next_deadline()` as before: the loop and the slice give the same deadline.
- The park item and the retry thread share the request deadline through the clone (M12). `admit` and the item rule are Plan 69-05.
- The `dead_code` allow on `Patience::deadline` stays (69-04/69-05).

## State and requirements

- `requirements-completed` is empty. WAIT-02 also needs the park space wait and the park item (Plan 69-05), so `requirements.mark-complete` was not run.
- `roadmap.update-plan-progress 69`, `state.record-metric`, `state.add-decision` (2) and `state.record-session` worked.
- `state.advance-plan` refused, as for 69-01 and 69-02 (`plan_position_unreadable`: STATE.md has no `Current Plan: N of M` line). `state.update-progress` was skipped (no `Progress:` line). I did not edit STATE.md by hand.

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth path, file access or schema change.
- T-69-06: `Arc<AtomicU64>`, `a_deadline_extend_is_seen_by_every_clone`, M12.
- T-69-08: each wait ends at most `stall_limit` after the last progress it saw. The pool doc is updated, and the `check_stall_limit` bound is unchanged.
- T-69-SC: no dependency change.

## Self-Check: PASSED

- Commits `63d9a8e1`, `b2391631`, `35a398d8`, `1248eeb0`, `ae1aed77` and `bc7bc65e` are in HEAD. The three logs exist.
