---
phase: 45-virtual-time-in-tests
plan: 03
subsystem: slicefs (lease, collector, follow, ctl, stop)
tags: [virtual-time, manual-clock, lease, collector, follow, VT-01, VT-03]
requires: [45-01]
provides:
  - "RenewThread (writer, hold, views), CollectorThread and Follower wait on the clock of their store, with loop tracks"
  - "StopSignal::spawn_loop: the loop thread has its track before the start returns"
  - "LeaseSetup::on_wait throttles on WaitInfo.waited (engine clock), summed over new watches of one open"
  - "a_live_mount_keeps_its_lease on a ManualClock (tracer)"
affects: [45-04, 45-06, 45-10]
key-files:
  created: []
  modified:
    - crates/slicefs/src/lease.rs
    - crates/slicefs/src/collector.rs
    - crates/slicefs/src/follow.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/stop.rs
    - crates/slicefs-cli/tests/lease_tests.rs
    - crates/slicefs-cli/tests/collector_tests.rs
    - crates/slicefs-cli/tests/follow_tests.rs
requirements: [VT-01, VT-03]
status: complete
commits: 8
plan_head_before: 54f2c6f6aa771a8648645a53463fcdb949db89ac
plan_head_after: bb4c1a289b27503aa4f0ef8f7ac8939c0792395c
pr: 428
crash_run: 48538753204
actuals:
  tokens: 6900
  tasks: 2
  commits: 8
---

# Phase 45 Plan 03: Periodic threads on the store clock Summary

The lease renew threads (writer, hold, views), the collector thread and the follower now wait on the clock of their store, with loop tracks and a start handshake (`StopSignal::spawn_loop`); the lease wait printer throttles on the engine clock; `a_live_mount_keeps_its_lease` runs in process on a `ManualClock`, 200 of 200.

PR: #428 (into `develop`), branch `feature/45-03-periodic-threads`, head `bb4c1a289b27503aa4f0ef8f7ac8939c0792395c`.
Crash gate: `crash.yml` mode=both rounds=50, run id **48538753204**, head SHA `bb4c1a289b27503aa4f0ef8f7ac8939c0792395c` (dispatched once after the last push; not waited for).
`actuals.tokens` = chars/4 of the diff (27438 bytes).

## Commits (in order)

| Hash | Message |
| ---- | ------- |
| 675f4f52 | test(45-03): a live mount keeps its lease on a ManualClock |
| 513318fc | feat(45-03): the renew threads wait on the store clock |
| a5a6538a | test(45-03): the collector and the follower run on the manual clock |
| 4f8e9adc | feat(45-03): the collector and the follower wait on the store clock |
| 9d600994 | fix(45-03): the renew threads have their track before the start returns |
| 77e9953c | test(45-03): a wait that watches again prints once for each period |
| 1d8d1f5b | fix(45-03): the wait printer counts on over a new watch of one open |
| bb4c1a28 | fix(45-03): spawn_loop ignores the handshake results with let _ |

## Red evidence

- Task 1, `a_live_mount_keeps_its_lease` on the old renew threads (commit 675f4f52):
  ```
  thread 'a_live_mount_keeps_its_lease' panicked at crates/slicefs-cli/tests/lease_tests.rs:233:10:
  a live writer holds the branch
  test result: FAILED. 0 passed; 1 failed; ... finished in 1.26s
  ```
  (The open of the other machine took the branch over: no renewal in the virtual watch.) Same result on a second run.
- Task 1, `lease::tests::a_wait_prints_at_once_and_then_once_for_each_period` on the old real-time throttle:
  ```
  panicked at crates/slicefs/src/lease.rs:469:9:
  assertion `left == right` failed: the third look is past the period of the first line
    left: 1
   right: 2
  ```
- Task 2 (commit a5a6538a), both on the old threads:
  ```
  thread 'a_collector_thread_runs_on_the_manual_clock' panicked at crates/storage-engine/src/manual_clock.rs:354:17:
  ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)
  thread 'a_follower_polls_on_the_manual_clock' panicked at crates/storage-engine/src/manual_clock.rs:354:17:
  ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)
  ```
- Start race (see deviation 1): the collector test on clock + track but no handshake failed the same way (`advance_until ... after 10s`). Debug prints: the test's `advance(1.9 s)` ended before the thread ran its first line (`loop enter 3.5s`); the thread's `track` returned only at 11.9 s; the first round started at 13.9 s instead of 2 s.
- Restart throttle (commit 77e9953c), on the `saturating_sub` throttle:
  ```
  panicked at crates/slicefs/src/lease.rs:492:9:
  assertion `left == right` failed: the whole wait is one period past the second line
    left: 2
   right: 3
  ```

Tracer gate (auto): verify re-run after Task 1 green (`a_live_mount_keeps_its_lease` 1 passed, `lease::` 11 passed); expanding.

## Stability and time

- `a_live_mount_keeps_its_lease`: 200 of 200 passed (test binary run directly with `--exact`, binary built at commit 1d8d1f5b; 1117 s for the loop). A first loop was stopped early and not counted: its binary was built from a temporarily instrumented source.
- `a_collector_thread_runs_on_the_manual_clock`: 30 of 30. `a_follower_polls_on_the_manual_clock`: 30 of 30.
- Real time of the tracer test (cargo "finished in"): before 4.96 s, 5.67 s, 6.16 s (3 runs); after 3.18 s (1 run). The load was not recorded for these runs. Later, at load average 6 to 10: 5.5 s to 5.8 s (3 runs). No real wait is left in the test. Measured parts (debug prints, one run): seed ~0.85 s, start ~0.13 s, `drive` of the open ~0.17 s, `advance(3.5 s)` ~1.7 s. The cause of the 1.7 s was not measured (a guess: the store writes of about 35 renewals).

