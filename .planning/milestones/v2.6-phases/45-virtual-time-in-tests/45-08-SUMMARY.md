---
phase: 45-virtual-time-in-tests
plan: 08
subsystem: slicefs (flusher, stop, commit timer, mount), slicefs-cli tests
tags: [virtual-time, manual-clock, flusher, commit-timer, VT-03]
requires:
  - 45-03 (StopSignal::with_clock, spawn_loop, loop tracks)
  - 45-05 (FlushCtl::clock, flusher wait and throttle on the clock of the file system)
  - fix-431 / #444 (SliceScope / InScope)
  - fix-flusher-passes / #440 (kick_for, end_pass; not touched)
provides:
  - flusher_tests on a ManualClock App (fresh_fs returns the clock)
  - FlushCtl without clock_offset_ms; no test_advance_clock
  - test_pause_flusher(false) is a kick (no lost resume)
  - stop / commit_timer / gc-interval in-src tests on a ManualClock
  - "// real time:" reasons on every remaining real wait of the plan files
affects: [45-10]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/flusher_tests.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/flusher.rs
    - crates/slicefs/src/stop.rs
    - crates/slicefs/src/commit_timer.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/unmount.rs
    - crates/slicefs/src/fuset_watch.rs
    - crates/slicefs-cli/tests/pool_panic_tests.rs
requirements: [VT-03]
status: complete
pr: 468
branch: feature/45-08-in-src-tests
crash_run: 48746695325
issues: [466, 471]
commits: 7
plan_head_before: 5ee7edb2c9305c18978c79402a1ecb6a48d1d2bb
plan_head_after: cdafc23e333997e774c2a82108a8fe55f5aad781
actuals:
  tokens: 10400
  tasks: 3
  commits: 7
---

# Phase 45 Plan 08: In-src tests on the manual clock; flusher clock hook removed Summary

The flusher tests open their store through an `App` with a `ManualClock` and move it with `advance`; the private flusher clock offset (`FlushCtl.clock_offset_ms`, `test_advance_clock`) is gone. The stop-signal, commit-timer and gc-interval in-src tests run on a `ManualClock`; every other real wait of the plan files has a `// real time:` reason.

PR **#468** into `develop`, head `cdafc23e333997e774c2a82108a8fe55f5aad781` (contains origin/develop b68a7a8a, incl. #464).
Crash run (optional): `crash.yml` mode=both rounds=50, run **48746695325**, head `60c8408c`; dispatched once, not waited for. The later commit cdafc23e adds only comments.
`commits` = `git rev-list --count --first-parent 5ee7edb2..HEAD` (6 task commits + 1 merge of develop). `actuals.tokens` = chars of the own crates diff / 4.

## Commits

| Hash | Message |
| ---- | ------- |
| 17a3747e | test(45-08): the flusher tests move the clock of their file system |
| 243c7786 | refactor(45-08): remove the test hook that moved the flusher clock |
| 6ef177f0 | test(45-08): the stop, commit timer and gc-interval tests run on the manual clock |
| b8000ecb | test(45-08): the in-src tests say why they wait in real time |
| a37424e1 | Merge develop into feature/45-08-in-src-tests |
| 60c8408c | fix(45-08): a resume of the flusher is a kick, so it is not lost |
| cdafc23e | test(45-08): the real-time bounds of hung tests say why |

## Mutation red (not committed)

Form 1 (the test clock replaced by the system clock) for every file:

- `flusher_tests.rs` (App built without `.clock(manual)`): `test result: FAILED. 17 passed; 11 failed`. Failed: all 9 tests that called the hook, `a_write_does_not_wait_for_a_cell_in_its_back_off` (via `fail_to_the_cap`), and `a_throttled_writer_writes_after_the_limit` (`ManualClock::advance_until: ... still false`). Example: `panicked at flusher_tests.rs:1213:5` (`an_idle_file_is_flushed`). The 17 event-only tests (kick, stop, panic wake, gate) need no time and give no red in this form; not claimed. `a_hot_file_is_left_to_its_own_writer` passes in both forms (real time also ages the data); the 1 ms advance keeps the expired-hot check meaningful on the manual clock.
- `stop.rs` (`StopSignal::new()`): `assertion left == right failed: the wait ended at its time on the clock  left: 0ns right: 20ms`, `0 passed; 1 failed`.
- `commit_timer.rs` (`StopSignal::new()`): both tests `the timer waits on the clock: not seen in 10s`, `3 passed; 2 failed`.
- `mount.rs` gc test (App without `.clock(manual)`): `the first round ran on the clock of the mount: []`, `0 passed; 1 failed`. The test now holds a reader lock so the first round writes `gc: this round is skipped`; without that positive check the absence test would pass on any clock (T-45-21).

