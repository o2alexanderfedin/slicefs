---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 05
subsystem: tests
tags: [VT-06, timing-tests, ManualClock, gc, crash_load]
status: complete
requires: []
provides:
  - gc clock test of #410 on a ManualClock
  - gc-of-a-copy test on a ManualClock
  - Bucket::wait_for (pure) in the crash_load example
affects: [46-02]
tech-stack:
  added: []
  patterns: ["ManualClock::drive around a blocking gc_report", "pure wait function plus a thin real-time take()"]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/gc_clock_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/examples/crash_load/load.rs
decisions:
  - "gc clock test: a real-time watchdog of 5 min is the hang guard (a healthy run is 5-45 s; a gc on the system clock waits ~16 min)"
  - "gc of a copy: the virtual-time assert is red only under a mutation that makes gc sleep expire; the judge mutation makes expired 1 red"
metrics:
  duration: "about 4 h (most of it the 200-run load loops)"
  completed: 2026-12-11
actuals:
  tokens: 2875
  tasks: 2
  commits: 44
plan_head_before: 309d22cae7bb08f1564369a91510b23d4865bbf6
plan_head_after: 4a7afff66893152f2b1b8a63be78a52e6d1fe892
---

# Phase 46 Plan 05: Timing tests gc clock, gc of a copy, crash_load bucket Summary

Three wall-clock upper bounds are gone: the two gc tests run their gc inside `ManualClock::drive` and check virtual time and report lines; the crash_load bucket wait is a pure `Bucket::wait_for(n, now)` that the test calls with built instants.

PR: #458 (`feature/46-05-timing-gc-bucket` into `develop`), head 4a7afff6. CI on the earlier head 796c82da: all three checks pass.

## Per test

