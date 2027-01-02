---
phase: 70-engine-slot-wait-734
plan: 05
subsystem: storage-engine writer, chunk-store front, slicefs mount tests
tags: [storage-engine, chunk-store, slicefs, slot-wait, wake, lease, close, eng-02]
status: complete

requires:
  - phase: 70-engine-slot-wait-734
    provides: "70-01: the red tests and rigs; 70-03: the one wait turn and the injected wake cap; 70-04: the slot_stall switch outside the engine and the fixed slow-backend rig"
provides:
  - Flight::events, the event counter of the slot wait (upload end Ok and error, panicked upload, lost lease, change of the close flag)
  - Core::lost and the held guard (HeldGuard): every lock of held goes through it; its drop wakes the waiters after held is free
  - Core::closing, Writer::set_closing and Writer::slot_events (doc hidden)
  - the wait turn gives LeaseLost and then Stopped, before the stall and the hand-back
  - ChunkStore::close sets the close flag before its flush and clears it when the flush fails
  - two end-to-end tests on a mount (lost lease, close of the front), each red before its wake
affects: [70-06, 70-07]

actuals:
  tokens: 19660
  tasks: 3
  commits: 9
plan_head_before: f0dd361821401c17b8ab7a6cc3a927e4c7f8bed0
plan_head_after: 35496e13a70afd04838e839ad28d1a5585704031

tech-stack:
  added: []
  patterns:
    - "A wake that takes a lock earlier in the lock order runs in the drop of a guard, after the later lock is let go"
    - "A notify test runs on a clock whose slice lasts until a wake, with a wake cap of 1 h: a lost notify fails the event bound at once"
    - "An end-to-end wake test stops the clock when the cause is seen (the front is failed), so the waiter must end with no more move of the clock"

key-files:
  created:
    - .planning/phases/70-engine-slot-wait-734/70-05-red-e2e.log
    - .planning/phases/70-engine-slot-wait-734/70-05-tdd-red.log
    - .planning/phases/70-engine-slot-wait-734/70-05-mutations.log
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/chunk-store/src/engine.rs
    - crates/storage-engine/tests/upload_slots.rs
    - crates/chunk-store/tests/upload_slots.rs
    - crates/slicefs/src/patient_wait_tests.rs

key-decisions:
  - "70-05: the lost-lease wake is a guard around every lock of held (HeldGuard), not a call after each scope: sync and swap set Held::lost and their callers return early with ?"
  - "70-05: M34 is proven by a new engine test on a clock whose slice lasts until a wake; the front test that the plan names for M34 stays green with the break (short ManualClock slices let renewal get held between turns)"
  - "70-05: ENG-02 is not marked complete: its WINDOW part is Plan 70-06, and that test is still ignored"

requirements-completed: []

duration: 80min
completed: 2026-12-26
---

# Phase 70 Plan 05: The slot-wait wakes at a lost lease and at close() Summary

**A put that waits for an upload slot now ends at once at a lost lease (`LeaseLost`) and at `close()` of its front (`Stopped`). One event counter under the `flight` lock makes each wake lossless. A test on a 1 h clock proves the notify of each wake source: an upload end, an upload failure, a lost lease and the close flag. Two mount tests prove the lost-lease wake and the close wake end to end. Each of the 13 mutations M25..M37 turns a test red. For M34 the test that the plan names did not go red with a one-slice break; a new engine test did (see deviation 2).**

## Performance

- **Duration:** about 1 h 20 min (most of it in the gates of the four crates, 36 min).
- **Tasks:** 3 of 3.
- **Files:** 5 source and test files, 3 logs.

## Accomplishments

- **Task 1 (tracer), the lost lease:**
  - `Flight::events` (u64). +1 under `flight` in `Core::upload` (Ok and error), in `Unwound::drop` (a panicked upload) and in `Core::wake_slot_waiters`. `slot.notify_all()` runs after the unlock.
  - `Core::lost` and `HeldGuard`. Each lock of `held` goes through `Writer::held()`. The guard derefs to `Held`. Its drop lets `held` go, and then, when `Held::lost` is set for the first time, it sets `Core::lost` and wakes the waiters.
  - The wait turn: the claim step, then `LeaseLost` when `Core::lost` is set. The turn reads `seen = fl.events` before its checks in the same hold of `flight`, and it waits its slice only while `fl.events == seen`.
  - `Writer::slot_events()` (doc hidden).
  - The end-to-end test `e2e_eng02_a_release_that_waits_for_a_slot_ends_at_the_lease_loss_of_the_mount`. The forced take-over uses the engine open on a second `Store` of the same location from the `App` of the rig (`open_store` with `OpenMode::bare()`). The open was not refused, so no seam is in the product code.
