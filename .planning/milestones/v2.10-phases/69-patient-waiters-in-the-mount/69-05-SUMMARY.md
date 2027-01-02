---
phase: 69-patient-waiters-in-the-mount
plan: 05
subsystem: mount-waits
tags: [stall-limit, retry-park, patience, stop-flag, manual-clock, mutation-check]
status: complete

requires:
  - phase: 69-02
    provides: "request::Patience, Verdict, NO_PART, fs.stall_limit(), test_set_stall_limit"
  - phase: 69-03
    provides: "sliding request Deadline (shared atomic, extend on progress); nested ManualClock tracks"
  - phase: 69-04
    provides: "retry_busy (the blocking busy-retry; the park was the last reader of store_busy_limit)"
provides:
  - "retry::Item holds patience: Option<Patience> (started in retry_or_park before the first attempt); Item::new(p, wait) is pub(crate)"
  - "The retry thread checks the Patience before each attempt and after each busy one; the pause is cut to p.left(); a stopped head is due at once (one last attempt)"
  - "RetryPark::admit on Patience: parked_queue_space at stall or deadline; a stop and a closed park count nothing"
  - "The space wait takes a clock track; freed bytes and the close call runs() on it before the notify (Shared::space_freed)"
  - "No fixed busy window: STORE_BUSY_RETRY_MAX, store_busy_limit_ms, store_busy_limit(), test_set_store_busy_limit are gone"
  - "No Plan 69-01 test is still ignored"
affects: [69-06, 71]

key-files:
  created:
    - .planning/phases/69-patient-waiters-in-the-mount/69-05-tdd-red.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-05-red-integration.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-05-mutations.log
  modified:
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/request.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs
    - crates/storage-engine/src/busy.rs

key-decisions:
  - "The retry thread checks the Patience before each attempt too: an item whose time is up makes no attempt, and an item that waited behind another head sees the progress and keeps its deadline (research pitfall 8)"
  - "Only a stop makes a head due early; progress does not (as in 69-04): the round rigs assume no attempt runs during a round"
  - "The park space wait has a clock track, and space_freed calls runs() under the state lock before the notify, as has_work does for the retry thread: the cure of an i02 flake on the manual clock; the system clock does not track, so production does not change"
  - "At unmount (destroy sets the stop flag first) a parked request gets one last attempt and then EIO if the store is still busy; before, the park retried it until it was done"

requirements-completed: [WAIT-02]

actuals:
  tokens: 22412
  tasks: 3
  commits: 7
plan_head_before: 04e69a6b6f4bf3eb041237d9f040a5e3be74743d
plan_head_after: 205521c8fa9400999c269ed8a897df21ece48bea
commits: 7

duration: 51min
completed: 2026-12-25
---

# Phase 69 Plan 05: The park on `Patience` Summary

**A parked request now waits on one `Patience` from before its first attempt to its last. It waits while the store makes progress, gives up exactly `stall_limit` after the last progress (`busy_limit`, or `request_deadline` in a scope), and ends at once at a stop after one last attempt. The parked-queue space wait follows the same rule (`parked_queue_space`). The fixed 60 s busy window is gone from the code.**

## Performance

- **Duration:** about 51 min (2026-12-25T11:46Z to 12:37Z)
- **Tasks:** 3 of 3
- **Files:** 8 source and test files changed, 3 logs created

## Task Commits

1. **Task 1 (tracer): a parked request waits on one `Patience`**: `607d1df8`
2. **Task 2: the space wait on `Patience`; the fixed busy window goes**: `34f5a3a9`
3. **Fix of the round script `space_rounds`** (found by mutation M30): `abd761c9`
4. **Task 3: mutation log**: `31fe009e`
5. **`destroy_drains_the_park` under the stop rule**: `6abd0999`
6. **First SUMMARY and state**: `955c5995`
7. **Statistical mutation row M32 for `space_freed`**: `205521c8`

## What changed

- `Item`:
  - The fields `limit_at` and `deadline` are gone. The new field is `patience: Option<Patience>`.
  - `Item::new(p, wait)` is now `pub(crate)`, because `Patience` is `pub(crate)`. It has no caller outside the crate.
  - `run_attempt` gets the deadline from the `Patience` of the item. That deadline is a clone that shares the time.
