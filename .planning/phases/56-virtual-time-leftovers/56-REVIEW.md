---
phase: 56-virtual-time-leftovers
reviewed: 2026-12-16T03:23:06Z
depth: standard
files_reviewed: 28
files_reviewed_list:
  - .github/workflows/ci.yml
  - crates/slicefs-cli/tests/common/mod.rs
  - crates/slicefs-cli/tests/ctl_spool_tests.rs
  - crates/slicefs-cli/tests/flusher_tests.rs
  - crates/slicefs-cli/tests/fuse_mount_tests.rs
  - crates/slicefs-cli/tests/gc_cli_tests.rs
  - crates/slicefs-cli/tests/gc_clock_tests.rs
  - crates/slicefs-cli/tests/lock_wait_rows.rs
  - crates/slicefs-cli/tests/mount_roots_tests.rs
  - crates/slicefs-cli/tests/root_commit_tests.rs
  - crates/slicefs-cli/tests/sigterm_mount_tests.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/store_spec_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - crates/slicefs-cli/tests/temp_branch_tests.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/fuset_watch.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs/src/stop.rs
  - crates/slicefs/src/unmount.rs
  - crates/storage-engine/tests/seal.rs
  - crates/storage-engine/tests/stop.rs
  - crates/storage-engine/tests/takeover.rs
  - crates/storage-s3/tests/tls.rs
  - docs/design/adr/0002-composition-root.md
  - docs/design/clocks.md
  - scripts/time-inventory.sh
findings:
  critical: 0
  warning: 3
  info: 4
  total: 7
  necessity: 0
status: issues_found
fix_status: 7 of 7 fixed (WR-01 and WR-03 require human verification)
---

# Phase 56: Code Review Report

**Reviewed:** 2026-12-16T03:23:06Z
**Depth:** standard
**Files Reviewed:** 28
**Status:** issues_found

## Summary

Scope: `git diff --name-only origin/develop...HEAD -- ':!.planning'` on `chore/56-virtual-time` (develop merged in). No project `CLAUDE.md` and no project skills are in the worktree. The necessity rubric and the CI/CD rubric were read. The only CI change is a comment in `ci.yml`, so no CI/CD finding applies.

What was checked by running code, not only by reading:
- `scripts/time-inventory.sh --self-test` and `--gate` pass on BSD awk (macOS) and on mawk 1.3.4 (Debian bookworm). Both give the same counts: 31 event polls, 6 spike sleeps, 0 fixed waits, 0 unmarked.
- Fixture files run against a copy of the gate (results in WR-01, WR-02, IN-01).

No Critical issue was found. The production change is small and sound:
- `ctl_state` reads one `OnceLock` and two atomics, so it takes no lock.
- The order of its reads (joined, then stopped) cannot give a state that is older than the real state in a wrong direction.
- `set_ctl_thread` has one caller (`ctl.rs:331`).
- A read-only mount gets no request thread (`mount.rs:1089-1090`), as the doc says.

The new event waits checked here have a bound and wait for an event: the `HostPlaces` probe in `unmount.rs`, the pool-clock deadline in `fuse_callbacks.rs`, the `ctl_state` poll in `ctl_spool_tests.rs`, and the paused tokio timer in `tls.rs`. In `tls.rs`, only the back-off runs on the paused runtime. The requests stay on the real runtime of the store (`storage-s3/src/lib.rs:229-235`), so tokio does not move paused time forward while a request waits for I/O.

A stall of the stress harness on the manual clock has a bound. `stall_watchdog` and the 60 s settle cap of `ManualClock` stop it. The 56-05 clock-wait table lists the waits that a run reaches. This review did not check each row of it again. `long_run` was run again after the change of the commit loop (56-05 SUMMARY, deadlock-detect run).

The main problems:
1. The new loop rule of the gate accepts fixed waits, and one 2 s fixed wait in the tree passes as an event poll (WR-01).
2. The docs say that a fixed wait makes CI fail, but the gate cannot see most kinds of fixed wait (WR-02).
3. `lock_wait_rows` no longer finds a lock held across the park in a release build (WR-03).

On the manual clock, the stress harness no longer starts new ops while a commit waits for the gate. This is a trade-off that the plan did not record (IN-04).

Public text was checked: no home path, e-mail address, license text, work-side name, `pkill -f` or `killall` is in the diff.

