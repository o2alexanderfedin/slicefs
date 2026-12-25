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
decisions:
  - "The slicefs mark functions stay as thin wrappers (same names, same call sites), as CONTEXT decided."
metrics:
  tasks_planned: 2
  tasks_complete: 1
  tasks_partial: 1
status: partial
actuals:
  tasks: 1
  commits: 2
plan_head_before: 78d4f426fc10aef0b43ea3bb1f5f8302a296e6fb
plan_head_after: c1b981539f30891e7ba99de01f9540a90a0daef6
commits: 2
completed: 2026-12-24
---

# Phase 68 Plan 03: Busy mark in chunk-store Summary

The busy mark now lives in chunk-store and `timed_out` sets it where the store wait ends. The slicefs mark functions are thin wrappers. One planned test (the commit case) could not be written as the plan describes. See "Open finding".

## What was done

- Task 1 (`fa2d7c14`): `STORE_BUSY` thread-local and `mark_store_busy`, `clear_store_busy`, `take_store_busy` in `crates/chunk-store/src/lib.rs`. `timed_out` calls `mark_store_busy()`. Two tests in `mod store_busy_tests`: `a_store_wait_timeout_sets_the_busy_mark_for_any_error_type` (also shows `LeaseLost` and `Stopped` do not set it) and `the_busy_mark_is_per_thread_and_take_clears_it`. Both pass.
- Task 2, part 1 (`c1b98153`): in `crates/slicefs/src/filesystem.rs` the local `STORE_BUSY` is gone. `note_store_busy`, `clear_store_busy`, `take_store_busy` and `mark_store_busy_for_test` keep names and callers and call chunk-store. `handlers.rs` and `retry.rs` are untouched. No dependency changed.

The commit text names the behavior change: a busy put in an attempt whose error was not marked before is now marked, so the retry loops try it again within their existing limits, and the flusher may report `Busy` where it reported `Failed`.

## Verification

- `cargo test -p chunk-store --lib` store_busy tests: 2 passed.
- `cargo test -p slicefs-cli --test store_busy_tests`: all 9 existing tests passed with the wrappers in place (no limit raised, no test changed).
- `cargo test -p slicefs --lib`: 739 passed, 0 failed.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0).
- `scripts/safety/clippy.sh`: result=ok.
- `git diff 78d4f426 -- Cargo.lock crates/*/Cargo.toml`: empty.

## Open finding (halt of the plan's own rule): commit test not written

Task 2 asks for `a_commit_that_meets_a_busy_store_keeps_the_busy_mark` and says: if the commit gives another `MetaError` variant, stop and report, and do not change the rig.

I wrote the test as the plan shapes it (rig `pack_objects = 64`, new entry "dirty", `fill_to_the_cap`, clear mark, `commit()`). Result in this rig:

```
busy=true took=150ms res=Err(Io(Custom { kind: TimedOut, error: StoreWaitTimeout("the chunk store waited 150 ms for a free upload slot of a pack") }))
```

- The commit does wait for a slot (150 ms on the manual clock) and the mark is true on the commit thread.
- The error is `MetaError::Io`, not `MetaError::Corrupted`. The first new-node puts of `finish_inner` are the tree applies (`apply_batch` at `crates/metadata/src/store.rs:1278-1281`). They use `?` and keep the `io::Error` type, so they fail before the `NodeWriter` path (`:1337`, the root record and commit object puts) that makes `Corrupted(String)`.
- So the plan's assumption "the commit's put errors become `Corrupted`" does not hold for the tree-apply puts. Only the root-record and commit-object puts, and the sync steps (`:1359-1371`), produce `Corrupted(String)`.

I removed the test (not committed) and did not change the rig. Options for the owner or the planner:
1. Accept that criterion 4 is shown for the type-kept `Io` commit error plus the chunk-store test with a `String`-formatted error (test 1 covers the "type lost" case at the source level), and write the commit test with `Err(_)` and the mark true.
2. Build a rig where the tree applies find room and only the root-record or commit-object put meets the full slots. This needs a precise object count and is fragile; it needs a design decision.
3. Phase 71 decides, because it owns the commit wait.

## Deviations from Plan

- [Halt] The commit test of Task 2 was not committed (see above). Acceptance items for the test (`grep -c "fn a_commit_that_meets_a_busy_store_keeps_the_busy_mark"` = 1, `chunk_store::clear_store_busy()` in the test file) are not met.
- No other deviation. Task 1 tests passed at the first run; the RED step (tests failing before the functions exist) was not run as a separate step.

## Known Stubs

None.

## Threat Flags

None. T-68-08 mitigation shown: only `timed_out` sets the mark; `LeaseLost` and `Stopped` do not; the mark is per thread.

## Self-Check: PASSED

- `crates/chunk-store/src/lib.rs`, `crates/slicefs/src/filesystem.rs`: found.
- Commits `fa2d7c14`, `c1b98153`: in HEAD.
