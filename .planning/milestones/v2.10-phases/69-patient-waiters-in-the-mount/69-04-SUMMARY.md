---
phase: 69-patient-waiters-in-the-mount
plan: 04
subsystem: mount-waits
tags: [stall-limit, retry-busy, typed-give-up, patience, stop-flag, manual-clock, mutation-check]
status: complete

requires:
  - phase: 69-02
    provides: "request::Patience, Verdict, NO_PART, pause_watch, fs.stall_limit(), test_set_stall_limit"
  - phase: 69-03
    provides: "sliding request Deadline; SyncWait::wait_on_until with a track and a wake on a manual clock; nested ManualClock tracks"
provides:
  - "handlers::retry_busy<T>(fs, what, attempt, failed) -> Retried<T>: the one blocking busy-retry on Patience (pub)"
  - "handlers::Retried<T> { Done(T), GaveUp { last, why, waited } } and GiveUp { Stalled, Deadline, Stopped, ShutDown } (pub, Debug)"
  - "handle_write_retrying and busy_retrying are thin wrappers of retry_busy (same names and signatures)"
  - "S7 harness commit loop on retry_busy (failed = Result::is_err); store_busy_tests commit test on retry_busy"
affects: [69-05, 69-06, 71]

tech-stack:
  added: []
  patterns:
    - "A blocking retry checks Patience after each attempt and again after each pause; only a stop ends a pause early"
    - "A unit test whose broken version can reach a pause runs under ManualClock::drive, so a mutant fails on an assert and does not hang"

key-files:
  created:
    - .planning/phases/69-patient-waiters-in-the-mount/69-04-tdd-red.log
    - .planning/phases/69-patient-waiters-in-the-mount/69-04-mutations.log
  modified:
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/patient_wait_tests.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/stress_harness.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs
    - crates/slicefs-cli/tests/patient_waits.rs

key-decisions:
  - "The pause of retry_busy ends early only at a stop (cancel = stop flag), not at store progress: in production nothing wakes that pause on progress (pause <= 1 s = one slice), and in a test a progress wake started an attempt while the rig still changed the store (research Design 6 has cancel = stop; the plan text said stop or progress)"
  - "GaveUp carries the last result, so the wrappers return the last EIO and Phase 71 can map GaveUp { why: Stalled } of a commit to its typed busy error"
  - "M21 (stop check before the first attempt) is applied in the write wrapper: retry_busy has no result T to give before an attempt"

requirements-completed: []

actuals:
  tokens: 17500
  tasks: 3
  commits: 5
plan_head_before: 20c0a6254090038ed9a23ebeb518c4f806c5bf7f
plan_head_after: d1a6919e6df5a5ff5a01fafa86054eab77c46be3
commits: 5

duration: 38min
completed: 2026-12-25
---

# Phase 69 Plan 04: The one blocking busy-retry (`retry_busy`) Summary

**`retry_busy` waits on a busy store while the store makes progress, gives a typed `GaveUp { why: Stalled }` at the stall limit (no-progress time counted from before the first attempt), stops at once at a stop with no new attempt, and is now used by `handle_flush`/`handle_fsync` (and so replay of a `Flush` record), the S7 harness write and commit, and a real commit in a test.**

**WAIT-03 is PARTIAL by decision (Planning decision 1).** The production commit (`commit_timer`, ctl `root commit`, the commit after replay, the final commit) and replay `Write`/`Release` do not use `retry_busy` yet. They move to it in Phase 71 (REL-02, REL-03). The verifier must read criterion 3 with this scope.

## Performance

- **Duration:** about 38 min (2026-12-25T10:52Z to 11:30Z)
- **Tasks:** 3 of 3
- **Files:** 6 source/test files modified, 2 logs created

## Task Commits

1. **Task 1 (tracer): `retry_busy`, `Retried`, `GiveUp`, the two wrappers, the rewritten tests**: `70a6a7e0`
2. **Fix: the pause ends early only at a stop** (found in Task 2): `4bdfbc04`
3. **Task 2: harness commit on `retry_busy`, commit test, integration and e2e un-ignored**: `9d1846ad`
4. **Task 3: mutation log**: `9875ff43`
5. **Stale doc of `store_busy_limit`**: `d1a6919e`

