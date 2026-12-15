---
phase: 45-virtual-time-in-tests
plan: 06
subsystem: slicefs-cli tests (lease, collector, follow, ctl spool)
tags: [virtual-time, manual-clock, lease, collector, follow, ctl, VT-03]
requires: [45-03]
provides:
  - "common::manual_app(clock: Arc<ManualClock>, tuning: Tuning) -> App"
  - "common::watchdog(name, limit) -> mpsc::Sender<()> (with the watchdog real-time comment)"
  - "lease, collector and follower tests of the #390 table on one ManualClock per test"
affects: [45-07, 45-10]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/common/mod.rs
    - crates/slicefs-cli/tests/lease_tests.rs
    - crates/slicefs-cli/tests/collector_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs
    - crates/slicefs-cli/tests/ctl_spool_tests.rs
requirements: [VT-03]
status: complete
pr: 464
branch: feature/45-06-lease-gc-tests
head: dbdaccc6c3d079d4cf2bbfdead7d4cc9876b20b9
commits: 6
plan_head_before: 44610e240da7b8c3cc4b8b4ccc4a830c85bcd663
plan_head_after: dbdaccc6c3d079d4cf2bbfdead7d4cc9876b20b9
issues: [451, 463]
crash_run: none (test files only)
actuals:
  tokens: 13500
  tasks: 3
  commits: 6
---

# Phase 45 Plan 06: lease, collector, follower and ctl spool tests on the manual clock

The in-process lease, collector and follower tests of the #390 table run on one `ManualClock` per test through `common::manual_app`. Each store of a converted test comes from an `App` on the test clock, and the collector stores come from `open::collector_store`. `collector_tests.rs` and `follow_tests.rs` have no `thread::sleep`. Each real wait left in the 4 files has a `// real time:` reason.

PR #464 into `develop`, head `dbdaccc6`. `commits: 6` is first-parent (4 test commits, 2 merges of develop). `actuals.tokens` = chars/4 of the diff of the 5 test files (53829 bytes).

## Commits

| Hash | Message |
|---|---|
| bb197137 | test(45-06): the lease tests run on the manual clock |
| 11e86110 | test(45-06): the collector and follower tests run on the manual clock |
| 08f15ca4 | test(45-06): the ctl spool tests say why they wait in real time |
| e0cb897f | test(45-06): two hold tests stop the writer before the clock moves; the ctl probe waits for the claimed file to go |
| e176a007 | Merge develop |
| dbdaccc6 | Merge develop (45-05, 45-09, 47-01, 47-02) |

## manual_app (for plan 45-07)

```rust
pub fn manual_app(clock: Arc<storage_engine::ManualClock>, tuning: storage_engine::Tuning) -> slicefs::App
pub fn watchdog(name: &'static str, limit: std::time::Duration) -> std::sync::mpsc::Sender<()>
```

The files keep a thin local `manual_app(&clock)` that calls `common::manual_app` with the times of the file.

## Converted tests

- lease (2 + the 45-03 tracer): `a_tag_mount_keeps_its_lease`, `a_lost_lease_makes_writes_eio_and_keeps_reads`, `a_live_mount_keeps_its_lease`.
- collector (6 + the 45-03 test): `a_mount_collects_while_it_writes`, `no_gc_interval_and_a_read_only_mount_run_no_collector`, `a_second_collector_is_skipped_with_a_note`, `the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing`, `a_stop_does_not_wait_for_a_round_that_runs`, `the_collector_thread_says_a_failed_round_and_goes_on`; `a_collector_thread_runs_on_the_manual_clock`.
- follow (8 + the 45-03 test): `a_follower_sees_the_next_commit`, `a_view_ends_with_its_last_handle`, `a_directory_handle_keeps_its_commit`, `the_hold_of_each_live_view_is_renewed`, `a_lost_hold_reads_as_io_not_corrupt`, `a_hold_that_was_lost_is_told_once`, `ttl_is_at_most_the_interval`, `the_live_views_stay_at_most_max_views`; `a_follower_polls_on_the_manual_clock`.

Hold tests (note of 45-09): `a_tag_mount_keeps_its_lease`, `the_hold_of_each_live_view_is_renewed` and `a_lost_hold_reads_as_io_not_corrupt` each run two collect rounds on ONE store value, each proven by a mutation (below).