| Test | Old bound | New check | D-17 form | Mutation red (not committed) | 200 runs under load |
|------|-----------|-----------|-----------|------------------------------|---------------------|
| `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app` (#410) | `took < FAST` (20 s wall) | each gc in `clock.drive(poll, ..)`; first gc: virtual delta 0 and `expired 0;`; `--for` gc (limit `stay + poll`): virtual delta >= `expire` and `expired 1;`; lease records | 1 | `opener.rs` without `store.clock = self.clock();` -> `ManualClock::advance: after 60s of real time, at 0ns: loop the closure of drive (thread gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app) has not finished its pass`, then `watchdog: test gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app did not finish in 300 s` (exit 134) | 200 of 200 under load |
| `rehash_tests::gc_of_a_copy_does_not_wait_for_the_hold_of_a_killed_rehash` | `t.elapsed() < 20 s` | gc in `clock.drive(poll, expire, ..)`; virtual time of the call < `expire`; `expired 1;` | 1 and 2 | (a) `liveness::judge` gives `Unknown` for `SameKernel` -> `the dead hold of the copy ends: gc: ... expired 0; ...`; (b) `collector::run_rounds` sleeps `expire` on the store clock before it returns -> `gc of the copy waited 60s of the clock for a dead hold` | 200 of 200 under load |
| `crash_load` `bucket_waits_when_empty` -> `bucket_wait_is_the_missing_bytes_over_the_rate` | `< 50 ms` and `>= 40 ms` wall | `wait_for(8 MiB, t0) == 0`; after the take, `wait_for(4 MiB, t0)` = 62.5 ms within 1 us; `wait_for(4 MiB, t0 + 62.5 ms) == 0` | 2 | `wait_for` without the refill at `now` -> `assertion left == right failed: after the wait the 4 MiB are in the bucket; left: 62.5ms, right: 0ns` | 200 of 200 under load |

`git diff` shows none of the mutations; `crash_load/main.rs` is unchanged against `origin/develop`.

## Load evidence

macOS host, 32 CPUs, already at load 36-75 from other work. Each loop started one `yes` per CPU (32), recorded the PIDs from `$!`, and killed them after. The two gc loops ran at the same time (64 `yes` plus the other loop beside each test), in chunks of at most 3600 s each with their own load:
- gc clock: 13 + 55 + 132 = 200 passed, 0 failed.
- gc of a copy: 13 + 58 + 129 = 200 passed, 0 failed.
- bucket: 200 passed, 0 failed (one chunk).
The binaries were copies built at 796c82da (after the first develop merge). After the second develop merge (4a7afff6, which brought the GC policy service of 47-01) the three verify commands were run once more: all green.

## Verification

- `cargo test -p slicefs-cli --test gc_clock_tests`: 1 passed.
- `cargo test -p slicefs-cli --test rehash_tests` (all 46): passed (before the second merge); `-- --exact gc_of_a_copy_...`: passed after it.
- `cargo test -p slicefs-cli --example crash_load`: 79 passed; `cargo build -p slicefs-cli --example crash_load`: ok.
- Wall-bound grep: 0 in each of the three files. `VirtualClock` in gc_clock_tests.rs: 0; `ManualClock`: present. `fn wait_for`: 1; `fn bucket_wait_is_the_missing_bytes_over_the_rate`: 1.
- `scripts/safety/clippy.sh`: `CLIPPY result=ok`, `UNSAFE result=ok`. `cargo clippy -p slicefs-cli --all-targets`: no warning in changed lines. `scripts/storage-inventory.sh --gate`: exit 0. `scripts/time-inventory.sh`: not on the branch.

## Deviations from Plan

1. **[Rule 2] Watchdog limit 5 min, not the 60 s of `lease_tests.rs`.** A healthy run took about 30 s on the loaded host (18 collector rounds of durable file syncs; a sample showed the test thread in `fcntl`/`open`/`rename`/`pwrite`, no real-time wait), 5 s on a quiet host. The watchdog is a hang guard for a gc that sleeps on the system clock (about 16 min); it is not a time check. Its line has the `// real time: fixed wait (watchdog): ...` comment.
2. **Mutation for the gc-of-a-copy time assert.** The plan's `liveness::judge` mutation makes `expired 1;` red, not the virtual-time assert, because a gc round never waits for a hold. A second mutation (`run_rounds` sleeps `expire`) shows the virtual-time assert red. A test-input mutation (`stay: expire + poll`) was tried and stopped: at `poll` 50 ms it needs 1200 rounds of about 1.5 s.
3. **Bucket TDD order.** The test and `wait_for` were written in one step (no red-first run; the test does not compile without `wait_for`). The mutation is the red evidence.
4. **Load runs in chunks and at the same time.** 200 runs of about 30-45 s do not fit one `timeout 3600`. The first loop version had no per-run log; it was stopped and replaced (no failures seen). A script fix (a TERM trap that dropped the run in progress) restarted the loops after 13 runs. The second chunk stopped early (55 and 58 runs) for a cause that is not known (no timeout; no failure logged); the next chunk went on. No run failed; none was dropped from the counts.
5. **Develop merged twice** into the branch (the PR head must contain develop): `commits: 44` is measured with `git rev-list`; 5 are first-parent commits of this plan (3 task commits, 2 merges).
6. **Order of steps.** The Task 1 commit and the start of Task 2 came before the 200 runs of Task 1 ended (all loops ran in the background on copies of the binaries). The mutation sites (`store.clock = self.clock();` in `opener.rs`, `run_rounds` in `collector.rs`, `liveness.rs`) did not change in the second develop merge (`git diff 796c82da 4a7afff6` shows no removed line there), so the red lines stand for the final head.
7. **State files not updated.** Per the task rules, STATE.md, ROADMAP.md, REQUIREMENTS.md and the windows ledger were not changed, and this SUMMARY is not committed.

## Known Stubs

None.

## Issues filed

None. No flake was seen: one run of the unmodified test on develop failed at the start (the run took 30.40 s; only the last lines were read), which is consistent with the known #410 failure that this plan fixes.

## Self-Check: PASSED

- crates/slicefs-cli/tests/gc_clock_tests.rs, rehash_tests.rs, examples/crash_load/load.rs: modified on the branch.
- Commits 90adc1d5, 1e5768f5, 711819b9, 796c82da, 4a7afff6: on `feature/46-05-timing-gc-bucket`, pushed; PR #458 head 4a7afff6.