## What changed

- `retry_busy<T>(fs, what, attempt, failed) -> Retried<T>`:
  - `Patience::start(fs.content(), fs.stall_limit(), request::deadline())` before the first attempt.
  - Each turn: `clear_store_busy()`, `attempt()`. A result that is not `failed` with a busy mark is `Done`.
  - After a busy attempt, one helper decides: `is_shut_down` gives `ShutDown`; then `check(NO_PART)`: `Stopped` (no count), `Deadline` (`request_deadline`), `Stalled` (`busy_limit`).
  - Else: `count_store_busy_retry`, the first-time log line ("waits and tries again while the store makes progress"), the `debug_assert!` that no rank lock is held, `pause_watch(nap, clock, pause.min(p.left()), stop)`, the pause doubles from `PAUSE_MIN` to `PAUSE_MAX`.
  - After the pause the same helper runs again. So a stop that ended the pause gives up with no new attempt, and a pause cut at the limit gives up at the limit.
  - The give-up log line names `why` and the time waited.
  - `pool::tick()` comes from `Patience::check` (once per progress change).
- `handle_write_retrying` and `busy_retrying` keep their names and signatures, call `retry_busy` with `failed = matches!(r, ..Error(EIO))`, and return `last` on `GaveUp`.
- `handlers.rs` has no `store_busy_limit`, `request::clamp` or `request::expired` now. `store_busy_limit` and its hook stay for the park (Plan 69-05). Its doc now says that only the park reads it.
- The time rule: a retry sees progress at its checks (after an attempt, after a pause), so its no-progress time starts again at most one pause (1 s) after the progress. The exit is at the stall limit after the last progress that a check saw. On the manual clock the five-rounds test ends in `[355 s, 356 s]`.

## Callers of `retry_busy` now

| Caller | How |
|--------|-----|
| `handle_flush`, so `handle_fsync` and replay `Op::Flush` (`oplog.rs`) | `busy_retrying` -> `retry_busy` (no code change in `oplog.rs`) |
| S7 harness write (`stress_harness.rs`, `handle_write_retrying`) | wrapper, no edit |
| S7 harness commit (`commit_loop_every`) | `retry_busy(&self.fs, "commit", \|\| timed_commit(..), Result::is_err)`; a give-up records the last error and names `why` |
| A real commit on a busy store (`store_busy_tests`) | `retry_busy(&fs, "commit", \|\| fs.meta().commit(), Result::is_err)` |
| Production commit, replay Write/Release/finish | **Phase 71** (REL-02, REL-03) |

A replay-record test on a busy store is Phase 71 (REL-02 owns the replay busy wait).

## Verification

| Check | Result |
|-------|--------|
| Task 1 verify: `cargo test -p slicefs --lib -- handlers::tests patient_wait_tests::w03_ ..s04 (2)` | 87 passed |
| Tracer gate after the Task 1 commit (end-of-phase mode, automated verify only) | the same verify again on `70a6a7e0`: 87 passed; then Task 2 |
| `cargo test -p slicefs --lib` | 777 passed, 5 ignored (all 5 are 69-05 tests; 69-03 end: 767 / 10) |
| `cargo test -p slicefs-cli --lib` | 87 passed |
| `--test store_busy_tests --test lock_free_io --test reply_after_locks --test patient_waits --test follow_tests` | 11, 32, 2, 2 (+1 ignored, 69-05), 20 passed |
| `--test stress_harness -- short_one_file short_many_files crash_replay_matches_apply` | 3 passed |
| `scripts/time-inventory.sh --gate` | exit 0; unclassified 0, fixed-wait 0, busy-wait 0 |
| `RUST_STABLE=stable scripts/safety/clippy.sh` | CLIPPY result=ok, UNSAFE result=ok |
| `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh` | MODEL ok (11 models) |
| `cargo check --workspace --all-targets` | ok |
| `git diff --quiet 09609318 -- Cargo.lock crates/*/Cargo.toml crates/slicefs/src/config.rs crates/storage-engine/src/store.rs crates/metadata` | exit 0 |
| Acceptance greps of Tasks 1-3 | `pub fn retry_busy<T>` 1, `pub enum GiveUp` 1, `store_busy_limit` 0, `request::clamp\|expired` 0, wrappers call `retry_busy(` 1 each, `retry_busy(&self.fs` 1, commit test 1, `ignore = "red until 69-04` 0 in both files, `handle_flush` calls `busy_retrying(` 1, 7 distinct `RESULT Mn: red` |

