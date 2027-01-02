---
phase: 69-patient-waiters-in-the-mount
plan: 01
subsystem: testing
tags: [red-first, manual-clock, stall-limit, stop-flag, slow-backend, e2e]
status: complete

requires:
  - phase: 68-stall-primitive-and-progress-sources
    provides: "Store.progress (+1 per pack upload end), StopFlag (own part per store), STALL_LIMIT_DEFAULT"
provides:
  - "Regression level of Phase 69: 22 criterion tests, each red on the phase base for the old-limit reason, committed ignored with the plan that makes it green"
  - "In-crate rig `patient_wait_tests` (ManualClock fs with a handle on Store.progress, held holder step, clock script)"
  - "Integration rig `slicefs-cli/tests/patient_waits.rs` (MemShared, real upload rounds that keep the writer busy)"
  - "End-to-end seam: SlowBackend through AppBuilder::backend + mount::start (SEAM OK)"
  - "Four red logs in the phase folder"
affects: [69-02, 69-03, 69-04, 69-05, 69-06]

actuals:
  tokens: 32000
  tasks: 4
  commits: 7
plan_head_before: 3a95351e02ce332ccb2cd7e4ead7df9758ac8459
plan_head_after: de5246f6def1944c61cbbb6c0eff7fa5b6e16e3d
commits: 7

tech-stack:
  added: []
  patterns:
    - "Real-time waits of an in-crate test file live in a `#[cfg(test)] mod rt` (time-inventory reads a test region only from a cfg(test) line)"
    - "Capture (result, clock time, counter delta), clean up, assert last; non-scoped threads with Arc clones"
    - "Script thread = tracked loop of the clock; untracked helpers block on std channels/condvars"
    - "A real upload round starts just after a busy attempt (the writer sleeps its pause), and refills the open pack to the cap"

key-files:
  created:
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs
    - .planning/phases/69-patient-waiters-in-the-mount/69-01-red-wait01.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-01-red-rounds.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-01-red-stop.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-01-red-integration-e2e.log
  modified:
    - crates/slicefs/src/lib.rs

key-decisions:
  - "SEAM OK: the SlowBackend through AppBuilder::backend + mount::start works on the first attempt; three e2e tests exist and are red on the base"
  - "Integration busy rounds are all real upload ends (no bumped rounds); each round waits for a busy attempt to end and fills the open pack to the cap"
  - "Logs of tests that seed a store run with --test-threads=2: the seed prints a commit id from an uncaptured thread that breaks the libtest result line"

patterns-established:
  - "Park drain in tests: advance_until(park.is_empty()) then close_and_drain with no clock move (a drive pump runs ahead of the close)"
  - "End a thread that sleeps on the clock and is not tracked: advance(STEP) once, then wait for is_finished in real time"

requirements-completed: []

duration: 48min
completed: 2026-12-25
---

# Phase 69 Plan 01: Red-first criterion tests and the end-to-end spike Summary

**22 criterion tests of Phase 69 (unit-level regression, integration on real pack uploads, and end to end through `mount::start` with a slow backend), each red on the phase base for the old fixed limit, saved in four logs and committed ignored with the plan that makes it green.**

## Performance

- **Duration:** about 48 min
- **Started:** 2026-12-25T07:40:31Z
- **Completed:** 2026-12-25T08:28Z
- **Tasks:** 4 of 4
- **Files:** 2 test files created, 1 line added to `lib.rs`, 4 logs

## Spike verdict

**SEAM OK.** A `SlowBackend` (the directory backend; while a hold is on, each pack write waits on the `ManualClock`, or on a std condvar in event mode) goes in through `AppBuilder::backend`. On a mount from `mount::start`, the holder write's stream step uploads a pack into the held backend, the waiter on a second handle waits for that step, and the test gets EIO at 15 s on the base. The test then unmounts cleanly (`shutdown` + `Started::stop`), mounts again and reads the file back. It worked on the first attempt. Three e2e tests exist (`fn e2e_` = 3).

A by-hand check (not committed) with the old limits pushed to 1000 s through the old test hooks made each e2e and integration test pass, so the rigs work on the green path too; the red runs fail only on the limit.

## Tests and their red reason on the base

