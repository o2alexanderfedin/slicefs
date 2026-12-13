---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 13
subsystem: phase close (evidence only)
tags: [vt-04, vt-05, vt-06, ci, inventory]
requires: [46-01, 46-02, 46-03, 46-04, 46-05, 46-06, 46-07, 46-08, 46-09, 46-10, 46-11, 46-12, 46-14]
provides: [closing inventory of the VT-06 class on develop@bfae4351]
affects: []
key-files:
  created: [.planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-13-SUMMARY.md]
  modified: []
decisions:
  - "All 17 VT-06-class hits left on develop are hang guards in bounded poll loops (one is also inside the #[ignore] s7_budget_baseline); no VT-06 gap"
  - "Task 2 stopped on its precondition: 0 of 10 completed ci.yml push runs on develop after the last Phase 46 merge (#487, bfae4351)"
  - "Task 3 not run: no comment, no close on #332, #410, #388; #426 was already closed before this plan"
status: blocked
checked: 2026-12-11
inspected_sha: bfae4351
actuals:
  tasks: 1
  commits: 0
---

# Phase 46 Plan 13: Phase close evidence Summary

**Status: BLOCKED after Task 1.** The closing inventory is done. The 10-run window does not exist yet: the last Phase 46 merge (#487, `bfae4351`) is the head of `develop`, and its push run 48818323716 was still in progress at the check. The plan forbids a wait loop and re-runs (rule 2), so Tasks 2 and 3 stopped. The window fills only through 10 new pushes to `develop`.

No code change, no commit, no PR (the plan forbids a PR; worktree `../slicefs-46-13` is detached at `origin/develop` = `bfae4351`).

## Closing inventory

Class grep on `origin/develop@bfae4351`:
`grep -rcE --include='*.rs' 'assert!\(.*(elapsed\(\)|took|wall|begin|started).*<' crates` -> **17** (the plan expected at most 14; its verify `fails_when > 14` is red on the count).

Every hit is a hang guard inside a bounded poll loop: the assert sits in a `while !event` / `loop` that waits for an event of another thread, and only bounds how long the test waits before it fails. No hit is a wall-clock bound on the work under test. Thus **no VT-06 gap**, and no gap issue.

| # | File:line | Test fn / helper (callers) | Kind |
|---|-----------|----------------------------|------|
| 1 | crates/storage-engine/tests/manual_clock.rs:303 | `a_thread_that_waits_in_slices_sees_its_deadline_before_the_clock_goes_on` (poll on `next_deadline()`) | hang guard in a bounded poll loop |
| 2 | crates/storage-engine/tests/manual_clock.rs:337 | `a_scoped_wait_that_ends_by_its_condition_does_not_hold_the_clock` (poll on `next_deadline()`) | hang guard in a bounded poll loop |
| 3 | crates/storage-engine/src/manual_clock.rs:529 | helper `sleeper` (unit tests at lines 548-577; poll on `sleepers()`) | hang guard in a bounded poll loop |
| 4 | crates/slicefs-cli/tests/pool_tests.rs:218 | `drain_runs_every_queued_job` (poll on `next_deadline()`) | hang guard in a bounded poll loop |
| 5 | crates/slicefs-cli/tests/mount_clock_tests.rs:132 | `a_throttled_writer_pays_at_the_limit_of_the_manual_clock` (poll on `test_flusher_running()`) | hang guard in a bounded poll loop |
| 6 | crates/slicefs-cli/tests/mount_clock_tests.rs:162 | `a_throttled_writer_pays_at_the_limit_of_the_manual_clock` (poll on `test_throttled_now()`) | hang guard in a bounded poll loop |
| 7 | crates/slicefs-cli/tests/stress_harness.rs:2118 | `s7_budget_baseline` (`#[ignore]`; poll on `test_flusher_running()`) | hang guard in a bounded poll loop, in an `#[ignore]` test |
| 8 | crates/slicefs-cli/tests/ctl_spool_tests.rs:212 | helper `run_while_the_server_goes` (caller at line 225; poll for the `.req` file of a real client process) | hang guard in a bounded poll loop |
| 9 | crates/slicefs-cli/tests/ctl_spool_tests.rs:313 | helper `wait_for` (callers at lines 260, 335) | hang guard in a bounded poll loop |
| 10 | crates/slicefs-cli/tests/store_busy_tests.rs:174 | helper `slow_disk` (via `with_slow_disk` and four direct callers; poll on `held_writes()`) | hang guard in a bounded poll loop |
| 11 | crates/chunk-store/src/sync.rs:782 | `wait_on_ends_at_the_limit_of_the_clock` (poll on `next_deadline()`) | hang guard in a bounded poll loop |
| 12 | crates/slicefs/tests/clock_contract.rs:75 | `the_manual_clock_wakes_a_sleeper_on_advance` (poll on `sleepers()`) | hang guard in a bounded poll loop |
| 13 | crates/slicefs/tests/slice_waits.rs:40 | helper `until_sliced` (poll on the set of sliced threads) | hang guard in a bounded poll loop |
| 14 | crates/slicefs/src/ctl.rs:922 | `send_stops_when_its_request_is_gone` (poll for the `.req` file) | hang guard in a bounded poll loop |
| 15 | crates/slicefs/src/commit_timer.rs:187 | helper `until` (callers at lines 216, 221, 304) | hang guard in a bounded poll loop |
| 16 | crates/slicefs/src/filesystem.rs:6088 | `wait_step_ends_at_the_deadline_of_the_manual_clock` (poll on `next_deadline()`) | hang guard in a bounded poll loop |
| 17 | crates/slicefs/src/retry.rs:736 | helper `wait_until` (callers at lines 843, 890, 911) | hang guard in a bounded poll loop |

Why 17, not 14 (checked with the same grep at the planning commit `44610e24`):

- From the plan's list of 14, 11 are left: the `lease_tests.rs` and `collector_tests.rs` guards are gone, and `store_busy_tests.rs` has 1 guard, not 2 (46-12 deviation 3).
- 6 hits landed after `44610e24` in Phase 45 test commits: `mount_clock_tests.rs` 2 and `filesystem.rs` 1 and `chunk-store/src/sync.rs` 1 (`3c6bdaae`, 45-05), `pool_tests.rs` 1 (`65d08113`, 45-07), `commit_timer.rs` 1 (`6ef177f0`, 45-08). All six are hang guards that wait for a thread to sit on the manual clock. (`pool_tests.rs` had 2 hits at `44610e24`, the submit and drain bounds at lines 173 and 209; 46-12 converted both. The guard at line 218 is a different line.)
- 11 + 6 = 17.

`s7_budget_baseline` (row 7): the plan named it "`#[ignore]` strict form". At `bfae4351` the hit is a hang guard (it waits for the flusher thread to start) inside that ignored test.

### OQ4: metadata and storage crates

`grep -rnE 'elapsed\(\)' crates/metadata crates/storage --include='*.rs'` (crates/storage has no hit). None of these is an assert of the class.

| File:line | Side | Reason |
|-----------|------|--------|
| crates/metadata/tests/create_bench.rs:29, :35 | test | bench print, no assert |
| crates/metadata/tests/commit_bench.rs:64, :72, :103, :106, :118 | test | bench print / measured value for print, no assert |
| crates/metadata/tests/commit_counter_tests.rs:107 | test | bench print, no assert |
| crates/metadata/src/scrub_walk.rs:309 | production | renew interval check, not a test |
| crates/metadata/src/rehash/mod.rs:194 | production | progress interval check, not a test |
| crates/metadata/src/store.rs:1255, :1375 | production | commit phase timing for stats, not a test |

### Tests that a plan stopped on

None of 46-05 to 46-12 stopped on a test with no D-17 cure. Flakes found during these plans and their state: #469 (closed), #471 (closed), #481 (closed, fixed by #482), #486 (closed, fixed by #488), #489 (closed, fixed by #491).

## 10-run window

**Not met. Task 2 precondition unmet: 0 of 10.**

- Last Phase 46 merge: #487, merge commit `bfae4351` (2026-12-11T15:51:28Z). It is the head of `develop`.
- Push runs of `ci.yml` on `develop` with `headSha` that contains `bfae4351`: one, 48818323716, `in_progress` at the check (attempt 1; step "In-process crash suite (VT-04)" pending in the Linux and the macOS job).
- Plan verify (newest 10 completed push runs, success and attempt 1): **9**. The 10th is red, see below. All 10 are before the last Phase 46 merge, so none counts.

Red run before the window: 48796618364 on `0c1bd2c7` (the merge of #483, plan 46-12), attempt 1, macOS job, `cargo test --workspace`: `store_busy_tests::an_append_that_meets_a_busy_store_is_in_the_file_once` panicked at `store_busy_tests.rs:253:5` "no write met a busy store: the test did not run the case". No issue existed; filed **#492** (label bug) today. The test file has not changed since that run. This open flake can break the window; under rule 3 the count starts again after its fix.

## Issues

Nothing posted by this plan. States at the check:

| Issue | State | Note |
|-------|-------|------|
| #332 | OPEN | not commented: needs the 10-run window |
| #410 | OPEN | not commented: its comment points to the #332 comment |
| #426 | CLOSED | already closed before this plan; not commented |
| #388 | OPEN | not commented: no completed `develop` run has run the suite step yet |
| #390 | OPEN | not touched (D-19) |
| #492 | OPEN | filed by this plan (flake of run 48796618364) |

## Owner calls

- **D-13 (VT-05 wording).** VT-05 in REQUIREMENTS.md and success criterion 3 of Phase 46 say that lease, GC, journal, commit, shutdown, store-wiring and mount PRs "need the in-process suite" and that `crash.yml` runs after such merges and before each release. Under the owner decision of 2026-12-10 the suite is a step of `ci.yml` and thus part of `gh pr checks` on every PR (46-04), and `crash.yml` is optional, nightly on `develop`, and needed before the release. The owner decides whether to change the VT-05 text.
- **D-14 (release check).** The release phases need a step (46-04 wording): before the real release, a `crash.yml` run on `develop` must pass, checked by `release.yml`.

## Deviations from Plan

1. Task 1 verify is red on the count (17 > 14). The acceptance line on kind holds: every hit is a hang guard. The bound of 14 was a planning estimate made before six Phase 45 hang guards landed. Owner to accept or reject.
2. Task 2 stopped on its precondition (0 of 10 runs after the last merge), as the plan says. No wait loop, no re-run.
3. Task 3 not run (depends on the window). #426 was already closed.
4. Flake #492 filed (red run before the window, no issue before). Not fixed in this plan (coordinator: a separate fix).
5. No PR: the plan has no code change and forbids a PR. The executor rules ask for one PR; there is nothing to commit.
6. GSD state updates (STATE, ROADMAP, REQUIREMENTS) not run: forbidden by the plan and the executor rules.

## Next step to close

After #492 is fixed and 10 more pushes to `develop` complete green on attempt 1 with the suite step green in both jobs, re-run Tasks 2 and 3 of this plan.