- `retry_or_park`:
  - It calls `Patience::start(fs.content(), fs.stall_limit(), request::deadline())` before the first attempt. A request that queues behind other items also gets its `Patience` there.
  - After a busy first attempt it calls `check(NO_PART)`: `Deadline` counts `request_deadline`, `Stalled` counts `busy_limit`, `Stopped` counts nothing. For each of these, `done` runs on the request thread.
  - The log line now says "waits and tries again while the store makes progress".
- `retry_loop`:
  - Before each attempt it checks the item. `Stalled` or `Deadline` gives the item up with no attempt (one count). `Wait` and `Stopped` run the attempt, so a stop gets one last attempt.
  - After a busy attempt it checks the item again. `Wait` sets `due = now + min(pause, p.left())`. Other verdicts give up the item with one count (a stop counts nothing).
  - The helpers are `count_exit` and `give_up_head`. An item with no `Patience` (the loom models) never ends by time.
- `pick`: a head whose stop flag is set is due at once.
- `admit(st, weight, wait: Option<&mut Patience>)`:
  - Each turn checks `closed` first (no count), then the fit, then `check(NO_PART)`.
  - `Deadline` or `Stalled` counts `parked_queue_space`. `Stopped` counts nothing.
  - The slice is `scope.slice(p.left()).min(WAIT_SLICE)`.
- The space wait has a clock track. See deviation 1.
- `filesystem.rs`: `STORE_BUSY_RETRY_MAX`, `store_busy_limit_ms`, `store_busy_limit()` and `test_set_store_busy_limit` are removed.
- `busy.rs`: the docs of `parked_queue_space` and `busy_limit` now name `stall_limit` with no store progress. The field names did not change.
- `retry.rs`: the module doc rules "Memory" and "Time" and the residual-limit note are rewritten. The memory bound is still `QUEUE_BYTES` (8 MiB), plus one `Patience` for each item.
- `request.rs`: the `dead_code` allow on `Patience::deadline` is removed. That method now has its user.

## Tests

| Test | Level | Result |
|------|-------|--------|
| `retry::tests::a_parked_item_gives_up_at_exactly_its_stall_limit` | unit (new) | gives up at exactly 10 s, one `busy_limit` |
| `retry::tests::a_busy_first_attempt_that_took_the_stall_limit_gives_up_at_once` | unit (new) | EIO on the request thread, not parked, one `busy_limit` |
| `retry::tests::an_item_queued_behind_a_parked_head_keeps_its_deadline_while_the_store_makes_progress` | unit (new) | the second request runs at 170 s with a live deadline, `Ok` |
| `retry::tests::a_busy_first_attempt_past_its_limit_counts_busy_limit` | unit (rewritten, `test_set_stall_limit(ZERO)`) | `(1, 0, 0)` |
| `retry::tests::an_item_gives_up_when_its_limit_has_passed` | unit (rewritten, on `Patience`) | one count each; no attempt (deviation 3) |
| `retry::tests::a_park_over_the_bound_ends_at_its_deadline_with_give_up` | unit (rewritten, on `Patience`) | `parked_queue_space` 1 |
| `store_busy_tests::a_parked_write_gives_up_on_the_manual_clock` | integration (rewritten, two runs) | no scope: `busy_limit` 1; scope: `request_deadline` 1, `busy_limit` 0; it asserts that no upload ended while the disk was held |
| `patient_wait_tests::i02_a_write_that_waits_for_park_space_waits_while_real_uploads_end` | integration (new) | red first (EIO at 60.05 s, `69-05-red-integration.log`), green now |
| `w02_a_parked_write_waits_through_five_rounds_of_store_progress`, `w02_a_write_that_waits_for_park_space_waits_through_five_rounds`, `s04_a_stop_ends_a_parked_item_at_once`, `s04_a_stop_ends_a_wait_for_park_space_at_once` | regression (69-01, un-ignored) | green |
| `a_parked_write_waits_while_real_uploads_end` (cli) | integration (69-01, un-ignored) | green |
| `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` | end to end (69-01, SEAM OK, un-ignored) | green |
| `fuse_callbacks::tests::destroy_drains_the_park` | unit (rewritten, deviation 4) | `Ok` reply sent by `destroy` |

