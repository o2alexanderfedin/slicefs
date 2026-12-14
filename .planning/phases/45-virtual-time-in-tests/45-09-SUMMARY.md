---
phase: 45-virtual-time-in-tests
plan: 09
subsystem: tests (storage-engine, slicefs-cli)
tags: [virtual-time, manual-clock, test-waits, VT-03]
requires: [45-01, 45-03, fix-431]
provides:
  - "takeover a_copied_journal_folder_waits_for_expire on a ManualClock (tracked renew thread, both opens in drive)"
  - "stop a_stop_ends_a_round_that_waits_for_its_grace on a ManualClock (tracked round thread, advance(0) sync)"
  - "mount_roots a_reader_mount_renews_its_hold on one ManualClock (mount App + collector_store), two rounds"
  - "a // real time: reason in the 45-10 gate form above every thread::sleep left in the 14 files"
affects: [45-06, 45-10]
key-files:
  created: []
  modified:
    - crates/storage-engine/tests/takeover.rs
    - crates/storage-engine/tests/stop.rs
    - crates/storage-engine/tests/big_objects.rs
    - crates/storage-engine/tests/writer_get.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
    - crates/slicefs-cli/tests/lock_wait_rows.rs
    - crates/slicefs-cli/tests/s3_front_tests.rs
    - crates/slicefs-cli/tests/store_spec_tests.rs
    - crates/slicefs-cli/tests/write_log_replay_tests.rs
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - crates/slicefs-cli/tests/gc_cli_tests.rs
    - crates/slicefs-cli/tests/root_commit_tests.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
requirements: [VT-03]
status: complete
pr: 448
commits: 3
plan_head_before: 44610e240da7b8c3cc4b8b4ccc4a830c85bcd663
plan_head_after: 7a7760aa8d6248cef768347bf3f2ce7d41f2eab0
actuals:
  tokens: 6950
  tasks: 3
  commits: 3
---

# Phase 45 Plan 09: Remaining test waits Summary

Three tests move to a `ManualClock` (takeover renew, collector stop, mount-roots hold expiry); every other real wait in the 14 files has a `// real time:` reason in the form that the 45-10 gate checks.

PR: **#448** into `develop`, branch `feature/45-09-remaining-test-waits`, head `7a7760aa8d6248cef768347bf3f2ce7d41f2eab0`, base `44610e24` (includes #444 / fix-431). No crash test (tests only).
`actuals.tokens` = chars/4 of the diff (27817 bytes).

## Commits

| Hash | Message |
| ---- | ------- |
| 9dfc4f07 | test(45-09): the storage-engine renew and stop tests run on the manual clock |
| 5532c409 | test(45-09): the mount-roots hold expiry runs on the manual clock; polls say why |
| 7a7760aa | test(45-09): the real-process, FUSE and load tests say why they wait in real time |

## Mutation red (not committed)

- takeover `a_copied_journal_folder_waits_for_expire` (form: the renew thread on its own `ManualClock` that the test never advances):
  `thread 'a_copied_journal_folder_waits_for_expire' panicked at crates/storage-engine/tests/takeover.rs:708:5: Ok(())` and `test result: FAILED. 0 passed; 1 failed` (the open took the branch over instead of `BranchBusy`).
- stop `a_stop_ends_a_round_that_waits_for_its_grace` (form: the stop flag is never set):
  `ManualClock::advance_until: the condition is still false after 60s of virtual time (limit 60s)` and `test result: FAILED. 0 passed; 1 failed` (grace 120 s).
