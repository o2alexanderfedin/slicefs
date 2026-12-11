---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 12
subsystem: slicefs-cli tests (pool, store busy)
tags: [clock, virtual-time, manual-clock, tests, VT-06]
requires:
  - 45-07 (store-busy tests on one ManualClock rig; drain_runs_every_queued_job on Pool::with_clock; PR #477)
provides:
  - an_oversize_job_passes_when_the_queue_is_empty on a still ManualClock pool
  - drain_limit_reports_a_stuck_worker in ManualClock::drive
  - the store-busy limit test bounded by the drive limit, no wall-clock sample
affects: []
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/pool_tests.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
key-decisions:
  - "Store-busy drive limit = busy limit + 2 x STORE_WAIT + 2 x STEP (900 ms); the measured give-up is 600 ms of the clock, the worst case is limit + STORE_WAIT + a step"
requirements: [VT-06]
status: complete
pr: 483
branch: feature/46-12-timing-pool-busy
crash_run: none (tests only, D-12)
issues: []
duration: ~45 min
completed: 2026-12-11
commits: 2
plan_head_before: 009225d3de74c31a7d00f6a7f3c7dc1440682f06
plan_head_after: 74f889a520d93302d9c0f98f32b47a9e489c88e8
actuals:
  tokens: 1600
  tasks: 2
  commits: 2
---

# Phase 46 Plan 12: pool submit/drain and store-busy limit on the manual clock Summary

The two pool timing tests run on `Pool::with_clock(1, ManualClock)` and the store-busy limit test is bounded by the limit of `ManualClock::drive`; no wall-clock sample is compared with an upper bound in these three tests. PR **#483** into `develop`, head `74f889a520d93302d9c0f98f32b47a9e489c88e8` (contains `origin/develop` 009225d3). `actuals.tokens` = chars/4 of the diff of the two test files (6385 bytes).

## Commits

| Hash | Message |
| ---- | ------- |
| b1d5736e | test(46-12): pool submit and drain tests run on a ManualClock pool |
| 74f889a5 | test(46-12): the store-busy limit test runs on a ManualClock rig |

## Task 1 step 0: state after plan 45-07

- `an_oversize_job_passes_when_the_queue_is_empty`: still on `Pool::with_limits` (system clock), `assert!(t.elapsed() < 1 s)`. Not converted.
- `drain_limit_reports_a_stuck_worker`: still on `Pool::with_limits`, `assert!(took < 2 s)` of wall time. Not converted.
- `pool_tests.rs` already had `mod common` with `common::watchdog` (45-06/45-07): no file-local watchdog added.
- `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit`: half converted by 45-07. It already ran on the ManualClock rig in `drive(STEP, LIMIT = 30 s)` and measured `took` on the clock. Left: `let t = Instant::now()` for the log line, `assert!(took < limit + 10 s)` (virtual), and the 30 s drive limit.

## Per test

| Test | Old bound | New check | D-17 form | Mutation red (not committed) | Under load |
|---|---|---|---|---|---|
| `an_oversize_job_passes_when_the_queue_is_empty` | `t.elapsed() < 1 s` (wall, system clock), weight 5000 over 1000 | still `ManualClock`, weight `QUEUE_BYTES + 1`, `common::watchdog` 60 s; `manual.now() == 0` after submit; job ran; `max_weight == weight` | (1) | `q.jobs.is_empty() \|\|` removed from the submit loop: `test an_oversize_job_passes_when_the_queue_is_empty has been running for over 60 seconds` then `process didn't exit successfully ... (signal: 6, SIGABRT: process abort signal)` (abort at the 60 s watchdog limit; the watchdog line is lost with the captured output) | 200 of 200 |
| `drain_limit_reports_a_stuck_worker` | `took < 2 s` (wall) | `manual.drive(10 ms, 200 ms + 4 x 10 ms, drain_and_join(200 ms))`; `Err(1)`; virtual time used `>= 200 ms`; the drive limit is the upper check; watchdog 60 s | (1) | `return Err(n - q.exited)` in `close_and_wait` replaced by `let _ = n - q.exited;`: `ManualClock::drive: the closure still waits after the limit of 240ms of virtual time (now 240ms)`, `0 passed; 1 failed` | 200 of 200 |
| `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit` | `took < limit + 10 s` (virtual) and the 30 s drive limit; a wall-clock sample in the log line | `drive(STEP, limit + 2 x STORE_WAIT + 2 x STEP = 900 ms)`; `took >= limit`; errno EIO; `store_busy_retries() >= 1`; held-write check kept; log line with virtual times only; no `Instant` in the body | (1) | `handle_write_retrying` limit = `clamp(Duration::from_secs(3600))` (not `store_busy_limit`): `ManualClock::drive: the closure still waits after the limit of 900ms of virtual time (now 900ms)`, `0 passed; 1 failed` | 200 of 200 |

Measured: write 3 starts at 0 ns of the clock (the earlier writes use no virtual time) and gives up after 600 ms (3 runs, `--nocapture`). Mechanism: tries at 0/200/450 ms, each waits `STORE_WAIT` 150 ms for a slot; pauses 50, 100 ms; at 600 ms `waited >= limit`. Worst case: limit + `STORE_WAIT` + one step = 700 ms < 900 ms.

After each mutation `git checkout -- <file>` and `git diff --stat -- crates/slicefs/src` was empty.

## Load evidence

Final binaries (built at 74f889a5 code) copied to scratch, `--exact`, `</dev/null`, `timeout 120` per run, the loop under `timeout 3600`; one `timeout 3700 yes > /dev/null` per CPU (32), PIDs from `$!`, killed by an EXIT trap (0 `yes` left after). Load averages at the end of each loop: 19.46, 21.74, 35.87.

| Test | Passed |
|---|---|
| pool: an_oversize_job_passes_when_the_queue_is_empty | 200 of 200 under load |
| pool: drain_limit_reports_a_stuck_worker | 200 of 200 under load |
| store_busy: a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit | 200 of 200 under load |

## Verification

- `cargo test -p slicefs-cli --test pool_tests`: `9 passed; 0 failed`.
- `cargo test -p slicefs-cli --test store_busy_tests`: `7 passed; 0 failed`.
- `grep -c "Pool::with_clock" pool_tests.rs`: 3.
- Wall-clock grep `assert!\(.*(elapsed\(\)|took|wall|begin|started).*<`: pool_tests.rs 1 hit (line 218, the 45-07 hang guard "the drain did not start its wait" in a bounded yield poll); store_busy_tests.rs 1 hit (line 174, "the uploads of two packs did not park", bounded poll with `// real time: event poll` comment).
- `cargo clippy -p slicefs-cli --all-targets`: no warning in the changed files.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.
- `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh`: not on the branch.

## Deviations from Plan

1. **[Plan text vs HEAD] No `rig_on`.** Plan 45-07 merged `rig()` and `rig_on(clock)` into one `rig()` on a `ManualClock`. The acceptance item "uses `rig_on(`" and the artifact `contains: "rig_on("` cannot hold; the test uses `rig()`, which is the ManualClock rig. The helper was not added back for a grep.
2. **[Plan text vs HEAD] Pool grep prints 1, not 0.** The hit is the hang guard of `drain_runs_every_queued_job` (added by 45-07 after the plan count at 44610e24): a bounded yield poll until the drain is in its clock wait. Allowed by the plan `<done>` (poll-loop hang guard); not reworded.
3. **[Plan text vs HEAD] One store-busy hang guard, not two.** "the flusher did not step the file again" is gone since 45-07 (the flusher loop is `advance_until`). Only "the uploads of two packs did not park" stays.
4. **Store-busy test was half converted by 45-07** (see step 0); this plan removed the virtual `< limit + 10 s` assert, the wall sample, and set the drive limit from the mechanism, then ran the load evidence.
5. **Mutation for the store-busy test**: the plan form "ignores the store-busy limit" was done as a large limit value (3600 s), not by removing `waited >= limit` (that removal would underflow `limit - waited` and fail on a Duration panic, not on the drive limit).
6. The drive limit has `STORE_WAIT * 2`. The code comment and the second commit message say "one more slot wait". One `STORE_WAIT` comes from how the retry works; the second one is margin (worst case 700 ms, limit 900 ms). The comment was left as it is, so that no new push starts CI again.
7. No STATE.md / ROADMAP.md / REQUIREMENTS.md updates and no metadata commit (owner execution rules).

## Issues filed

None. No flake seen (600 of 600 runs under load passed; all local test runs passed).

## Self-Check: PASSED

- crates/slicefs-cli/tests/pool_tests.rs, crates/slicefs-cli/tests/store_busy_tests.rs: modified on the branch.
- b1d5736e, 74f889a5: ancestors of the PR head 74f889a5.