Owned criterion tests that are green now:
- `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress`
- `w03_each_progress_step_of_a_busy_retry_ticks_the_pool_watchdog` (3 ticks for 3 changes)
- `s04_a_stop_ends_a_blocking_busy_retry_at_once`
- `s04_a_stop_before_a_busy_retry_allows_one_attempt`
- `a_blocking_write_retry_waits_while_real_uploads_end` (cli, integration)
- `e2e_a_flush_on_a_mount_waits_for_slow_uploads_and_reads_back` (SEAM OK in 69-01, so the top level of WAIT-03 is end to end)

The integration test and the e2e flush test each passed 5 runs in a row after the fix (the hang of deviation 1 was a race).

## TDD (Task 1)

- **RED:** the five `handlers::tests::retry_busy_*` tests were written first. They did not build (`retry_busy`, `Retried`, `GiveUp` did not exist): 18 errors, `exit: 101` (`69-04-tdd-red.log`, exit code captured to the file, not through a pipe).
- **GREEN:** after the change the five pass, with the 4 owned criterion tests.
- RED and GREEN of Task 1 are in one commit, as in 69-02 and 69-03. The red evidence is the log.
- The new commit test of Task 2 needed no code change (a commit already has the shape that `retry_busy` takes), so it was green at once. Its regression evidence is the unit level (`retry_busy_on_a_commit_shaped_result`, M17-M23) and the harness.

## Mutation check (`69-04-mutations.log`)

| # | Break | Test | Result |
|---|-------|------|--------|
| M17 | `Patience` starts again after the first attempt | `retry_busy_starts_its_stall_before_the_first_attempt` | red (2 attempts, not 1) |
| M18 | the full pause, not `pause.min(p.left())` | `retry_busy_gives_up_at_exactly_the_stall_limit` | red (10.55 s, not 10 s) |
| M19 | no check after the pause (attempt first) | `s04_a_stop_ends_a_blocking_busy_retry_at_once` | red (an attempt after the stop) |
| M20 | `Stopped` counts `busy_limit` | `s04_a_stop_before_a_busy_retry_allows_one_attempt` | red ("a stop counts nothing") |
| M21 | stop flag checked before the first attempt (in the write wrapper) | `s04_a_stop_before_a_busy_retry_allows_one_attempt` | red (0 attempts, not 1) |
| M22 | `request::pause` instead of `pause_watch` | `s04_a_stop_ends_a_blocking_busy_retry_at_once` | red ("the wait did not end at the stop") |
| M23 | a fixed window of `stall_limit` from the start (no progress rule) | `w03_the_blocking_busy_retry_waits_through_five_rounds_of_store_progress` | red (end at 61 s) |

Each row: clean tree, one break, one `--exact` test, FAILED with a panic on its own assert, exit 101, `git status --short -- crates` empty after the restore.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] The pause of `retry_busy` woke on store progress, and the integration test hung**
- **Found during:** Task 2 (`a_blocking_write_retry_waits_while_real_uploads_end`).
- **Issue:** Task 1 used the cancel of the gate wait (`p.stopped() || p.changed(NO_PART)`), as the plan text says ("the stop flag or a store progress change"). On a manual clock the cancel is read each `TICK` (5 ms real time). The writer woke while `upload_round` had the disk open, took a freed slot, and its own upload was caught when the hold came back. That hold is off the clock, so `drive` never settled: the settle cap panicked at 50.76 s.
- **Check that decided it:** `SyncWait::wait_on_until` waits in slices of `scope.slice(left).min(WAKE)` with `WAKE` = 1 s, and nothing notifies the `nap` condvar on progress. A busy-retry pause is at most `PAUSE_MAX` = 1 s, so in production `changed` never ends a pause early. It acted only in tests, where it added the race.
- **Fix:** cancel = stop only, as research Design 6 says ("`cancel` = stop"). Progress is seen at the next check, at most one pause later. The doc of `retry_busy` states this time rule. No assert, time or limit changed. The rig of 69-01 assumes that the writer sleeps its pause during a round; that is true again.
- **Files:** `crates/slicefs/src/handlers.rs`. **Commit:** `4bdfbc04`