## Warnings

### WR-01: The loop rule of the gate accepts fixed waits as event polls

**Fix status:** fixed in 715127d4 (requires human verification: a logic change of the gate and of a lock path). The innermost loop of a marked sleep needs a state exit (a `while` part that does not read the time, or a `break`/`return` of that loop itself under a guard that does not read the time; an inner loop, a closure, an async block, a nested fn and `?` do not count) and a time limit (a `for` header, or `.elapsed()`/`Instant::now()` in the loop). Self-test cases W1-W6 (the five fixtures and a break under a time guard), E9, E10, I1, I2, U1 and U2. BSD awk and mawk 1.3.4 (Docker `debian:bookworm-slim`) give the same counts: 30 event polls, 6 spike sleeps, 0 fixed waits, 0 unmarked. The change from 31 event polls: `write_log_replay_tests.rs` has no sleep now (-1); `store_busy_tests.rs` `slow_disk` had no time limit and now has `HELD_WAIT` (30 s); the deadlock-detect thread of `stress_harness.rs` has no time limit by design (it runs for the life of the process), so it is a row of the new `UNBOUNDED` table with a reason. The real case: a size change that finds the stripe of its inode held gives the new pause point `SizeStripeWait` (`NamespaceLocks::try_lock`, then `lock`). The test releases the create on that event and fails when the size change ends first; no fixed wait. Mutations checked: with no stripe in the size change the test fails (after `LIMIT`); with the create holding only the parent stripe it fails at once. Not changed: line 1492 of the same file (`done.recv_timeout(300 ms)`, a check that a create does not end) is a fixed wait of the kind the gate does not read (WR-02).

**File:** `scripts/time-inventory.sh:566-593` (`pollmark`, `loopexit`, new in Phase 56)
**Issue:** `loopexit` accepts a loop as an event poll if any one of these is true:
- the loop is a `while` with any condition;
- the body has a `?` or a `return` anywhere;
- the body has a `break` that is nested deeper than the loop body.

None of these shows that the loop waits for an event, or that it has a bound. These fixtures run against a copy of the gate are all classed `test-event-poll`, and `--gate` exits 0:
- `while t.elapsed() < Duration::from_millis(200) { sleep(20ms) }`: a fixed 200 ms wait.
- `for _ in 0..3 { for x in xs() { break; } sleep(20ms) }`: the `break` ends the inner loop only.
- `for _ in 0..3 { let _ = f()?; sleep(20ms) }`: the `?` is an error exit, not an event.
- `for _ in 0..3 { let g = || { return 1; }; sleep(20ms) }`: the `return` is in a closure.
- `loop { if done() { break; } sleep(20ms) }`: no bound. The header (lines 65-67) and `clocks.md` call such a loop "bounded".

The tree has a real case of this. `crates/slicefs-cli/tests/write_log_replay_tests.rs:1543-1546` checks that a size change does *not* happen during a park: `while size == 0 && t0.elapsed() < 2 s { sleep(5ms) }`. When the code is correct, the size stays 0, so every passing run waits the full 2 s of real time. The gate classes it `test-event-poll`.

**Fix:**
1. In `loopexit`, count a `break` only when the loop it ends is the candidate loop. To do this, keep the depth of the loops between the candidate loop and the `break`.
2. Do not count `return` or `?` inside a closure body: a line with `|...| {` opens a closure.
3. Do not accept a `while` whose condition only compares a time (`elapsed()`, `Instant`, `deadline`). This does not catch the `write_log_replay_tests.rs` loop, because its condition also has a part that is not a time. Only fix 5 cures that case.
4. Add self-test cases for each of the five fixtures above.
5. Change `write_log_replay_tests.rs:1543` to an event. For example, a test hook that reports that `handle_setattr` has reached the stripe wait, then release the park. This is the same pattern as the `Probe` of `unmount.rs`.

### WR-02: The docs say that a fixed wait makes CI fail, but the gate sees only `sleep` calls in tests

**Fix status:** fixed in 87e92a40 (docs route). `clocks.md`, ADR 0002, the `ci.yml` comment and the script header now state the rule for a sleep call and name the fixed waits that the gate does not find; the code review must find those. The gate is not extended: test files have 143 `recv_timeout`/`park_timeout`/`wait_timeout`/`recv_deadline` calls and only 12 watchdog marks, so it is not low-noise. af:plain; `docs-check.py pages` and `same-facts` ok.

