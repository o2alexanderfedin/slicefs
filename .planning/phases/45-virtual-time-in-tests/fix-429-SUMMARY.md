---
plan: fix-429
phase: 45-virtual-time-in-tests
branch: fix/429-manual-clock-race
pr: 432
head: daba8a49cc81ca541bc5cde45e7f6efdab5423f9
crash_run: 48547792800
issues: [429, 430, 431]
---

# fix-429 Summary: ManualClock flaky slice wait (#429)

## Root cause (in the clock)

`SliceWait::live()` in `crates/storage-engine/src/manual_clock.rs` decided from real
time (`at.elapsed() < 2 * TICK`, 10 ms) if a thread still waits in slices. `advance`
stopped at the 1 s deadline correctly, but when the OS ran the waiter late (probe:
24..205 ms with `taskpolicy -b`), `settle` took the old record as a thread that left
and moved on to 2 s. The clock cannot tell a late thread from a thread that left by its
condition, so the cure needs a signal from the waiter.

Evidence: unchanged develop, exact test with `taskpolicy -b`: 53/100 fail with the CI
message. `live()` forced true (only change): 0/100. Probe (30 runs, first 30 sorted
lines seen): the observed path was `settle` ("record dl 1s not seen, stale by N ms at
now 1s"); `next_stop`/`next_deadline` use the same rule and the backdate unit test
covers them. Plain CPU load on the
32-core host (64/128 busy processes): 0 failures (macOS boosts woken threads).

## Fix

- `storage_engine::SliceScope` (RAII) + `Clock::wait_starts` / `Clock::wait_ends`
  (no-op defaults). In `ManualClock`, a record made in a scope is live until the scope
  ends; the scope end removes it and notifies `changed`.
- Unscoped waits keep the real-time rule: PRs #423/#427 add unscoped event-exit waits,
  and `stop.rs` (changed by #428) has one already; removing the rule now would make them
  hold `settle` to its cap. Follow-up #431.
- Test waiter of #429 wrapped in a scope; assertion unchanged.
- New tests: in-module `a_scoped_slice_wait_holds_the_clock_while_its_thread_is_late`
  (backdates `at`, no real wait; covers `next_deadline`, `next_stop`, `unsettled`);
  integration `a_scoped_wait_that_ends_by_its_condition_does_not_hold_the_clock`
  (short settle cap).
- Sibling flake #430 (found under the same load, different cause): unit-test helper
  `sleeper()` read `sleepers() + 1` after the spawn; now before. 4/150 -> 0/200;
  a 50 ms pause after the spawn failed it every time before the fix.

## Verification

- #429 test, `taskpolicy -b`: 53/100 fail before, 0/400 after.
- `--lib manual_clock::`, `taskpolicy -b`: 4/150 before helper fix, 0/200 after.
- whole `manual_clock` binary, `taskpolicy -b`: 0/32. slicefs `stop::`: 0/150.
- Mutation: scope end keeps the record -> both new tests fail.
- `cargo test -p storage-engine`: 21/21 result lines ok (207 passed).
- `scripts/safety/clippy.sh`: ok. `bash scripts/storage-inventory.sh --gate`: exit 0
  (the script has no exec bit).

## Deviations

- Branch `fix/429-manual-clock-race` (as the task said), not `feature/<PLAN>-<slug>`.
- PR also fixes #430 (separate commit), a second flake found under the same load.
- `stop.rs` (#428 file) not changed: its untracked wait path is unscoped; listed in #431.
