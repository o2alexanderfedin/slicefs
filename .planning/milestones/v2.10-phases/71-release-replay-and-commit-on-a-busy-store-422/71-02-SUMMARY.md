---
phase: 71-release-replay-and-commit-on-a-busy-store-422
plan: 02
subsystem: tests
tags: [sc7, flake, patient-wait-tests, loop-proof, mutation, "842"]
status: complete

requires:
  - phase: develop 8513ab7f
    provides: "PR #860 (b6539476): the rigs of patient_wait_tests keep their store in RAM (MemShared), the cause and the fix of #842"
provides:
  - "71-sc7-loop.sh: a bounded loop runner of the slicefs lib tests (RUNS, PAR, FILTER; 600 s per run, 150 min per loop)"
  - "The SC7 proof on the phase head: 120 module runs at 6 in parallel, 0 failures"
  - "Mutation M22: the disk store in rig() brings the g839 failures back"
affects: [71-05, 71-06, 71-08, 71-09]

tech-stack:
  added: []
  patterns:
    - "Proof loop of a test module: one build, xargs -P runs, own TMPDIR per run, one summary line `SC7 runs= failed_runs= g839_failures= other_failures= load=`"

key-files:
  created:
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-sc7-loop.sh
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-02-loop-proof.log
    - .planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-02-mutations.log
  modified: []

key-decisions:
  - "71-02 reduced scope: PR #860 found and fixed the cause of #842 (the rigs did real disk I/O inside the 10 s real-time watchdog); this plan only proves the fix on the phase head (SC7) and checks it with a mutation"

requirements-completed: []

duration: 35min
completed: 2026-12-27

actuals:
  tokens: 9000
  tasks: 3
  commits: 2
plan_head_before: 14bf441b5af544e96924fb1263a046fcd2f1d6bb
plan_head_after: fff104a20723de9e0bbae3d9ff0ee11bcc4555a8
---

# Phase 71 Plan 02: SC7 proof of the #842 fix Summary

**The whole patient_wait_tests module passes 120 of 120 runs at 6 in parallel on the phase head. When the rig store goes back to the disk, 12 of 30 runs fail in the g839 commit test again.**

## Reduced scope

The orchestrator reduced the scope of this plan to the SC7 proof.
PR #860 (commits b6539476 and ec85485b, merged in develop 8513ab7f) found the cause of #842 and fixed it.
The cause: the rigs of `patient_wait_tests` kept their store on the real disk.
A commit wrote its packs with a temporary file, a `rename` and an fsync.
On a loaded machine one write took more than the 10 s real-time watchdog (`rt::EVENT`).
The fix: `rig()` and `SlowBackend` keep their packs and values in RAM (`MemShared`).
The notes of that work are in `.planning/debug/842-rig-disk-io.md`.
This plan did not change that code and did not do the cause search again.

## Results

| Loop | Head | Runs | Parallel | Failed runs | g839 failures | Other failures | Load (1 min, start/end) |
|------|------|------|----------|-------------|---------------|----------------|-------------------------|
| `patient_wait_tests::` (50 tests per run) | 14bf441b | 120 | 6 | 0 | 0 | 0 | 80 / 44 |
| `store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted` | 14bf441b | 120 | 6 | 0 | 0 | 0 | 56 / 56 |
| M22: `rig()` on the disk store, the module without the rig guard (49 tests per run) | 14bf441b + M22 | 30 | 6 | 12 | 12 | 0 | 71 / 54 |

- The three tests of #842: `g839_the_end_of_a_commit_wakes_a_gate_wait_behind_it_with_no_clock_move` (in the module loop), `e2e_a_parked_write_on_a_mount_with_slow_uploads_completes_and_reads_back` (in the module loop) and the `store_host` test (its own loop). No run of the three failed on the head.
- M22 gives back both failure texts of #842 row 2: 6 times "no event: the commit waits for the gate (no new reader gets in)" and 6 times "the commit ran" (`Err(Timeout)`).
- With M22, the rig guard `rig_a_commit_writes_its_packs_to_ram_not_to_the_disk` fails ("the commit wrote its packs to the RAM store of the rig"): `RESULT M22: red`.
- After M22 the tree was restored with `git checkout HEAD -- crates/slicefs/src/patient_wait_tests.rs`. `git status --porcelain -- crates` printed nothing, and the module passed again (50 of 50).
- The load of this machine was 44 to 80 during these loops. The data of #842 came from a load of 130 to 600. The mutation loop at this lower load still failed in 12 of 30 runs, so the loop can see the failure at this load.