**File:** `docs/design/clocks.md:124`, `docs/design/adr/0002-composition-root.md:299`, `scripts/time-inventory.sh:7-10` and `:643`, `.github/workflows/ci.yml:72-76`
**Issue:** Both docs say: "A fixed wait makes CI fail" (`clocks.md:124`) and "Thus a fixed wait in a test makes CI fail" (`0002-composition-root.md:299`). But in a test region or a test file, line 643 drops every hit that is not `sleep`. Also, `what()` (line 555) skips `.sleep(` and `::sleep(` that do not come after `thread` or `time`.

None of these fixed waits in a test file gives a hit, so the gate passes:
- `rx.recv_timeout(300ms)` on a channel that nobody sends on;
- `std::thread::park_timeout(300ms)`;
- a busy loop on `Instant::elapsed`;
- `Clock::sleep(&SystemClock::default(), d)`;
- `SystemClock::default().sleep(d)`.

Fixed waits inside production functions that a test calls are not seen either. IN-02 shows one.

A reader of the ADR will think that CI enforces this rule. It does not.

**Fix:** Change both docs and the CI comment to say what is enforced: "a real `thread::sleep`/`time::sleep` in a test must be an event poll or a listed spike". Or extend the gate:
- In test code, class each `recv_timeout(`, `park_timeout(` and `wait_timeout(` hit, and each `.sleep(` on a `SystemClock`.
- Ask each of them for a `// real time: watchdog:` or `// real time: event poll:` mark. The watchdogs already have the mark, so the cost is small.

### WR-03: `lock_wait_rows` can no longer find a lock held across the park in a release build

**Fix status:** fixed in 10f7b473 (requires human verification: the release-build failure was not run, to save a full release build). `assert_no_rank_held` panics in a release build, so each test fails there instead of a skip. Debug run with `--features lock-stats`: 4 passed. Owner exception 1 of 56-07 now records that the window rows cannot find a hold across the park and that an unranked lock is not checked.

**File:** `crates/slicefs-cli/tests/lock_wait_rows.rs:199-201`, `:248-250`, `:353-355`, `:385-387` (snapshot before `go`); `:143-152` (`assert_window_holds`); `:157-165` (`assert_no_rank_held`)
**Issue:** The lock recorder adds a hold when the guard drops (`crates/chunk-store/src/sync.rs:439-441`). The new tests take `lock_stats::snapshot()` before they send `go`. A lock that the writer took before the park and releases after `go` is therefore never in the window rows. `assert_window_holds` cannot fail for the property it replaced ("no site was held across the parked I/O").

What still checks the property:
- `parked_still`, but only for locks that the readers also take.
- `assert_no_rank_held`, but only for ranked locks, and only in a debug build. A release build prints `rank_check=skipped`.

The old test checked every timed site in every build. No workflow under `.github/` builds with `lock-stats`, so this test runs only by hand. That makes the weaker check easy to miss. Owner exception 1 of 56-07 accepts that the file stays on real time. It does not record that the check of a hold across the park is lost in a release build.

**Fix:** Do not compare the holds with the length of the park. Holds that start after `go` are correct, and with no fixed wait the park can be a few ms on a loaded host. A time check needs a minimum park, and that is a fixed wait again. Make the gap visible instead:
1. Do not let a release build pass with the check skipped. For example, change `#![cfg(feature = "lock-stats")]` to `#![cfg(all(feature = "lock-stats", debug_assertions))]`, or let `assert_no_rank_held` panic where it now prints `rank_check=skipped`. Then the only remaining check of a hold across the park (`rank::held()`) always runs.
2. Add to owner exception 1 of 56-07 that the window rows cannot find a hold across the park, and that unranked locks are not checked at all.

## Info

### IN-01: The gate rejects a valid poll whose `while` condition spans more than one line

**Fix status:** fixed in 715127d4 (with WR-01, the same function). A line that is only `{` ends a header of more lines; a loop on the line of the sleep is read. Self-test cases I1 and I2.

