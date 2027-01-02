---
phase: 70-engine-slot-wait-734
plan: 01
subsystem: testing
tags: [storage-engine, chunk-store, slicefs, slot-wait, red-first, manual-clock]
status: complete

requires:
  - phase: 69-patient-waiters-in-the-mount
    provides: SlowBackend e2e rig, Helpers, script_on, retry_or_park with the mount park
provides:
  - Turnstile test backend (holds the next n pack writes by count; release_one, fail_one, open)
  - two-writer rig on one Store (one shared Store::progress) and two-front rig on clones of one Store
  - criterion tests of SC1-SC4, red on the phase base 030a3894, committed ignored with their owning plan
  - guard tests that pass on the base (cases 2 and 3 ten rounds, upload-end and upload-failure wakes, eight big-chunk file writers)
  - slow_mount_with(tuning) and Helpers::start_with(len) in patient_wait_tests.rs
  - four red logs in the phase folder
affects: [70-02, 70-03, 70-04, 70-05, 70-06, 70-07]

actuals:
  tokens: 25272
  tasks: 4
  commits: 5
plan_head_before: 04c365debcdd7f74306bf34ad05e97414a189c9a
plan_head_after: 6dfd5d14bc4bd8c4f37340c2b6faad3934f288c6

tech-stack:
  added: []
  patterns:
    - "Put under test on its own non-scoped thread; result and clock time on a channel; real-time EVENT bound with a watchdog line"
    - "Script of timed events as a tracked loop of the ManualClock"
    - "Detect a wait on the clock by the slice record of a named thread (ManualClock::describe or a Spy mark)"

key-files:
  created:
    - crates/storage-engine/tests/upload_slots.rs
    - crates/chunk-store/tests/upload_slots.rs
    - crates/slicefs-cli/tests/upload_slot_waits.rs
    - .planning/phases/70-engine-slot-wait-734/70-01-red-sc1.log
    - .planning/phases/70-engine-slot-wait-734/70-01-red-engine.log
    - .planning/phases/70-engine-slot-wait-734/70-01-red-front.log
    - .planning/phases/70-engine-slot-wait-734/70-01-red-mount.log
  modified:
    - crates/chunk-store/src/file.rs (tests module only)
    - crates/slicefs/src/patient_wait_tests.rs

key-decisions:
  - "70-01: the case-2 rig uses large_object_min 8 KiB and objects of 9000 bytes, not 1024 and 1500: large_object_min below the default small_object_max (4 KiB) is BadInput"
  - "70-01: the eight-writer file test passes on the base, so it is an active guard (Plan 70-04, M24)"
  - "70-01: the big-chunk e2e test uses the default pack size (no pack_objects 4), so no ordinary pack upload blocks a request or park thread in the held backend off the clock"

requirements-completed: []  # ENG-01..03 are not met by this plan: it adds only the red tests and guards; Plans 70-02..70-06 make them green.

duration: 40min
completed: 2026-12-26
---

# Phase 70 Plan 01: Red-first criterion tests of the engine slot wait Summary

**Criterion tests of SC1-SC4 at the unit, integration and e2e levels (a `Turnstile` backend, a two-writer rig on one `Store`, a mount rig with large slots held), each red on base `030a3894` for the reason of the old 10 s rule, committed ignored with the plan that makes it green; the guards pass on the base.**

## Performance

- **Duration:** about 40 min
- **Started:** 2026-12-26T02:02:59Z
- **Completed:** 2026-12-26T02:43Z
- **Tasks:** 4 of 4
- **Files:** 5 test files (one of them only in its `#[cfg(test)]` module), 4 logs

## Accomplishments

- `crates/storage-engine/tests/upload_slots.rs`: `Turnstile`, `Spy` (with the `whole` switch, off here), the rig `Two`, and 9 tests (5 ignored, 4 guards).
- `crates/chunk-store/tests/upload_slots.rs`: two fronts on clones of one `Store`; 3 ignored tests and the eight-writer guard. `file.rs` tests module: the `WINDOW` test.
- `crates/slicefs/src/patient_wait_tests.rs`: `slow_mount_with`, `Helpers::start_with`, `end_one_upload`, `eng_script`, and 2 ignored e2e tests.
- `crates/slicefs-cli/tests/upload_slot_waits.rs`: the rig with no short slot wait and a `progress` handle; 2 ignored tests (flusher step, commit).

## Red runs on the base (old-rule reasons)