- **Task 2, the close flag:**
  - `Core::closing` and `Writer::set_closing(bool)` (doc hidden). The turn gives `Stopped` after the lost-lease check. `flush` does not read the flag.
  - `ChunkStore::close` sets the flag under its read guard before the flush, and clears it when the flush fails. `Drop for ChunkStore` is not changed.
  - The end-to-end test `e2e_eng02_close_of_the_mount_front_wakes_a_waiting_put_and_the_committed_data_reads_back`.
- **Task 3:** the gates, the mutation check, and one more engine test for M34 (see deviation 2).

## The sites of the held guard (D-06 check)

Every guard must drop while the same thread holds no `open`, `flight`, thread list of `uploads` or `state`. The check also covers `state` (the order is `flight` before `state`, and the wake takes `flight`).

| Site | Other locks of the thread while the guard lives | Result |
|---|---|---|
| `head` | none | ok |
| `write_delta` | the `delta` lock is a temporary, gone before; callers hold `tag` or `listing` | ok |
| `renew` | the `state` guard is in an inner block, gone before the swap | ok |
| `hold` | none | ok |
| `head_list` | `listing` (caller) | ok |
| `settle` | `tag` (caller) | ok |
| `make_tag` (2 sites) | `tag`; the `state` guard of `published` is dropped at once | ok |
| `finish_pending` (2 sites) | `tag`, or the caller owns the writer | ok |
| `commit_on` (2 sites) | `listing`; `state` guards are temporaries or in a block; `InFlight` holds no lock | ok |
| `close` (2 sites) | none: `uploads.stop()` let the thread list go before | ok |

`grep -c "lock(&self.held)" writer.rs` is 1 (inside `fn held`).

## Red/green evidence

- `70-05-red-e2e.log`:
  - lost lease, before the wake (base `f0dd3618` plus the test): FAILED, "the release did not end when the mount saw the lost lease at 15s (9 steps after the take-over at 6s); it ended with Some((Err(5), 61.1s))". The release ended at the stall limit.
  - close, before the wake (base `559f7fc7`, the lost-lease wake only): FAILED, "the put did not end at close() of the front". The put waited until 61 s on the clock.
- `70-05-tdd-red.log` (Task 1 code, tests only):
  - `storage-engine --test upload_slots`: no build (`set_closing` does not exist).
  - `chunk-store --test upload_slots`: `sc2_close_wakes_a_waiting_put_and_returns` FAILED ("the waiting put did not end at close()"). `sc2_a_failed_close_does_not_leave_the_front_closing` passed: the Task 1 code has no flag that can stay set. It is a guard, and M32 proves it.
- Green after each task: both e2e tests, `storage-engine --test upload_slots` 26 passed 0 ignored, `chunk-store --test upload_slots` 5 passed 0 ignored.
- The upload-failure guard of Plan 70-01 now also runs on the 1 h clock (`991b8ad6`), as the upload-end guard does. The M35 break turns it red too.

## Loops

