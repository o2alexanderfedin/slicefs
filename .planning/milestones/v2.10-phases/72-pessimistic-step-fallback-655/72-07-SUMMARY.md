---
phase: 72-pessimistic-step-fallback-655
plan: 07
subsystem: filesystem-write-path
tags: [step-fallback, real-contender, test-seam, errno, stress-harness, deadlock-gate, red-first, mutation-check]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "locked twins of all step kinds at sites A to D, the step counters, the stress harness fallback cases (72-01 to 72-06)"
provides:
  - "two test seams: the push hook runs at the end of overlay_base and after the empty manifest of a truncate to 0"
  - "real-fsync tests: one counted drop, no EIO, right content, locked retry with After(1)"
  - "errno tests: a failed cap step and a failing store keep EIO through the locked twins and recover"
  - "broad AlwaysLocked regression of every write shape"
  - "one-file stress case that drives real dropped and locked cap steps (closes WINDOWS entry 9)"
  - "long stress and deadlock-gate logs with drop_every 1 and 3"
affects: [72-08]

actuals:
  tokens: 7431   # chars/4 over the diff of the plan (29725 chars, git diff plan_head_before..HEAD -- crates)
  tasks: 3
  commits: 6
plan_head_before: b56fad6f8650d98468dc9be9f6fd7d66faf3788d
plan_head_after: 6ece8119ab926f0eea5f217a8b3297a1674e7558

tech-stack:
  added: []
  patterns:
    - "a test hook that runs a real fsync inline, armed by an AtomicBool swap so the nested push hook of the fsync and the retry do nothing"
    - "rig_tuned: a RAM store rig with a Tuning (pack_objects 1) so fail_writes and fail_reads reach a step"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-07-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-07-mutations.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-07-stress.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs-cli/tests/step_fallback.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - .planning/WINDOWS.md

key-decisions:
  - "The seam is the existing push hook, not a separate hook: every test that sets a push hook stays green (lock_free_io 33, patient_waits 3, write_log_replay_tests 34, patient_wait_tests 54, step_fallback)."
  - "The one-file stress case uses drop_every 1, After(1) and a 1 KiB dirty limit, not drop_every 3: only then does one file reach the hard cap and take counted steps."

patterns-established:
  - "A mutation of a test in a module of a lib crate needs the full test path with --exact (patient_wait_tests::name)."

requirements-completed: []  # STEP-01 and STEP-03 are not marked here (dispatch rule).

duration: about 4 h (the long runs and the 338 s write_log_replay_tests run dominate)
completed: 2026-12-30
status: complete
---

# Phase 72 Plan 07: Real contenders, real errors and the long runs Summary

**A real `fsync` inside the I/O phase of a switch or of a truncate to 0 drops that step once, counted, with no EIO and the right content. A real store error keeps its errno through the locked twins. Under `AlwaysLocked` every write shape reads back the model. The long stress runs and the deadlock gate are clean.**

## Accomplishments