## Verification

| Check | Result |
|-------|--------|
| `cargo test -p slicefs --lib` | 786 passed, 0 ignored (69-04 end: 777 / 5) |
| `cargo test -p chunk-store --lib` | 82 passed |
| `cargo test -p slicefs-cli --lib` | 87 passed |
| `--test store_busy_tests --test lock_free_io --test reply_after_locks --test patient_waits` | 11, 32, 2, 3 passed |
| The 8 new or un-ignored park tests, 40 runs in a row (after deviation 1) | 40 of 40 green |
| `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | MODEL ok (11 models), after Task 1, after Task 2 and on the final tree |
| `RUST_STABLE=stable scripts/safety/clippy.sh` | CLIPPY result=ok, UNSAFE result=ok (on the final tree) |
| `scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 |
| `cargo check --workspace --all-targets` | ok |
| `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml crates/slicefs/src/config.rs crates/storage-engine/src/store.rs` | exit 0 |
| `! git grep -q -e STORE_BUSY_RETRY_MAX -e store_busy_limit -e limit_at -- crates` | exit 0 |
| `! git grep -q 'ignore = "red until 69-0' -- crates` | exit 0 |
| Acceptance greps | `limit_at` 0, `store_busy_limit` 0 (retry.rs and filesystem.rs), `patience: Option<Patience>` 1, `Patience::start(` in `retry_or_park` 1, new test fn 1, `check(NO_PART)` in `admit` 1, `QUEUE_BYTES` still `8 << 20` |

Tracer gate after Task 1 (end-of-phase mode, automated verify only): the Task 1 lib verify ran again on `607d1df8` (21 passed), then Task 2 started.

## TDD

- **RED (Task 1)** is in `69-05-tdd-red.log`. The new and rewritten `retry::tests` ran on the base `retry.rs`, which had the fixed window. Three tests failed on their asserts because of the old 60 s window.
- `a_busy_first_attempt_that_took_the_stall_limit_gives_up_at_once` passed on the base: the old 60 s window from the first attempt also ends a 70 s attempt. The log says this. Its red proof is M27.
- **RED (Task 2, integration)** is in `69-05-red-integration.log`. `i02_...park_space...` ran on the tree after Task 1, where `admit` still used the fixed deadline. The request got EIO at 60.05 s.
- RED and GREEN of each task are in one commit, as in 69-02..69-04. The logs are the red evidence.

## Mutation check (`69-05-mutations.log`)

| # | Break | Test | Result |
|---|-------|------|--------|
| M24 | `pick` ignores the stop of a head | `s04_a_stop_ends_a_parked_item_at_once` | red ("the wait did not end at the stop") |
| M25 | `admit` does not check `Patience` | `s04_a_stop_ends_a_wait_for_park_space_at_once` | red ("the wait did not end at the stop") |
| M26 | `head.due = now + head.pause` | `a_parked_item_gives_up_at_exactly_its_stall_limit` | red (10.55 s, not 10 s) |
| M27 | `retry_or_park` starts its `Patience` after the first attempt | `a_busy_first_attempt_that_took_the_stall_limit_gives_up_at_once` | red (no EIO at once) |
| M28 | `admit` counts `parked_queue_space` on `Stopped` | `s04_a_stop_ends_a_wait_for_park_space_at_once` | red ("a stop counts nothing") |
| M29 | the retry thread gives up 60 s after the first attempt, also with progress | `w02_a_parked_write_waits_through_five_rounds_of_store_progress` | red (60.55 s) |
| M30 | `admit` ends at the request deadline only, with no check | `w02_a_write_that_waits_for_park_space_waits_through_five_rounds` | red (60.05 s) |
| M31 | no check before an attempt on the retry thread | `an_item_queued_behind_a_parked_head_keeps_its_deadline_while_the_store_makes_progress` | red (the attempt ran with an expired deadline) |