**2. [Rule 1 - Bug in a test] The busy-retry stop test waited for a clock sleeper**
- With `pause_watch` the pause is a slice wait, not a sleeper (69-02 and 69-03 notes). The event of `s04_a_stop_ends_a_blocking_busy_retry_at_once` is now `calls >= 1 && next_deadline() == Some(PAUSE_MIN)`: the retry is blocked in its first pause. No assert changed. M19 and M22 are red with it. **Commit:** `70a6a7e0`

**3. [Rule 3] The fill of the open pack runs inside `drive` in the new commit test**
- `fill_to_the_cap` waits one slot wait on the manual clock. Outside `drive` nothing moved the clock (the first run hit the 60 s watchdog). It now runs at the start of the `drive` closure, as in `with_slow_disk`. **Commit:** `9d1846ad`

**4. [Rule 3] `store_busy_tests.rs` has its own `upload_round`**
- The file had no round helper. It is the order of `patient_waits.rs` (`upload_round`): wait for a busy attempt, end the hold, wait for an upload end, hold again, wait for both slots, fill the open pack. It reads `fs.content().progress()` (no new rig field).

**5. [Rule 1 - Stale doc] `store_busy_limit` named `handle_write_retrying`**
- Its doc now says that only the park reads it. **Commit:** `d1a6919e`

**6. Mutation M21 is in the write wrapper**
- "Check the stop flag before the first attempt" cannot be written inside `retry_busy`: before an attempt there is no result `T` to give. The break is a stop check in `handle_write_retrying` before `retry_busy`; it is the path of the test.

## Notes for the later plans

- 69-05: `retry.rs` still reads `store_busy_limit()` and `test_set_store_busy_limit` (`store_busy_tests.rs:822`); this plan did not touch them. `Patience::deadline` keeps its `dead_code` allow (69-05 uses it). `request::clamp` and `request::expired` have no production caller now; they are `pub`, so no warning.
- Phase 71: map `Retried::GaveUp { why: GiveUp::Stalled, .. }` of a commit to the typed busy error; put `commit_timer`, ctl `root commit`, replay `Write`/`Release`/`finish` and the final commit on `retry_busy`.
- A round script for a waiter that checks progress only after a pause: the waiter sees a change at most `PAUSE_MAX` later; the exit window `[last + LIMIT, last + LIMIT + STEP]` holds with `STEP` = 1 s.
- Not run in this plan: the Linux suite (`scripts/docker-linux-test/run.sh test`) and `crash_inproc`. Run them at the phase gate.

## State and requirements

- `requirements-completed` is empty: WAIT-03 is PARTIAL by decision (see the top), so `requirements.mark-complete` was not run.
- `roadmap.update-plan-progress 69` (4 of 6 summarized), `state.record-metric`, `state.add-decision` (2) and `state.record-session` worked.
- `state.advance-plan` refused, as for 69-01..69-03 (`plan_position_unreadable`: STATE.md has no `Current Plan: N of M` line). `state.update-progress` was skipped (no `Progress:` line). I did not edit STATE.md by hand.

## Known Stubs

None.

## Threat Flags

None. No new endpoint, auth path, file access or schema change.
- T-69-09: pauses double from 50 ms to 1 s; no retry count; at most one attempt per pause (progress does not start an extra attempt).
- T-69-10: the `debug_assert!` that no rank lock is held stays in `retry_busy`; the harness commit closure takes the gate only inside `timed_commit`.
- T-69-11: M17 (stall before the first attempt), M22 (stop in `pause_watch`), and the shutdown check.
- T-69-SC: no dependency change.

## Self-Check: PASSED

- The SUMMARY and both logs exist. Commits `70a6a7e0`, `4bdfbc04`, `9d1846ad`, `9875ff43` and `d1a6919e` are in HEAD.
