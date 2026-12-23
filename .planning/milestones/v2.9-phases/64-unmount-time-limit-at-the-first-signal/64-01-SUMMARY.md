---
phase: 64-unmount-time-limit-at-the-first-signal
plan: 01
subsystem: signals
status: complete
tags: [signals, unmount, store-process, config, virtual-time]
requires: []
provides:
  - "store_host::stop_all: one worker per mount on the injected clock; busy mount tried every 200 ms until the limit, then named, session stopped, forced"
  - "store_host::signal_stop(host, own, &StopOps, &clock, StopTimes) -> SignalStop { late, starting }"
  - "MountConfig.unmount_limit / ConfigBuilder::mount_unmount_limit (seconds, default 5 s via store_host::UNMOUNT_LIMIT)"
  - "signals::late_text, the line of a late mount"
  - "signals::install / start closure: FnOnce(c_int) that prints its own lines"
affects: [crates/slicefs/src/mount.rs run_mount on_stop, plan 64-02 (bounded unmount/force commands, CLI key), plan 64-03 (docs, fact row of the late line)]
tech-stack:
  added: []
  patterns:
    - "StopSignal::spawn_loop workers that are tracked on the injected clock; the stop thread waits only on a second StopSignal (done)"
    - "per-mount Mutex<bool> held over the late call, so the late line comes before the session stop on both paths"
key-files:
  created: []
  modified:
    - crates/slicefs/src/config.rs
    - crates/slicefs/src/store_host.rs
    - crates/slicefs/src/signals.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/tests/signal_tests.rs
decisions:
  - "A mount whose unmount worker cannot start ends at the bound (limit + force), as the plan says, not at once"
  - "SignalStop.late is read only by tests; production prints each late line through StopOps::late (dead_code expect with reason on non-test builds)"
  - "Type aliases Left, UnmountOp, ForceOp for the StopOps closures (clippy type_complexity)"
metrics:
  duration: about 50 min (no start time was recorded)
  completed: 2026-12-22
estimate:
  tokens: 140000
  tasks: 3
actuals:
  tokens: 10000
  tasks: 3
  commits: 3
plan_head_before: 8cec75bc95ff802c1a3c8889cb384bc69e03ed43
plan_head_after: 2eda15be5fc3d1754d82c8a05436a3a77330d91e
---

# Phase 64 Plan 01: Unmount time limit at the first signal Summary

At the first stop signal, the store process now unmounts each mount on its own thread (`store_host::stop_all`). A mount that unmounts gets its session stop at once. A busy mount is tried again every 200 ms of the injected clock until the limit (`mount.unmount_limit`, default 5 s). Then the process prints its late line, stops its FUSE session, and runs the after-limit step (`try_force_unmount` for now; plan 64-02 bounds it). The stop thread joins no worker. It waits only on the clock, at most limit + 2 s. D-01 replaces the E3 rule of Phase 61: a busy mount does not keep serving until a second signal.

## Tasks

| Task | Name | Commit |
|---|---|---|
| 1 | Config value and the stop engine `stop_all` (TDD) | 0a7e023d |
| 2 | Wiring: `signal_stop`, `late_text`, closure of `install`, `run_mount`, CLI signal test | 571cd023 |
| 3 | Edge cases: mount becomes free, hanging unmount, time left, no mount | 2eda15be |

## Tests

- RED evidence for Task 1 only: the tests did not compile before the code existed: `cannot find function stop_all`, `time_left`, `type StopOps`, `StopTimes`, `trait Clock` (11 errors). For Task 2, I wrote the tests and the code together, so no failing run was seen. The four tests of Task 3 passed on their first run against the Task 1 engine, so no fix was needed.
- New in `store_host::tests` (all on a `ManualClock` with `drive`, no real sleep):
  `the_healthy_mounts_stop_at_once_and_a_busy_one_at_the_limit`, `time_left_is_zero_after_the_deadline`, `a_busy_joined_mount_is_stopped_after_the_limit` (rewrite of `a_busy_mount_point_is_named`; the E3 assert "the busy session goes on" is gone), `a_signal_after_the_first_root_ended_stops_the_others` (new signature), `a_mount_that_becomes_free_unmounts_within_the_limit`, `a_hanging_unmount_does_not_delay_the_other_mounts`, `the_unmount_gets_the_time_left_to_its_deadline`, `a_stop_with_no_mount_returns_at_once`.