- **Extra item (WINDOWS entry 9, done first).** The case `short_one_file_drop_every_3_after_1` made no counted step on one file. Cause: with the default dirty limit one file has no `Tries` step after the setup, and with `drop_every` 3 one step in three gets through and frees at least 1 MiB, so the overlay never reaches the hard cap. It is replaced by `short_one_file_small_limit_drop_every_1_after_1`: `drop_every` 1, `After(1)`, a 1 KiB dirty limit, 100 ops per thread. Every over-limit step of the writers is dropped, the overlay grows to the hard cap, and each write that passes it takes one dropped cap step and then one locked step. `Outcome` keeps the counters at the end of the setup (`setup_steps`), so the case asserts at least 3 dropped and 3 locked steps from the workers only (4 to 7 and 5 to 8 in 7 runs, 7 s). Red evidence: the same body with `drop_every` 3 fails (0 dropped, `72-07-tdd-red.log`); mutation M42 (the locked cap step does not count `fell_back`) turns it red. I did not delete the case: one file can drive steps in this shape. WINDOWS entry 9 is marked fixed.
- **Task 1 (tracer).** Seam: `self.run_push_hook()` as the last statement of `overlay_base`. Tests `real_fsync_inside_a_switch_gives_one_counted_drop`, `..._with_after_1_falls_back`, `..._with_off_gives_no_eio`: a stream with 64 KiB and no committed root, a second handle, a hook that runs `test_fsync` of that handle at its first call only. A 4 KiB write at 0 then gives `Ok`, `steps_dropped` +1, `step_fallbacks` +0 (default), +1 (`After(1)`), +0 (`off`), `step_tries` +0, and the content equals the model before and after the release. The tracer gate (re-run of the verify) passed.
- **Task 2.** Second seam after `prepare_manifest(&[])` in `setattr_size_open`, in the unlocked form (inside `run_step`) and in the locked form (cell held; the hook is spent after its first call, so no fsync tries to lock the held cell). Tests `real_fsync_inside_a_truncate_to_zero_gives_one_counted_drop` and `..._with_after_1_falls_back`. Errno tests: `policy_always_locked_cap_step_store_error_gives_eio` (`test_fail_steps(1)` through the locked cap step: EIO, nothing changed, no `steps_dropped`, `step_tries`, `slot_wait`, `step_wait`; the same write then gives `Ok`), and `step_fallback_locked_steps_keep_the_errno_of_a_store_error` (a failing store write in the in-order stream step, a failing write in the switch, a failing read in the switch of a file with committed content; each as a control under the default policy and under `AlwaysLocked`; recovery with the same write).
- **Task 3.** `policy_always_locked_write_shapes_read_back`: in order, ahead and drain, ahead then switch (a pending write moved into the overlay), a sparse jump past `REORDER_WINDOW`, random writes, `O_APPEND` on a file with content, a cut, an extension and a truncate to 0, fsync between writes, two handles, the hard-cap gate and the post-apply loop. After each step the content equals the model, again after the release; no dropped step, no `step_tries`, fallbacks above 0, the bounded-copy mark at or below `FINAL_STEP`.

### Store-error probe (step 0 of Task 2)

With the default `rig()` tuning, `fail_writes` and `fail_reads` did not reach the steps (all three shapes returned `Ok`: the put stays in the open pack in RAM). `rig_with` now calls `rig_tuned(policy, Tuning)`; with `pack_objects: 1` each put writes a pack, and all three shapes give `Err(EIO)` under the default policy (the control) and under `AlwaysLocked`.

### Seam choice (research assumption A2)

The seam is the push hook itself. Every test that sets a push hook was run after the change (`lock_free_io` 33, `patient_waits` 3, `write_log_replay_tests` 34, `patient_wait_tests` 54, `step_fallback` 57): all green, so no separate hook was needed.

### Retired-cell spin test (research Pitfall 1)

Not built. Under a policy that locks every step no unlocked window exists in which a release can retire the cell. The guard is the locked-result helper `locked_step_done` of Plan 72-01 and its test (M18).

## Red evidence

| Item | Log | Result |
|---|---|---|
| one-file stress case, old shape (`drop_every` 3) | `72-07-tdd-red.log` block 1 | FAILED (0 dropped) |
| three switch tests, no seam | `72-07-tdd-red.log` block 2 | all FAILED (the hook never ran: `None` in place of `Some(Ok(()))`) |
| two truncate tests, no seam | `72-07-tdd-red.log` block 3 | both FAILED, same reason |
| errno tests, broad regression | `72-07-mutations.log` | guards of kept behavior; red under M39, M40, M41 |
| mutations | `72-07-mutations.log` | M38, M39, M40, M41, M42: all `RESULT ... red` |

The errno part of the real-fsync tests is a declared control (green on the old code: a real fsync drops at most one step per file state). The red evidence there is that no drop is seen before the seam exists. M40 first ran with a test name without its module path (`--exact` ran 0 tests); the log says so, and the rerun is red.

