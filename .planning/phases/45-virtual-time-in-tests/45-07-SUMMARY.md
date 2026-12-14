---
phase: 45-virtual-time-in-tests
plan: 07
subsystem: slicefs-cli tests (store busy, lock-free I/O, pool, ctime)
tags: [clock, virtual-time, manual-clock, tests, VT-03]
requires:
  - 45-04 (request deadline, retry park and pool on the mount clock; Pool::with_clock)
  - 45-05 (flusher back-off, step wait on the clock of the file system)
  - 45-06 (common::manual_app, common::watchdog)
  - 45-11 (slot wait on the store clock)
provides:
  - store_busy_tests on one ManualClock rig (drive / advance_until)
  - the step-progress test of lock_free_io on a ManualClock
  - event waits (latch, condvar, drain-in-wait) in lock_free_io and pool_tests
  - ctime tests on a frozen wall clock
affects: [45-10]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/lock_free_io.rs
    - crates/slicefs-cli/tests/pool_tests.rs
    - crates/slicefs-cli/tests/coverage_boost_tests.rs
requirements: [VT-03]
status: complete
pr: 477
branch: feature/45-07-request-tests
crash_run: none (tests only)
issues: []
commits: 6
plan_head_before: c09033561aeb6b2e4f6ea84dee589be4703acf1e
plan_head_after: 78fa2bbf8717bd6cae37e89e5fafb1086444b8f4
actuals:
  tokens: 10250
  tasks: 3
  commits: 6
---

# Phase 45 Plan 07: request-layer tests off real waits Summary

The store-busy, lock-free I/O, pool and ctime tests of the #390 table wait for events, move a `ManualClock`, or freeze the wall time. No unmarked `thread::sleep` is left in the 4 files (one marked event poll in `store_busy_tests.rs`).

PR **#477** into `develop`, head `78fa2bbf8717bd6cae37e89e5fafb1086444b8f4` (contains `origin/develop` 2e128494). `commits: 6` = first-parent count from `c0903356` (4 test commits, 2 merges of develop). `actuals.tokens` = chars/4 of the diff of the 4 test files (40996 bytes). No crash run (plan: tests only).

## Commits

| Hash | Message |
| ---- | ------- |
| 52540535 | test(45-07): the store-busy tests run on the manual clock |
| 65d08113 | test(45-07): the lock-free I/O and pool tests wait for events or the manual clock |
| 51de5e4b | test(45-07): the ctime tests set the wall time with the frozen clock |
| 2fc75c86 | test(45-07): the race-window hooks yield at most 64 times |
| b7780002 | Merge develop into feature/45-07-request-tests |
| 78fa2bbf | Merge develop into feature/45-07-request-tests |

## What changed

- `store_busy_tests.rs`: one `rig()` on a `ManualClock` (the old `rig()` and `rig_on` merged). Test-thread calls that can meet a full slot (`with_slow_disk` body, `fill_to_the_cap` + first `flush_pass`, `write_until_parked`, the later `park_write` loop, the limit test write loop) run in `drive(PAUSE_MIN, 30 s)`. The disk-freeing thread moves the clock (`advance(PAUSE_MIN)`) until `store_busy_retries() >= 2` (bound 30 s of the clock). Park results come through `next_results` (`advance_until` on `try_recv`). The limit test measures `took` on the clock. The flusher back-off loop is `advance_until(20 ms, 1 s, flush_pass + published)` and asserts the clock moved. `with_slow_disk` asserts `manual.now() >= STORE_WAIT`. The held-writes poll stays: `// real time: event poll: the held-writes count of the test backend (no event)`.
- `lock_free_io.rs`: step test on `common::manual_app` + `open::store_io` (`fs_of`); hook = 50 × (`put` or none, `clock.sleep(20 ms)`); the waiting writer runs in `manual.drive(20 ms, 10 s)`; the writer of the step holds `clock.track(..)` until `test_write` returns; then `advance_until` until its result; `assert manual.now() >= 1 s`; `common::watchdog` 60 s. `park_all` waits on a `Latch` (Mutex + Condvar, 10 s cap). The three race-window hooks: `widen(&landed)`, wait until `landed` (a counter that the writer threads bump after each write) moves, at most `WIDEN = 64` `yield_now` calls (form: event wait with bounded yields, not a Barrier).
- `pool_tests.rs`: `Ran` (Mutex + Condvar) instead of `AtomicUsize`; `wait_count` = `wait_timeout_while` 2 s. `drain_runs_every_queued_job`: `Pool::with_clock(1, manual)`, 4 queued jobs, bounded yield poll until `manual.next_deadline().is_some()` (the drain is in its slice wait), then `rel.open()`; watchdog 60 s.
- `coverage_boost_tests.rs`: `file_at_t` makes the file with `test_create` under `freeze_at((CTIME_T, 0))` (guard returned to the test); rename/link under `freeze_at((CTIME_T + 1, 0))`; asserts `after > before` and `after == T + 1`.

## Mutation red (temporary, not committed; each file restored from a saved copy, `cmp` equal)