| Test | Owner | Red on the base |
|------|-------|-----------------|
| `w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s` | 69-02 | waiter EIO at 15 s |
| `w01_a_step_waiter_gets_eio_at_the_stall_limit_with_no_progress` | 69-02 | EIO at 15 s, not 60 s |
| `w01_a_step_waiter_waits_through_five_rounds_of_store_progress` | 69-02 | EIO at 15 s |
| `w02_a_step_waiter_in_a_request_waits_through_five_rounds` | 69-03 | EIO at 15 s |
| `w02_the_gate_wait_waits_while_the_store_makes_progress_and_ends_60_s_after_the_last` | 69-03 | EIO at the fixed 60 s deadline (61 s read after the drive step); wall time 0.19-0.25 s for 61 s of clock (A8: cheap) |
| `w02_a_write_that_waits_for_park_space_waits_through_five_rounds` | 69-05 | give-up at 60.05 s (request deadline) |
| `w02_a_parked_write_waits_through_five_rounds_of_store_progress` | 69-05 | give-up at 60.55 s (60 s busy window) |
| `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress` | 69-04 | EIO at 60 s |
| `w03_each_progress_step_of_a_busy_retry_ticks_the_pool_watchdog` | 69-04 | end at 60 s, not 90 s (the tick assert comes after the time assert) |
| `s04_a_stop_ends_a_step_wait_at_once` | 69-02 | "the wait did not end at the stop" |
| `s04_a_failed_start_sets_the_own_stop_flag` | 69-02 | own flag clear after `Started::stop` |
| `s04_a_stop_ends_a_gate_wait_at_once` | 69-03 | "the wait did not end at the stop" |
| `s04_a_stop_ends_a_blocking_busy_retry_at_once` | 69-04 | "the wait did not end at the stop" |
| `s04_a_stop_before_a_busy_retry_allows_one_attempt` | 69-04 | "the wait did not end at the stop" |
| `s04_a_stop_ends_a_wait_for_park_space_at_once` | 69-05 | "the wait did not end at the stop" |
| `s04_a_stop_ends_a_parked_item_at_once` | 69-05 | "the wait did not end at the stop" |
| `a_step_waiter_gets_no_eio_while_a_real_pack_upload_takes_40_s` (cli) | 69-02 | waiter EIO at 15 s |
| `a_blocking_write_retry_waits_while_real_uploads_end` (cli) | 69-04 | piece 3 EIO at 60.15 s |
| `a_parked_write_waits_while_real_uploads_end` (cli) | 69-05 | parked write EIO at about 60 s |
| `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back` | 69-02 | waiter EIO at 15 s |
| `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back` | 69-04 | flush EIO after 60.1 s busy |
| `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` | 69-05 | parked write EIO after 61 s busy |

Integration rounds: all rounds are real upload ends (no bumped rounds). The step test has one real upload end at 40 s; the busy tests have real rounds at 50 s and 100 s and the disk free at 130 s. The e2e busy tests have real rounds at 59 s and 118 s and the disk free at 150 s.

## Task Commits

1. **Task 1 (tracer): WAIT-01 tests + red log** - `3ad373aa`
2. **Task 2: WAIT-02/WAIT-03 round tests + red log** - `c42bc7c3`
3. **Task 3: stop and failed-start tests + red log** - `9407ba16`
4. **Task 4: integration + e2e tests, spike + red log** - `98b7b915`
5. **Clippy fix (type alias) + logs saved again** - `7db8b6d7`
6. **First SUMMARY and state** - `2203c14a`
7. **Comment fix in the failed-start test** - `de5246f6`

## Verification

- `cargo test -p slicefs --lib`: 741 passed, 19 ignored. `cargo test -p slicefs-cli --test patient_waits`: 3 ignored.
- `cargo check --workspace --all-targets`: ok.
- `scripts/time-inventory.sh --gate`: exit 0, unclassified 0, fixed-wait 0, busy-wait 0.
- `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh`: MODEL ok (11 models).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: CLIPPY result=ok.
- `git diff --name-only 09609318 -- crates/`: only `crates/slicefs-cli/tests/patient_waits.rs`, `crates/slicefs/src/lib.rs`, `crates/slicefs/src/patient_wait_tests.rs`.
- `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml`: unchanged.
- No removed name (`test_set_step_wait`, `REQUEST_MAX`, `STEP_WAIT`, `store_busy_limit`, `limit_at`, ...) in either test file.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Real-time helpers in a `#[cfg(test)] mod rt`**
- **Found during:** Task 1
- **Issue:** `scripts/time-inventory.sh` takes a file under `crates/slicefs/src/` as production code and reads a test region only from a `#[cfg(test)]` line in the file. The `cfg` on the `mod` line in `lib.rs` is not seen, so real-time waits in the test fns counted as unclassified.
- **Fix:** every real-time wait (event poll, watchdog bounds, the condvar hold of the slow backend) is in `#[cfg(test)] mod rt` in the file; test fns call it. The test names stay `patient_wait_tests::<name>`.

**2. [Rule 1 - Bug in the test] Park drain on the manual clock**
- **Found during:** Task 3
- **Issue:** `drive(.., || park.close_and_drain(..))` let the pump run 100+ s of virtual time ahead in a few ms of real time: the close waits in slices with a far deadline, so the drive limit passed before the retry thread ended.
- **Fix:** `drain` moves the clock only until the park is empty, then closes with no clock move. Threads that sleep on the clock and are not tracked end with one `advance(STEP)` and a real-time wait for `is_finished`. The rounds log was saved again.

