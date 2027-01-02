---
phase: 72-pessimistic-step-fallback-655
plan: 01
subsystem: filesystem-write-path
tags: [step-fallback, step-policy, di, counters, tracer, spike, red-first, mutation-check]

requires:
  - phase: 69-patient-waiters-in-the-mount
    provides: wait_step on Stall (no STEP_WAIT_MAX), the rig and Held helper of patient_wait_tests
  - phase: 67-evidence-counters-and-red-tests
    provides: BusyCounters / BusySnapshot, the 16-drop EVID-01 test
provides:
  - "StepPolicy trait (Off, After(K)) injected with SliceFsFilesystem::set_step_policy; default After(3)"
  - "Tries: the drops in a row of one call, with the counters; fallback is per call"
  - "the locked stream step (stream_step_fallback) for the in-order arm of write_in_cell (site A)"
  - "steps_dropped and step_fallbacks counters in BusyCounters / BusySnapshot"
  - "the D-02 part (b) verdict: a parked locked step blocks only its own file"
affects: [72-02, 72-03, 72-04, 72-05, 72-06, 72-07, 72-08]

actuals:
  tokens: 12500   # chars/4 over the diff of the plan (49934 chars, git diff plan_head_before..HEAD -- crates)
  tasks: 3
  commits: 3
plan_head_before: 38ec22e66d97ee6c65c000efeace31b1e1ec9fba
plan_head_after: 7f4583c23e522697b78b0bd3c00ed599d6be6ee5

tech-stack:
  added: []
  patterns:
    - "an injected strategy object (Arc<dyn StepPolicy>), no global, no cfg switch on the hot path"
    - "one Tries value per call: the count of dropped steps in a row and the counters in one place"
    - "a locked step is final: Ok(true) publishes, Ok(false) is a bug (EIO with a note, debug panic), never a loop"

key-files:
  created:
    - crates/slicefs/src/step_policy.rs
    - crates/slicefs-cli/tests/step_fallback.rs
    - .planning/phases/72-pessimistic-step-fallback-655/72-01-red-site-a.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-01-red-stress.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-01-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-01-mutations.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/storage-engine/src/busy.rs
    - crates/slicefs-cli/tests/lock_free_io.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - .planning/WINDOWS.md

key-decisions:
  - "StepMode (Unlocked, Settle, Fallback) replaces the bool as_step of stream_step_in. Fallback runs the push hook after its I/O (Open Question 6); Settle (test_destroy) keeps no hook."
  - "Tries borrows the policy and the counters (Tries<'a>), made by SliceFsFilesystem::tries(); no allocation per call."
  - "locked_step_done is a free function that takes the result and the notes, so a unit test reaches it with no cell guard; it pushes the note before the debug_assert."
  - "The interim exit in_a_row >= STEP_TRIES stays in every mode for step kinds with no locked twin (Plan 72-04 removes it)."

patterns-established:
  - "Mutation harness: stage the tests, apply one break to a committed file, run one test with --exact, restore with git checkout; a break is red only if the build worked, one test ran, it panicked and the exit is not 0."

requirements-completed: []  # STEP-01..03 are NOT complete: only site A (in-order stream step) has the fallback. Plans 72-02..72-08 finish them.

duration: 50min
completed: 2026-12-29
status: complete
---

# Phase 72 Plan 01: Tracer of the pessimistic step fallback Summary

**An injected `StepPolicy` (`Off`, `After(K)`, default 3) makes the in-order stream write of a file run its next step with the cell locked after 3 dropped steps, so it succeeds at 16, 17 and 1000 drops (EIO on the base); two new counters and a spike that shows a parked locked step blocks only its own file.**

## Performance

- **Duration:** about 50 min (build of the worktree included)
- **Completed:** 2026-12-29
- **Tasks:** 3 (1 tracer, 2 auto)
- **Files modified:** 9 under `crates/`, 4 logs, `.planning/WINDOWS.md`

## Accomplishments

