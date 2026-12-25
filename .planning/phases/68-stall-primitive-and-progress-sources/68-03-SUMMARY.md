---
phase: 68-stall-primitive-and-progress-sources
plan: 03
subsystem: chunk-store, slicefs
tags: [busy-mark, stall, STALL-03]
requires: []
provides:
  - chunk_store::mark_store_busy / clear_store_busy / take_store_busy (thread-local busy mark)
  - timed_out sets the mark where the store wait ends
affects: [phase 71 (commit waits on a busy store)]
tech-stack:
  added: []
  patterns: [thread-local mark moved to the crate that builds the error]
key-files:
  created: []
  modified:
    - crates/chunk-store/src/lib.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
decisions:
  - "The slicefs mark functions stay as thin wrappers (same names, same call sites), as CONTEXT decided."
metrics:
  tasks_planned: 2
  tasks_complete: 2
  tasks_partial: 0
status: complete
actuals:
  tasks: 2
  commits: 4
plan_head_before: 78d4f426fc10aef0b43ea3bb1f5f8302a296e6fb
plan_head_after: a7c83571f5838e35ace2ee75ec60ab0534c1d372
commits: 4
completed: 2026-12-24
---

# Phase 68 Plan 03: Busy mark in chunk-store Summary

The busy mark now lives in chunk-store and `timed_out` sets it where the store wait ends. The slicefs mark functions are thin wrappers. The commit test asserts the contract of criterion 4 (see "Finding and decision").

## What was done

- Task 1 (`fa2d7c14`): `STORE_BUSY` thread-local and `mark_store_busy`, `clear_store_busy`, `take_store_busy` in `crates/chunk-store/src/lib.rs`. `timed_out` calls `mark_store_busy()`. Two tests in `mod store_busy_tests`: `a_store_wait_timeout_sets_the_busy_mark_for_any_error_type` (also shows `LeaseLost` and `Stopped` do not set it) and `the_busy_mark_is_per_thread_and_take_clears_it`. Both pass.
- Task 2, part 1 (`c1b98153`): in `crates/slicefs/src/filesystem.rs` the local `STORE_BUSY` is gone. `note_store_busy`, `clear_store_busy`, `take_store_busy` and `mark_store_busy_for_test` keep names and callers and call chunk-store. `handlers.rs` and `retry.rs` are untouched. No dependency changed.

The commit text names the behavior change: a busy put in an attempt whose error was not marked before is now marked, so the retry loops try it again within their existing limits, and the flusher may report `Busy` where it reported `Failed`.

## Verification

- `cargo test -p chunk-store --lib` store_busy tests: 2 passed.
- `cargo test -p slicefs-cli --test store_busy_tests`: all 10 tests pass (9 existing, unchanged, and the new commit test).
- `cargo test -p slicefs --lib`: 739 passed, 0 failed.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0).
- `scripts/safety/clippy.sh`: result=ok.
- `git diff 78d4f426 -- Cargo.lock crates/*/Cargo.toml`: empty.

## Finding and decision: commit test

Task 2 asks for `a_commit_that_meets_a_busy_store_keeps_the_busy_mark` with `Err(MetaError::Corrupted(_))`. In this rig the commit gives `MetaError::Io` instead:

```
busy=true took=150ms res=Err(Io(Custom { kind: TimedOut, error: StoreWaitTimeout("the chunk store waited 150 ms for a free upload slot of a pack") }))
```

The tree-apply puts of `finish_inner` (`crates/metadata/src/store.rs` about line 1278) use `?` and keep the `io::Error` type, so they fail before the `NodeWriter` path (`:1337`) that makes `Corrupted(String)`. I stopped, as the plan's rule says.

Decision (option 1, by the orchestrator, 2026-12-24): the test asserts the contract of criterion 4, not a fixed type. The commit gives an error (any `MetaError`, printed), it waited at least one slot wait on the manual clock, and `take_store_busy()` is true on the commit thread and false after the take. The mark is cleared after the fill, so the test cannot pass with no mark from the commit. The `Corrupted(String)` path is covered by the chunk-store test `a_store_wait_timeout_sets_the_busy_mark_for_any_error_type`. The full commit retry is Phase 71.

Result: the test passes 3 of 3 runs; all 10 tests of `store_busy_tests` pass; `scripts/time-inventory.sh --gate` exits 0.

## Deviations from Plan

- [Decision] The commit test asserts "any `MetaError`" instead of `Corrupted(_)` (see above). The rig is as the plan shapes it.
- No other deviation. Task 1 tests passed at the first run; the RED step was not run as a separate step.

## Known Stubs

None.

## Threat Flags

None. T-68-08 mitigation shown: only `timed_out` sets the mark; `LeaseLost` and `Stopped` do not; the mark is per thread.

## Self-Check: PASSED

- `crates/chunk-store/src/lib.rs`, `crates/slicefs/src/filesystem.rs`: found.
- Commits `fa2d7c14`, `c1b98153`, the test commit: in HEAD.