| Test | Owner | Result on 030a3894 |
|------|-------|--------------------|
| `sc1_case1_a_put_waits_through_ten_rounds_of_store_progress` | 70-03 | FAILED: `Err(Busy(10s))` at 10 s, round 1 |
| `sc1_case1_a_put_gives_busy_at_exactly_the_stall_limit_with_no_progress` | 70-03 | FAILED: `Err(Busy(10s))` at 10 s, not `Busy(60s)` |
| `sc1_case2_a_large_put_gives_busy_at_exactly_the_stall_limit_with_no_progress` | 70-03 | FAILED: no Busy at the stall limit, the wait of case 2 has no limit |
| `sc1_case3_a_backpressure_put_gives_busy_at_exactly_the_stall_limit_with_no_progress` | 70-03 | FAILED: no Busy at the stall limit, the wait of case 3 has no limit |
| `sc2_a_waiting_put_wakes_at_a_lost_lease_with_no_clock_move` | 70-05 | FAILED: the waiting put did not end at the lost lease |
| `sc1_a_front_put_waits_while_another_front_of_the_store_ends_uploads` | 70-04 | FAILED: `TimedOut` "the chunk store waited 10 s for a free upload slot" |
| `sc3_the_lease_renews_while_a_put_waits_through_three_stall_periods` | 70-04 | FAILED: the same 10 s busy error before the first renewal check |
| `sc2_close_wakes_a_waiting_put_and_returns` | 70-05 | FAILED: the waiting put did not end at close() |
| `file::tests::window_is_free_while_a_big_chunk_cut_waits_for_a_large_slot` | 70-06 | FAILED: WINDOW is held while the cut waits for a slot |
| `e2e_eng03_a_big_chunk_write_hands_back_parks_completes_and_reads_back` | 70-04 | FAILED: the first attempt did not hand back at 10 s; it waits off the clock with no limit (a control run with no large chunks returns at once, so the block is the case-2 slot wait) |
| `e2e_eng03_a_release_on_a_mount_gets_no_hand_back_and_waits_while_uploads_end` | 70-04 | FAILED: the release gave `Err(5)` (EIO) after 10 s |
| `a_flusher_step_waits_for_a_slot_while_uploads_end` | 70-04 | FAILED: busy step after 10 s (`busy: 1`) |
| `a_commit_waits_for_a_slot_while_uploads_end` | 70-04 | FAILED: `TimedOut` 10 s error |

The "at" times of the front tests show the clock time when P sent its result (59 s, 15 s), not the time of the busy error. The error text says 10 s.

Guards (active, green on the base): `sc1_case2_..._waits_through_ten_rounds_...`, `sc1_case3_..._waits_through_ten_rounds_...`, `sc2_..._upload_end_...`, `sc2_..._upload_failure_...`, and `eight_file_writers_with_big_chunks_store_all_while_uploads_end_every_59_s` (it passed on the base: a guard, Plan 70-04 M24).

Rig checks (not committed; the file was put back with `git checkout`): with a temporary default `slot_wait` of 60 s the case-1 stall test passed (exact limit read); with 900 s the case-1 ten-round test and the front ten-round and renewal tests passed; with 200 s the flusher and commit tests passed. These runs prove the rig mechanics, not the new rule.

## Task Commits

1. **Task 1: Turnstile, two-writer rig, SC1 case-1 pair** - `f34e7c59` (test)
2. **Task 2: SC1 cases 2 and 3, SC2 engine wakes** - `10ea8980` (test)
3. **Task 3: front tests and the WINDOW test** - `2aaa9cd5` (test)
4. **Task 4: e2e mount tests, flusher and commit tests** - `469637f7` (test)
5. **Clippy fix (cloned_ref_to_slice_refs) in the engine tests** - `6dfd5d14` (test)

## Gates