- Site A (the in-order arm of `write_in_cell`) falls back end to end: policy object, locked stream step, counters. `test_drop_steps` at 15, 16, 17 and 1000 all return `Ok(16 KiB)` with `steps_dropped` +3, `step_fallbacks` +1, `step_tries` +0, and the content right before and after the release.
- `Off` keeps the old rule exactly: 16 drops give EIO, `step_tries` +1, `steps_dropped` +16, `step_fallbacks` +0. The EVID-01 test is rewritten for `Off`, with a twin for the default policy.
- D-02 part (b) passed (see below).
- Red evidence on record: base-red logs for the four in-order tests and the stress case, a one-break tdd-red log (every new test has an entry), and ten mutations red (M1, M2, M3, M8, M9, M10, M11, M18, M19, M20).

D-02 part (b): PASSED. With file A parked in a locked fallback step (cell held, write request holding the gate shared), a read of file B ended at once with no move of the manual clock (`now() == t0`). A reader of file A was seen as a cell waiter (`test_cell_waiters() >= 1`) and a queued commit as a gate waiter (`test_gate_exclusive_waiters() == 1`); both were still blocked before the release and both ended after it (the reader saw both chunks, the cell waiter count went back to 0, the commit got the gate). Counters moved only `step_fallbacks` +1; `step_wait`, `slot_wait` and `step_tries` did not move. No rank panic in a debug build, no lock cycle. Part (a) (a locked step whose store I/O makes no progress ends at the stall limit) follows in Plan 72-02. M19 (the locked step also holds the `readers` lock, which every read takes) makes the read of B time out, so the test can fail.

## Task Commits

1. **Task 1 (tracer): policy, locked in-order step, counters, base-red tests** - `d04e3fe4` (feat)
2. **Task 2: D-02 spike part (b) and M19** - `aab4bb3d` (test)
3. **Task 3: policy tests, fakes, locked-step helper, tdd-red and mutation logs** - `7f4583c2` (test)

**Plan metadata:** the commit of this SUMMARY and the state files (docs).

## Red evidence

| Item | Log | Result |
|------|-----|--------|
| `sites_a_in_order_drop_16/17/1000` | `72-01-red-site-a.log` | FAILED with `Err(5)` on the base; `_15` ok (declared control) |
| `short_one_file_drop_every_1` | `72-01-red-stress.log` | FAILED on the base (EIO mismatches); still red after this plan (sites B, C, D and the other step kinds have no fallback yet), so it is `#[ignore = "red until 72-05: STEP-03 drop_every 1"]` and a skipped-test entry is in `.planning/WINDOWS.md` |
| all other new tests | `72-01-tdd-red.log` | one-break FAILED runs (8 breaks, 22 FAILED lines) |
| mutations | `72-01-mutations.log` | M1, M2, M3, M8, M9, M10, M11, M18, M19, M20: all `RESULT Mn: red`, tree clean after each restore |

M18 note: the break returns `Ok(())` from the helper for a locked `Ok(false)` (the caller would go on as if the step published); the unit test catches it with `catch_unwind` in debug builds and expects `Err(EIO)` in release builds.

## Files Created/Modified

- `crates/slicefs/src/step_policy.rs` - `StepDecision`, `StepPolicy`, `Off`, `After`, `STEP_TRIES`, `STEP_FALLBACK_AFTER_DEFAULT`, and the decision-table unit tests.
- `crates/slicefs/src/filesystem.rs` - `Tries`, `StepMode`, `locked_step_done`, `stream_step_fallback`, `set_step_policy`, `step_policy` field (end of the struct), `write_in_cell` and `cap_step` on `Tries`, doc updates (`stepping`, push hook).
- `crates/storage-engine/src/busy.rs`, `crates/slicefs/src/handlers.rs` - `steps_dropped`, `step_fallbacks` at the end of both structs; the exhaustive literal fixed.
- `crates/slicefs-cli/tests/step_fallback.rs` - site A criterion tests and policy tests with the fakes `AlwaysLocked` and `Counting`.
- `crates/slicefs-cli/tests/lock_free_io.rs` - EVID-01 test rewritten for `Off`; twin for the default policy.
- `crates/slicefs-cli/tests/stress_harness.rs` - `short_one_file_drop_every_1` (ignored, red until 72-05).
- `crates/slicefs/src/patient_wait_tests.rs` - `rig_with`, `AlwaysLocked`, the spike test.

