---
phase: 72-pessimistic-step-fallback-655
plan: 05
subsystem: filesystem-write-path
tags: [step-fallback, locked-twin, drain, size-change, stress-harness, red-first, mutation-check]

requires:
  - phase: 72-pessimistic-step-fallback-655
    provides: "StepPolicy, Tries, locked_step_done, stream_step_fallback (72-01); to_overlay_fallback, locked cap step, gap fill and content check at site A (72-04)"
provides:
  - "drain_lined_up (site B) falls back to a locked stream step"
  - "the post-apply hard-cap loop (site C) has no exit of its own at 16 drops; only the off policy gives up"
  - "setattr_size_open (site D) has a locked twin for each of its four steps"
  - "step_tries counts only with write.step_fallback = off (doc in busy.rs)"
  - "stress harness: policy field, STRESS_STEP_FALLBACK, three fallback cases"
affects: [72-06, 72-07, 72-08]

actuals:
  tokens: 11150   # chars/4 over the diff of the plan (44611 chars, git diff plan_head_before..HEAD -- crates)
  tasks: 3
  commits: 4
plan_head_before: 409b037b87d368f13853b2072a4ae01a20203e38
plan_head_after: 156dbad992c203016ee3f70b46253ef90cbc598d

tech-stack:
  added: []
  patterns:
    - "each site asks its own Tries; GiveUp keeps the old exit, Locked runs the twin with the cell held, then fell_back() and published()"
    - "a read-only locked step (content check) counts one fallback and does not reset the drops in a row"

key-files:
  created:
    - .planning/phases/72-pessimistic-step-fallback-655/72-05-red-sites.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-05-tdd-red.log
    - .planning/phases/72-pessimistic-step-fallback-655/72-05-mutations.log
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/storage-engine/src/busy.rs
    - crates/slicefs-cli/tests/step_fallback.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - .planning/WINDOWS.md

key-decisions:
  - "The post-apply loop keeps no count of its own. cap_step already asks the policy, so the loop only needs the GiveUp arm."
  - "Tries::in_a_row was removed: no code used it after the interim exits went (clippy dead-code)."
  - "The stress case for drop_every 3 with After(1) has a many-files twin that asserts counts, because one-file mode makes almost no steps."

patterns-established:
  - "Mutation script as in 72-01 to 72-04: staged code, one break, one test with --exact, restore from the index."

requirements-completed: []  # STEP-01 and STEP-03 are not marked here (dispatch rule).

duration: about 3 h (the -p slicefs --lib run alone takes 257 s)
completed: 2026-12-30
status: complete
---

# Phase 72 Plan 05: Sites B, C and D, and the stress cases Summary

**The drain of lined-up pending writes, the post-apply hard-cap loop and the size change now fall back to a locked step. No site gives up with the default policy. Only `off` keeps the old EIO after 16 dropped steps, and only `off` counts `step_tries`.**

## Accomplishments

- **Site B, `drain_lined_up`.** It has its own `Tries`. After K drops the step runs through `stream_step_fallback`. With 16, 17 and 1000 drops the write returns with `test_dirty_cost` 0, `steps_dropped` +3, `step_fallbacks` +1 and `step_tries` +0. With `off` the entry stays pending (`step_tries` +1, `steps_dropped` +16). With `After(20)` and 1000 drops: +20 and +1.
- **Site C, the post-apply loop.** The exit `in_a_row >= STEP_TRIES` is removed. Only `GiveUp` (the `off` policy) ends the loop, with the old note (the write is in and returns Ok).
- **Site D, `setattr_size_open`.** It has a `Tries`. The content check, the empty manifest of a truncate to 0, the pending stream step and the switch each run locked after K drops. `g.wait_step()` stays at the top of each pass. A cut of a stream gives `Ok` with +3 and +1; a cut with a pending write gives +6 and +2 (two steps). With `off`: EIO, `step_tries` +1, `steps_dropped` +16, nothing changed.
- **`busy.rs` docs.** `step_tries` counts only with `off`. `steps_dropped` and `step_fallbacks` say how they count.
- **Stress harness.** `Config::step_fallback` and the variable `STRESS_STEP_FALLBACK` (`off` or a number) are new, and the report prints the step counters. The ignore of `short_one_file_drop_every_1` is removed. Two cases are new: `short_one_file_drop_every_3_after_1` and `short_many_files_drop_every_3_after_1`. (Update of Plan 72-09: Plan 72-07 replaced the one-file case by `short_one_file_small_limit_drop_every_1_after_1`, because the `drop_every 3` body made 0 counted steps on one file; see the section below and 72-07-SUMMARY.md.) The `.planning/WINDOWS.md` entry 8 is marked fixed.

