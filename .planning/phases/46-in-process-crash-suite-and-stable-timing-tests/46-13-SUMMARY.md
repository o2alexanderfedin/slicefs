---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 13
subsystem: phase close (evidence only)
tags: [vt-04, vt-05, vt-06, ci, inventory]
requires: [46-01, 46-02, 46-03, 46-04, 46-05, 46-06, 46-07, 46-08, 46-09, 46-10, 46-11, 46-12, 46-14]
provides: [closing inventory of the VT-06 class on develop@c9d90221, the 10-run window, closing comments on #332 #410 #426 #388]
affects: [.planning/REQUIREMENTS.md, .planning/ROADMAP.md]
key-files:
  created: []
  modified: [.planning/phases/46-in-process-crash-suite-and-stable-timing-tests/46-13-SUMMARY.md, .planning/REQUIREMENTS.md, .planning/ROADMAP.md]
decisions:
  - "All 17 VT-06-class grep hits on develop@c9d90221 are hang guards in bounded poll loops (one inside the #[ignore] s7_budget_baseline) or a simulated-clock compare (snapshot_publish.rs); no VT-06 gap"
  - "10-run window met: 49099342853 to 49120811977, all success on attempt 1, suite step green in both jobs, all after the last Phase 46 merge bfae4351"
  - "The count restarts after the red run (D-11), not after the merge of its fix (plan rule 3 wording); see 10-run window"
  - "#332, #410, #388 commented and closed; #426 (closed 2026-12-11) commented only; #390 not touched"
status: complete
checked: 2026-12-13
inspected_sha: c9d90221
actuals:
  tasks: 3
  commits: 1
---

# Phase 46 Plan 13: Phase close evidence Summary

**Status: COMPLETE.** Task 1 ran on 2026-12-11 at `bfae4351` and was checked again on 2026-12-13 at `c9d90221`. Tasks 2 and 3 ran on 2026-12-13. VT-04, VT-05 and VT-06 are met. Phase 46 is complete (14 of 14 plans).

## Closing inventory

Re-check on `origin/develop@c9d90221` (2026-12-13): the sum is still **17**, with two changes since `bfae4351`:

- `crates/slicefs-cli/tests/store_busy_tests.rs` has 0 hits now (row 10 below is gone): the #588 fix (#591 and its earlier commits) removed the wall-clock poll of `slow_disk`; the hold now ends on events of a loop that the manual clock tracks.
- New hit `crates/storage-engine/tests/snapshot_publish.rs:821` (commit `b88eba41`, plan 49-06), test `an_adopted_snapshot_tag_does_not_wait_for_a_round_that_condemned_its_pack`: `assert!(took < s.t.poll, ..)`. `took` is `s.clock.now() - start` of a `Sim` store (`model::store(host)`), a simulated clock. This is not a wall-clock sample, so it is outside the VT-06 class (a grep false positive; D-17 form 1).

Thus: 16 hang guards in bounded poll loops (one of them inside the `#[ignore]` test `s7_budget_baseline`, now at `stress_harness.rs:2198`) and one simulated-clock compare. No VT-06 gap.

Original Task 1 inventory, class grep on `origin/develop@bfae4351`:
`grep -rcE --include='*.rs' 'assert!\(.*(elapsed\(\)|took|wall|begin|started).*<' crates` -> **17** (the plan expected at most 14; its verify `fails_when > 14` is red on the count).

Every hit is a hang guard inside a bounded poll loop: the assert sits in a `while !event` / `loop` that waits for an event of another thread, and only bounds how long the test waits before it fails. No hit is a wall-clock bound on the work under test. Thus **no VT-06 gap**, and no gap issue (also true at `c9d90221`, see above).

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

**Met.** Plan verify (2026-12-13, one shot, just before the first issue comment): `gh run list --workflow ci.yml --branch develop --event push --status completed --limit 10 --json conclusion,attempt --jq '[.[] | select(.conclusion == "success" and .attempt == 1)] | length'` -> **10**.

| Run | Head | Created at (UTC) | Conclusion | Attempt | Suite step Linux | Suite step macOS |
|-----|------|------------------|------------|---------|------------------|------------------|
| 49120811977 | 6172c614 | 2026-12-13T14:20:45Z | success | 1 | success | success |
| 49119046306 | 362fb128 | 2026-12-13T14:03:50Z | success | 1 | success | success |
| 49117286915 | 9b35d10b | 2026-12-13T13:46:22Z | success | 1 | success | success |
| 49115244307 | 978ed7da | 2026-12-13T13:26:04Z | success | 1 | success | success |
| 49113092913 | 27ac01af | 2026-12-13T13:04:50Z | success | 1 | success | success |
| 49110588963 | f52d85b7 | 2026-12-13T12:39:11Z | success | 1 | success | success |
| 49105301962 | 225af819 | 2026-12-13T11:43:09Z | success | 1 | success | success |
| 49103618253 | 2d991614 | 2026-12-13T11:25:00Z | success | 1 | success | success |
| 49101879327 | 9ae90f5a | 2026-12-13T11:06:29Z | success | 1 | success | success |
| 49099342853 | 757016b1 | 2026-12-13T10:38:39Z | success | 1 | success | success |

The suite step is "In-process crash suite (VT-04)" of the jobs "Linux (tests, FUSE smoke, live checks, pjdfstest — in Docker)" and "macOS (cargo test, FUSE-T build)"; each was read once with `gh run view <id> --json jobs`.

- Last Phase 46 merge: #487, merge commit `bfae4351` (2026-12-11T15:51:28Z). `git merge-base --is-ancestor bfae4351 757016b1` (the oldest run of the window) exits 0.
- Runs 49093590330 (629653a5), 49089331752 (393e476b) and 49096780532 (9646ef3e) are also green on attempt 1 with the suite step green: 13 green runs in a row on `develop`.
- The last red push run before them: 49087823226 on `14fddf44` (merge of #571), macOS job, `pack_list::a_round_frees_a_list_that_no_commit_names`. Filed as flake #578 the same day; fixed by #580 (merge `225af819`, 2026-12-13T11:43Z).
- Raw run list saved at the check time in the scratch folder of this plan (not committed).
- No re-run, no wait loop. Run 49122732546 (`c9d90221`) was still in progress at the check and is not counted.

**Restart rule.** D-11 (CONTEXT) says: a red test in the window is a flake; fix it the same day or open an issue; "the count starts again". Plan rule 3 says "the count starts again after the fix". This SUMMARY counts from the next run after the red run (D-11: an issue alone is enough, so the restart cannot depend on a fix merge). Under the stricter reading (only runs whose head contains the fix `225af819`), the count is 7 (49105301962 to 49120811977), not 10. Owner to accept or reject this reading.

Flakes seen in the same period; only #578 was in a `develop` push run, before the window (all filed and fixed the same day, owner rule "flake seen once: fix now"):

| Flake | Where seen | Fix |
|-------|-----------|-----|
| #578 | develop push run 49087823226 (before the window) | #580 |
| #581 | local coverage run (Linux Docker) | #584 |
| #582 | local coverage run (Linux Docker) | #585 |
| #588 | PR run 49112486112 (PR #585), the same test as #492 | #591 (merge `c9d90221`, no completed run at the check) |

## Issues

Each comment went through `af:plain`; no home or tmp path, no license word, no work-side project name.

| Issue | Comment | State |
|-------|---------|-------|
| #332 | https://github.com/o2alexanderfedin/slicefs/issues/332#issuecomment-7674352055 | CLOSED (by this plan) |
| #410 | https://github.com/o2alexanderfedin/slicefs/issues/410#issuecomment-7674352820 | CLOSED (by this plan) |
| #388 | https://github.com/o2alexanderfedin/slicefs/issues/388#issuecomment-7674353622 | CLOSED (by this plan) |
| #426 | https://github.com/o2alexanderfedin/slicefs/issues/426#issuecomment-7674354324 | CLOSED (already closed 2026-12-11; comment only) |
| #390 | none | OPEN, not touched (D-19) |
| #492 | none | CLOSED 2026-12-11 (filed by the first try of this plan); the same test flaked again as #588, fixed by #591 |

## Owner calls

- **D-13 (VT-05 wording).** VT-05 in REQUIREMENTS.md and success criterion 3 of Phase 46 say that lease, GC, journal, commit, shutdown, store-wiring and mount PRs "need the in-process suite" and that `crash.yml` runs after such merges and before each release. Under the owner decision of 2026-12-10 the suite is a step of `ci.yml` and thus part of `gh pr checks` on every PR (46-04), and `crash.yml` is optional, nightly on `develop`, and needed before the release. The owner decides whether to change the VT-05 text.
- **D-14 (release check).** The release phases need a step (46-04 wording): before the real release, a `crash.yml` run on `develop` must pass, checked by `release.yml`.

## Deviations from Plan

1. Task 1 verify is red on the count (17 > 14). The acceptance line on kind holds: every hit is a hang guard or, at `c9d90221`, a simulated-clock compare. The bound of 14 was a planning estimate made before six Phase 45 hang guards landed. Owner to accept or reject.
2. First try (2026-12-11) stopped on the Task 2 precondition; this second try ran Tasks 2 and 3 on 2026-12-13.
3. Restart rule: the window counts from the run after the red run (D-11), not from the merge of the fix (plan rule 3). Under the stricter reading the count is 7. See "10-run window".
4. On the coordinator's order (overrides plan rule 1): a branch `planning/46-13-close`, one commit and one PR into `develop`; VT-04, VT-05 and VT-06 marked complete in REQUIREMENTS.md; Phase 46 marked complete in ROADMAP.md (checkbox and progress row 14/14, 2026-12-13). STATE.md not changed.
5. #426 was already closed: comment only, no re-close.