| File | Mutation | Result |
|---|---|---|
| store_busy_tests.rs | engine store on `SystemClock` | `test result: FAILED. 0 passed; 7 failed; ... finished in 30.43s`; lines: `ManualClock::advance_until: the condition is still false after 30s of virtual time (limit 30s)` (2 park tests), `... after 1s of virtual time (limit 1s)` (flusher), `... after 10s ...` (parked gives up), `write 3 gave up after 0ns of the clock, before the limit 500ms` (limit), `the busy waits did not run on the manual clock: 50ms` (write, append) |
| lock_free_io.rs | step test app = `common::app_with(..)` (system clock) | `the step did not run on the manual clock: 0ns`, `0 passed; 1 failed` |
| lock_free_io.rs | `release.open()` removed (hard-cap test) | NOT red: `1 passed ... finished in 81.50s` (each hook call ends at its 10 s cap; normal run under 1 s here plus the 5 s recv_timeout) |
| pool_tests.rs | pool on `SystemClock` + no notify in `count` | `drain_runs_every_queued_job`: `the drain did not start its wait`, `8 passed; 1 failed`. The 3 `wait_count` tests NOT red: they pass at the 2 s bound |
| lock_free_io.rs | `landed.fetch_add` removed (3 race-window tests, final head) | NOT red: `3 passed; 0 failed ... finished in 1.62s`; each hook goes on after 64 yields. The hooks only widen a race window; they check no time |
| coverage_boost_tests.rs | second freeze removed | `ctime must go up after rename: 1700000000 -> 1700000000`, `ctime must go up after link: 1700000000 -> 1700000000`, `2 passed; 2 failed` |

## 200-run counts (binary copied to scratch, `--exact`, one loop at a time, load 50 to 110)

| Test | Passed |
|---|---|
| store_busy: a_write_waits_for_a_busy_store_and_succeeds | 200/200 |
| store_busy: an_append_that_meets_a_busy_store_is_in_the_file_once | 200/200 |
| store_busy: a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit | 200/200 |
| store_busy: a_flusher_step_that_meets_a_busy_store_is_not_an_error_and_goes_again | 200/200 |
| store_busy: a_parked_write_lets_other_requests_run | 200/200 |
| store_busy: two_parked_writes_to_one_file_keep_their_order | 200/200 |
| store_busy: a_parked_write_gives_up_on_the_manual_clock | 200/200 |
| lock_free_io: a_writer_waits_for_a_step_while_it_makes_progress | 200/200 |
| lock_free_io: a_writer_at_the_hard_cap_waits_without_the_cell | 200/200 |
| lock_free_io: dirty_cost_stays_under_the_hard_cap | 200/200 |
| lock_free_io: forced_drops_keep_content_and_the_cap | 200/200 |
| lock_free_io: overwriters_do_not_starve_a_writer_at_the_cap | 200/200 |
| pool: drain_runs_every_queued_job | 200/200 |
| pool: submit_blocks_at_the_slot_bound, submit_blocks_at_the_byte_bound, an_oversize_job_passes_when_the_queue_is_empty (wait_count) | 200/200 each |
| coverage_boost: test_rename_updates_ctime_of_moved_inode, test_link_updates_ctime | 200/200 each |

The loop binaries are from the code before the merges of develop (52540535 for store_busy; 2fc75c86 for the rest); the merges brought no change to these files or to the clock code (47-03 index, 46-14 crash suite, 50-05 release scripts).

## Race counts of the three hooks (temporary `eprintln`, 5 runs each)

| Test | Base (2 ms sleep) | 1000-yield form (65d08113) | Final (landed or 64 yields) |
|---|---|---|---|
| dirty_cost rebases | 8, 9, 11, 8, 10 | 9, 7, 7, 7, 8 | 10, 9, 8, 8, 8 |
| forced_drops rebases | 13, 20, 13, 13, 24 | 15, 1, 14, 22, 22 | 24, 28, 24, 25, 28 |
| overwriters rebases | 30, 28, 20, 33, 31 | 13, 15, 17, 24, 16 | 19, 21, 20, 23, 23 |
| overwriters overwrites | [45,53] [49,60] [39,27] [90,73] [95,79] | [37,20] [52,42] [38,74] [74,74] [50,29] | [48,54] [55,68] [61,57] [51,37] [46,49] |

A pure 64-yield form (not committed) gave fewer rebases (overwriters 11 to 12, forced_drops 2 to 9). The 1000-yield bound took up to 11.4 s per test at load 87 (base 1.46 s): a writer at the cap waits for the step and cannot land a write, so the hook spun its whole bound.

## Wall time (`finished in` of each binary; base and branch binaries in turns)

| Run | store_busy | lock_free_io | pool | coverage_boost | Load |
|---|---|---|---|---|---|
| base 0 (before any change) | 1.32 s | 6.27 s | 0.21 s | 5.46 s | 36 |
| base 3 | 1.50 s | 6.70 s | 0.20 s | 5.62 s | 52 |
| after 3 | 1.25 s | 6.96 s | 0.21 s | 5.79 s | 52 |
| base 4 | 1.57 s | 7.31 s | 0.20 s | 5.50 s | 54 |
| after 4 | 1.25 s | 6.94 s | 0.20 s | 5.71 s | 54 |