## Decisions Made

See `key-decisions` above. The fallback is per call (D-07) because `Tries` is built once per `write_in_cell` call. `Off` and the interim exit both give EIO at 16 for every step kind; the in-order arm is the only one that uses `Locked` in this plan.

## Deviations from Plan

### Auto-fixed Issues

None needed (Rules 1-3 did not trigger).

### Differences from the plan text (no behavior risk)

1. **`lock_wait_rows`** needs `--features lock-stats` (its file is `#![cfg(feature = "lock-stats")]`); the plan's command runs 0 tests. Run with the feature: 4 passed.
2. **The decision-table unit tests** are in the Task 1 commit (the module needed them), not in Task 3. Task 3 added their tdd-red entries.
3. **tdd-red breaks** differ from the plan's examples: `After::decide` never locks, `Off::decide` never gives up, `After::decide` always locks, `set_step_policy` ignores its argument, the default policy is `Off`, the default constant is 4, `locked_step_done` returns `Ok(())` or drops the errno. At the advisor's review three tests had no entry; entries were added for them.
4. **The stress case stays red** after Task 1, as the plan allowed: it is ignored, and the ignore is recorded in the Broken-windows ledger.
5. **The mutation log note**: M19 ran with the Task 2 test staged but not yet committed, and the nine mutations of Task 3 ran with the Task 3 tests staged. "Clean" means no unstaged change under `crates/`. The log says so.
6. **`time-inventory.sh --gate`** exited 1 once, in a combined command, with no output kept; it exited 0 in 17 later runs on the same tree (and 0 before). The cause is not known. See "Issues".

## Known Stubs

None. The only stub-like item is by design: the interim `in_a_row >= STEP_TRIES` exit in `write_in_cell` and the post-apply loop, which serves the step kinds that have no locked twin; Plan 72-04 removes it. `drain_lined_up` and `setattr_size_open` still count their own `drops` (Plan 72-05).

## Threat Flags

None new. T-72-01 (the cell lock across one bounded step, only after K drops) is mitigated and shown by the spike: another file is not blocked; T-72-02 (`Ok(false)` never loops) by `locked_step_done` and M18. No package was added: `git diff 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is empty.

## Verification

- `step_fallback` 8 passed; `lock_free_io` 33; `flusher_tests` 28; `lock_wait_rows` (with `lock-stats`) 4; `rebase_step_tests` 4; `store_busy_tests` 20; `patient_waits` 3; `stress_harness` 7 passed, 7 ignored (the new case among them); `-p slicefs --lib` 867; `-p storage-engine --lib` 162; `patient_wait_tests` 52. The old drop-hook tests pass with no edit.
- Gates: `time-inventory.sh --gate`, `storage-inventory.sh --gate`, `fault-ledger.sh --strict` and the clippy gate exit 0.

## Owner questions (one-way doors)

- New public Rust items: `slicefs::step_policy::{StepDecision, StepPolicy, Off, After, STEP_TRIES, STEP_FALLBACK_AFTER_DEFAULT}`, `SliceFsFilesystem::set_step_policy`, and two new public fields in `BusyCounters` / `BusySnapshot`. A program that builds `BusySnapshot { .. }` with every field named breaks at compile time (use `..Default::default()`). Undo touches every caller.

## Issues

- One non-reproducible exit 1 of `scripts/time-inventory.sh --gate` (see deviation 6); issue #892 is open for it.

## Next Phase Readiness

Plan 72-02 can build the config key and the `App` wiring on `set_step_policy`, and run D-02 part (a). Plan 72-04 adds the locked twins of the other step kinds and removes the interim exit; Plan 72-05 moves `drain_lined_up` and `setattr_size_open` onto `Tries` and un-ignores the stress case.

## Self-Check

PASSED: the six created files exist and the three task commits (`d04e3fe4`, `aab4bb3d`, `7f4583c2`) are ancestors of HEAD.