### Site C probe (planning decision 8)

Shape: a stream file with 1 MiB in order, dirty limit 256 KiB (hard cap 2 392 064), then one random write of 3 MiB at offset 0. The write switches the stream to an overlay with dirty cost 0, so the gate (`cost_before > 0`) does not step. The apply puts in 3 MiB and the post-apply loop runs. A rebase hook arms `test_drop_steps` at its first call.

| Policy and drops | Code before this plan | After |
|---|---|---|
| default `After(3)`, 16 drops | Ok, `step_tries` +0, +3 dropped, +1 fallback, cost 2 097 216 (under the cap) | the same |
| `After(17)` or `After(20)`, 1000 drops | Ok, `step_tries` +1, +16 dropped, +0 fallback, cost 3 145 792 (above the cap) | cost 2 097 216, +17 or +20 dropped, +1 fallback, `step_tries` +0 |

## Red evidence

| Item | Log | Result |
|---|---|---|
| `sites_b_drain_drop_16/17/1000` | `72-05-red-sites.log` (block 1) | FAILED (16 KiB left pending); `_15` ok (declared control) |
| `policy_after_17/20_post_apply_drop_1000` | `72-05-red-sites.log` (block 2) | FAILED (`step_tries` +1) |
| `sites_d_cut_drop_16/17/1000`, `sites_d_pending_drop_16/1000` | `72-05-red-sites.log` (block 3) | FAILED with `Err(5)`; `_15` ok |
| site D tests with exact counters, `AlwaysLocked`, `off`, `After(20)` | `72-05-tdd-red.log` (block 1) | all 10 FAILED on the unchanged `setattr_size_open` |
| `policy_off_drain_…`, `policy_off_post_apply_…`, the other `sites_c_` tests | `72-05-tdd-red.log` (one-break runs T1, T2, T3) | red under one break each |
| mutations | `72-05-mutations.log` | M5, M6, M6b, M7, M33, M34, M35 and MS1: all `RESULT … red` |

M6b and M35 re-add the exit at 16 drops. They ran before `Tries::in_a_row` was removed; a rerun needs a local counter. The mutation of the stress case is named MS1 (M36 belongs to Plan 72-06). `grep -o "^RESULT M[0-9]*: red" … | sort -u | wc -l` gives 6 (M5, M6, M7, M33, M34, M35).

## Deviations from Plan

### The Task 2 red gate does not hold (plan premise wrong)

`grep -cE "sites_c_post_apply_drop_(16|17|1000) \.\.\. FAILED" 72-05-red-sites.log` gives **0**, not 3. Cause: since Plan 72-04, `cap_step` asks the policy. With the default policy the loop falls back at 3 drops and never reaches 16. So the three default-policy tests are green on the old code. They stay as regression guards, and a break (T3, M6) turns each red. The real red evidence is `After(17)` and `After(20)` with 1000 drops (table above), plus M6 and M6b. The old exit was reachable only with K above 16.

### `short_one_file_drop_every_1` was not red at 409b037b

The plan said it stays red until 72-05. It is already green with the `filesystem.rs` of 409b037b (3 runs, recorded in `72-05-tdd-red.log`). Sites A (Plans 72-01 to 72-04) fixed it. This plan only un-ignores it, and it now asserts that at least one step was dropped and one ran locked (3 and 2 in each of 12 runs).

