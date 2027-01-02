---
phase: 69-patient-waiters-in-the-mount
plan: 02
subsystem: mount-waits
tags: [stall-limit, patience, wait-step, stop-flag, manual-clock, mutation-check]
status: complete

requires:
  - phase: 68-stall-primitive-and-progress-sources
    provides: "Stall, StopFlag, ChunkStore::progress(), mount.stall_limit, STALL_LIMIT_DEFAULT"
  - phase: 69-01
    provides: "red criterion tests (patient_wait_tests.rs, patient_waits.rs) and their rigs"
provides:
  - "request::Patience + Verdict + NO_PART: one rule for the waits of a request (stop first, tuple key, any change restarts and ticks the pool, deadline wins a tie)"
  - "chunk_store::sync::SyncWait::wait_on_until + WaitEnd + WAKE (1 s real-time cap per condvar slice)"
  - "request::pause_watch: a pause that a cancel ends at once"
  - "HostPlaces::stall_limit (default STALL_LIMIT_DEFAULT); SliceFsFilesystem::{set_stall_limit, test_set_stall_limit, stall_limit}"
  - "CellGuard::wait_step on Patience (WAIT-01); the step slice, the 120 s step maximum and test_set_step_wait are gone"
  - "The limit reaches the fs of a mount, of a write-log recovery (RecoverOpts.stall_limit) and of a follow view"
  - "Started::stop sets the own stop flag (failed start)"
  - "patient_wait_tests::step_rounds: a round script that holds the clock until the step waiter restarted its stall"
affects: [69-03, 69-04, 69-05, 69-06]

tech-stack:
  added: []
  patterns:
    - "A blocking wait passes a cancel closure (stop flag || key changed) into wait_on_until; the outer loop asks Patience::check each turn"
    - "Patience key = (part of the wait, store progress), compared element by element; the first part is the start, not a change"
    - "Stop tests stop the waiter only when its slice deadline is on the clock (it is blocked), never at its entry"

key-files:
  created:
    - .planning/phases/69-patient-waiters-in-the-mount/69-02-tdd-red.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-02-mutations.log
  modified:
    - crates/slicefs/src/request.rs
    - crates/chunk-store/src/sync.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/mount_target.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs/src/roots.rs
    - crates/slicefs/src/follow.rs
    - crates/storage-engine/src/busy.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs
    - crates/slicefs-cli/tests/lock_free_io.rs

key-decisions:
  - "Patience feeds a local epoch (+1 per key change) to Stall::observe; the first check adopts the part with no change, so a wait does not tick the pool for its own start"
  - "Task 2 RED ran on compilable stubs (new signatures, old behaviour) so the red run fails on asserts, not on a build error"
  - "Unused readers for later plans (Patience::stopped/deadline/clock, NO_PART, pause_watch) carry allow(dead_code) with the plan that uses them"

requirements-completed: [WAIT-01]

actuals:
  tokens: 24466
  tasks: 4
  commits: 7
plan_head_before: bf921736368f24255912e18bc349cc01f2678696
plan_head_after: 6158c7bd291c0ed2e531d1c1f162d6b970a2db58
commits: 7

duration: 34min
completed: 2026-12-25
---

# Phase 69 Plan 02: Patience, the cancellable waits and WAIT-01 Summary

**`CellGuard::wait_step` now waits while the store or the step makes progress. It ends only after `mount.stall_limit` with no progress (`step_wait`), at the request deadline (`request_deadline`), or at once at a stop (no count). The limit comes from the config through the `App` to every file system that a mount, a recovery or a follow view builds.**

## Performance

- **Duration:** about 34 min (2026-12-25T08:42:45Z to 09:17Z)
- **Tasks:** 4 of 4
- **Files:** 13 source files modified, 2 logs created

## Task Commits

