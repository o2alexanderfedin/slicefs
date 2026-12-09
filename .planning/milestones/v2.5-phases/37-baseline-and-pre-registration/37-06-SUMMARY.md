---
phase: 37-baseline-and-pre-registration
plan: 06
subsystem: testing
tags: [baseline, pilot, queue-estimate, owner-checkpoint]
status: complete

requires:
  - phase: 37-03
    provides: "the pinned driver scripts/baseline/run-all.sh"
  - phase: 37-05
    provides: "the Linux Boost mount run and runs/boost-workload.txt"
provides:
  - "runs/pilot/: 11 pilot CSVs, logs, machine.txt, driver.log, checks.txt"
  - "runs/queue.txt: measured run times and a queue estimate of 8.9 hours"
  - "runs/timeouts.txt: a time limit for each of the 11 cells"
  - "the owner answer on the host state: loaded"
affects: [37-08, 37-09, 37-10]

actuals:
  tokens: 6000
  tasks: 3
  commits: 6

plan_head_before: 830b8f288512fc17e981b0661086e1cc5299bfc2
plan_head_after: 7c7b58482d5a1fda490cc2c80e5261f026f94ee6

key-files:
  created:
    - .planning/phases/37-baseline-and-pre-registration/runs/pilot/
    - .planning/phases/37-baseline-and-pre-registration/runs/queue.txt
    - .planning/phases/37-baseline-and-pre-registration/runs/timeouts.txt
  modified: []

key-decisions:
  - "Owner answer for the host state of the baseline runs: loaded. The driver runs with --accept-loaded. BASELINE.md records the loaded host as the host state."
  - "Time limit of a cell is max(900, 3 x the longest pilot run), in whole seconds."
  - "The macOS cold run is a fresh directory only (no sudo for purge). It is not a cold page cache."

requirements-completed: [BASE-01]

duration: not measured
completed: 2026-12-02
---

# Phase 37 Plan 06: Pilot, queue estimate and owner answer Summary

**All 11 cells ran once as warm-up, warm and cold through the pinned driver. The queue of the real baseline is about 8.9 hours. The owner accepted the loaded host: the baseline runs use --accept-loaded.**

Note on `commits:` in the frontmatter: the count is measured from the plan ledger (base 830b8f2 to HEAD). It is 6. Two commits belong to this plan (57f7035, be3d54f). The other four are commits of plan 37-07, which ran in the same wave.

## Accomplishments

- Task 1 (tracer): the pilot ran at the pinned tree (src_rev 830b8f2, tree not dirty). The 11 CSVs, the logs, machine.txt and driver.log are in `runs/pilot/` (commit 57f7035).
- Task 2: `runs/queue.txt`, `runs/timeouts.txt` and `runs/pilot/checks.txt` (commit be3d54f).
- Task 3: the owner answered the checkpoint (see below).

## Owner answer (Task 3)

Asked: a quiet window (`quiet <hours>`), or accept the loaded host (`loaded`), or `stop`.

Owner answer, word for word, on 2026-12-02: "Accept loaded host"

Meaning: the answer is `loaded`.

- The driver runs the baseline with `--accept-loaded`. A run above the load limits is kept at once and marked `loaded`. There are no re-runs.
- The queue stays at about 8.9 hours (no growth by re-runs).
- BASELINE.md records the loaded host as the host state.
- Plan 37-08 writes this answer in `runs/window.txt` before it starts. This plan does not write that file.
- No baseline run was started in this plan.

## Pilot results

Queue (`runs/queue.txt`): `est_s = warmup_s + 10 x warm_s + 5 x cold_s`. Total 8.9 hours. The longest cells are crash-linux (8623 s), tests-macos (8409 s), coverage-linux (4823 s), tests-linux (4449 s) and boost-linux (2684 s). The estimate has no re-runs.

Time limits (`runs/timeouts.txt`): `max(900, 3 x the longest pilot run)`. Nine cells have 900 s or about 900 s (coverage-linux 905 s). The two longer ones are tests-macos (1617 s) and crash-linux (1640 s).

Assumption checks (`runs/pilot/checks.txt`), all four are `ok`:

- A2 (a cache drop reaches the next container): chunk-linux `blocks_in_count` warm 0, cold 3374232; index1m-linux open major faults warm 0, cold 7; open read bytes warm 0, cold 82317312.
- A7 (the sync counter sees syncs): index1m-linux cold `syncs_count` 55; boost-linux `syncs_pack_count` 89, 89 and 88 for warm-up, warm and cold.
- Boost input: the sha256 of the host tar and of the volume tar are equal (fda716c9...67ff71).

## Findings

1. **Failing product test under load.** `lock_tail_tests::put_and_read_pass_a_held_keep_cap_wait` (`crates/chunk-store/src/lock_tail_tests.rs`) failed in 4 of 6 coverage-linux pilot runs on the loaded host. The 4 failed runs: warm-up attempt 1, and warm attempts 1, 2 and 3. tests-linux and tests-macos passed 3 of 3 runs. The test is most likely load-sensitive. It is not fixed: this plan makes no product change. The failed rows are kept. The warm run of coverage-linux has no run with rc 0 in the pilot; `queue.txt` uses the time of the successful warm-up (302 s) for the warm run, because the failed warm runs stopped after about 43 s. The owner or a later plan decides what to do with this test before the baseline of coverage-linux is used.
2. **macOS cold is a fresh directory only.** There is no sudo for purge on the host, so the macOS cold run is the first run on a new directory. It is not a cold page cache. The Linux cold runs drop the cache in the VM, and check A2 shows that this works.
3. **The host was loaded during the whole pilot.** Host load1 over 36 rows (all attempts): min 3.62, median 36.56, max 114.10. VM load1: min 4.61, median 48.65, max 82.64. 32 of 36 rows are marked loaded or void. Foreign containers: 0 to 5. The tolerance limits are HOST_LOAD1_MAX 8.0, VM_LOAD1_MAX 2.0, FOREIGN_MAX 0 and MAX_RERUNS 2. This is the reason for the owner choice above.

## Deviations from Plan

None. No script and no product code changed. Task 3 is a checkpoint; the answer is recorded here and not in `runs/window.txt` (plan 37-08 writes that file).

## Known Stubs

None.

## Threat Flags

None.

## Self-Check: PASSED

- `runs/pilot/`, `runs/queue.txt` and `runs/timeouts.txt` exist.
- Commits 57f7035 and be3d54f are in the history of HEAD.
