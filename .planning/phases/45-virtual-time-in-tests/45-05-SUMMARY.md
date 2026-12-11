---
phase: 45-virtual-time-in-tests
plan: 05
subsystem: slicefs (flusher, throttle, step wait, time lines), chunk-store (SyncWait)
tags: [clock, virtual-time, manual-clock, flusher, throttle, step-wait, VT-01]
requires:
  - 45-01 (ManualClock, Clock::track)
  - 45-04 (request::Deadline with its clock, SliceFsFilesystem::clock, mount_clock_tests)
  - fix-431 / #444 (SliceScope + InScope API, no real-time rule in ManualClock)
  - fix-flusher-passes / #440 (FlushCtl::kick_for, end_pass)
provides:
  - FlushCtl::clock (the clock of the content store); FlushCtl::new(clock); now_ms on it
  - flusher_loop as a tracked loop ("slicefs-flusher") with a pass wait in slices of the clock
  - throttle_wait and wait_step on the clock; time lines on the clock
  - chunk_store::sync::SyncWait::wait_on(&dyn Clock, limit)
affects: [45-08, 45-10]
key-files:
  created: []
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/flusher.rs
    - crates/chunk-store/src/sync.rs
    - crates/slicefs-cli/tests/mount_clock_tests.rs
requirements: [VT-01]
status: complete
pr: 453
branch: feature/45-05-fs-waits
crash_run: 48724037025
issues: [450]
commits: 5
plan_head_before: 44610e240da7b8c3cc4b8b4ccc4a830c85bcd663
plan_head_after: 7a0e3c8b82ae243547b085450153e49c133e2587
actuals:
  tokens: 6857
  tasks: 3
  commits: 5
---

# Phase 45 Plan 05: File system waits on the clock of the file system Summary

The flusher clock, the flusher pass wait, the throttle wait of a writer, the wait for a step in flight (`wait_step` through the new `SyncWait::wait_on`) and the splice/commit/relog time lines all read the clock of the file system (the content store clock; in a mount, the `App` clock). On a `ManualClock` mount an idle file is saved and a throttled writer pays in virtual time.

PR **#453** into `develop`, head `7a0e3c8b82ae243547b085450153e49c133e2587` (contains `origin/develop` 63fc0fa3; the merge brings no `crates/` change).
Crash run (optional): `crash.yml` mode=both rounds=50, run **48724037025**, head `7a0e3c8b`; dispatched once, not waited for.
`commits` = `git rev-list --count --first-parent 44610e24..HEAD` (4 task commits + 1 merge of develop). `actuals.tokens` = chars of `git diff 44610e24 616d7d62` / 4.

## Commits

| Hash | Message |
| ---- | ------- |
| 97d3e051 | test(45-05): the flusher saves an idle file on the manual clock |
| 4f5c76bd | feat(45-05): the flusher clock and the flusher wait are the clock of the file system |
| 3c6bdaae | test(45-05): the throttle and the step wait end on the clock |
| 616d7d62 | feat(45-05): the throttle, the step wait and the time lines read the clock of the file system |
| 7a0e3c8b | Merge develop into feature/45-05-fs-waits |

## Red evidence

- Task 1 tracer `mount_clock_tests::an_idle_file_is_saved_on_the_manual_clock` (commit 97d3e051, old code):
  `ManualClock::advance_until: the condition is still false after 10s of virtual time (limit 10s)`, `test result: FAILED. 0 passed; 1 failed; ... finished in 1.08s` (well below the real 5 s idle time, so the real-time flusher could not save it first).
- Task 2 (commit 3c6bdaae, old code; `wait_on` stub = old `wait_timeout`):
  - `sync::tests::wait_on_ends_at_the_limit_of_the_clock`: `the waiter does not wait on the manual clock`, `29 passed; 1 failed ... 5.02s`.
  - `filesystem::tests::wait_step_ends_at_the_deadline_of_the_manual_clock`: `the step waiter does not wait on the manual clock`, `0 passed; 1 failed ... 10.65s`.
  - `mount_clock_tests::a_throttled_writer_pays_at_the_limit_of_the_manual_clock`: `the writer returns when the mount clock passes the limit: Timeout`, `0 passed; 1 failed ... 7.87s`.