Mutations: M38 seam removed in `overlay_base`; M39 locked cap step ignores `forced_fail`; M40 `locked_step_done` swallows an `Err`; M41 the locked switch drops the pending writes; M42 the locked cap step does not count a fallback.

## Stress and deadlock results (`72-07-stress.log`, release build)

| Run | Steps (dropped / locked) | Result |
|---|---|---|
| one-file, `drop_every` 1, default policy, serialized, 20 s (the plan's run) | 3 / 2 | ok, `step_tries` 0 |
| one-file, `drop_every` 3, `After(1)`, serialized, default limit (the plan's run) | 0 / 0 | ok; it is the empty shape of entry 9 |
| one-file, `drop_every` 1, `After(1)`, 64 KiB limit, serialize off | 19 / 20 | ok |
| one-file, `drop_every` 3, `After(1)`, 64 KiB limit, serialize off | 1 / 1 | ok |
| many-files, `drop_every` 3, `After(1)`, serialize off | 188 / 348 | ok |
| multi-handle, `drop_every` 3, `After(1)`, serialize off | 0 / 0 | ok |
| `deadlock.sh`, `STRESS_DROP_EVERY=3 STRESS_STEP_FALLBACK=1`, both modes | one-file 0 / 0, many-files 302 / 555 | `DEADLOCK ok`, no cycle, no stall |
| `deadlock.sh`, one-file, `drop_every` 1, `After(1)`, 64 KiB limit | 144 / 145 | `DEADLOCK ok`, `max_inflight` 8 |

No EIO, no mismatch, no lock cycle, no stall, `step_tries` 0 in every run. Assumption A3 holds: `deadlock.sh` passes `STRESS_DROP_EVERY` and `STRESS_STEP_FALLBACK` through (the steps line shows them).

## Deviations from Plan

### 1. [Orchestrator item] The one-file stress case is replaced, not deleted

See the first accomplishment. This adds a field to the stress harness `Outcome` (`setup_steps`) and one test; `filesystem.rs` is not touched for it.

### 2. [Rule 3 - Blocking] `rig_tuned` added to `patient_wait_tests.rs`

The plan allowed "a tuning argument". `rig_with` now calls `rig_tuned(policy, Tuning::default())`; behavior of the 50 users of `rig_with` is unchanged.

### 3. The plan's drop_every 3 long run on one file makes no steps

Run 2 in the table above. This is the entry 9 cause, now closed in the short suite by the new case; the long runs with a 64 KiB dirty limit and serialize off drive the steps.

### 4. Task 2 and Task 3 each have one commit with their tests inside

As in Plan 72-05: red runs are in the logs, not in separate commits. The plan type is `execute`.

## Known Stubs

None.

## Threat Flags

None new. T-72-19 (the seams): with no hook set a seam costs one short lock, no allocation; M38 proves the first. T-72-20 (errno through a locked step): the errno tests, M39, M40. T-72-21 (deadlock): the long runs and the parking_lot detector, no cycle. T-72-SC: `git diff --quiet 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is clean.

## Verification

- Tests (one cargo each): `step_fallback` 57, `lock_free_io` 33, `flusher_tests` 28, `streaming_tests` 25, `fsync_tests` 7, `stress_harness` 10 passed and 6 ignored (long runs), `patient_waits` 3, `write_log_replay_tests` 34, `-p slicefs --lib` 879: all `ok`.
- Gates: `scripts/safety/clippy.sh` result ok; `scripts/time-inventory.sh --gate`, `bash scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict` exit 0.
- No flake was seen. No issue was opened.

## Owner questions (one-way doors)

None. No public API, on-disk format or lock order changed. The seams are `pub(crate)`-level calls of an existing hook.

## Next Phase Readiness

STEP-01 and STEP-03 are proved with real contenders, real errors and long runs. Plan 72-08 is the final check.

## Self-Check

PASSED: the three logs exist; the commits caa20e6e, c31907da, 7254d600, 0fc724ee, 9adac25b and 6ece8119 are ancestors of HEAD; five mutations (M38 to M42) are red.