**File:** `scripts/time-inventory.sh:571-580` (`pollmark`)
**Issue:** `pollmark` skips each line whose start depth is not below the current depth. In the rustfmt form of a long condition (`while !done()\n    && t.elapsed() < LIMIT\n{`), the lines of the condition are at the same depth as the `{` line. So the walk goes past the `while` to the fn, and the poll is classed `test-unmarked` (fixture checked). A poll on one line (`while !done() { sleep(..) }`) is also missed, because the walk starts at the line above the sleep. Both cases fail closed, so CI does not let a wrong wait pass.
**Fix:** When the line that opens the block is only `{`, walk up through the lines at the same depth until a `while`, `for` or `loop` keyword. Also look at the line of the sleep itself. Add self-test cases.

### IN-02: The rewritten unmount test still waits a fixed 300 ms of real time

**Fix status:** fixed in c5e86737. `Duration::ZERO` at both lines; each fn checks once before it compares the time. `unmount::` tests: 18 passed.

**File:** `crates/slicefs/src/unmount.rs:714`
**Issue:** `assert!(!wait_store_free(&app, dir.path(), Duration::from_millis(300)))` polls for 300 ms of real time while both locks are held. The wait is in the production function, so the gate does not see it (see WR-02). `wait_store_free` (`unmount.rs:424-435`) checks once, then returns `false` when `t.elapsed() >= limit`. With `Duration::ZERO` it checks the same thing, returns at once and waits for no time. `unmount.rs:639` (`wait_exit(.., 300ms)`) has the same form. That line is older than this phase, but it is in a file that this phase changed.
**Fix:** Use `Duration::ZERO` at both lines (`:714`, `:639`). The checks and the messages do not change.

### IN-03: `CtlState` is a published enum with no `#[non_exhaustive]`

**Fix status:** fixed in e64c8e9a.

**File:** `crates/slicefs/src/filesystem.rs:1281-1292`
**Issue:** `CtlState` is `pub` and has no `#[non_exhaustive]`. If a later change adds a state, an embedder that matches all the states will not build. CONTEXT says that this accessor is a published API, so it is costly to change later.
**Fix:** Add `#[non_exhaustive]` to `CtlState` now, while the API is new.

### IN-04: On the manual clock, no new op starts while a commit waits for the exclusive gate

**Fix status:** fixed in 1cdd9d31 (recorded, not changed). The cost and what still covers the overlap are in 56-05-SUMMARY, section "Cost: no new op during a queued commit". To get the overlap back is an owner call.

**File:** `crates/slicefs-cli/tests/stress_harness.rs:557-575` (`keep_going`); `crates/storage-engine/src/manual_clock.rs:250-268` (`advance` holds `driver` through `settle`)
**Issue:** Each worker calls `manual.advance(OP_TIME)` before each op. When an advance reaches a `COMMIT_EVERY` deadline, it holds the `driver` mutex of the clock until the tracked commit loop has ended its whole pass: the wait for the exclusive gate, the commit, and the release. During that time, the `keep_going` of every other worker blocks on `driver`. So the only ops that overlap the wait of the commit for the gate are the ops that are already in flight (at most `threads - 1`). Before the change, workers went on sending new shared requests while the commit was queued for the exclusive gate.

This is a choice of the plan: `56-05-PLAN.md:54` puts the advance in `keep_going` so that virtual time is "ops x OP_TIME" and the commit count is exact. `56-05-PLAN.md:58` rejects a pump. But the plan does not record that the random overlap of new requests with a queued commit is lost from the per-PR stress tests (`serialize_off_target`, `crash_replay_matches_apply`).

What still covers it:
- Fixed tests queue a commit behind a held shared gate: `flusher_tests.rs:710-731` and `:770-795`, and `commit_timer.rs:222`.
- `long_run` covers the random overlap on real time, in the release safety gate (`scripts/safety/deadlock.sh`).

Each op also goes through `driver`, so all admissions are serialized. This can be part of the open slowdown of the binary (deferred-items item 2), but that is not shown.
**Fix:** Record the trade-off in the module doc of `stress_harness.rs` and in the 56-07 exceptions. If the owner wants the overlap back in the per-PR suite, let one ticker thread move the clock by `OP_TIME` for each counted op, so that workers do not wait for the commit. Then `assert_eq!(commits, want)` must allow a range of the ops in flight. That gives up the exact count that the plan chose.

---

_Reviewed: 2026-12-16T03:23:06Z_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