Resume race (commit 60c8408c), A/B of `a_writer_over_the_budget_waits_for_the_flusher --exact`: binary before the fix 5/25 failed (`the writer returns after the flusher step: Timeout`), after 0/25.

## Verification

- `cargo test -p slicefs-cli --test flusher_tests --test mount_clock_tests --test pool_panic_tests`: 28 / 3 / 4 (1 ignored) passed, after the merge of develop.
- `cargo test -p slicefs --no-fail-fast`: lib 524, backend_conformance 2, clock_contract 5, library_commit 2, slice_waits 1, example 1, doc 1+1: all ok.
- `cargo test -p slicefs --lib flusher::` 2, `filesystem::` 130, `stop::` 4, `commit_timer::` 5, `mount::` 51: ok.
- Repeats: full `flusher_tests` binary 0/20 failed (idle host); under `taskpolicy -b` with builds running beside it 2/20 failed, each a 10 s real-time commit limit in a `common::new_fs_with` test that this plan did not change (`all_writers_throttled_while_a_commit_waits_flusher_paused`, `a_commit_that_finishes_during_the_destroy_work_ends_before_the_close`; filed **#471**; the two alone, 12 runs under `taskpolicy -b`: 0 failed); `stop::...a_wait_ends_at_the_stop_or_at_its_time`, both commit timer tests, the gc-interval test: 0/30 each.
- Loom (`MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh`), log `/private/tmp/claude-501/s/369519666953/scratchpad/45-08-scratch/model-45-08.log`:
  ```
  test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 519 filtered out; finished in 13.58s
  MODEL crate=slicefs passed=11
  MODEL ok
  ```
  (Run before 60c8408c; that commit changes only the test hook `test_pause_flusher`, which no loom model calls.)
- `storage-inventory.sh --self-test` and `--gate`: exit 0. `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE files=35 tokens=144 result=ok`. `cargo clippy -p slicefs -p slicefs-cli --all-targets`: only the existing `tests/multi_handle_posix.rs:58`.
- Acceptance: `git grep -e test_advance_clock -e clock_offset_ms -- crates` no hit; `ManualClock` in flusher_tests.rs present; `thread::sleep` in stop.rs 0, commit_timer.rs 0; `ManualClock` in commit_timer.rs 3; Task 2 awk 0; pool_panic awk 0; Task 3 awk from `mod tests` 0 (plan form: 2, see deviation 6).
- Not run: whole `cargo test -p slicefs-cli` (over 30 min locally, 45-05); CI runs it.

## Real-time waits left

| File | Wait | Reason comment |
|---|---|---|
| flusher_tests.rs `wait_until` | 5 ms poll | event poll: a condition that another thread makes true |
| flusher.rs tests `wait_until` | 10 ms poll | event poll: the start of the flusher thread |
| fuse_callbacks.rs `destroy_drains_before_shutdown` | 5 ms poll | event poll: the start of the flusher thread |
| fuse_callbacks.rs same test | 100 ms in the job | fixed wait (#466): no event for "destroy waits" |
| ctl.rs test | 5 ms poll | event poll: the in-process ctl client writes its request file on real time |
| unmount.rs `the_wait_ends_when_the_store_and_server_locks_are_free` | 2 x 200 ms | fixed wait (other-process) |
| fuset_watch.rs `the_watcher_ends_at_once_on_stop` | 50 ms | fixed wait (real-latency) |
| mount.rs `a_stop_does_not_wait_for_a_thread_tick` | 50 ms | fixed wait (real-latency) |
| pool_panic_tests.rs | 20 ms poll | event poll: a real child process |
| flusher_tests.rs `watchdog` | recv_timeout | fixed wait (watchdog) |
| mount.rs gc-interval test | 60 s stop bound | fixed wait (watchdog) |

Issues filed: **#466** (destroy drain fixed wait; label bug; links #390), **#471** (two flusher_tests commit limits under high load; flake seen once each).

## Deviations from Plan

1. **[Adapted] Store on a ManualClock.** `fresh_fs()` uses `common::builder(Config::default()).clock(manual)` + `slicefs_cli::open::open`, not `common::manual_app` (45-06 owned `tests/common/mod.rs` while this ran; its `manual_app` came later with #464). All 23 `fresh_fs` tests run on the ManualClock; the `common::new_fs_with` tests stay on the system clock (not hook users).
2. **[Rule 2] Two more flusher tests converted.** `a_throttled_writer_writes_after_the_limit` needs time (throttle limit): `advance_until`, wait measured on the clock. `a_hot_file_is_left_to_its_own_writer` advances 1 ms before `test_set_dirty_expire(1)`. `wait_until` callers that wait for events (thread start, kick pass, throttled count, gate waiters) keep a bounded poll with an event-poll reason, not `advance_until` (an advance could pass through a timed pass and hide a broken kick).
3. **[Rule 1] `test_pause_flusher(false)` sets the kick** (filesystem.rs). A resume notify that came while the flusher was outside its wait was lost; on a ManualClock the timed pass that hid it never comes. Seen 1 time in a full run after the merge, then 5/25 in an A/B. It existed only on unpushed branch code (on develop the only resume caller, flusher_tests, runs on the system clock; `mount_clock_tests` is on a ManualClock but only calls `test_pause_flusher(true)`), so no issue was filed (same as the fix-431 spy race); cured at its cause before the push.
4. **[Adapted, plan step 2.2] Commit timer gate test.** The timer's pass blocks on `gate.write()` while the test holds the gate; an `advance` on the test thread would wait to the 60 s settle cap. The advance runs on a scoped helper thread; the test sees the queued commit, drops the gate, joins. The first advance is gated on `next_deadline() == Some(interval)` (the timer tracks inside its thread). `wait_until` removed; event waits use a bounded `yield_now` loop `until(..)` (no `thread::sleep` left).
5. **[Adapted, plan step 2.3] gc-interval test.** The App is built inline (`App::builder(..).known_flag(..).clock(manual)`), no `knowing()` variant. Added a positive check (a reader lock makes round 1 say "skipped") for a red form. The stop runs on a helper thread while the clock moves until `next_deadline()` is None: the collector is in a `clock.sleep(poll)` inside its round, and a stop flag does not end a manual-clock sleep (first try hit the 60 s sleep cap). Then a 60 s real-time bound on the stop.
6. **[Plan check] Task 3 awk prints 2 on ctl.rs.** `#[cfg(test)] impl Prepared` (ctl.rs:149, from #435) starts the plan awk before the production waits at ctl.rs:254 and :690 (owned by 45-10). Not annotated. The same awk started at `^mod tests` prints 0.
7. **[45-10 gate form] Poll loops tightened.** ctl.rs test and pool_panic_tests.rs loops were reordered so the sleep is within 6 lines of its `loop` (45-10 gate rule); flusher_tests `wait_until` is now a `while` loop.
8. **[develop changes] #440 kept** (`kick_for`, `end_pass` not touched); **#444** not needed (no new slice wait); **#435** not touched (only the awk effect, deviation 6); **#453** basis used (FlushCtl::clock). Lines found again by grep (FlushCtl 903, now_ms 1003, hook 1689 at the plan start).
9. **45-05 kick gap: recorded, not closed.** A kicked flusher stays `Waiting(deadline)` on the clock until its thread calls `runs()`; a test that kicks and advances at once can move the clock past a pass. Loop records are per thread (manual_clock.rs `LoopRec` by `ThreadId`); closing it needs a cross-thread "mark running" method in storage-engine, outside this plan's files. No test needs a pass between a kick and an advance (`a_throttled_writer_writes_after_the_limit` kicks and then advances, with the flusher paused).
10. **Process (exec rules over plan):** loom log in the scratch folder, crash run optional (dispatched once, not waited for), no STATE/ROADMAP/REQUIREMENTS edits, this SUMMARY written in the main checkout and not committed; develop merged before the push.

## Notes

- The slicefs lib test run takes about 62 s; no module takes more than 20 s alone (header 20 s, mount 10 s, scrub 10 s). The same binary with the 4 converted in-src tests skipped took 102.6 s (with a background test loop on the host), so the time is not from these tests.

## Known Stubs

None.

## Threat Flags

None. T-45-20 (hook and field removed; git grep gate empty), T-45-21 (mutation per file, above), T-45-SC (no new dependency) mitigated.

## Self-Check: PASSED

All 11 key files exist; commits 17a3747e, 243c7786, 6ef177f0, b8000ecb, a37424e1, 60c8408c, cdafc23e are ancestors of HEAD cdafc23e; PR #468 open; issue #466 open; crash run 48746695325 on 60c8408c.