## Mutation red (temporary, not committed; `git diff` clean after each)

Form 1: `common::manual_app` on `SystemClock`. Form 2: the acting side (mount or collector) on its own `ManualClock` that is never moved. Form 3: a test input that starts the thread.

| Test | Form | Failing line |
|---|---|---|
| a_live_mount_keeps_its_lease | 2 | `panicked at lease_tests.rs:207:10: a live writer holds the branch` |
| a_tag_mount_keeps_its_lease | 2 | `assertion left == right failed: the hold of the mount was renewed: Collected { ... expired: 1 ... }` |
| a_lost_lease_makes_writes_eio_and_keeps_reads | 2 | `ManualClock::advance_until: the condition is still false after 60s of virtual time (limit 60s)` |
| a_mount_collects_while_it_writes | 1 | `ManualClock::advance_until: ... after 60s of virtual time` (final form, re-run) |
| no_gc_interval_and_a_read_only_mount_run_no_collector | 3 (gc interval 1 on the first mount) | `["gc: freed 2 packs, 4227292 bytes; ..."]` |
| a_second_collector_is_skipped_with_a_note | 1 | `ManualClock::advance_until: ... after 60s of virtual time` |
| the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing | 1 | `ManualClock::advance_until: ... after 60s of virtual time` |
| a_stop_does_not_wait_for_a_round_that_runs | 1 | `ManualClock::advance_until: ... after 60s of virtual time` |
| a_collector_thread_runs_on_the_manual_clock | 1 | `ManualClock::advance_until: ... after 10s of virtual time (limit 10s)` |
| the_collector_thread_says_a_failed_round_and_goes_on | store clock not set | `ManualClock::advance_until: ... after 60s of virtual time` |
| a_follower_sees_the_next_commit | 1 | `ManualClock::advance_until: ... after 5s of virtual time (limit 5s)` |
| a_hold_that_was_lost_is_told_once | 1 | `ManualClock::advance_until: ... after 5s of virtual time (limit 5s)` |
| a_follower_polls_on_the_manual_clock | 1 | `ManualClock::advance_until: ... after 10s of virtual time (limit 10s)` |
| the_hold_of_each_live_view_is_renewed | 2 (follower on `with_caps(5 s, 5 s)`, never moved) | `both holds are alive, so nothing is freed: Collected { packs: 2, ... expired: 2 ... } left: (2, 2) right: (0, 0)` |
| a_lost_hold_reads_as_io_not_corrupt | 2 (collector on a clock never moved) | `the collector freed the commit that nobody held: Collected { packs: 0, ... expired: 0 ... }` |
| ttl_is_at_most_the_interval | 3 (interval 1, the 2 asserts on interval 0 removed) | `panicked at follow_tests.rs:681:5: no poll: the mount shows the commit that it opened` |
| a_view_ends_with_its_last_handle, a_directory_handle_keeps_its_commit, the_live_views_stay_at_most_max_views | none | NOT RED under any clock mutation: the event (a view ends with its last handle) does not depend on the clock (see Deviations) |

Form 1 passed (not red) for `a_live_mount…`, `a_tag_mount…`, `a_lost_lease…`, `no_gc…`, `the_hold…`, `a_lost_hold…`, `ttl…`: with real time the event also happens. Forms 2 and 3 above are the evidence for these.

ctl probe check: a request planted after the mount start makes `stale_spool_files_are_removed_at_mount_start` fail (`the planted request did not run`), so the probe reply is a real event.

## Loop counts (the test binary copied to scratch, `--exact`, runs in a row)

| Tests (one run = all of them) | Runs | Passed | Failed |
|---|---|---|---|
| a_collector_thread_runs_on_the_manual_clock | 200 | 200 | 0 |
| a_second_collector_is_skipped_with_a_note | 200 | 200 | 0 |
| the_collector_thread_runs_no_round_beside_a_reader_that_holds_nothing | 200 | 200 | 0 |
| a_stop_does_not_wait_for_a_round_that_runs | 200 | 200 | 0 |
| the_collector_thread_says_a_failed_round_and_goes_on | 200 | 200 | 0 |
| a_follower_sees_the_next_commit + a_view_ends… + a_directory_handle… | 190 | 190 | 0 |
| a_tag_mount… + a_lost_lease… + a_live_mount… | 168 | 166 | 2 (both a_live_mount, watchdog) |
| a_mount_collects… + no_gc… | 153 | 151 | 2 (both a_mount_collects, watchdog) |
| the_hold… + a_lost_hold… + a_hold_that_was_lost… | 148 | 147 | 1 (the_hold, watchdog) |
| ttl… + the_live_views… + a_follower_polls… | 160 | 159 | 1 (ttl, watchdog) |

