---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 08
subsystem: tests (flusher, commit timer)
tags: [VT-06, timing-tests, manual-clock, flake]
requires: [45-08 (PR #468)]
provides: [flusher throttle and pass tests checked by counts, load evidence for the #332 flusher and timer tests]
affects: [crates/slicefs-cli/tests/flusher_tests.rs]
key-files:
  created: []
  modified: [crates/slicefs-cli/tests/flusher_tests.rs]
decisions:
  - "a_throttled_writer_does_not_wait_when_the_flusher_cannot_free: 2 s wall bound removed; counters (timeouts 0, no_room_exits 1) are the check (D-17 form 2)"
  - "a_pass_ends_when_no_step_frees (#481, coordinator decision): the pass runs to its end on the test thread under the 60 s watchdog; the step count is the check (D-17 form 2)"
  - "The #471 commit waits stay as they are: 200 of 200 under CPU load; the slow part seen under background priority is real CPU and I/O time (relog_ms=3226), no test-only clock cure; owner call"
status: complete
completed: 2026-12-11
requirements: [VT-06]
actuals:
  tokens: 1500
  tasks: 3
  commits: 23
plan_head_before: 2e128494ceae6f289b16443e6c0aaefd4308a4c9
plan_head_after: 3215846dc9c61631fa196a31d328dd334d9d6f9b
---

# Phase 46 Plan 08: Timing tests, flusher throttle, shutdown and commit timer Summary

The no-room throttle test and the no-step-frees pass test now check counters, not wall time; the named #332 flusher and commit-timer tests passed 200 of 200 runs each beside a CPU load. PR #482 into `develop`.

`commits: 23` counts `2e128494..HEAD` and includes the commits of `develop` brought in by two merges. On the first-parent line the branch has 2 task commits (cbcf4ba0, ecf109ab) and 2 merges of `develop` (47f90449, 689e1ba4).

## Task 1 step 0: state after plan 45-08

| Test | Wall-clock upper bound | Clock |
|---|---|---|
| `a_throttled_writer_does_not_wait_when_the_flusher_cannot_free` | yes: `took < 2 s` | `ManualClock` (`fresh_fs`) |
| `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends` | no (event waits, `recv_timeout(10 s)`, `wait_until(10 s)`) | system clock (`common::new_fs_with`) |
| `all_writers_throttled_while_a_commit_waits_flusher_paused` | no (event waits; commit `recv_timeout(10 s)`) | system clock (`common::new_fs_with`) |
| `commit_timer::tests::timer_commits_changes_and_waits_for_the_gate` | no | `ManualClock` (converted by 45-08) |
| `commit_timer::tests::a_timed_commit_writes_its_nodes_with_the_gate_released` | no (pause hooks) | n/a |

The plan Facts say 45-08 moved the two Task 2 tests to a `ManualClock`; it did not. No run failed, so they were not changed.

`45-08-SUMMARY.md` does not exist; the PR #468 body was used in its place.

## Per test

| Test | Old form | New check | D-17 form | Mutation red | Load |
|---|---|---|---|---|---|
| `a_throttled_writer_does_not_wait_when_the_flusher_cannot_free` | wall time `took < 2 s` | counters `timeouts` 0, `no_room_exits` 1, `errors` 1, write result | (2) | no-room exit removed from `throttle_wait`: `the writer returns: Timeout` (flusher_tests.rs:417) after 20.7 s; reverted | 200 of 200 |
| `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends` | event waits | no change: stable after 45-05/45-08 | n/a | n/a | 200 of 200 |
| `all_writers_throttled_while_a_commit_waits_flusher_paused` | event waits | no change: stable after 45-05/45-08 | n/a | n/a | 200 of 200 |
| `a_commit_that_finishes_during_the_destroy_work_ends_before_the_close` (#471, evidence only) | event waits | no change | n/a | n/a | 200 of 200 |
| `timer_commits_changes_and_waits_for_the_gate` | converted by 45-08 | no change | (1) by 45-08 | n/a (no change) | 200 of 200 |
| `a_timed_commit_writes_its_nodes_with_the_gate_released` | pause hooks | no change | (2) | n/a | 200 of 200 |
| `a_pass_ends_when_no_step_frees` (#481, added by coordinator decision) | `recv_timeout(5 s)` on a real pass | pass on the test thread under the 60 s watchdog; `st.steps <= 2`, `drops >= 1`, `published == 0` | (2) | `tried` filter removed from the budget-full loop of `flush_pass`: the pass loops, process aborts at 60 s (`SIGABRT`; the log has only "has been running for over 60 seconds", the watchdog line is lost with the captured output); reverted | 200 of 200 |

Load: each test, its binary with `--exact`, 200 runs in a row, beside one `timeout 3700 yes` per CPU (PIDs from `$!`, killed by a trap).

## #471

Under CPU load both #471 tests passed 200 of 200. That load is not the #471 load (full binary, background priority, a build beside). A probe of the full binary with `taskpolicy -b` beside the CPU load passed 19 of 20; a commit of the four-file throttle setup (the log of 28 parallel tests is mixed, so the test is not certain) printed `relog_bytes=4587520 relog_ms=3226`: the slow part is real CPU and I/O time of the relog, not a wait on a clock. No clock cure fits. The same form as the #481 fix (wait to the end under the watchdog; conditions `c.is_ok()` and `throttled_now == 4`) can apply, but this plan's Facts list and T-46-18 count it as a longer limit, so it was not applied. Owner call. #471 stays open; the PR references it without a closing keyword.

## Deviations from Plan

1. [Rule 2 / coordinator decision] `a_pass_ends_when_no_step_frees` was not in the plan. It failed once in the probe (`the pass returns: Timeout`, flusher_tests.rs:329). Issue #481 was filed; by coordinator decision the fix is in this PR (commit ecf109ab, "Fixes #481").
2. The GSD state, roadmap and requirements updates and the docs commit were skipped: the plan's rule 1 and the executor rules forbid them.
3. The #481 fix removes a `recv_timeout` and waits to the end under the 60 s watchdog. The Task 2 acceptance diff and T-46-18 flag that form; it is the coordinator's reversible decision, not the owner's.
4. The 200-run loops ran on builds of cbcf4ba0 and ecf109ab, before the merges of `develop` (the merges change no file of this plan). On the final head 689e1ba4: flusher_tests 28 passed, commit_timer::tests 5 passed, clippy clean in the changed file, storage-inventory gate pass. `scripts/time-inventory.sh` does not exist.
5. No `crash.yml` run (tests only, D-12).

After the #481 fix, a second probe of the full binary with `taskpolicy -b` (no CPU load) passed 20 of 20.

## #471 fix (coordinator decision, after the first report)

Commit 928d2865: in `all_writers_throttled_while_a_commit_waits_flusher_paused` the commit runs to its end (`recv()`); checks `c.is_ok()` and `throttled_now == 4`. In `a_commit_that_finishes_during_the_destroy_work_ends_before_the_close` the commit and the shutdown run to their end; checks `c == Ok(true)` and the shutdown result. The 60 s watchdog guards a hang. D-17 form (2); same deviation note as #481.
- Mutation red: a `park()` loop after the cut in `commit` (commit_timer.rs): both tests abort at the 60 s watchdog (SIGABRT); reverted.
- Load: 200 of 200 each beside one `yes` per CPU (build of 928d2865).
- Left as is: other 10 s commit waits in the file (for example `a_queued_commit_is_seen`, `shutdown_with_a_parked_flusher_step_and_a_queued_commit_ends`); the paused test still has the 30 s system-clock throttle limit of its writers (`throttle_setup`), which a commit longer than 30 s would trip.
- PR body: "Fixes #471. Fixes #481." Comment on #471 points to PR #482.

## Issues

- #481 (filed, label bug; fixed by PR #482; comment added). The default branch is `main`, so "Fixes #481" does not close it on a merge into `develop`: close it by hand after the merge.
- #471: fixed by PR #482 (commit 928d2865); needs a close by hand after the merge, as #481.

## Self-Check: PASSED

- crates/slicefs-cli/tests/flusher_tests.rs: FOUND
- cbcf4ba0, ecf109ab: FOUND on feature/46-08-timing-flusher