### `short_one_file_drop_every_3_after_1` runs almost no step

Update of Plan 72-09: this case is now `short_one_file_small_limit_drop_every_1_after_1` (Plan 72-07). Reason: with the default dirty limit one file has no counted step after the setup, and with `drop_every` 3 one step in three gets through and frees at least 1 MiB, so the overlay never reaches the hard cap (0 dropped and 0 locked steps). The replacement uses `drop_every` 1, `After(1)` and a 1 KiB dirty limit, and asserts at least 3 dropped and 3 locked steps of the workers; M42 turns it red (72-07-mutations.log). WINDOWS entry 9 is fixed.

One-file mode shares one cell between the workers, so a run makes few calls of `Tries`: `steps_dropped` is 0 in most runs. The case is green but proves little. It cannot be turned red by any break of this phase. The intent "the locked path runs often on one file" is not met. A ledger entry of kind `unmet-truth` is in `.planning/WINDOWS.md` (open). T-72-15 rests on `short_many_files_drop_every_3_after_1` (about 10 drops and 20 locked steps in each run, asserted, in a debug build with the rank checker; MS1 turns it red), on `short_one_file_drop_every_1`, and on the 72-01 spike. I tried four harness shapes for the one-file case (small dirty limit, other `drop_every`, a release and open every 10th op) and stopped. Mutations M5 and M7 (sites B and D ignore the decision) do not turn the stress cases red: the harness makes few steps at B and D. The site tests are the coverage there.

### Other differences (no behavior risk)

1. `Tries::in_a_row` is removed (no user left).
2. The test `policy_off_post_apply_drop_16_keeps_the_old_note` arms 1000 drops: with 16 the over-limit step after the loop frees the cost, and the cost would no longer be above the cap. The note text itself is not asserted (counters and cost are).
3. Task 3 is `tdd="true"` but each task has one `feat` commit with the tests inside, as the plan says "Commit." once. The red runs are in the logs, not in separate `test(…)` commits. The plan type is `execute`.
4. Each counter assert of a site test was added after its first red run (the control must be green on the old code).
5. The harness case for many files (`short_many_files_drop_every_3_after_1`) is added beyond the plan.

## Known Stubs

None.

## Threat Flags

None new. T-72-13 (a locked step holds one cell lock across bounded work): only after K drops. T-72-14 (`off` keeps old results): the `off` tests at B, C, D and M35. T-72-15 (deadlock): no rank panic in any run of a debug build; see the `unmet-truth` entry above for the limit of the one-file case. T-72-SC: no package added (`git diff 6bec6f9e -- Cargo.lock crates/*/Cargo.toml` is empty).

## Verification

- `step_fallback` 49 passed; `stress_harness` 10 passed, 6 ignored (long runs); `lock_free_io` 33; `flusher_tests` 28; `lock_wait_rows` (with `lock-stats`) 4; `rebase_step_tests` 4; `streaming_tests` 25; `posix_compliance_tests` 38; `-p storage-engine --lib` 162; `-p slicefs --lib` 875.
- Gates: clippy (`scripts/safety/clippy.sh`, result ok, after the dead-code fix), `time-inventory.sh --gate`, `storage-inventory.sh --gate`, `fault-ledger.sh --strict` exit 0. `git grep 'red until 72-05' -- crates` finds nothing.
- No flake was seen. No issue was opened.

## Owner questions (one-way doors)

None. No public item, no on-disk format and no lock order changed. The stress variable `STRESS_STEP_FALLBACK` is test-only.

## Next Phase Readiness

STEP-01 (all four sites) and the code part of STEP-03 are in place. Plans 72-06 to 72-08 add the live stats rows, the real-contender seam and the final checks.

## Self-Check

PASSED: the three logs exist; the commits `8c8ecac4`, `200013be`, `c10fdd5a` and `156dbad9` are ancestors of HEAD.