1. **Task 1 (tracer): the config limit reaches a Patience on a mount**: `9072316c`
2. **Task 2: the rules of Patience, wait_on_until, pause_watch (test-first)**: `07629fdf`
3. **Task 3: wait_step on Patience (WAIT-01); the old step limits go**: `3b93cd79`
4. **Task 4: recovery and follow paths, Started::stop**: `3fd34e64`
5. **Stop-test fix found by mutation M5**: `a3d47de0`
6. **Mutation log**: `355bc4ab`
7. **Stale `REQUEST_MAX` doc**: `6158c7bd`

## What changed

- `HostPlaces::stall_limit()` (default `STALL_LIMIT_DEFAULT`). `App` returns `mount::stall_limit(config)`. There is no `StartArgs` field, so the about 30 `..StartArgs::default()` sites cannot give a zero limit.
- `SliceFsFilesystem::{set_stall_limit, test_set_stall_limit, stall_limit}`. `start_in`, `recover_pending` (through `RecoverOpts.stall_limit`) and `follow::open_view` set it.
- `request::Patience`:
  - The key is `(part, store count)`, compared element by element.
  - Each change does `epoch += 1` and calls `pool::tick()`.
  - Order of a check: stop, then restart on a change, then `Deadline`, then `Stalled`, else `Wait`.
  - `left()` is the earlier of the stall and the deadline.
- `SyncWait::wait_on_until(clock, limit, cancel)`:
  - Each turn reads done, then cancel, then the time left.
  - `scope.slice(left).min(WAKE)` is on the `wait_for` line, with `WAKE` = 1 s.
  - `wait_on` did not change.
- `wait_step`:
  - It starts one `Patience` before the loop.
  - The part of the key is `(Arc::as_ptr(token.progress), token count)`, so a new token is a change too.
  - The cell is unlocked while it blocks in `wait_on_until`, whose cancel is `stop.is_set() || p.changed(part)`.
  - The old `pool::tick()` of this function went into `Patience::check`.
- Removed: `STEP_WAIT` (15 s slice), `STEP_WAIT_MAX` (120 s), `step_wait_ms` and `test_set_step_wait`. `STEP_TRIES` stays (Phase 72).
- `Started::stop` calls `fs.stop_flag().stop_own()` first.

## Verification

| Check | Result |
|-------|--------|
| `cargo test -p slicefs --lib` | 757 passed, 13 ignored (69-01 end: 741 / 19) |
| `cargo test -p chunk-store --lib` | 82 passed |
| `cargo test -p slicefs-cli --lib` | 87 passed |
| `--test store_busy_tests --test lock_free_io --test reply_after_locks --test patient_waits` | 10, 32, 2 passed; patient_waits 1 passed, 2 ignored (69-04, 69-05) |
| `cargo test -p storage-engine --lib busy` | exit 0, but the filter matches 0 tests (my change in `busy.rs` is one doc comment) |
| `scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 |
| `RUST_STABLE=stable scripts/safety/clippy.sh` | CLIPPY result=ok, UNSAFE result=ok |
| `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | MODEL ok (11 models) |
| `cargo check --workspace --all-targets` | ok (only the old warnings of the vendored fuser) |
| `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml crates/slicefs/src/config.rs crates/storage-engine/src/store.rs` | exit 0 |
| `! git grep -q -e STEP_WAIT_MAX -e test_set_step_wait -e step_wait_ms -- crates` | exit 0 |

The tracer gate after Task 1 (interactive mode, `end-of-phase`, automated verify only) ran the verify again. It passed, so Task 2 went on.

Owned criterion tests that are green now: `w01_a_step_waiter_gets_no_eio_while_the_holder_upload_takes_40_s`, `w01_a_step_waiter_gets_eio_at_the_stall_limit_with_no_progress`, `w01_a_step_waiter_waits_through_five_rounds_of_store_progress`, `s04_a_stop_ends_a_step_wait_at_once`, `s04_a_failed_start_sets_the_own_stop_flag`, `e2e_a_step_waiter_on_a_mount_with_a_40_s_upload_gets_no_eio_and_reads_back` (SEAM OK), and `a_step_waiter_gets_no_eio_while_a_real_pack_upload_takes_40_s` (cli). Before the change, the five lib tests failed for the old reasons (EIO at 15 s; the wait did not end at the stop).