- The log has 8 distinct `RESULT Mn: red` lines.
- For each row: the build worked, exactly one `--exact` test ran under `timeout 300`, that test failed with a panic on its own assert, and the exit was 101. After each row, `git status --short -- crates` was empty.
- **The IDs are M24-M31, as the plan names them.** The highest ID before this plan is M23 (69-04), so these IDs are new and unique. M17-M20 were used two times before this plan, in 69-03 and in 69-04. This plan does not use them again. The log header says this. I kept the plan's IDs and did not use a `69-05-M1` form, because the verify regex `^RESULT M[0-9]*: red` does not match that form.
- The first run of M30 was red on a script panic, not on its time assert. The fix is deviation 2. The log was then written again, and all 8 rows ran on the fixed tree.
- **M32** is an extra row for deviation 1. It removes the two `space_freed()` calls. It is statistical: red in 4 of 40 runs. Its result line has a different form (`RESULT M32 (deviation 1, statistical): ...`), so the plan's verify still counts exactly 8 rows.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] On a manual clock, a woken space waiter could miss its turn, and `i02` failed 2 times in about 14 runs**
- **Found during:** Task 2, in a repeat run of the new tests.
- **Issue:** The filler ended at 130.05 s and freed its bytes, and the notify woke the waiter in real time. But the clock still had the waiter as "waits until its deadline" (a slice wait in the closure of `drive`). The pump then ran to that deadline (182 s or 187 s) before the waiter looked at the park. The waiter was admitted late, and its item gave up at once with `Deadline`. The debug prints showed `admit ok at 187.05s`, then `pre-check: Deadline`.
- **Fix:** The fix is in the park, not in the test.
  - At its first turn that must wait, `admit` takes a clock track, `space_track`. Each turn it calls `waits(Some(now + left))`, or `waits(None)` when there is no `Patience`. After each wake it calls `runs()`.
  - The track has an `on_due` wake that notifies `space` under the state lock, as `SyncWait::wait_on_until` does (69-03).
  - `Shared::space_freed` calls `runs()` on each live space track. `pop_head` and `close_and_drain` call it under the state lock, before the notify. This is what `has_work` already does for the retry thread.
  - The system clock does not track, so production does not change. No timeout, limit or assert changed.
- **Evidence (statistical, see M32 in the mutation log):**
  - Without the track and `space_freed`: 2 failures in about 14 runs.
  - With the track but without the two `space_freed()` calls: 4 of 40 runs failed, with EIO at 160-175 s.
  - With both: 40 of 40 runs green, two times.
  - So `space_freed` is the cure. No deterministic test holds it (see "Open").
- **Files:** `crates/slicefs/src/retry.rs`. **Commit:** `34f5a3a9`

**2. [Rule 1 - Bug in a test] `space_rounds` did not see a waiter that left before a round (found by M30)**
- `w02_a_write_that_waits_for_park_space_waits_through_five_rounds` needs a round script that holds the clock until the waiter has seen the bump. This is the 360 s problem of 69-02 deviation 1.
  - `step_rounds` cannot be used here: the filler sleeps on the clock in 1 s steps, so `next_deadline()` is never bump + `LIMIT`.
  - `space_rounds` therefore waits for two more `space_waits()` turns. The second turn checked after the bump.
  - It also stops waiting when the waiter has left, that is, when its exit was counted.
- The first version read the exit count at each round. With M30 the waiter left at 60 s, so the script waited at the 118 s round for turns that never came. The script panicked, and the test failed on that panic, not on its time assert.
- **Fix:** read the exit count once, before the wait begins. No assert changed.
- **Commit:** `abd761c9`

**3. [Rule 1 - Changed by design] `an_item_gives_up_when_its_limit_has_passed` asserts no attempt**
- The old assert was "each item made at least one attempt before it gave up". Plan step 3 adds the check before each attempt. So an item whose `Patience` has already stalled, or whose deadline has passed, now gives up with no attempt.
- The assert is now exact: `events(&log, "attempt").is_empty()`. The counts did not change: `busy_limit` 1 and `request_deadline` 1.
- In production the first attempt always runs on the request thread (`retry_or_park`) before an item is parked.

