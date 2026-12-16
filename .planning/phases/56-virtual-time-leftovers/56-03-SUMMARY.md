---
phase: 56-virtual-time-leftovers
plan: 03
subsystem: tests
tags: [virtual-time, tests, unmount, lock-stats, fuse]
status: complete
requires: []
provides:
  - "the unmount lock test is ordered by HostPlaces call events (Probe), no fixed sleep"
  - "lock_wait_rows: the writer goes at the readers-done event; window rows; rank::held() at the park; HOLD_BOUND 300 ms"
  - "wait_container_age of fuse_mount_tests.rs is a bounded event poll (60 s)"
affects: [scripts/time-inventory.sh rows of unmount.rs, lock_wait_rows.rs, fuse_mount_tests.rs]
tech-stack:
  added: []
  patterns:
    - "a test HostPlaces that wraps the App and reports its calls on a channel: the order of a test comes from the calls of the code under test"
    - "window lock rows: lock_stats::reset() at the park, snapshot() before go"
key-files:
  created: []
  modified:
    - crates/slicefs/src/unmount.rs
    - crates/slicefs-cli/tests/lock_wait_rows.rs
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
decisions:
  - "unmount test: Poll events only; a store directory makes no journal_dir call in the store-lock check, so the plan's StoreCheck event never comes for this test (the probe still reports it)"
  - "lock_wait_rows stays on real time: an exception for the 56-07 disposition table (owner to accept or reject)"
  - "lock_wait_rows checks wal_pending in place of wal_queue: no code takes wal_queue since 41-17"
requirements: [VT-03]
metrics:
  duration: "about 25 min"
  completed: 2026-12-15
actuals:
  tokens: 6300
  tasks: 3
  commits: 5
plan_head_before: f77b12a1dbf4b93e0312b0d4468c9e3fe63542c2
plan_head_after: f242b0a2
---

# Phase 56 Plan 03: three fixed real waits become events or bounded polls Summary

The unmount lock test frees its locks at poll events from a test `HostPlaces`. `lock_wait_rows.rs` lets the parked writer go when the readers end, reads window rows and checks the ranked locks of the writer at the park. The container-age wait of the FUSE mount tests polls `/proc/uptime` with a 60 s bound. No production code changed.

## What changed

- `crates/slicefs/src/unmount.rs` (test module only, all hunks after line 477): new `Seen` enum (`Poll`, `StoreCheck`, `Returned(bool)`) and a `Probe` that implements `HostPlaces` by delegation to an `App` and sends `Poll` per `ctl_dir` call and `StoreCheck` per `journal_dir` call. The test `the_wait_ends_when_the_store_and_server_locks_are_free` runs `wait_store_free(&probe, ..)` on a scoped thread, which sends `Returned(free)` at the end. The test thread frees the server lock after the first `Poll`, drains the channel (a `Returned` there fails the test), waits for a `Poll` sent after the drop (that poll sees no mount and checks the store lock), waits for the next `Poll` (the check did not end the wait), frees the reader lock and asserts `Returned(true)`. Each receive has a 10 s bound. The helper thread and both 200 ms sleeps are gone.
- `crates/slicefs-cli/tests/lock_wait_rows.rs`: `HELD` and `go_after_held` are removed; `go` is sent as soon as the readers (or the thread on Y) end. `lock_stats::reset()` is after the receive of `parked` and `lock_stats::snapshot()` is before `go` in all 4 tests. `held_hook()` is now `held_hook_at(1)`; the hook stores `rank::held()` of the writer thread before it sends `parked`. `assert_no_rank_held` asserts the list is empty in a debug build and prints `rank_check=skipped (release build)` in a release build. `assert_window_holds` replaces `assert_no_hold_across`: each window `hold_max_ns` is below `HOLD_BOUND` (300 ms). Module and test docs updated.
- `crates/slicefs-cli/tests/fuse_mount_tests.rs`: `wait_container_age` keeps the start ticks of PID 1, `_SC_CLK_TCK` and the early returns, then polls `while age().is_some_and(|a| a < 45.0)`: an assert on a 60 s bound and a 200 ms step (`AGE_POLL`) with the comment `// real time: event poll: the age of the container (/proc/uptime) reaches 45 s (OrbStack holds new mounts)`. The `while` line is 3 lines above the sleep and the loop exits on its condition, so it passes the gate before and after 56-04.

## Verification