## TDD (Task 2)

- **RED:** the tests ran on compilable stubs. `check(part)` ignored the part, did not tick and did not read the deadline. `wait_on_until` was `wait_on` with no cancel. `pause_watch` was `clock.sleep`. 5 of 9 slicefs tests and 1 of 3 sync tests failed on their asserts (`69-02-tdd-red.log`).
- **Semantic assessment:** four slicefs failures and the sync failure are on the planned assert: the tie gave `Stalled`, `left` ignored the deadline, a smaller part was no change, there was no tick, and the cancel of `wait_on_until` had no effect. The fifth, `pause_watch_ends_on_cancel_with_no_clock_advance`, did not fail on its assert. The stub slept on the clock and hit the 60 s sleep cap of `ManualClock` (`manual_clock.rs:497`), so the log shows "a scoped thread panicked". The reason is the same (the cancel had no effect), but the failure is a cap panic, not the assert.
- **Commit shape (deviation from `tdd.md`):** RED and GREEN of Task 2 are in one commit (`07629fdf`), not a `test(...)` commit before a `feat(...)` commit. The RED evidence is `69-02-tdd-red.log`. History was not rewritten.
- **Passed on the stub:** `patience_key_is_a_tuple_not_a_sum`, `patience_reads_the_stop_flag_first`, `patience_stalls_at_exactly_the_limit_and_not_before`, `pause_watch_ends_at_the_same_virtual_time_as_a_clock_sleep`, and the done and timeout tests of `wait_on_until`. The stub already did what these tests check (it watched only the store count, read the stop flag first, and slept). The mutation check is the red proof of the tuple test (M2).
- **Classifier:** `gsd_run check tdd-red-evidence` has no libtest adapter, so it was not run.
- **GREEN:** the same command gave 19 and 3 passed.

## Mutation check (`69-02-mutations.log`)

| # | Break | Test | Result |
|---|-------|------|--------|
| M1 | `wait_step` ends 120 s after it began | `w01_..._five_rounds_...` | red (EIO at 177 s) |
| M2 | key compared as the sum of the counts | `patience_key_is_a_tuple_not_a_sum` | red |
| M3 | a change only when the count goes up | `patience_restarts_on_any_change_also_a_smaller_count` | red |
| M4 | no `pool::tick()` in `check` | `patience_ticks_the_pool_once_per_progress_change` | red |
| M5 | the cancel of `wait_step` does not read the stop flag | `s04_a_stop_ends_a_step_wait_at_once` | **green on the first run**; the test was fixed (`a3d47de0`); red on the run again (timeout of the event wait) |
| M6 | `wait_on_until` does not call `cancel()` | `sync::tests::wait_on_until_ends_on_cancel_with_no_clock_advance` | red |
| M7 | the `Stopped` exit counts `step_wait` | `s04_a_stop_ends_a_step_wait_at_once` | red ("a stop counts nothing") |
| M8 | no `set_stall_limit` in `start_in` | `the_stall_limit_of_the_config_reaches_the_file_system` | red |
| M9 | no `stop_own()` in `Started::stop` | `s04_a_failed_start_sets_the_own_stop_flag` | red |
| M10 | stall tested before the deadline | `patience_deadline_wins_a_tie_with_the_stall` | red |

There are 10 distinct `RESULT Mn: red` lines. A row is red only when it built, exactly one test ran, that test FAILED with a panic, and the exit was not 0. The tree under `crates/` was clean after each row.

No behaviour test holds the `set_stall_limit` calls of recovery and follow in this phase: the replay busy wait is Phase 71 (REL-02). The grep gates of Task 4 hold them.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug in a test] The five-rounds test needed `step_rounds`**
- **Found during:** Task 3 (the risk was in the 69-01 summary)
- **Issue:** with the plain `rounds` script, the drive pump runs to the end of the waiter's stall before the waiter sees a bump. The stall then restarts at 60, 120, ... s, and the exit is at 360 s, not in `[355, 356]`. I saw this 3 times out of 3 on purpose, with the fix taken out.
- **Fix:** `step_rounds`. After each bump the script stays in its pass, so the clock does not move, until `next_deadline() == bump + LIMIT` (the waiter restarted at the bump) or the waiter has left (`test_step_waiters() == 0`). No assert changed. Plans 69-03 and 69-05 can use the same idea for their round tests.
- **Files:** `crates/slicefs/src/patient_wait_tests.rs`. **Commit:** `3b93cd79`