The last 5 loops were stopped before 200 (develop moved; the merge rebuilds the `slicefs` binary that the tests call). 3 to 5 loops ran at once, at a load average of 15 to 70 (other executors). Each of the 6 failures is the 60 s `common::watchdog` abort in a run that took 60 to 100 s; alone each test takes 4 to 13 s. Cause (sample): each renew deadline that a clock move crosses is one real store write (`Writer::swap`: rename + fsync), about 1 s each under that disk load. Filed as **#463** (bug).

Earlier loops on older builds (not counted): the first lease loop 95/95 then 3600 s timeout; first collector and follower loops showed watchdog aborts and one harness fault (`NotFound` for `CARGO_BIN_EXE_slicefs` during a rebuild of the worktree). Those led to deviations 3 and 4.

## Wall time (4 files, the binaries one after the other)

Before any change (base, load 14): 88 s (`cargo test`, 4 binaries: collector 25.9 s, ctl 6.7 s, follow 26.1 s, lease 23.2 s).

Base `44610e24` and this branch in turns, same host, other loops running:

| Run | lease | collector | follow | ctl spool | Total | Load |
|---|---|---|---|---|---|---|
| base 1 | 24.8 s | 35.5 s | 46.3 s | 12.3 s | 122 s | 13 |
| after 1 | 23.7 s | 35.7 s | 26.2 s | 12.9 s | 99 s | 15 |
| after 2 | 27.0 s | 35.6 s | 28.5 s | 12.9 s | 105 s | 15 |
| base 2 | 25.9 s | 39.3 s | 68.8 s | 16.5 s | 150 s | 8 to 12 |

Less wall time in total; the gain is in `follow_tests`. `collector_tests` and `lease_tests` are about the same (the renew writes of the virtual moves cost about what the real sleeps did).

## Real-time waits left (each with its comment)

