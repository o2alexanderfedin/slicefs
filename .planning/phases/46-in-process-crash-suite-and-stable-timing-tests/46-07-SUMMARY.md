---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 07
subsystem: slicefs-cli tests (lease)
tags: [virtual-time, manual-clock, lease, VT-06]
requires: [45-06]
provides:
  - "lease_tests::manual_app_of(clock, tuning, ids, machine_id_file): the App of a kill test on a ManualClock"
affects: []
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/lease_tests.rs
requirements: [VT-06]
status: complete
pr: 473
branch: feature/46-07-timing-lease
head: 47f85e3013ca75bf0e0fdd040e90b440245c7f16
commits: 12
commits_first_parent: 4
plan_head_before: c09033561aeb6b2e4f6ea84dee589be4703acf1e
plan_head_after: 47f85e3013ca75bf0e0fdd040e90b440245c7f16
issues: []
crash_run: none (test file only, D-12)
actuals:
  tokens: 3600
  tasks: 3
  commits: 12
---

# Phase 46 Plan 07: lease kill, restart, gc-after-kill and busy tests on the manual clock

The six lease tests with a wall-clock upper bound now check the virtual time of a `ManualClock` and the lease lines. The kill tests keep their real child process and the real `kill -9`; the SIGSTOP child stays real. `collector_tests::a_stop_does_not_wait_for_a_round_that_runs` was converted by 45-06 (no change; mutation and load evidence only).

PR #473 into `develop`, head `47f85e30`. `commits: 12` is `git rev-list --count c0903356..HEAD` (it counts the 8 commits that the merge of `develop` brought); first-parent: 3 test commits and 1 merge. `actuals.tokens` = chars/4 of the diff of `lease_tests.rs` (14499 bytes).


## Commits