- The whole `patient_wait_tests` module, 4 processes in parallel, one built binary (`7881e333`), 10 rounds: **40 of 40 module runs green**, 40 tests in each run. 0 failures of any test, also 0 of the `g839` tests (#842).
- `storage-engine --test upload_slots`: 40 of 40 runs green. `chunk-store --test upload_slots`: 40 of 40 runs green. Both ran 4 + 4 in parallel, 10 rounds.

## Mutation check (`70-05-mutations.log`)

The log header says that this log keeps the numbering of the plan. The debug session D70-04-1 used the names M25a..M25d for other breaks.

| # | Break | Test | Result |
|---|---|---|---|
| M25 | the turn does not read `core.lost` | `sc2_a_waiting_put_wakes_at_a_lost_lease_with_no_clock_move` | red: "the waiting put did not end at the lost lease" |
| M26 | the held guard sets `lost` and does not wake | `eng02_a_lost_lease_wakes_the_waiter_by_its_notify` | red: "no notify woke it (its slice lasts an hour)" |
| M27 | `wake_slot_waiters` calls no `notify_all` | `eng02_a_close_flag_wakes_the_waiter_by_its_notify` | red: "no notify woke it" |
| M28 | `Core::upload` does not move `events` | `eng02_an_upload_end_moves_the_event_count` | red: "0 from 0" |
| M29 | `Unwound::drop` does not move `events` | `eng02_a_panicked_upload_moves_the_event_count` | red: "0 from 0" |
| M30 | the turn does not read `core.closing` | `sc2_close_wakes_a_waiting_put_and_returns` (chunk-store) | red: "the waiting put did not end at close()" |
| M31 | `set_closing` does not wake | `eng02_a_change_of_the_close_flag_moves_the_event_count` | red |
| M32 | `close` does not clear the flag after a failed flush | `sc2_a_failed_close_does_not_leave_the_front_closing` | red: the later put ended at once, so it did not wait for a slot ("the put does not wait for a slot on the clock") |
| M33 | `flush` gives `Stopped` when the flag is set | `eng02_flush_does_not_read_the_close_flag` | red: "the flush gave Err(Stopped)" |
| M34 | the turn keeps `held` across its slice | run 1: `sc3_the_lease_renews_while_a_put_waits_through_three_stall_periods` (chunk-store, the named test); run 2: `sc3_a_renewal_does_not_wait_behind_a_put_that_waits_for_a_slot` (engine, new) | run 1 **green**; run 2 red: "the renewal did not return while a put waited for a slot" (deviation 2) |
| M34 (run 3) | the put keeps `held` across its whole wait (from its first turn to its end) | the named front test | red: "ManualClock::advance: after 60s of real time, at 15s: loop the renew loop of front A ... has not finished its pass" |
| M35 | `Core::upload` calls no `notify_all` | `sc2_a_waiting_put_wakes_at_an_upload_end_with_no_clock_move` (on the 1 h clock); also `sc2_a_waiting_put_wakes_at_an_upload_failure_and_uploads_the_pack_again` (on the 1 h clock) | red: "the waiting put did not end at the upload end"; red: "the waiting put did not end at the upload failure" |
| M36 | the turn does not read `core.lost` (mount) | `patient_wait_tests::e2e_eng02_a_release_that_waits_for_a_slot_ends_at_the_lease_loss_of_the_mount` | red: the release ended at 61.1 s |
| M37 | the turn does not read `core.closing` (mount) | `patient_wait_tests::e2e_eng02_close_of_the_mount_front_wakes_a_waiting_put_and_the_committed_data_reads_back` | red: the put did not end at close() |

- 13 distinct `RESULT Mnn: red` lines (M25..M37). The log also has one `RESULT M34: GREEN` line (run 1), with its cause.
- Each break was made on committed code and undone with `git checkout -- <file>`. `git status --short -- crates` was empty after each row.

## Task Commits

1. **Task 1:** `a7fbf14a` (feat: the counter, the guard, the lost-lease wake, the engine tests, the lost-lease e2e test and its red log), `559f7fc7` (test: M26).
2. **Task 2:** `0ff21d00` (feat: the close flag, the front close, the tests, the close e2e test, the red logs).
3. **Task 3:** `dd647eb0` (test: the engine renewal test for M34), `76295b9b` (M25, M27..M35), `7881e333` (M36, M37), `991b8ad6` (test: the upload-failure guard on the 1 h clock), and the log commit of M35 (second test) and M34 (run 3).

## Gates

- Every test target of the four crates, one crate at a time (`cargo test -p <crate> --no-fail-fast`, each with a bound), at `7881e333`: 166 targets, 0 failed.
  - storage-engine: 47 targets, exit 0, 544 s (`each_step` 11 passed in 278 s).
  - chunk-store: 15 targets, exit 0, 91 s.
  - slicefs: 14 targets, exit 0, 316 s (`--lib` 821 passed, 0 ignored).
  - slicefs-cli: 90 targets, exit 0, 1177 s.
- The ignored counts of the plan are exact:

| Binary | Ignored | Expected |
|---|---|---|
| `storage-engine --test upload_slots` | 0 (26 passed) | 0 |
| `chunk-store --test upload_slots` | 0 (5 passed) | 0 |
| `chunk-store --lib` | 1 (82 passed) | 1 (`WINDOW`, 70-06) |
| `chunk-store --test front_bounded_memory` | 1 (2 passed) | 1 (long test) |
| `slicefs --lib` (holds `patient_wait_tests`) | 0 (821 passed) | 0 |

- The other ignores are older and not of this phase: long tests (`big_objects`, `front_limits`, and some `slicefs-cli` targets), benches and measurements run by hand.
- `scripts/safety/clippy.sh` (stable; `--workspace --all-targets -D warnings`): `CLIPPY result=ok`, `UNSAFE result=ok`. It ran again after the last test change (`991b8ad6`): ok. `storage-engine --test upload_slots` ran again then: 26 passed, 0 ignored.
- `scripts/safety/model.sh` (stable): exit 0 (1 passed, 12 passed).
- `scripts/time-inventory.sh --gate` (also again after `991b8ad6`): exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0). The slice wait keeps `.slice(` on its line.
- `bash scripts/storage-inventory.sh --gate`: exit 0 (unclassified=0).
- `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- `git diff --quiet 030a3894 -- Cargo.lock crates/*/Cargo.toml`: exit 0. No commit of this plan changes `crates/storage-engine/src/store.rs`.
- Acceptance greps: `lock(&self.held)` 1; `fn wake_slot_waiters(&self)` 1; `events.wrapping_add(1)` 3; `red until 70-05` 0; the lost-lease e2e test 1; `set_closing(true)` 1 and `set_closing(false)` 1 in `engine.rs`; `closing` in the body of `flush` 0; `set_closing` in `Drop for ChunkStore` 0; `set_slot_wake(Duration::from_secs(3600))` 4 (at least 3).
- No Linux FUSE run and no FSKit run were needed: this plan changes no FUSE path.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] The cargo command of the TDD red run of the engine**
- The plan writes `cargo test -p storage-engine --test upload_slots eng02_ sc2_`. Cargo refuses two filters before `--`. The log uses `-- eng02_ sc2_` and says so.

**2. [Rule 1 - Weak test] M34 did not turn the front renewal test red**
- **Found during:** Task 3.
- **Issue:** with the break (the turn keeps `held` across its slice), `sc3_the_lease_renews_while_a_put_waits_through_three_stall_periods` passed. On the `ManualClock` of that rig a slice is short in real time. The waiter lets `held` go between two turns, and the renewal gets it there. So that test does not prove the rule.
- **Fix:** a new engine test, `sc3_a_renewal_does_not_wait_behind_a_put_that_waits_for_a_slot`. It runs on the clock of the notify tests (a slice lasts until a wake, wake cap 1 h). A renewal on another thread must return within the event bound while the put waits. With the break, the renewal waits for the slice of an hour. The log keeps the green first run and its cause.
- **Run 3:** a stronger break keeps `held` across the whole wait. The named front test is red with it (the renew loop does not finish its pass in 60 s of real time). So the named test catches a lock that a renewal needs for the whole wait, but not for one slice. For the plan tally of 70-07: the named test did not go red with the break of the plan; the new engine test did.
- **Commit:** `dd647eb0`.

**2b. [Rule 2 - Missing proof] The upload-failure wake had no notify proof**
- The upload-failure guard of Plan 70-01 ran on the short-slice rig, so a lost notify of a failed upload would not fail it. It now runs on the 1 h clock (`991b8ad6`), and M35 turns it red.

**3. The four-crate `cargo test` of Task 3**
- The orders of this run do not allow one four-crate `cargo test`. Each crate ran alone (see Gates).

**4. Host name in the logs**
- The lease line of the mount names the branch, which is the host name. The saved logs show `<host>` in its place.

### Not done (by rule)

- `state.advance-plan` was skipped (orchestrator instruction).
- ENG-02 is **not** marked complete. Its `WINDOW` part is Plan 70-06, and that test is still ignored (`chunk-store --lib`: 1 ignored).

## Issues seen

- None of the known flakes came in the loops (D70-04-2, #842, #843).
- #843 (upload threads hold no clock track between the queue and the write) was not needed by these tests: the new e2e tests stop the clock at their events, and they passed 40 of 40 module runs.

## Owner decisions needed

- None new. ENG-02 closes with Plan 70-06 (the `WINDOW` rule).

## Known Stubs

None.

## Threat Flags

None. The new public calls (`Writer::set_closing`, `Writer::slot_events`) are `#[doc(hidden)]` (D-15). The take-over in the tests uses the public engine open; no seam was added.

## Next Phase Readiness

- Plan 70-06 can use `Writer::slot_events()` and the `seen` read of the turn for the `WINDOW` retry (`wait_slot_event`).
- The engine has no loom model (no `cfg(loom)` code in `storage-engine`); `scripts/safety/model.sh` runs the models of the other crates (the front `close` changed).

## Self-Check: PASSED

- Files: `writer.rs`, `engine.rs`, both `upload_slots.rs`, `patient_wait_tests.rs`, `70-05-red-e2e.log`, `70-05-tdd-red.log` and `70-05-mutations.log` exist.
- Commits `a7fbf14a`, `559f7fc7`, `0ff21d00`, `dd647eb0`, `76295b9b`, `7881e333` and `991b8ad6` are ancestors of HEAD.