- `cargo test -p storage-engine --test upload_slots`: 4 passed, 5 ignored.
- `cargo test -p chunk-store --test upload_slots`: 1 passed, 3 ignored. `-p chunk-store --lib`: 82 passed, 1 ignored.
- `cargo test -p slicefs --lib`: 809 passed, 2 ignored. `-p slicefs-cli --test upload_slot_waits`: 2 ignored.
- `cargo check --workspace --all-targets`: ok.
- `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0 (unclassified=0, fixed-wait=0, busy-wait=0, unmarked=0).
- `scripts/safety/clippy.sh` (stable): `result=ok` after the fix in commit 5. `MODEL_CRATES=chunk-store scripts/safety/model.sh`: `MODEL ok` (the new test in `file.rs` builds under `--cfg loom` with no gate).
- `git diff --name-only 030a3894 -- crates/`: the 5 files of this plan. `git diff --quiet 030a3894 -- Cargo.lock crates/*/Cargo.toml`: exit 0.
- The production part of `file.rs` (before its `#[cfg(test)]` line) is identical to `030a3894`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Case-2 tuning: `large_object_min` 8 KiB, large objects of 9000 bytes**
- **Found during:** Task 2
- **Issue:** the plan gives `large_object_min: 1024` and objects of 1500 bytes. The default `small_object_max` is 4 KiB, and writer.rs:1732 refuses `small_object_max > large_object_min` (`BadInput`).
- **Fix:** `large_object_min: 8 << 10` and `LARGE = 9000` (fields that the plan allows); the objects of writer B (1500 bytes) stay small.
- **Commit:** `10ea8980`

**2. [Rule 3 - Blocking] Big-chunk e2e test: no `pack_objects: 4`**
- **Found during:** Task 4
- **Issue:** with `pack_objects: 4`, the ordinary chunks of the write fill an ordinary pack whose upload runs on the request (or park) thread into the held backend: a wait off the clock that hangs the clock, not the case-2 slot wait.
- **Fix:** the default pack size (32 MiB, 16 Ki objects); only the large slots are full (helpers of 16 KiB objects via `Helpers::start_with`).
- **Commit:** `469637f7`

**3. [Rule 3 - Blocking] e2e first attempt on its own thread, not in `manual.drive`**
- **Issue:** on the base the case-2 wait is off the clock, so `drive` would hang (its pump cannot settle and the attempt never returns).
- **Fix:** the first attempt runs on a named thread; the test waits (event, 10 s) until it has a slice record on the clock (`ManualClock::describe`), then moves the clock 1 s at a time and waits for the return when the attempt has left its wait. On the base the red text is "the first attempt did not hand back at 10 s: it does not wait for a slot on the clock (a wait with no limit)".

**4. [Rule 3 - Blocking] `WINDOW` test detection**
- **Issue:** the seams that the plan names (`slot_waits` of the writer, a Spy mark) are not reachable from the `file.rs` tests module on the base (the writer is private to the front, and case 2 does not slice on the base).
- **Fix:** a `CutMark` hasher marks the hash of an object above 1 MiB on the thread `cut` (on the base the put waits after the hash with `WINDOW` held), and a `CutClock` marks a slice of the thread `cut` (the pre-wait of D-08 in Plan 70-06). The test waits for either mark, then polls `WINDOW.try_lock()`. `MemShared::hold_with_no_cap(true)` keeps the 10 s real-time cap of the hold from ending it; a drop guard ends the hold also on a panic.

**5. [Rule 3] `release_one` and `fail_one` of the engine `Turnstile` came in Task 2, not Task 1**
- **Issue:** Task 1 uses neither; clippy runs with `-D warnings` (dead code).

**6. [Rule 1] Clippy `cloned_ref_to_slice_refs` in two engine tests**
- **Fix:** `std::slice::from_ref(&data)`. **Commit:** `6dfd5d14`

### Other notes

- Cases 2 and 3 call `wait_turn(&p, false)`: on the base they wait off the clock, so there is no slice to wait for. Plan 70-03 can set it to `true` when the wait moves to the clock (a stronger check, allowed by the plan).
- `70-01-red-mount.log`: the seed of the slicefs rig prints a root id with `roots::print_line` (a direct write to stdout that the test harness does not capture), so for the two `e2e_eng03_` tests the word `FAILED` is on the line after `... <id>`. The plan grep `name.* \.\.\. FAILED` counts 2 of 4 in that log; the log says this in a header line, and both tests show `FAILED` and their panic text. The log was not edited in any other way.
- `state.advance-plan` was skipped (STATE.md has no "Current Plan" line). `requirements.mark-complete` was skipped: this plan adds only tests, and ENG-01..03 are not met yet.

## Known Stubs

None.

## Next Phase Readiness

- Plans 70-02..70-06 remove the ignore of their own tests (see the ownership table of the plan).
- Plan 70-02 changes `slow_mount()`; `slow_mount_with` keeps the new tests off the short slot wait.
- In the new rule, `fill_open_pack` / `fill_to_the_cap` get their busy error only at the stall limit (60 s) or by a hand-back scope; the drive limits of the new tests allow 60 s.

## Self-Check: PASSED

- All 9 files of the plan exist; commits `f34e7c59`, `10ea8980`, `2aaa9cd5`, `469637f7`, `6dfd5d14` are ancestors of HEAD.