| Hash | Message |
|---|---|
| 0cea4e71 | test(46-07): the same-host remount after a kill checks the clock, not the wall time |
| 25bd6a16 | test(46-07): kill, restart and gc-after-kill tests check the clock |
| 1560e7f8 | test(46-07): busy and collector stop tests check events, not the wall time |
| 47f85e30 | Merge develop into 46-07 (47-03, PR #465) |

## Task 1 step 0: tests with a wall-clock upper bound after 45-06

`lease_tests.rs` (at `c0903356`): `a_same_host_remount_after_a_kill_is_fast` (2 s), `a_remount_after_a_kill_needs_no_machine_id` (2 s), `a_restart_with_a_configured_machine_id_is_taken_after_one_renew` (< `EXPIRE`), `gc_after_a_kill_keeps_what_only_the_write_log_names` (< `EXPIRE`), `a_busy_branch_gives_the_busy_message_at_once` (10 s), `a_stopped_writer_stays_busy` (10 s per round, plus a real sleep of `EXPIRE` + 500 ms).
`collector_tests.rs`: none (`a_stop_does_not_wait_for_a_round_that_runs` converted by 45-06).

## Per test

| Test | Old bound | New check | D-17 form |
|---|---|---|---|
| a_same_host_remount_after_a_kill_is_fast | `start` < 2 s wall | `start` in `clock.drive(POLL, expire + LIMIT)`, virtual time < `expire` (60 s); 0 waiting, 1 "taking it at once" | (1)+(2) |
| a_remount_after_a_kill_needs_no_machine_id | `start` < 2 s wall | the same | (1)+(2) |
| a_restart_with_a_configured_machine_id_is_taken_after_one_renew | `RENEW + POLL` <= wall < `EXPIRE` | `RENEW + POLL` <= virtual < `EXPIRE`; "waiting up to 250 ms", "the machine restarted" | (1)+(2) |
| gc_after_a_kill_keeps_what_only_the_write_log_names | `gc_report` < `EXPIRE` wall | `gc_report` and the remount each in a drive; together virtual < `EXPIRE`; `expired 0;`; 0 waiting | (1)+(2) |
| a_busy_branch_gives_the_busy_message_at_once | < 10 s wall | mount and open on the clock, open in a drive; busy text, 0 waiting, virtual < `RENEW` | (1)+(2) |
| a_stopped_writer_stays_busy | < 10 s wall per round + real sleep | each open in a drive; busy text, 0 waiting, virtual < `RENEW`; `clock.advance(EXPIRE + 500 ms)` replaces the sleep | (1)+(2) |
| collector_tests::a_stop_does_not_wait_for_a_round_that_runs | none left (45-06) | converted by 45-06 | (1) |

## Mutation red (not committed; `git diff` clean after each)

| Test | Mutation | Failing line |
|---|---|---|
| a_same_host_remount_after_a_kill_is_fast | `liveness::judge`: same lock file gives `Unknown` | `panicked at lease_tests.rs:570:5: the remount used 60s of the clock: ["branch ... is held by writer ...; waiting up to 60 s for it to renew (waited 50 ms); ..."` |
| a_remount_after_a_kill_needs_no_machine_id | same | `panicked at lease_tests.rs:672:5: the remount used 60s of the clock: [...]` |
| gc_after_a_kill_keeps_what_only_the_write_log_names | same | `panicked at lease_tests.rs:608:5: the gc and the remount used 3s of the clock: ... gc: freed 0 packs, 0 bytes; copied 0 bytes; expired 1; ...` |
| a_restart_with_a_configured_machine_id_is_taken_after_one_renew | `judge` never gives `Restarted` | `panicked at lease_tests.rs:694:5: the open used 3s of the clock: ["... waiting up to 3 s for it to renew (waited 50 ms) ..."` |
| a_busy_branch_gives_the_busy_message_at_once | test input: open with another journal folder (`m2`), so the journal lock does not refuse it | `panicked at lease_tests.rs:370:5: no wait: ["... waiting up to 3 s for it to renew (waited 50 ms); ..."]` |
| a_stopped_writer_stays_busy | test input: SIGKILL and reap the child after round 0 (its flock goes) | `panicked at lease_tests.rs:773:14: a hung writer holds the branch` |
| collector a_stop_does_not_wait_for_a_round_that_runs | the grace loop of a round (collect.rs step 7) does not call `beat()` | `panicked at manual_clock.rs:352:17: ManualClock::advance_until: the condition is still false after 60s of virtual time (limit 60s)` |

Each mutation run failed in 2 to 8 s of real time; none hit the watchdog.

## Load evidence (binary copied to scratch, `--exact`, 200 runs in a row, one `timeout 3700 yes` per CPU (32), PIDs killed in a trap; loops one at a time; load average 45 to 104)

| Tests (one run = all) | Binary | Runs | Passed | Failed | Wall |
|---|---|---|---|---|---|
| the 4 kill tests | before the develop merge (1560e7f8) | 200 | 200 | 0 | 2452 s |
| a_busy_branch…, a_stopped_writer_stays_busy | merged head (47f85e30) | 200 | 200 | 0 | 1092 s |
| collector a_stop_does_not_wait… | merged head (47f85e30) | 200 | 200 | 0 | 699 s |

So "200 of 200 under load" for each of the 7 tests.

## Verification

- Task 1 verify: 1 passed. Task 2 verify: 4 passed (the filter also took Task 1's test). Task 3 verify on merged head: `collector_tests` 11 passed, `lease_tests` 17 passed, 1 ignored.
- Grep `assert!\(.*(elapsed\(\)|took|wall|begin|started).*<`: 0 in `lease_tests.rs`, 0 in `collector_tests.rs`.
- `gh pr list --head feature/46-07-timing-lease --base develop`: 1.
- `cargo clippy -p slicefs-cli --all-targets`: no warning in the changed files (merged head). `scripts/safety/clippy.sh`: CLIPPY ok, UNSAFE ok (before the merge). `storage-inventory.sh --gate`: exit 0 (merged head). `scripts/time-inventory.sh`: not on the branch.
- PR CI on 47f85e30: Linux, macOS, Release scripts all SUCCESS.

## Deviations from Plan

1. **Mount stop on the test thread, not on a helper thread with `advance_until`.** `started.stop()` does not wait on the clock (the 45-06 tests already call it this way), and 45-06 deviation 5 showed that `advance_until(.., helper ended)` moves the clock while the helper is not scheduled; each renew deadline it crosses is a real fsync (#463). The watchdog bounds the stop.
2. **`gc_after_a_kill_…`: the virtual-time check covers `gc_report` and the remount, plus 0 waiting lines.** With the `judge` mutation the round itself also waited (`expired 1`), but the remount is the place that must not wait for the lease of the dead writer, so both are in the sum. Under that mutation the `expired 0;` assert still passed (it uses `.any`, and an earlier round line matched while a later line said `expired 1`); for this test the virtual-time assert is the check that fails, not the count. The assert form is the pre-plan form and is not changed.
3. **Drive limit `expire + LIMIT`** (virtual cap, above `expire` as the plan asks) so that a mutation fails by the virtual-time assert, not by a race with the cap. `LONG_EXPIRE` (60 s) names the long `expire` of the two remount tests.
4. **Busy mutations are test inputs** (another journal folder; SIGKILL of the child), as the plan allows.
5. **`a_stopped_writer_stays_busy`**: the parent has no mount, so the clock move between rounds crosses no renew of the parent. The open measures `expire` from its own first look, so the move adds no extra proof; it is kept per the plan.
6. **#426 not closed**: it also names `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app` and `rehash_tests::gc_of_a_copy_does_not_wait_for_the_hold_of_a_killed_rehash`, which are outside this plan. The PR says "Refs #426".
7. **#463 not fixed** (needs product code or `common/mod.rs`). In the converted tests the clock moves only inside the drive of an open or of the gc; no converted test calls `advance` while a mount of the parent is alive (not measured as a count of renew writes).
8. The kill-test loop used the binary from before the merge of `develop` (47-03, index code only); the other two loops used the merged binary.
10. **Local `cargo test` scope**: only the two touched test targets (`--test lease_tests --test collector_tests`) ran locally, not every target of `slicefs-cli`; the macOS CI job ran `cargo test` on head 47f85e30 (SUCCESS).
9. GSD STATE/ROADMAP/REQUIREMENTS not updated (owner rules: only this SUMMARY, not committed in the main checkout).

## Issues

None filed: no flake was seen (600 loop runs, 3 full file runs, CI green).

## Known Stubs

None.

## Threat Flags

None. T-46-16: the lease-line asserts stay; mutation table above. T-46-17: watchdog per converted test, `Reaper` for the SIGSTOP child, 200 runs under load each.

## Self-Check: PASSED

Commits 0cea4e71, 25bd6a16, 1560e7f8, 47f85e30 are on `origin/feature/46-07-timing-lease`; PR #473 exists.
