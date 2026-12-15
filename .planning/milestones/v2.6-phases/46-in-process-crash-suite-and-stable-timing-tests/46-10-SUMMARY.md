---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 10
subsystem: tests
tags: [virtual-time, lease, gc, temp-branch, VT-06]
status: complete
requires: [45-09]
provides: [gc and root keep kill tests with no wall-clock bound]
key-files:
  modified:
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
decisions:
  - "gc after a killed hold runs inside ManualClock::drive; the check is virtual time < expire"
  - "root keep after a kill is checked by its exit status and result; no wait can happen there (refusal path)"
metrics:
  completed: 2026-12-11
actuals:
  tasks: 2
  commits: 3
pr: 476
plan_head_before: c0903356
plan_head_after: 2adb8f788432dc6f54c944c5c42ba279219e2e94
---

# Phase 46 Plan 10: gc and root keep after a kill, no wall-clock bound - Summary

The gc kill tests now run gc on a ManualClock App and check the virtual time it used. The root keep kill test is now checked by its exit status and result. All killed children stay real processes. PR #476 into develop, head 2adb8f78.

## Per test

| Test | Old bound | New check | D-17 form | Mutation-red line | Load |
|---|---|---|---|---|---|
| gc_does_not_wait_for_the_hold_of_a_killed_process | `t.elapsed() < 20 s` (wall) | `gc_report` inside `clock.drive(50 ms, 120 s)`; virtual time used < expire (60 s); `expired 1;`, lease records, lock files | (1) | A: `the hold of the killed process ends: ... expired 0`; B: `gc waited 60s of virtual time (expire 60s) for a dead hold` | 200 of 200 under load |
| gc_does_not_wait_for_a_killed_rehash_scrub_or_stats_hold | same (shared helper) | same | (1) | A and B as above | 200 of 200 under load |
| root_keep_takes_a_killed_temp_mount | `started.elapsed() < 20 s` (wall) | exit status 0 via `stdout_of`, `temps_of` empty, `info_of(.., "kept")` | (2) | `slicefs root error: tmp/<id> is held by a writer (a mount): unmount it first` | 200 of 200 under load |

Mutations (not committed, reverted; `git status` clean after each):
- A: `judge` in `crates/storage-engine/src/liveness.rs` returns `Verdict::Unknown` when `old.kernel_file == new.kernel_file`.
- B: A plus `Collector::expire` in `crates/storage-engine/src/collect.rs` partitions no lease as a hold (gc waits for holds like writer leases).

Load: the three loops ran in parallel beside 32 `yes` processes (`hw.ncpu` = 32); each test 200 runs in a row with `--exact`; all 32 load PIDs were alive at the end.

## Commits

- 4b0036ff test(46-10): gc after a killed hold checks the clock, not the wall time
- 820e8cad test(46-10): root keep of a killed temp mount checks its exit status
- 2adb8f78 Merge develop into 46-10

## Deviations from Plan

1. **Mutation A did not fail by the clock in the gc tests.** The plan said gc waits for expire under `judge` -> Unknown. It does not: `Collector::expire` never waits for a hold (a reader lease); `look` only ends it with row-1 proof. So both gc tests failed by `expired 1;` (still a rule-3 red by condition). To prove the new virtual-time assert is live, mutation B (also `collect.rs`, not in the plan) was added: then gc waits 60 s of virtual time and the assert fails.
2. No watchdog added: the drive limit and the clock caps bound the call (T-46-23); a 60 s real-time watchdog would put a wall-clock bound back.
3. The merge of develop was needed before the PR (develop moved: #456, #465); both test files pass after the merge.
4. GSD STATE/ROADMAP/REQUIREMENTS updates and the GSD docs commit were skipped per owner exec rules (SUMMARY only, uncommitted, in the main checkout).

## Tests run

- Plan verify: both gc tests (2 passed); `root_keep_takes_a_killed_temp_mount --exact` (1 passed); wall-clock grep = 0 in both files; `gh pr list --head feature/46-10-timing-gc-temp --base develop` = 1.
- `cargo test -p slicefs-cli --test gc_cli_tests`: 9 passed, 1 ignored (after merge too).
- `cargo test -p slicefs-cli --test temp_branch_tests`: 17 passed, 1 ignored (after merge too).
- `cargo clippy -p slicefs-cli --all-targets`: no warning in changed lines (pre-existing: vendor/fuser, multi_handle_posix.rs).
- `scripts/safety/clippy.sh`: ok. `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh`: not on the branch.
- Crash workflow: not dispatched (tests only, D-12).

## Issues filed

None. No flake seen.

## Self-Check: PASSED

- Commits 4b0036ff, 820e8cad, 2adb8f78 are on feature/46-10-timing-gc-temp; PR #476 open.