| Check | Result |
|-------|--------|
| `cargo test -p slicefs --lib -- --exact unmount::tests::the_wait_ends_when_the_store_and_server_locks_are_free` | 1 passed (0.9 s) |
| the same, 20 runs in a row | 20/20 passed |
| Mutation: `wait_store_free` returns true when only the mount lock is free (store-lock check skipped) | FAILED in 0.32 s: "a poll that starts after the server lock is free: the wait returned true first"; restored after |
| `cargo test -p slicefs-cli --features lock-stats --test lock_wait_rows -- --nocapture` | 4 passed, no `rank_check=skipped` line (debug build), `rank_held_at_park=[]` in all 4 tests |
| the same, 20 runs in a row | 20/20 passed |
| Docker: `cargo test -q -p slicefs-cli --test fuse_mount_tests -- --nocapture` (fresh container, after a `--no-run` build) | 4 passed in 49.6 s, no SKIP line; the run went through the age poll (about 45 s) |
| `scripts/time-inventory.sh --gate` / `--self-test` | exit 0 / exit 0 |
| inventory hits of `the_wait_ends_when_the_store_and_server_locks_are_free` | 0 (HEAD 2) |
| inventory `fixed` records in `unmount.rs` | 0 |
| inventory hits in `lock_wait_rows.rs` | 0 (HEAD 1) |
| `wait_container_age` class | `test-event-poll` (HEAD `test-fixed-wait`) |
| `grep -c "impl HostPlaces for" unmount.rs` | 1 |
| `lock_wait_rows.rs` greps: `thread::sleep` 0, `const HELD` 0, `fn assert_no_hold_across` 0, `fn assert_window_holds` 1, `const HOLD_BOUND` 1, `rank::held()` 3, `for at least 300 ms` 0 | as planned |
| `cargo clippy -p slicefs --tests`, `cargo clippy -p slicefs-cli --features lock-stats --test lock_wait_rows` | exit 0 for both; no warning in the changed files |

### `io` count of the window rows (lock_wait_rows)

| Test | `io` n in the window |
|------|----------------------|
| readers_do_not_wait_for_writer_io_rows | 0 |
| other_files_do_not_wait_rows | 0 |
| readers_do_not_wait_when_steps_drop_rows | 0 |
| release_with_drops_does_not_block_readers_rows | 0 |

No reader in the window takes the `io` site (a std `Mutex<StoreIo>` with no rank entry), so no reader can wait for it. In these 4 tests the `io` site is outside criteria 1 and 2: `rank::held()` does not show it and the `parked_still` check does not cover it.

## Real-time exception of lock_wait_rows.rs (for the 56-07 disposition table)

CONTEXT puts `lock_wait_rows.rs:120` with the stress and latency tests that move to the manual clock. This plan keeps the file on real time. This is an exception for the owner to accept or reject; this plan does not decide it:

- The rows come from the lock-stats recorder in `crates/chunk-store/src/sync.rs` (`Timing`, `Instant::now()` / `elapsed()`, gate class `lock-stats`). It reads real time. Chunk-store is out of the scope of this phase (CONTEXT [scope]).
- The VT-06 owner override of 2026-12-15 (`46-VERIFICATION.md:77-80`) keeps this file as the optional real-time test behind the `lock-stats` feature. It covers VT-06 (no tight wall-clock sample), not VT-03 (the manual clock for tests).
- What changed: the fixed wait is gone. The writer goes at the event "the readers have ended", and no check compares a hold with the length of the park.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] `other_files_do_not_wait_rows` checked a site that no code takes**
- **Found during:** Task 2
- **Issue:** the test asserted `count > 0` for `wal_queue`. No code takes that site since the old write log went (41-17; `lock_stats_report.rs:90` says the same). The test failed at HEAD too: with the old file in place, it failed with "no samples for lock site wal_queue".
- **Fix:** check `wal_pending` (the record queue of the write log, `journal.rs:72`) in its place, with a comment. Its window count is 100.
- **Files modified:** crates/slicefs-cli/tests/lock_wait_rows.rs
- **Commits:** 7603f904, f242b0a2 (comment wording)

### Adapted to the real call order (plan step 3 of Task 1)

**2. No `StoreCheck` event for a store directory**
- `header::lock_file` calls `journal_dir` only for an S3 store. For a store directory it locks the directory itself, and `App::ctl_dir` does not call `journal_dir` for `Location::Dir`. The plan sequence "receive until `StoreCheck`" would wait to its 10 s bound.
- The test uses `Poll` events only. After the server lock is dropped, it drains the channel. A `Poll` received after that was sent after the drop, so that poll sees no mount and runs the store-lock check. The next `Poll` shows that the check did not end the wait. The `Returned(bool)` message from the wait thread replaces the "returned" `AtomicBool`, so the mutation fails at once and not at a 10 s timeout. The probe still reports `journal_dir` calls (`StoreCheck`). The doc comment of the test gives the real order.

**3. `held_hook()` is `held_hook_at(1)`**
- The two hooks were the same code for call 1. One body now reads `rank::held()`, so the read is not duplicated.

**4. The Docker run did not use `scripts/docker-linux-test/run.sh`**
- `run.sh` has no mode that runs one test binary. The run used the plan's `docker run` command, which has the same image, devices, capabilities, volumes and `unshare` as the `RUN` array of `run.sh`, with `-- --nocapture` added so that a SKIP line would show.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/unmount.rs, crates/slicefs-cli/tests/lock_wait_rows.rs, crates/slicefs-cli/tests/fuse_mount_tests.rs
- FOUND: 3987385e, 7603f904, 7aa10d09, b5e136fa (first SUMMARY), f242b0a2 (ancestors of HEAD)