- mount_roots `a_reader_mount_renews_its_hold` (second form: the mount on its own `ManualClock` that the test never advances; collector store on the test clock):
  - with ONE collect round (the plan's shape): `test result: ok. 1 passed` -- the mutation stayed green (see deviation 3).
  - with TWO rounds (committed shape): `assertion left == right failed: the hold is alive, so nothing is freed: Collected { packs: 1, bytes: 303550, copied: 103, expired: 1, ... } left: (1, 1) right: (0, 0)` and `test result: FAILED. 0 passed; 1 failed`.

Tracer gate (auto): Task 1 verify re-run green before Task 2 (takeover 29, stop 2, big_objects 7, writer_get 12 passed; awk 0).

## Waits that stay, by reason

| Tag | Sites |
| --- | ----- |
| `event poll` | `big_objects.rs` and `writer_get.rs` (MemShared held counts; storage out of scope, no wait API); `s3_front_tests.rs` (child process end); `write_log_replay_tests.rs` (size change during the park); `fuse_mount_tests.rs` (mount table); `gc_cli_tests.rs:406` and `temp_branch_tests.rs:509` (child waits for its parent to end); `stress_harness.rs` flusher start (no event: only `test_flusher_running`) |
| `fixed wait (other-process)` | `store_spec_tests.rs`, `gc_cli_tests.rs:469`, `root_commit_tests.rs`, `temp_branch_tests.rs:541` (child-process polls whose loop line is more than 6 lines above the sleep); `fuse_mount_tests.rs` container age (OrbStack) and unmount EBUSY retry |
| `fixed wait (real-latency)` | `lock_wait_rows.rs` (lock-stats rows); `stress_harness.rs` 8 waits (commit pace x2, memory sample, hold time, holder pause, write pace, probe pace, load duration) |
| `fixed wait (watchdog)` | `stress_harness.rs` deadlock check; the new local watchdogs (`recv_timeout`, not gated) in takeover.rs, stop.rs, mount_roots_tests.rs |
| `fixed wait (#N)` | none; no issue opened |

## Verification

- Plan verify: Task 1 `cargo test -p storage-engine --test takeover --test stop --test big_objects --test writer_get`: 29 + 2 + 7 (1 ignored) + 12 passed; awk 0. Task 2 `--test mount_roots_tests --test lock_wait_rows --test store_spec_tests --test write_log_replay_tests`: 11 + 0 (feature-gated) + 4 + 34 passed; `--features s3 --test s3_front_tests --no-run` OK; awk 0. Task 3 `--test gc_cli_tests --test root_commit_tests --test temp_branch_tests`: 9 (1 ignored) + 25 + 17 (1 ignored) passed; `--test fuse_mount_tests --test stress_harness --no-run` OK; awk 0. Extra: `--features lock-stats --test lock_wait_rows --no-run` OK.
- Acceptance greps: `ManualClock` in takeover.rs 4; `thread::sleep` in stop.rs 0; `dir_store` in mount_roots_tests.rs 0; `ManualClock` in mount_roots_tests.rs 5.
- 6-line loop rule of the 45-10 gate for every `event poll` (scratch script over all storage-engine and slicefs-cli test files): no miss.
- Repeats: takeover test 20/20; stop.rs 20/20; `a_reader_mount_renews_its_hold` 15/15 (load average about 15).
- `storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/safety/clippy.sh`: CLIPPY ok, UNSAFE ok. `cargo clippy -p storage-engine -p slicefs-cli --all-targets`: no warning in the 14 files.
- `cargo test -p storage-engine --no-fail-fast` (load average about 15): unit tests, attacks, big_objects, branch_log_faults, build, dead_leases all ok; `each_step` did not finish inside the 2400 s bound of that run (low CPU, step-scheduled simulation; no failure line). Run alone afterwards (load average about 10): `test result: ok. 6 passed; 0 failed ... finished in 452.51s`. Slow, not hung. This PR does not change it (no storage-engine src change); CI on the base `44610e24` and on PR #448 passed. The binaries after it, run in a second command: fork 22, hashes 8, manual_clock 12, mem_shared 2, model 1, put_bench 0 (1 ignored), review 6, same_seed 1, seal 10, stop 2, takeover 29, tombstones 6, writer_get 12 passed; doc tests 1 + 2 passed.

## Deviations from Plan

1. **[Adaptation to #444] No API change needed.** None of the 14 files call `Clock::slice` or `wait_ends`, so the `InScope` change does not touch them; the converted tests use only `sleep`, `advance`, `advance_until`, `drive`, `track`, `now`. Line numbers matched the plan facts on `44610e24` (takeover `:670`, stop `:47`, big_objects `:47`, writer_get `:182`, mount_roots `:313`, etc.).
2. **[Rule 1] stop.rs: the round runs on a tracked thread, not with a setter thread.** With `drive`, the pump moves the clock at once, so a setter that waits for `sleepers() >= 1` races the grace (flaky). The round thread takes a track before the test moves the clock; `clock.advance(Duration::ZERO)` returns when the round sleeps (advance settles first), then the test sets the flag. The next `collect` runs inside `drive` (it may sleep on the clock). The real-time `begin.elapsed() < 30 s` check became a virtual `used < 1 s` check.
3. **[Rule 1] mount_roots: two collect rounds.** The collector keeps the first time it saw a hold in `Store.holds` (`HoldWatch`), so one round on a new store value never ends a hold. The test as planned passed also when the mount did not renew (mutation run). The test on develop has the same one-round shape; that it cannot go red either is read from `HoldWatch` and `look` (`collect.rs`), not from a run. The test now runs a first round, `advance(EXPIRE * 3)`, and a second round on the same store value; the mutation then fails (above).
4. **takeover.rs: the renew thread uses the `Arc<ManualClock>` directly** (`clock.sleep(50 ms)`), the same object as `Store.clock`, and has a track and a start handshake (needed: an untracked sleeper is settled once it leaves `sleep`, so the clock could step past its renewal). The real `start.elapsed() >= expire` became a virtual check on the clock.
5. **Comment class changed for four child-process polls.** `store_spec_tests.rs`, `gc_cli_tests.rs:469`, `root_commit_tests.rs`, `temp_branch_tests.rs:541` are polls, but their `loop`/`while` line is more than 6 lines above the sleep, so the 45-10 gate would not count them as `event poll`. They have `fixed wait (other-process)` (no code reshape). Also the `fuse_mount_tests.rs` unmount retry (plan: `event poll`) has `fixed wait (other-process)`: it is a retry pause while the FUSE mount is busy (EBUSY); its `loop` line is 10 lines above the sleep.
6. **Local watchdogs** in takeover.rs, stop.rs and mount_roots_tests.rs (copies of the 45-03 helper), because plan 45-06 owns `tests/common/mod.rs` and runs at the same time. Plan 45-06 can move them to `common`.
7. **Process.** Per the owner rules: no STATE/ROADMAP/REQUIREMENTS update, this SUMMARY is not committed, no crash test.

## Issues

- No new issue. No flake seen. `each_step` passed when run alone (452 s); the first run only ran out of its time bound under load.

## Note for 45-06 / the merge order

Plans 45-06 and 45-09 run side by side. The one that merges later rebases on `develop` and runs `lease_tests`, `collector_tests`, `follow_tests`, `mount_clock_tests` and `mount_roots_tests` again.

## Known Stubs

None.

## Threat Flags

None. T-45-22: mutation per conversion (above). T-45-23: each group with its reason in the PR body.

## Self-Check: PASSED

The 14 files exist; the 3 commits are ancestors of `7a7760aa` on `origin/feature/45-09-remaining-test-waits`; PR #448 exists.
