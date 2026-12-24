---
phase: 67-evidence-counters-and-red-tests
fixed_at: 2026-12-24T00:00:00Z
review_path: .planning/phases/67-evidence-counters-and-red-tests/67-REVIEW.md
iteration: 1
findings_in_scope: 6
fixed: 5
skipped: 1
status: partial
---

# Phase 67: Code Review Fix Report

**Fixed at:** 2026-12-24
**Source review:** .planning/phases/67-evidence-counters-and-red-tests/67-REVIEW.md
**Iteration:** 1

**Summary:**
- Findings in scope: 6
- Fixed: 5 (W1, W2, W3, W4 in part, W6; W5 only the flag leak)
- Skipped: 1 (W5 log lines: owner decision, not changed)

Where the fixes ran: in the main working tree, on branch `gsd/phase-67-evidence` (no worktree; the owner said no other agent writes there). The checks ran in the main checkout, so the numbers can be reproduced from it.

## Fixed Issues

### WR-01: A clamped busy limit can count `busy_limit` when the request deadline caused the exit

**Status:** fixed: requires human verification (a logic change in the choice of the counter)
**Files modified:** `crates/slicefs/src/handlers.rs`
**Commit:** c49e6f8e
**Applied fix:** `handle_write_retrying` and `busy_retrying` remember that the request deadline cut the retry window (`limit < configured`). An exit with a passed cut window now counts `request_deadline`. `busy_limit` counts only when the store busy limit itself ended the wait. No timeout, pause or retry changed. New ManualClock tests: the cut window (deadline 3 s, limit 10 s: `request_deadline` +2, `busy_limit` +0 for the two loops), the gap case (the deadline clock is 1 ms later than the clock of the file system, so the window ends before the deadline; this test fails on the old code), and the plain limit (limit 10 s, deadline 100 s: `busy_limit` +2, `request_deadline` +0).

### WR-02: `retry_or_park` counts on the park's counter set, not on the file system's

**Files modified:** `crates/slicefs/src/retry.rs`, `crates/slicefs/src/mount.rs`, `crates/slicefs/src/fuse_callbacks.rs`
**Commit:** 07accec3
**Applied fix:** The first-attempt exit in `retry_or_park` now counts on `fs.busy_counters()`, like every other site of the request path. A new `RetryPark::start_for_fs(progress, &fs)` takes the clock and the counter set from the file system; the mount (`serve_root`) and `MountedFs::new` use it, so the mount cannot start a park with another set. A new test checks with `Arc::ptr_eq` that the park has the set and the clock of the file system. The first-attempt test now uses a park with its own set, and checks that the set of the file system counted and the set of the park did not. The park set stays only for the paths that have no file system in hand (the wait for space in `admit`, and the retry thread).

### WR-03: `live_of` copies the "older release" string test of `ctl::older_release`

**Files modified:** `crates/slicefs/src/ctl.rs`, `crates/slicefs/src/stats.rs`
**Commit:** fe876361
**Applied fix:** One function `ctl::is_unknown_op(&dyn Error)` holds the test. `older_release` and `live_of` both call it. A `#[cfg(test)]` helper builds the error with the real `read_request` on a request file with an unknown op. The `ctl` test and the `stats` test use that real error, so a change of the server text fails both. The test also checks that other `read_request` errors (schema, size) and the client error for a bad reply do not match.

### WR-04: A timed-out `stats` request can leave `.running`/`.res` files

**Status:** fixed in part
**Files modified:** `crates/slicefs/src/ctl.rs`
**Commit:** a5f74c05
**Applied fix:** When the client runs out of polls, it now also removes a `.res` of its own ID (a reply that came after the last poll), in the new `give_up_request`. It does not wait and does not retry; it does not touch `.running`, which belongs to the server. A test covers it, with another ID and the `.running` file left alone.
**Not fixed:** a reply that the server writes after the client left still stays in `ctl/` until the next mount start. This needs a server-side clean-up or a wait in the client; both are outside the rules for this change (no new wait, no new retry). The doc of `send_within` already says so.

### WR-05 (flag leak only): S7 sets `LOG_SYNCS` and never resets it

**Files modified:** `crates/slicefs-cli/tests/stress_harness.rs`
**Commit:** 0ec84ecc
**Applied fix:** A guard in `s7_budget_baseline` restores the old value of `LOG_SYNCS` when the test ends, also on a panic. The two `[commit-finish]` / `[commit-head]` lines in the daemon were NOT changed (owner decision: they follow the existing `LOG_SYNCS` commit lines).

### WR-06: Tests cover only some counting sites

**Files modified:** `crates/slicefs/src/retry.rs`, `crates/slicefs/src/filesystem.rs`
**Commit:** b93b1ea0
**Applied fix:** Two ManualClock tests. (1) `retry_or_park`, first attempt, ends at the request deadline: `request_deadline` +1, nothing parked, no other source. (2) `wait_step` with progress in every 50 s slice runs past `STEP_WAIT_MAX`: no count after slices 1 and 2, then `step_wait` +1 and no other source. The other three `step_tries` sites are left for Phase 72 as planned.

## Skipped Issues

### WR-05: The two new `[commit-*]` stderr lines print in every production daemon

**File:** `crates/metadata/src/store.rs:1399-1411`, `crates/metadata/src/wal/journal.rs:222-232`
**Reason:** skipped by order: owner-accepted. The lines follow the existing `LOG_SYNCS` commit lines of the daemon. Only the S7 flag leak was fixed (see above).
**Original issue:** The lines print for every commit of every mounted daemon and read time with `Instant::now()` outside the injected clock.

## Verification

All run in the main checkout, after the last fix commit:

- `cargo test -p slicefs --lib`: 736 passed, 0 failed
- `cargo test -p slicefs-cli --test store_busy_tests`: 7 passed
- `cargo test -p slicefs-cli --test lock_free_io`: 32 passed
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, unmarked=0)
- `scripts/safety/clippy.sh` with `RUST_STABLE=1.100.0`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`
- `cargo test -p slicefs-cli --test stress_harness --no-run`: compiles (S7 is `#[ignore]`, not run)

---

_Fixed: 2026-12-24_
_Fixer: Claude (gsd-code-fixer)_
_Iteration: 1_