- New: `signals::tests::the_line_of_a_late_mount_names_it`, `mount::tests::the_unmount_limit_comes_from_the_config`; `config::tests::the_builder_sets_each_key` also checks `mount.unmount_limit`.
- `cargo test -p slicefs --lib -- store_host:: signals::`: 45 passed, three runs in a row (Task 3 acceptance). The new stop tests take 0.000 to 0.16 s each. The tests that start a host take about 30 s each when they run in parallel. That was already so before this plan.
- `cargo test -p slicefs --lib` (whole lib): 695 passed.
- `cargo test -p slicefs-cli --test signal_tests`: 1 passed.
- clippy `-p slicefs -p slicefs-cli --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0. The only warnings come from the vendored `fuser`, as before.
- `cargo check --workspace --all-targets`: exit 0 after Task 1, and again at HEAD 2eda15be with the status read directly (the Task 2 run went through a `grep`, so its status was not seen).
- `scripts/time-inventory.sh --gate`: exit 0 after each task.
- `scripts/docs-check.py facts docs/user/troubleshooting.facts docs/user/troubleshooting.md`: exit 0 after Task 2 and again at HEAD 2eda15be. The `stop_text` literals are byte-identical, and F52 still matches.
- Flakes: none seen.
- Coverage: not measured (the Docker coverage run is not part of this plan). Unit tests run each new production branch of `stop_all`, the worker, `name_late`, `time_left`, `late_text` and `unmount_limit`. Two paths have no test: a worker spawn that fails (the `if started > 0` skip, and the bound wait with a missing report), and the production closures in `run_mount`. No test of this plan runs them.

## Public API changes (for the slicecache message of REL-04)

- `slicefs::MountConfig` has a new field `unmount_limit: Option<u64>` (seconds). Code that builds `MountConfig` with a struct literal must add `..MountConfig::default()` or the field.
- `ConfigBuilder::mount_unmount_limit(u64)`.
- `signals::late_text(sig, mountpoint, limit) -> String` (new).
- `signals::install(on_stop)`: the closure is now `FnOnce(c_int)` and returns nothing. It prints its own lines (`stop_text`, `late_text`). Before, it returned the busy mount points and `install` printed `stop_text`.

## Deviations from Plan

1. **[Rule 3 - Blocking] Temporary `#[allow(dead_code, reason = ...)]` in Task 1.** The engine had no production caller until Task 2. I used `allow` with a reason, not `expect`: test and non-test builds report different items, so an `expect` was unfulfilled in one of them. Task 2 removed all of them (commit 571cd023).
2. **[Rule 3 - Blocking] clippy in Task 2.** `type_complexity` on the `StopOps` fields: I added the aliases `Left<'a>`, `UnmountOp` and `ForceOp`. `SignalStop.late` has no production reader (each late line is printed by `StopOps::late` before the session stop), so the field carries `#[cfg_attr(not(test), expect(dead_code, reason = ...))]`.
3. **`force` in production.** The plan gave `force` = `try_force_unmount` with its bool not used. The closure is `let _ = try_force_unmount(mp);`, not `drop(..)`, because `drop` of a `bool` triggers the `dropping_copy_types` lint.
4. **Worker after the bound.** In `UnmountWorker::run`, a `ticks.wait` that returns "stopped" goes straight to the end step, with no extra unmount try. `ticks` is stopped only at the bound, after the deadline, so that path is the same as the plan's "deadline passed, or ticks stopped".
5. **Commit guard.** The generic executor guard allows only `agent-*` worktree branches. The launcher named `gsd/phase-64-unmount-limit`, which is not protected, so I committed there. No re-home.

## Open items for plans 64-02 and 64-03

- **Old E3 rule in the Linux multi-mount check.** In `scripts/docker-linux-test/multi-mount.sh`, the step block `signal-busy-named` (lines 522-537) still expects the busy line (`these mount points are busy: ...`) from the store process. The store process does not print that line now. Plan 64-02 names this block and replaces it (`signal-busy-limit`, `second-signal-during-limit`). Until then, `run.sh multi-mount` fails at that step. This plan did not run it. No other test in `crates/slicefs-cli/tests` asserts the busy line of a store process.
- **Order of the session stop and the force step on Linux (risk for 64-02).** A late worker calls `stop.stop()` and then `force` (the lazy unmount), in the order the plan sets. On Linux, the session stop lets the main thread do the final commit and exit, and nothing waits for the worker. So the process can exit before the lazy unmount runs, and the mount point can stay as a dead "Transport endpoint is not connected" entry, which D-01 wants to prevent. The Linux check of 64-02 must look for that mount point after the exit.
- **Requirements.** SIGU-01, SIGU-02 and SIGU-03 are not marked complete. Plans 64-02 and 64-03 list the same requirements, and they are done only when those plans are done.

## Known Stubs

None. `force` and `unmount` do not use `left` yet. Plan 64-02 bounds each command with it, as the plan says.

## Threat Flags

None. No new endpoint, file access or trust boundary. T-64-01 to T-64-04 are handled as the plan says. T-64-02 is tested by `a_hanging_unmount_does_not_delay_the_other_mounts`. T-64-03 is tested by the late hook, which records whether the session stop was already set. T-64-04 is tested by `the_line_of_a_late_mount_names_it`.

## State updates

- `roadmap.update-plan-progress 64`: updated (1 of 3 summaries).
- `state.record-metric`, `state.add-decision` (two decisions), `state.record-session`: done.
- `state.advance-plan`: refused (`plan_position_unreadable`: STATE.md has no `Plan: N of M` line). `state.update-progress`: skipped (no `Progress:` line in the body). I did not edit STATE.md by hand.

## Self-Check: PASSED

- FOUND: crates/slicefs/src/store_host.rs (`fn stop_all` once), crates/slicefs/src/signals.rs (`did not unmount in`), crates/slicefs/src/config.rs (`unmount_limit`)
- FOUND: commits 0a7e023d, 571cd023, 2eda15be in HEAD