**4. [Rule 1 - Test encoded the old behaviour] `fuse_callbacks::tests::destroy_drains_the_park`**
- **Found during:** the full `cargo test -p slicefs --lib` after Task 3.
- **Issue:** `destroy` sets the stop flag first (69-02). The parked flush now gets one last attempt at once, and it gives up if the store is still busy (research "Trace of destroy"). The old test was busy for 2 retries, then `Ok`, so with the stop it got EIO.
- **Fix:**
  - The retry is now busy until the stop flag is set, and `Ok` after it.
  - The `Ok` assert, the empty-park assert and the shut-down assert did not change.
  - A new assert says that there is no reply before `destroy`.
  - The test now also covers T-69-13: an attempt that succeeds after a stop completes.
- **Commit:** `6abd0999`
- **Behaviour change for the PR body:** at unmount, a parked request on a busy store gets one last attempt and then EIO. Before, the park retried it until it was done or reached its 60 s window. The kernel session has already ended at `destroy`.

**5. [Rule 3] The rewrite of `a_park_over_the_bound_ends_at_its_deadline_with_give_up` came in Task 1, not Task 2**
- `Item::new` changed in Task 1, so the test had to build an item with a `Patience` in Task 1. In Task 1 `admit` still read the fixed deadline through `Item::deadline()`. Task 2 moved it onto `Patience`, and the test did not change again.

**6. [Rule 2] Test helpers that do not panic before the park is empty**
- `advance_to` and `empty_on` in `retry::tests` capture the result first, then empty and drain the park, and assert last. A failed test therefore does not hang in `RetryPark::drop`, which drains on a frozen manual clock.

## Open

- **No deterministic test for `space_freed`.** The only evidence is statistical (M32: 4 of 40 red without it, 0 of 40 with it). A deterministic test needs a view of the phase of a loop of the `ManualClock`. `next_deadline()` also lists the slice wait of the waiter, so it is the same with and without the break. Adding such a view to `storage-engine` was outside the scope of this plan.

## Notes for later plans

- **69-06:** `docs/design/request-handling.md:116,158` still names `STORE_BUSY_RETRY_MAX`. That page belongs to 69-06. The gate of this plan is `-- crates` only.
- **Not run in this plan:** the Linux suite (`scripts/docker-linux-test/run.sh test` with `SLICEFS_TARGET_VOL=slicefs-target-4026934643`), `crash_inproc` and `stress_harness`. Run them at the phase gate. The park change touches every mount that parks a request.
- **Loom-only warnings from earlier plans (not fixed here, out of scope):**
  - The `WaitEnd` import in `request.rs:34` (69-02/69-03).
  - `use storage_engine::Clock as _` in `fuse_callbacks.rs:1334` (69-03).
  - Both are unused under `--cfg loom`. `model.sh` passes.
- **Real time of `cargo test -p slicefs --lib`:** 177 s. The new tests take less than 3 s each.

## State and requirements

- `requirements-completed: [WAIT-02]`. 69-03 did the commit-gate wait and the request deadline. This plan did the parked item and the space wait. `requirements.mark-complete WAIT-02` worked.
- These worked: `roadmap.update-plan-progress 69` (5 of 6 summarized), `state.record-metric`, `state.add-decision` (3) and `state.record-session`.
- `state.advance-plan` refused, as it did for 69-01..69-04 (`plan_position_unreadable`: STATE.md has no `Current Plan: N of M` line). `state.update-progress` was skipped (STATE.md has no `Progress:` line). I did not edit STATE.md by hand.

## Known Stubs

None.

## Threat Flags

None. There is no new endpoint, auth path, file access or schema change.
- T-69-12: `QUEUE_BYTES` is still `8 << 20`. Each item has one `Option<Patience>`. The space-track list holds one `Weak` for each waiter, and dead entries are removed when a new waiter registers.
- T-69-13: one last attempt after a stop (M24). `destroy_drains_the_park` shows that an attempt that succeeds after the stop completes.
- T-69-SC: no dependency change (diff gate).

## Self-Check: PASSED

- The SUMMARY and the three logs exist.
- Commits `607d1df8`, `34f5a3a9`, `abd761c9`, `31fe009e`, `6abd0999`, `955c5995` and `205521c8` are in HEAD.