- lease: `slicefs_client`, `spawn_writer_with` (event poll: a real child process), `lease_child` (event poll: the parent process), `a_stopped_writer_stays_busy` (fixed wait (other-process)).
- ctl spool: `wait`, `run_while_the_server_goes` (event poll: a real client process), `take_server_lock` (event poll: a flock of another holder), `wait_for` (event poll: the real-time ctl server), `a_stop_with_no_shutdown_claims_no_more_requests` (fixed wait (#451)).
- common: `watchdog` `recv_timeout` (fixed wait (watchdog)).
- Not converted (no `thread::sleep`, the product waits on the system clock): `a_wait_for_a_dead_writer_prints_progress`, `a_copied_store_does_not_take_over_at_once`, `a_same_host_remount_after_a_kill_is_fast`, `a_remount_after_a_kill_needs_no_machine_id`, `a_restart_with_a_configured_machine_id_is_taken_after_one_renew`, `gc_after_a_kill_keeps_what_only_the_write_log_names` (#426), `a_dead_writer_lease_is_expired`, `gc_after_a_crash_keeps_what_only_the_write_log_names`, `gc_keeps_every_ref_on_a_sha256_store_with_16mib_chunks`.

## Verification on the merged head dbdaccc6 (load about 62)

- `collector_tests` 11 passed; `ctl_spool_tests` 11 passed; `follow_tests` 17 passed; `mount_clock_tests` 3 passed; `mount_roots_tests` 11 passed.
- `lease_tests` 14 passed, 3 failed: the #426 wall-clock limits (`a_same_host_remount_after_a_kill_is_fast`, `a_remount_after_a_kill_needs_no_machine_id`, `gc_after_a_kill_keeps_what_only_the_write_log_names`), not changed by this plan. All 4 files were green once at the same code before the merge (AFTER1 run: 17/11/17/11 passed).
- Plan awk gate: 0 unmarked sleeps in the 4 files. `dir_store` in lease_tests/follow_tests: 0. `thread::sleep` in collector_tests/follow_tests: 0. `pub fn manual_app` in common: 1.
- `storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/safety/clippy.sh` (before the last 2 test commits): CLIPPY ok, UNSAFE ok. `cargo clippy -p slicefs-cli --all-targets` on the merged head: no warning in the changed files.

## Deviations from Plan

1. **[Adaptation] API after #444/#435.** The plan's line numbers were stale; every wait was found again. #444 (`InScope`, no real-time rule) and #435 (`mounted.lock`) needed no test change: the tests use `advance`, `advance_until`, `drive` and `sleepers()` only, and `spool_files` already skipped `mounted.lock`.
2. **[Rule 2] `a_tag_mount_keeps_its_lease` got two collect rounds on one store value.** One round on a new store value only records the hold, so the old test could not fail. The first round is before the clock move, the second after; form 2 is red (`expired: 1`).
3. **`a_mount_collects_while_it_writes`: 6 passes with a 1 s clock move after each third pass**, not a 100 ms move per pass for 5 s. With 100 ms per pass the loop wrote 50 files, and each clock move serves the renew writes one at a time: the test took more than 60 s and hit the watchdog. Now a round runs after pass 3 and after pass 6, while the mount writes.
4. **`the_hold_of_each_live_view_is_renewed` and `a_lost_hold_reads_as_io_not_corrupt` stop the writer before the clock move** (it is not used after the last commit). The 30 renew writes of the writer (renew 100 ms over 3 s) made the tests take 12 to 53 s; now 5 to 6 s. The lease times are not changed. Mutation re-run on the final form (table).
5. **`a_stop_does_not_wait_for_a_round_that_runs` waits for `sleepers() == 0`, not for `helper.is_finished()`.** The helper thread is not known to the clock, so `advance_until(.., is_finished)` moved virtual time while the helper was not scheduled (one run: 21.9 s of the clock). The check is now "less than 20 s of the clock" (the old real-time number), far below the 120 s grace; the join of the helper is bounded by the watchdog.
6. **Extra tests converted, because the plan's `== 0` sleep greps needed it:** `a_follower_sees_the_next_commit`, `a_view_ends_with_its_last_handle`, `a_directory_handle_keeps_its_commit`, `the_live_views_stay_at_most_max_views` (callers of `wait_for`), `the_collector_thread_says_a_failed_round_and_goes_on` (caller of `wait_until`; its Rig store gets `es.clock = clock`).
7. **No mutation red for 3 view tests** (`a_view_ends…`, `a_directory_handle…`, `the_live_views…`): the must-have "a converted test fails under a mutation" is not met for them. Their event does not depend on the clock; they are on the clock only to remove the real-time poll.
8. **`readers(&store)` in collector_tests now takes the test `App`** (it built a second `App` on the system clock).
9. **`stale_spool_files_are_removed_at_mount_start`: the 1 s fixed wait became an event** (the reply of a later probe request with an unknown schema, and its `.running` file gone). Only the 300 ms wait got an issue (#451), not one issue for two waits.
10. **Lease 200-run count not reached** (168 in a row on the final binary, 2 watchdog aborts), and four other loops stopped at 148 to 190: see Loop counts and #463.
11. `#451` was first filed with the label `enhancement`; changed to `bug` on request of the coordinator.
12. The wall time was measured with base binaries built in a temporary worktree (removed), in turns with the branch binaries, because the host load changed from 8 to 70 during the plan.
13. Plan rule "no crash gate" kept: no crash run.

## Issues

- **#451** (bug): no API shows when `stop_ctl` has set its signal; the 300 ms fixed wait names it.
- **#463** (bug): the 60 s watchdog of manual-clock tests fires under a high disk load (6 failures in the loops).
- **#426**: comment with the 4 lease wall-clock failures at load 20 to 24 (comment 7611253707).

## Known Stubs

None.

## Threat Flags

None. T-45-16: mutation table above. T-45-17: stops on helper threads with clock-visible conditions, watchdog in each converted test; the watchdog aborts under load are #463.

## Self-Check: PASSED

Commits bb197137, 11e86110, 08f15ca4, e0cb897f, e176a007, dbdaccc6 are on `origin/feature/45-06-lease-gc-tests`; PR #464 exists; issues #451 and #463 exist.
