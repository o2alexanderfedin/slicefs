---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 09
subsystem: tests (slicefs in-src timing tests)
tags: [VT-06, virtual-time, ManualClock, timing-tests]
status: complete
requires: [45-08]
provides: [five in-src timing tests with no wall-clock upper bound]
affects: [crates/slicefs/src/stop.rs, crates/slicefs/src/mount.rs, crates/slicefs/src/fuset_watch.rs, crates/slicefs/src/unmount.rs, crates/slicefs/src/ctl.rs]
key-files:
  modified:
    - crates/slicefs/src/stop.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/fuset_watch.rs
    - crates/slicefs/src/unmount.rs
    - crates/slicefs/src/ctl.rs
decisions:
  - "Mount stop test uses a commit interval of 10 s: the lease renew waits 15 s, and next_deadline() shows only the least deadline"
  - "advance(Duration::ZERO) is the signal that every tracked loop is in its clock wait; it moves no time"
metrics:
  completed: 2026-12-11
actuals:
  tokens: 2400    # chars/4 over the diff of crates/slicefs/src
  tasks: 3
  commits: 9
plan_head_before: 2e128494ceae6f289b16443e6c0aaefd4308a4c9
plan_head_after: 9cb0b96cadbc1eb96c44b39222cc54a5d9627a23
pr: 480
---

# Phase 46 Plan 09: In-src stop, unmount and ctl timing tests Summary

Five in-src tests lose every wall-clock upper bound: three run on a `ManualClock` with a watchdog and no clock move, two check a returned value or a lock try. Test modules only. PR #480 into develop.

`commits: 9` counts the range from plan_head_before; it holds 3 task commits, 1 merge of develop, and the 5 commits of PR #476 (46-10) that the merge brought in.

## Step 0: the five tests after plan 45-08

The 45-08 SUMMARY is not on disk and not on develop; the list below is from develop@2e128494 (45-08 commit `6ef177f0`).

| Test | State after 45-08 |
|------|-------------------|
| `stop::tests::a_wait_ends_at_the_stop_or_at_its_time` | on `StopSignal::with_clock(ManualClock)`, no wall-clock read; but the first line used `StopSignal::new()` and `h.join()` had no watchdog (hangs under the mutation) |
| `mount::tests::a_stop_does_not_wait_for_a_thread_tick` | wall-clock bound left (`took < 200 ms`, fixed sleep 50 ms) |
| `fuset_watch::tests::the_watcher_ends_at_once_on_stop` | wall-clock bound left (`took < 200 ms`, fixed sleep 50 ms) |
| `unmount::tests::the_wait_ends_when_the_process_exits` | wall-clock bound left (`elapsed < 5 s`) |
| `ctl::tests::a_copy_of_the_handle_does_not_keep_the_server_lock` | wall-clock bound left (`elapsed < 100 ms`) |

## Per test

| Test | Old bound | New check | D-17 form | Mutation-red line | Under load |
|------|-----------|-----------|-----------|-------------------|------------|
| stop signal | none (join with no limit) | waiter sends its result on a channel; `recv_timeout(5 s)` watchdog; clock stays at 20 ms | (1) | `wait_on` does not check the flag in its loop: `the stop ends the wait with no move of the clock: Timeout` (old test form: hung until `timeout 60`) | 200 of 200 |
| mount stop | `took < 200 ms` | mount on a ManualClock; poll until `next_deadline() == Some(10 s)` (commit timer), `advance(ZERO)` (each tracked loop in its wait); stop on a helper, `recv_timeout(10 s)` watchdog; `now() == 0` | (1) | commit timer `shutdown.clock().sleep(interval)` then flag check: `the stop ends with no move of the clock: Timeout` | 200 of 200 |
| FUSE-T watcher | `took < 200 ms` | watcher on `StopSignal::with_clock(ManualClock)`; poll until `next_deadline() == Some(POLL_MOUNTED)`; stop; join on a helper, `recv_timeout(5 s)` watchdog; `true`; `now() == 0` | (1) | watcher `shutdown.clock().sleep(POLL_MOUNTED)`: `the watcher ends with no move of the clock: Timeout` | 200 of 200 |
| unmount wait | `elapsed < 5 s` | the empty list of `wait_exit` (child not reaped before the wait, so a zombie) | (2) | `runs` counts a zombie as running: `the process exited, and a zombie counts as exited: [66595]` (at the 10 s limit of `wait_exit`) | 200 of 200 |
| server lock | `elapsed < 100 ms` | one `try_lock` on a new open of `prepared.dir/server.lock` after the drop, then unlock; `server_live` and `prepare(..)` checks kept | (2) | `Flock::drop` without unlock: `the server lock is free at once after the drop: "WouldBlock"` | 200 of 200 |

Mutations were not committed; `git diff` showed only test-module lines after the revert. Load: 200 runs of each test binary `--exact`, the five loops in parallel, beside 32 `yes` processes (one per CPU, `sysctl -n hw.ncpu`), PIDs killed after the loops.

## Verification

- Plan verify commands: the five tests pass; the grep counts are stop 0, mount 0, fuset_watch 0, unmount 0, ctl 1 (the poll-loop hang guard "the client wrote no request").
- `cargo test -p slicefs --lib` on the merged head: 524 passed, 0 failed.
- `cargo clippy -p slicefs --all-targets`: no warning in changed lines (only vendor fuser warnings).
- `scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok.
- `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh` does not exist on the branch.
- Every changed line is inside the test module of its file (first changed line after the last `mod tests` in each file).

## Deviations from Plan

1. **stop.rs was not "load evidence only".** 45-08 had removed the wall-clock read, but the join had no watchdog: under the mutation the old test hung (checked with `timeout 60`). Task 1 adds the channel + watchdog and moves the zero-wait check onto the ManualClock signal (acceptance: no `StopSignal::new()`). The timeout half keeps the `drive` form of 45-08 (not `advance_until`).
2. **Mutation for stop.rs.** A `stop()` with no `notify_all` stays green, because `StopSignal::wait` on a ManualClock re-checks the flag every 5 ms slice (`TICK`). The mutation used is a wait that does not check the flag in its loop.
3. **Mount commit interval 30 s -> 10 s.** The lease renew thread waits for 15 s; `next_deadline()` shows the least deadline only, so 10 s makes the commit timer visible. `advance(Duration::ZERO)` then proves each tracked loop is in its wait, with no time move.
4. **Hang guards in the two new poll loops** use the deadline form `Instant::now() < hang_guard` with the `// real time: event poll:` comment. They are hang guards (rule 5), not bounds on the measured step; the plan grep does not count them. This is stated so the grep result is not read as "no real-time read at all".
5. The 45-08 SUMMARY does not exist; commit `6ef177f0` was used instead.
6. GSD STATE/ROADMAP/REQUIREMENTS updates and the docs commit were skipped (owner rules). The branch is `feature/46-09-timing-in-src` (owner rules), not `agent-*`.

## Related issues

- #451 (ctl_spool_tests fixed 300 ms wait) and #466 (destroy drain fixed 100 ms wait) are not fixed: both need a product test hook in files outside this plan. Referenced in the PR.

## Issues filed

None. No flake was seen (1000 runs under load, 524 lib tests).

## Self-Check: PASSED

- Commits 88bb75e6, 84c9ca43, af70e77d, 9cb0b96c are on `feature/46-09-timing-in-src`; PR #480 is open into develop.