## Verification

- `cargo test -p slicefs-cli --test lease_tests a_live_mount_keeps_its_lease`: 1 passed. `cargo test -p slicefs --lib lease::`: 12 passed.
- `--test collector_tests --test follow_tests --test lease_tests --test ctl_spool_tests`: 11 + 17 + 17 (1 ignored) + 11 passed.
- `cargo test -p slicefs --lib`: 513 passed. `cargo test -p slicefs --tests`: 523 passed (lib, 3 test files, example).
- Whole `cargo test -p slicefs-cli --no-fail-fast` at head `bb4c1a28` (load average 10 to 12): 65 test binaries, 1037 passed, 0 failed, 13 ignored.
- An earlier run without `--no-fail-fast` (load average 8 to 10) stopped after `lease_tests` with 3 failures: `a_same_host_remount_after_a_kill_is_fast` (2.15 s, limit 2 s), `a_remount_after_a_kill_needs_no_machine_id` (2.25 s), `gc_after_a_kill_keeps_what_only_the_write_log_names` (5.27 s, limit 3 s). These are the known wall-clock limits of issue #426 (system clock). Two later runs of `lease_tests` alone: 17 passed, 0 failed. Comment added to #426.
- `storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/safety/clippy.sh`: exit 0 (CLIPPY ok, UNSAFE ok). `cargo clippy -p slicefs -p slicefs-cli --all-targets`: no warning in changed lines (existing: `tests/multi_handle_posix.rs:58`).
- Acceptance greps: `with_clock` in lease.rs 2, collector.rs 1, follow.rs 1; `Instant` in production lease.rs 0; `thread::sleep` in lease.rs 0; `ManualClock` in lease_tests.rs present; `real time:` in ctl.rs 1.

## Helpers added (for plan 45-06)

- `lease_tests.rs`: `manual_app(&Arc<ManualClock>) -> App` (short lease times, the clock), `watchdog(name, limit)`, `seeded_on(&App, dir)`, `open_elsewhere_with(&App, store, local, lines, force)`.
- `collector_tests.rs`: `manual_app(&clock)`, `watchdog`, `seeded_on`, `mounted_on`, `with_garbage_on`.
- `follow_tests.rs`: `manual_app(&clock)` (default tuning), `watchdog`, `seeded_on(&App)`, `writer_on`, `follower_on`.
- The watchdog is a local copy in each file (plan 45-06 owns `tests/common/mod.rs` and can move it there). Its `recv_timeout` has no `// real time: fixed wait (watchdog): ...` comment yet; plan 45-06 / 45-10 must add it for the time-inventory gate.

## Note for the orchestrator

The loops of plan 45-04 (commit timer, FUSE-T watcher) have the same start race as deviation 1. `StopSignal::spawn_loop` cures it once PR #428 merges.

## Deviations from Plan

1. **[Rule 1 - Bug] Start race of a loop thread on a ManualClock.** The plan had the track taken at the start of each loop function. A test that advances right after `CollectorThread::start` ran ahead of the thread: the clock did not know it yet, and the thread could not get the clock lock while the test stepped (no unsettled loop, so `advance` keeps the state lock). Fix: `StopSignal::spawn_loop(name, body)` in `stop.rs` (a file not listed in the plan): the thread takes its track, signals on a channel, then runs; the start waits for the signal. Used by all four start functions; the tracks moved from the loop functions into the closures (one track per thread). Thread names: `collector`, `follow`, `lease-renew`, `lease-renew-views` (the views thread was named `lease-renew` before). The lease part is its own commit (9d600994).
2. **[Rule 1 - Bug] on_wait throttle and a new watch of one open.** `WaitInfo.waited` restarts from zero when one open watches again (a lost CAS race in `take_branch`, the `expire` watch after the restart watch). A plain `waited - last` would hold lines back. The printer now sums the ended watches (`Waited { before, watch, printed }`). Red test and fix in their own commits.
3. **Seeds on the test clock.** The converted tests seed through the `App` with the `ManualClock` (`seeded_on`), so no store of the test has a `SystemClock`.
4. **Lint fix commit** bb4c1a28: `drop(Result)` of a `Copy` value warned; changed to `let _ =`. The loop binaries were built before this commit (same behavior).
5. The feat commit of Task 1 was made before its 200-run loop ended (the loop then ran on the later binary, see above).

## Issues

- No new issue. The three wall-clock failures under load are #426 (open, same day); a comment with this occurrence was added.

## Known Stubs

None.

## Threat Flags

None. T-45-07: production clock is `SystemClock` (one timed wait per loop as before; the handshake adds one channel send and receive at thread start); tracks; 200 of 200; crash gate dispatched. T-45-08: ctl server keeps `StopSignal::new()` with the comment; `ctl_spool_tests` 11 passed.

## Self-Check: PASSED

All 8 commits are ancestors of `bb4c1a28` on `origin/feature/45-03-periodic-threads`; PR #428 exists; crash run 48538753204 dispatched on `bb4c1a28`.
