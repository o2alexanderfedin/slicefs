---
phase: 46-in-process-crash-suite-and-stable-timing-tests
plan: 11
subsystem: storage-engine tests
tags: [timing, virtual-time, takeover, collector, VT-06]
status: complete
requires: [45-09]
provides: [VT-06 rows takeover.rs and storage-engine/tests/stop.rs]
affects: [crates/storage-engine/tests/takeover.rs]
tech-stack:
  added: []
  patterns: [ManualClock::drive around a blocking open, wait hook as the no-wait check]
key-files:
  created: []
  modified: [crates/storage-engine/tests/takeover.rs]
decisions:
  - "stop.rs was already converted by 45-09 and PR #470: no edit, only the load evidence"
  - "the restart mutation fails at the i.most hook assert before the virtual-time upper bound; both guard the same case"
metrics:
  completed: 2026-12-11
actuals:
  tokens: 812
  tasks: 2
  commits: 1
plan_head_before: 2e128494ceae6f289b16443e6c0aaefd4308a4c9
plan_head_after: 4c0fe880a81276c68640bef414eefabfc4ea81fd
---

# Phase 46 Plan 11: Takeover and collector-stop timing tests Summary

The two takeover tests no longer bound a wall-clock sample: the remount test proves "no wait" by its panicking `on_wait` hook and the SameKernel verdict, and the restart test runs its open on a `ManualClock` and checks one renew plus one poll of virtual time, less than `expire`. The collector-stop test was already on a ManualClock (45-09, PR #470) and got its 200-run evidence.

PR: #478 (`feature/46-11-timing-takeover` into `develop`), head 4c0fe880. Not merged.

## Task 1 step 0: state after plan 45-09

- `same_host_remount_after_a_crash_is_fast`: wall-clock bound still there (`start.elapsed() < 2 s`).
- `a_restart_is_taken_over_on_a_dir_home`: both wall-clock bounds still there (`>= 1100 ms`, `< 5 s`).
- `a_stop_ends_a_round_that_waits_for_its_grace` (stop.rs): already converted by 45-09, and PR #470 (fix for #469) records the virtual time inside the round thread. Kept as it is; no edit.

## Per test

| Test | Old bound | New check | D-17 form | Mutation red | 200 runs under load |
|------|-----------|-----------|-----------|--------------|---------------------|
| `same_host_remount_after_a_crash_is_fast` | `start.elapsed() < 2 s` (wall) | `no_wait()` hook panics on a wait; verdict `[SameKernel]` | 2 (condition) | `judge` returns `Unknown` for the same lock file: `panicked at crates/storage-engine/tests/takeover.rs:27:36: the open waited` | 200 of 200 |
| `a_restart_is_taken_over_on_a_dir_home` | `>= 1100 ms` and `< 5 s` (wall) | store on `ManualClock`; open in `clock.drive(poll, 2*expire, ..)`; `used >= renew + poll` and `used < expire` (virtual); `i.most`, look count, verdict, head kept | 1 (virtual clock) | `judge` never returns `Restarted`: open waits for expire; fails first at the hook: `panicked at crates/storage-engine/tests/takeover.rs:751:13: assertion left == right failed, left: 60s, right: 1.1s`. Second mutation (watch loop in `proven`, writer.rs, bound `< store.t.expire` instead of `< most`): hook passes, fails at the new bound: `panicked at crates/storage-engine/tests/takeover.rs:759:5: the open did not wait for expire: 60s` | 200 of 200 |
| `a_stop_ends_a_round_that_waits_for_its_grace` | none left (converted by 45-09 / #470) | virtual time used `< 1 s` of the 120 s grace | 1 | from PR #470: a round that ignores the stop fails at the 60 s clock limit; a stop obeyed after 2 s fails with "2s" | 200 of 200 |

Load: one `timeout 3700 yes` per CPU (32), each test binary with `--exact`, 200 runs in a row; counted by `test result: ok. 1 passed` lines; all exits 0. Load PIDs recorded from `$!` and killed by an exit trap.

## Verification

- `cargo test -p storage-engine --test takeover -- same_host_remount_after_a_crash_is_fast a_restart_is_taken_over_on_a_dir_home`: 2 passed.
- `cargo test -p storage-engine` (whole crate): 22 test targets ok, 220 passed, 0 failed, 2 ignored.
- `cargo test -p storage-engine --test takeover`: 29 passed. `cargo test -p storage-engine --test stop`: 2 passed.
- `grep -cE 'assert!\(.*(elapsed\(\)|took|wall|begin|started).*<'`: 0 in takeover.rs, 0 in stop.rs.
- `grep -c "thread::sleep" crates/storage-engine/tests/stop.rs`: 0.
- `cargo clippy -p storage-engine --all-targets`: no warnings. `scripts/storage-inventory.sh --gate`: exit 0. `scripts/safety/clippy.sh`: CLIPPY ok, UNSAFE ok. `scripts/time-inventory.sh` does not exist on the branch.
- No crash.yml run (tests only, D-12).

## Deviations from Plan

- Task 2 made no code change and no commit: stop.rs was already converted (45-09 and PR #470), as the plan allows ("record converted by 45-09 and run only the load evidence"). The mutation red for it is cited from PR #470, not rerun.
- The first restart mutation fails at the hook's `i.most == 1.1 s` assert before the new virtual-time upper bound is reached; the expire wait reports `most = 60 s` on its first look. A second mutation (the watch lasts until expire) passes the hook and fails at the new virtual-time upper bound; it was added to prove that bound red on its own.
- A `watchdog` (120 s real time) was added to the restart test, as the other ManualClock tests in the file have.
- No STATE.md / ROADMAP.md / REQUIREMENTS.md updates, per plan rule 1.

## Issues filed

None. No flake seen in 600 runs under load.

## Self-Check: PASSED

- crates/storage-engine/tests/takeover.rs changed in 4c0fe880 (on origin/feature/46-11-timing-takeover).
- PR #478 open into develop.