- Time lines (splice, commit cut, commit, relog): metrics only, no red test.

Tracer gate (auto): Task 1 verify (mount_clock 2, flusher 28, lease 17, collector 11, follow 17: all ok) ran on the Task 1 code before its commit; then expanded.

## Verification

- Task 1 verify: `mount_clock_tests` 2, `flusher_tests` 28, `lease_tests` 17 (1 ignored), `collector_tests` 11, `follow_tests` 17: ok.
- Task 2 verify: `mount_clock_tests` 3, `flusher_tests` 28, `store_busy_tests` 7 ok; `chunk-store --lib sync::` 30 ok; `slicefs --lib filesystem::` 130 ok; `cargo test -p metadata` all result lines ok.
- Final code: `cargo test -p slicefs --no-fail-fast` rc 0; `cargo test -p chunk-store --no-fail-fast` rc 0.
- `cargo test -p slicefs-cli --no-fail-fast`: hit the 1800 s limit of the command; the 6 binaries not reached ran after (`temp_branch_tests` 17, `v3_store_tests` 3, `wal_durability_tests` 2, `wal_strategy_tests` 5, `write_log_replay_tests` 34, `write_path_tests` 24: ok). Failures, all host wall-clock / slow-disk, also on `develop` code:
  - `lease_tests` 4 (#426). A/B at the same time, same host: `develop` binary 4/2/3 failed, this branch 4/3/4; same tests.
  - `gc_clock_tests::gc_waits_for_a_dead_lease_with_no_proof_on_the_clock_of_the_app` (35.6 s, 32.2 s wall; #426, gc path not touched).
  - `rehash_tests::gc_of_a_copy_does_not_wait_for_the_hold_of_a_killed_rehash` 22.5 s once, passed on rerun (#426 comment).
  - `stress_harness::short_one_file`: watchdog abort (60 s); also on `develop` source; not a hang (progress, time in `pwrite`). Filed **#450**.
- Repeat runs under `taskpolicy -b`: `mount_clock_tests` binary 0/30 failed; `wait_step_ends_at_the_deadline_of_the_manual_clock` 0/30; `wait_on_ends_at_the_limit_of_the_clock` 0/30.
- Loom (`MODEL_CRATES="chunk-store slicefs" RUST_STABLE=stable scripts/safety/model.sh`), last lines:
  ```
  MODEL crate=chunk-store passed=1
  test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 519 filtered out; finished in 13.20s
  MODEL crate=slicefs passed=11
  MODEL ok
  ```
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=34 tokens=135 result=ok`.
- Acceptance greps: `CLOCK_EPOCH` 0; `wait_for(&mut f, pass)` 0; non-test `track(` in flusher.rs 1; every `.wait_for(` in non-test flusher.rs, `throttle_wait` and `impl SyncWait` has `.slice(`; `pub fn wait_on` 1; no `Instant` in `wait_timeout`, `throttle_wait`, `wait_step`; no `.wait_timeout(` in `wait_step`; `std::time::Instant::now` in filesystem.rs 0.

## Deviations from Plan

1. **[API change, #444] Scope shapes.** `Clock::slice` needs an `InScope` from `SliceScope`. Flusher (tracked): one `SliceScope` per turn, `waits(Some(deadline))` before, `runs()` after (as `retry_loop`). `throttle_wait` and `SyncWait::wait_on` (not tracked): one scope over the whole wait loop. The plan's `clock.slice(left)` became `scope.slice(left)` on the wait line.
2. **[Rule 1] Flusher wait ends on any wakeup.** The plan's loop ended only on stop, kick or deadline. That would drop the pass of `test_pause_flusher(false)` (notify with no kick) and change the #440 premise "a pass after each wakeup". The loop also ends when `wait_for` did not time out; under loom `wait_for` never times out, so the models are unchanged.
3. **#440 kept.** `kick_for` / `end_pass` not touched; line numbers of the plan were found again by grep (e.g. `FlushCtl` at 903, `now_ms` at 997, `throttle_wait` at 2255).
4. **#444: no real-time staleness rule in ManualClock.** No code relied on it; the red tests gate the first advance on `manual.next_deadline()` instead.
5. **`throttle_wait` reads its start before `ThrottledNow::enter`** (plan: start on `ctl.clock`). A test that advances when it sees `throttled_now == 1` would else move the deadline (same class as 45-04 deviation 9).
6. **Tracer test file is an overlay.** A new sequential stream has no dirty cost; the test writes, releases, reopens (`test_open`) and writes 512 bytes (an overlay), keeps that handle open. The mount has no commit timer (`StartArgs::default()`), so only the flusher can save it. Helper `mount_on` added.
7. **Throttle test goes through `fs.throttle_write()` + `handle_write_admitted` under `gate_shared`** (the throttle is in `fuse_callbacks`, not in `handle_write`); it waits first for `test_flusher_running()`, uses `test_set_dirty_budget(1)`, and asserts `admit.pay`, the write and `timeouts == 1`. On a failed receive it calls `stop_flusher` so the writer ends.
8. **`wait_step` red test: first form passed on the old code.** The advance ran before the waiter entered `wait_step`, so the request was already expired (EIO at once). Fixed before the red commit: the test waits (bounded, yield) for `manual.next_deadline() == Some(10 s)`. Same gate in the `sync` test. Helper `fs_on(dir, clock)` (copy of the 45-04 `make_fs_on`) in `filesystem::tests`; `use std::time::Instant` added to that test module (the crate import of `Instant` is removed).
9. **Loom log path:** `/private/tmp/claude-501/s/369519666953/scratchpad/45-05-scratch/model-45-05.log` (exec rules: scratch folder), not `$TMPDIR`.
10. **Process (exec rules over plan):** crash test optional, dispatched once, not waited for; no STATE/ROADMAP/REQUIREMENTS edits; this SUMMARY is written in the main checkout and not committed; develop merged into the branch before the push (up-to-date head).
11. **slicefs-cli full run** exceeded its 1800 s command limit; the rest ran in a second command (see Verification).

## Notes for plan 45-08

- Tests that still call the flusher test offset `test_advance_clock` (all in `crates/slicefs-cli/tests/flusher_tests.rs`, 16 calls): `the_flusher_lowers_the_total`, `the_flusher_steps_the_quiet_file_first`, `the_flusher_skips_a_cell_with_a_step_in_flight`, `a_quiet_file_over_its_limit_is_flushed`, `an_idle_file_is_flushed`, `an_expired_file_is_flushed`, `a_configured_idle_time_is_used`, `a_failed_step_backs_off`, `a_pass_ends_when_no_step_frees`, and the helper `fail_to_the_cap`. Definition: `SliceFsFilesystem::test_advance_clock` and `FlushCtl::clock_offset_ms` in filesystem.rs.
- Known gap: a kicked flusher stays "waits (deadline)" on the clock until its thread calls `runs()`; a test that kicks and advances at once could move the clock past a pass. Same class as 45-04 deviation 9 (the retry park `has_work`). No current test hits it.
- On `ManualClock` mounts the hot window, idle/expire times and back-off now pass only in virtual time, and the `step_wait` slice is virtual.

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth or file-access surface. T-45-13 (same limits; `SystemClock` in production; red tests; loom; crash run), T-45-14 (one clock per file system; process epoch removed), T-45-15 (`wait_timeout` = `wait_on` on the system clock; `cargo test -p metadata` ok) mitigated as planned.

## Self-Check: PASSED

The 4 key files exist; commits 97d3e051, 4f5c76bd, 3c6bdaae, 616d7d62 are ancestors of 7a0e3c8b; PR #453 open; issue #450 filed; crash run 48724037025 on 7a0e3c8b.