**2. [Rule 1 - Bug in a test] The step stop test could stop the waiter before it blocked**
- **Found during:** Task 4, mutation M5
- **Issue:** the event `test_step_waiters() == 1` becomes true at `Waiting::enter`, before the first `Patience::check`. The stop could then come before the waiter blocked, and with M5 the test stayed green.
- **Fix:** the event also waits for `next_deadline() == Some(LIMIT)`, so the waiter is blocked in `wait_on_until`. No assert changed. M5 is red now.
- **Files:** `crates/slicefs/src/patient_wait_tests.rs`. **Commit:** `a3d47de0`

**3. [Rule 1 - Stale doc] `REQUEST_MAX` named a 120 s step limit that no longer exists**
- **Fix:** I removed that sentence (commit `6158c7bd`). Plan 69-03 removes `REQUEST_MAX`.

**4. [Rule 3] Temporary `allow(dead_code)`**
- Task 1 and Task 2 used `Patience` only in tests until Task 3. I removed those allows in Task 3.
- `allow(dead_code, reason = "Plans 69-03..69-05 use it")` stays on `Patience::{stopped, deadline, clock}`, `NO_PART` and `pause_watch`. Remove each one when a plan uses that item.

**5. [Rule 3] `wait_step` returns at once with no step in flight**
- This makes no `Patience` (two `Arc` clones) on the common path. The behaviour is the same as before (no step: `Ok`).

## Notes for the later plans

- **Stop tests (69-03, 69-04, 69-05).** Wait for the blocked state (the slice deadline on the clock: `next_deadline()`), not for an entry counter, or a stop check before the wait is enough to pass the test (see deviation 2). With `pause_watch`, a pause is a slice wait, not a sleeper: `manual.sleepers()` stays 0.
- **Round tests that wait in slices** (`w02_a_step_waiter_in_a_request_waits_through_five_rounds`, `w02_a_write_that_waits_for_park_space_waits_through_five_rounds`) have the 360 s problem of deviation 1. Use a `step_rounds`-like script that holds the clock until the waiter restarted at the bump.
- `docs/design/request-handling.md:159` still names `STEP_WAIT` and `STEP_WAIT_MAX` (Plan 69-06 owns that page).
- `Patience` reads `Deadline::passed()` only. The sliding deadline (`extend` on a key change) is Plan 69-03.

## State and requirements

- `requirements-completed: [WAIT-01]`. `requirements.mark-complete WAIT-01` worked.
- These worked: `roadmap.update-plan-progress 69` (2 of 6 summarized), `state.record-metric`, `state.add-decision` (3) and `state.record-session`.
- `state.advance-plan` refused, as for 69-01. STATE.md has no `Current Plan: N of M` line.
- `state.update-progress` was skipped: STATE.md has no `Progress:` line.
- I did not edit STATE.md by hand. The orchestrator must put the plan position into STATE.md.

## Self-Check: PASSED

- Both logs exist. Commits `9072316c`, `07629fdf`, `3b93cd79`, `3fd34e64`, `a3d47de0`, `355bc4ab` and `6158c7bd` are in HEAD.

## Known Stubs

None. `pause_watch` and the three readers of `Patience` have no production caller yet, on purpose: Plans 69-03..69-05 use them. They are tested (`pause_watch_*`).

## Threat Flags

None. No new endpoint, auth path, file access or schema change. T-69-03: the tracer test, the `StartArgs` GUARD gate (0) and M8. T-69-04: the `w01_*` tests, the stop test, and the `WAKE` cap. T-69-05: the failed-start test asserts that the process part stays clear. T-69-SC: no dependency change.