**3. [Rule 1 - Bug in the test] Busy rounds left the writer room**
- **Found during:** Task 4
- **Issue:** after a real upload round the helpers refilled both slots but left room in the open pack, so the writer's next pieces passed and its 60 s window started again: no EIO on the base (a wrong-reason non-red).
- **Fix:** each round starts just after a busy attempt (the writer then sleeps its pause on a frozen clock) and fills the open pack to the cap after the slots are full again. Now the base gives EIO at 60 s, and all rounds stay real (no bump fallback was needed).

**4. [Rule 3] Logs of tests that seed a store use `--test-threads=2`**
- **Found during:** Task 3
- **Issue:** `create_seed_clone` prints a commit id on stdout from a thread that libtest does not capture. With one test thread libtest prints the test name first, and the id lands inside the `... FAILED` line, so the verify grep did not count it.
- **Fix:** the failed-start test and the e2e tests run in their own log section with `--test-threads=2` (libtest then prints the whole result line at the end). Each log section says why. All other runs use `--test-threads=1` as planned.

**4b. [Rule 3] The failed-start test uses `mount::start_with_lines`**
- **Found during:** Task 3
- **Issue/fix:** the plan names `mount::start`; the test uses `start_with_lines` with a sink that drops the lines (the same start, no stdout lines of its own). It did not remove the stray commit-id line of the seed (see 4).

**5. [Rule 3] The stop of each stop test is written in the test**
- **Found during:** Task 3 (acceptance: `stop_own()` at least 6)
- **Fix:** a `Mark` takes the clock and the counters, the test calls `rig.fs.stop_flag().stop_own()`, then `mark.wait(..)`.

**6. [Rule 3] clippy `type_complexity` in the test file**
- **Fix:** `type Done<R> = Box<dyn FnOnce(R) + Send>;` (commit `7db8b6d7`); the three affected logs were saved again so their line numbers match.

## Notes for the later plans

- The exit-time window is `[last + LIMIT, last + LIMIT + STEP]`, read after `drive` returns (the drive step can end up to 1 s after the exit). The park tests read the time in `done`, so they are exact.
- The e2e `SlowBackend` has two hold modes: clock sleeps (the step test: the holder is tracked and sleeps on the clock) and an event hold (the busy tests: helpers block on a std condvar, so a round can end uploads with the clock frozen).
- The step-wait e2e test, the integration step test and `w01_*` need 69-02 to read `content.progress()` in `wait_step`; the holder step's token count does not move in these tests.
- **Exit window of the slice-wait round tests (risk for 69-02, 69-03, 69-05).** A drive closure that waits in slices is settled until its slice deadline, so the pump does not stop for the waiter at a 59 s bump. A waiter that sees each bump only at its own slice deadline (60, 120, ... 300 s) would end near 360 s, outside `[355, 356]`. Affected: `w01_a_step_waiter_waits_through_five_rounds_of_store_progress`, `w02_a_step_waiter_in_a_request_waits_through_five_rounds`, `w02_a_write_that_waits_for_park_space_waits_through_five_rounds`. This cannot be seen on the base. Mechanics fix allowed by the plan (no weaker assert): after a bump, the script stays in its pass until `manual.next_deadline()` is bump + `LIMIT` (the waiter restarted its stall).
- **Stop-test events (69-03, 69-04).** The gate and busy-retry stop tests wait for `manual.sleepers() >= 1` (the pause is a clock sleep on the base). If the pause becomes a slice wait (`pause_watch`), that event never comes: change it to a `next_deadline()` event.
- **Seeded tests.** The failed-start test and the e2e tests print a stray commit id from the seed; a verify grep of their result lines needs `--test-threads=2` (or more).
- `69-01-red-wait01.log` is from the Task 1 tree; a run at HEAD (`7db8b6d7` + comment fix) gives the same 3 FAILED at 15 s.

## State and requirements

- `gsd-tools query state.advance-plan` refused: `plan_position_unreadable` (STATE.md has no `Current Plan: N of M` line under "Current Position"). `state.update-progress` was skipped (no `Progress:` line). STATE.md was not edited by hand. `roadmap.update-plan-progress`, `state.record-metric`, `state.add-decision` (2) and `state.record-session` worked. The orchestrator must put the plan position into STATE.md, or advance it.
- `requirements-completed` is empty and `requirements.mark-complete` was not run: this plan writes red tests only; WAIT-01..03 are not met until 69-02..69-05.

## Known Stubs

None.

## Threat Flags

None. Only test code was added; no production file changed.

## Self-Check: PASSED

- All 2 test files and 4 logs exist; commits `3ad373aa`, `c42bc7c3`, `9407ba16`, `98b7b915`, `7db8b6d7` are in HEAD.
- `cargo test -p slicefs-cli --test reply_after_locks`: 2 passed (the new gate call sites in the test file do not trip it).