## Task Commits

1. **Task 1+3: loop runner and proof loop** - `11082ba2` (test)
2. **Task 2: mutation M22** - `fff104a2` (test)

## Files Created/Modified

- `.planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-sc7-loop.sh` - The loop runner. Arguments RUNS, PAR, FILTER. Env `SC7_SKIP` (a libtest `--skip` filter) and `SC7_TOTAL_CAP` (a test of the cap). It writes the paths of the repo, the temp folder and the home folder as `<repo>`, `<tmp>`, `<home>`.
- `.planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-02-loop-proof.log` - The proof: the module loop and the `store_host` watch loop.
- `.planning/phases/71-release-replay-and-commit-on-a-busy-store-422/71-02-mutations.log` - M22: the guard red and the 30-run loop.

## Decisions Made

- M22 changes only the store line of `rig()`, not all of b6539476. A full revert also puts the slow backend back on the disk, and then the result does not show which half is the cure of the g839 failures.
- The mutation loop skips the rig guard (`SC7_SKIP`). The guard fails in every run with M22, and that failure hides the g839 count. The guard red is in the same log as its own step.

## Deviations from Plan

### Reduced scope (orchestrator)

These items of the plan are not made, because PR #860 did the cause search and the fix:
- No debug session `.planning/debug/842-g839-under-load.md` and no move to `resolved/`. The session of #860 is `.planning/debug/842-rig-disk-io.md`; this plan did not change it.
- No `71-02-loop-base.log` (base loop), no `71-02-loop-arms.log` (falsification arms), no `71-02-red-guard.log` and no instrument lines (`842-instrument`).
- No new guard test: the guard is `rig_a_commit_writes_its_packs_to_ram_not_to_the_disk` from #860. M22 is the revert of the store line of `rig()`.
- REL-03 is not marked complete: this plan does not make REL-03.

### Auto-fixed Issues

**1. [Rule 1 - Bug] The total cap of the loop runner did not kill the runs**
- **Found during:** Task 1, before the first loop
- **Issue:** with `seq | xargs &` under `set -m`, `seq` leads the process group, but `$!` is the pid of `xargs`. So `kill -- -$!` hit no group.
- **Fix:** `xargs ... < <(seq 1 RUNS) &`, so `xargs` leads its group. Test: with `SC7_TOTAL_CAP=8` the runner printed `SC7 capped`, exited 1, and no test process stayed.
- **Files modified:** `71-sc7-loop.sh`
- **Commit:** `11082ba2`

## Issues Encountered

None. No failure on the head in 240 runs, so no new issue.

## PR body line

Refs #842. #842 is open. PR #860 explains rows 2 and 3 ("Part of #842"). Row 1 (`store_host::tests::a_commit_with_no_ref_is_refused_while_several_roots_are_mounted`, a 30 s ctl limit) has no explanation: the #860 notes say that work did not look at it. It did not fail in 120 runs here, so this plan has no new evidence for it. Do not close #842 on this plan.

## Next Phase Readiness

Plans 71-05, 71-06, 71-08 and 71-09 add tests to `patient_wait_tests`. They can use `71-sc7-loop.sh 120 6` as their proof loop.

## Self-Check: PASSED

- FOUND: 71-sc7-loop.sh, 71-02-loop-proof.log, 71-02-mutations.log
- FOUND: 11082ba2, fff104a2 (ancestors of HEAD)
- The verify command of Task 3 of the plan exits 0 on `71-02-loop-proof.log`.