About the same. `lock_free_io` is mostly the 5 s `recv_timeout(WAIT)` of `a_writer_at_the_hard_cap_waits_without_the_cell` (it detects the writer that waits; not a `thread::sleep`, not in this plan).

## Real-time waits left (in the 4 files)

- `store_busy_tests.rs` `slow_disk`: `// real time: event poll: the held-writes count of the test backend (no event)` (bounded 8 s, `while` 2 lines above). `MemShared` has no wait API.
- `store_busy_tests.rs` `watchdog`: `recv_timeout(WAIT)` with `// real time: fixed wait (watchdog): ...`.
- Bounded event waits that are not sleeps: `Latch::wait` (10 s cap), `Ran`/`wait_count` (2 s), `Release::wait` (10 s), the drain-in-wait yield poll (5 s), the existing `recv_timeout` waits of `lock_free_io`.
- Not in scope, left as they are: `forced_drops_keep_content_and_the_cap` 400 ms real deadline of the writers; overwriters' 60 s real bound.

## Verification

- Loop logs checked: no `running 0 tests` line; `1 passed` lines = 1400 / 1000 / 800 / 400 = 200 x the tests of each loop.
- Plan verify on the final head 78fa2bbf: `cargo test -p slicefs-cli --test coverage_boost_tests --test store_busy_tests --test lock_free_io --test pool_tests`: 106 / 7 / 33 / 9 passed.
- `cargo test -p slicefs-cli --no-fail-fast` on b7780002 (after the first merge; the second merge changed only `crash_inproc` tests and release scripts, not re-run): 69 result lines, 1086 passed, 0 failed, 13 ignored, rc 0.
- Awk gate of the plan: 0 unmarked sleeps in each file. `thread::sleep` count: lock_free_io 0, pool_tests 0, coverage_boost_tests 0. `ManualClock` in store_busy 6, in lock_free_io 3; `freeze_at` in coverage_boost 3.
- `storage-inventory.sh --self-test` and `--gate`: exit 0 (before and after the last merge).
- `cargo clippy -p slicefs-cli --all-targets` on the final head 78fa2bbf: no warning in the 4 files (only vendored `fuser` and the old `multi_handle_posix.rs:58`).
- `RUST_STABLE=stable scripts/safety/clippy.sh` on 51de5e4b (before the 64-yield commit and the merges; test files only changed after): `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok`.
- Tracer gate (Task 1): verify re-run after commit 52540535: 7 passed.

## Deviations from Plan

1. **[Precondition] `git grep -c "clock: &dyn Clock" ... build.rs` printed 2, not 1.** The slot wait of 45-11 is there (`1dec7b59` is an ancestor of `origin/develop`); the second hit is `keep_alive(clock: &dyn Clock, ..)` of the same plan. Not a blocker.
2. **Race-window hooks: event wait with bounded yields, not a plain 64-yield loop.** A plain yield loop lowered the rebase counts (fewer races); the hook waits until a write of another thread lands (a counter), at most 64 yields. First committed with 1000 yields (65d08113), cut to 64 in 2fc75c86 after the run time grew under load.
3. **`drain_runs_every_queued_job` queues 4 jobs, not 5** (asserts `jobs == 5`, `ran == 4`). `Pool::with_clock(1, ..)` has 4 slots and the clock form of `with_limits` (`build`) is private; a fifth submit would wait on the manual clock. `pool.rs` not changed.
4. **ctime tests: the file is made with `test_create` under the first freeze** (it was `create_inode` + `link`, ctime 0), so the "before" value is T and the strict assert can fail.
5. **The disk-freeing thread of `with_slow_disk` moves the clock with `advance` in a loop** (not `advance_until`), so at its 30 s bound it frees the disk and the test fails on its own checks instead of a panic in a scoped thread.
6. **Extra virtual-time asserts** so that a `drive`-only test is red on the system clock: `with_slow_disk` (`now >= STORE_WAIT`), flusher test (`used > 0`), step test (`now >= 1 s`).
7. **Not red under a mutation:** the `park_all` latch never opened (passes slowly at the 10 s cap), the `wait_count` notify removed (passes at the 2 s bound), and the three race-window hooks with no landed write (pass; the hook goes on after 64 yields; these hooks widen a window and check no time). These are event waits with a real cap; the old polls had the same caps.
8. **Process (exec rules over plan):** no STATE/ROADMAP/REQUIREMENTS edits; this SUMMARY is in the main checkout, not committed; develop merged twice before the push (up-to-date head); no crash run.

## Issues

None filed: no flake seen (all loops 200/200; full slicefs-cli run green).

## Known Stubs

None.

## Threat Flags

None. T-45-18: mutation table above (2 event waits not red, listed). T-45-19: every ManualClock test drives with `drive`/`advance_until` and a limit, has a watchdog, and the writer of the step is tracked. T-45-SC: no package added.

## Self-Check: PASSED

The 4 files exist; commits 52540535, 65d08113, 51de5e4b, 2fc75c86, b7780002, 78fa2bbf are on `origin/feature/45-07-request-tests`; PR #477 exists.
