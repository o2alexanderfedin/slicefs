---
phase: 67-evidence-counters-and-red-tests
reviewed: 2026-12-24T00:00:00Z
depth: standard
files_reviewed: 25
files_reviewed_list:
  - crates/storage-engine/src/busy.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/src/conformance/model.rs
  - crates/storage-engine/tests/seal.rs
  - crates/chunk-store/src/engine.rs
  - crates/metadata/src/store.rs
  - crates/metadata/src/wal/journal.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/opener.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/store_host.rs
  - crates/slicefs/src/stats.rs
  - crates/slicefs/src/report.rs
  - crates/slicefs/src/filesystem.rs
  - crates/slicefs/src/fuse_callbacks.rs
  - crates/slicefs/src/handlers.rs
  - crates/slicefs/src/retry.rs
  - crates/slicefs/src/mount.rs
  - crates/slicefs-cli/tests/lock_free_io.rs
  - crates/slicefs-cli/tests/store_busy_tests.rs
  - crates/slicefs-cli/tests/stress_harness.rs
  - docs/user/README.md
  - scripts/time-inventory.sh
findings:
  critical: 0
  warning: 6
  info: 0
  total: 6
  necessity: 0
status: issues_found
---

# Phase 67: Code Review Report

**Reviewed:** 2026-12-24
**Depth:** standard
**Files Reviewed:** 25
**Status:** issues_found

## Summary

I reviewed the diff `fc6dd20a..HEAD` for the 25 files. I also read the code around each change. I ran `scripts/time-inventory.sh --gate`; it exits 0. I did not run cargo.

The core of the phase is sound:

- The seven counters exist with the exact key names `slot_wait`, `step_wait`, `step_tries`, `request_deadline`, `gate_deadline`, `parked_queue_space` and `busy_limit`.
- `live.busy_sources` has these seven keys. `live` is skipped when no mount runs.
- One `BusyCounters` set lives in `App::Inner`. `open_store` gives it to every store, the collector store too. `ChunkStore::busy_counters` and `FlushCtl` take it from there, so all roots of one store process share it.
- No counter is on a success path. Each `fetch_add` is on a failure branch.
- `step_wait` and `request_deadline` in `wait_step` cannot both count for one exit. The deadline check is first, and each exit returns at once.
- The ctl `stats` client has a poll bound (50 polls of 200 ms). The unclaimed request file is removed by an atomic rename-or-remove race that is safe, because the server claims by `rename`. The server answer is O(1) with no gate.
- Tests do not add real sleeps. The one real wait is the `POLL` sleep inside the ctl client, which is a listed `other-process` class.

I found no blocker. I found six warnings. The main one is a small window where `busy_limit` can be counted for an exit that the request deadline caused (WR-01). The others are duplicated logic, a split counter path, leftover files, log lines that now also print in production daemons, and test gaps. I did not read the structural findings block; none was given.

## Warnings

### WR-01: A clamped busy limit can count `busy_limit` when the request deadline caused the exit

**File:** `crates/slicefs/src/handlers.rs:566-590` and `crates/slicefs/src/handlers.rs:617-640`
**Issue:** `handle_write_retrying` and `busy_retrying` read `start = clock.now()` first. Then they compute `limit = request::clamp(store_busy_limit)`. `clamp` reads the time left to the deadline at a later moment. So `start + limit` is a little before the real deadline (by the time between the two reads). The pause is `pause.min(limit - waited)`, so a long pause wakes at `start + limit`, just before the deadline. If the next attempt ends busy in less time than that gap, then `at_limit` is true and `at_deadline` is false. The exit counts `busy_limit`, but the request deadline is the real cause. On the system clock, the gap is small, but the pause is built to end at exactly that point, so this is the usual exit path for a deadline-bound request. The phase exists to attribute these exits, so a wrong source is a defect in the evidence. The new tests do not catch this: the one deadline test uses `Duration::ZERO` and a `ManualClock`, where the gap is 0.
**Fix:** Remember that the limit was cut by the deadline, and treat that exit as the deadline:
```rust
let configured = fs.store_busy_limit();
let limit = crate::request::clamp(configured);
let cut_by_deadline = limit < configured; // a scope cut the window
// ...
let at_deadline = crate::request::expired() || (cut_by_deadline && waited >= limit);
let at_limit = waited >= limit;
```
Add a test with a non-zero deadline that is shorter than the limit, on the `ManualClock` with a start offset between the two reads, or a test that reads the deadline first and the start second.

### WR-02: `retry_or_park` counts on the park's counter set, not on the file system's

**File:** `crates/slicefs/src/retry.rs:718-729` (and the new field at `retry.rs:177-180`)
**Issue:** `retry_or_park(fs, park, ...)` takes both a file system and a park. The first-attempt exit counts on `park.shared.busy`. Every other exit in the phase counts on `fs.busy_counters()` (handlers, `wait_step`, gate). The two sets are the same only because `mount.rs` and `fuse_callbacks.rs` pass `fs.busy_counters()` to `RetryPark::start`. A caller that starts the park with another set (the new tests use `Arc::default()` in `park0`) makes the counts go to a set that `stats` never reads. The new test `a_busy_first_attempt_past_its_limit_counts_busy_limit` asserts on `park.shared.busy`, so it passes even if the wiring was wrong in production. The extra parameter of `RetryPark::start`/`with_limits` is also the cause of the changed signature in 9 test call sites.
**Fix:** In `retry_or_park`, count on `fs.busy_counters()` for the first attempt. Keep the park's set only for the retry thread and `admit`, which have no `fs` in hand (or have the park take the set from the first item). Add one test that starts a park with a counter set that differs from the one of the `fs` and checks which one counts.

### WR-03: `live_of` copies the "older release" string test of `ctl::older_release`

**File:** `crates/slicefs/src/stats.rs:222-231` and `crates/slicefs/src/ctl.rs:1786-1796`
**Issue:** `ctl::older_release` already knows the old-server wire form `request <id> does not parse:`. `live_of` repeats the same `starts_with("request ") && contains(" does not parse:")` test with its own text. If the server wording changes, one copy can go stale and `stats` would print the raw parse error instead of the note. The unit test for the old-mount case uses an invented string, not a reply from a real server, so it cannot catch drift.
**Fix:** Add one `pub(crate) fn is_unknown_op(e: &dyn Error) -> bool` in `ctl.rs`, use it in `older_release` and in `live_of`, and build the test string from the same function that makes the server error (`read_request` with a body that has `"op":"unknown_op"`).

### WR-04: A timed-out `stats` request can leave `.running`/`.res` files that only the next mount start removes

**File:** `crates/slicefs/src/ctl.rs:1906-1919`
**Issue:** The ctl request thread runs commits inline (`store_host.rs`, `Op::Commit` arm). A `stats` request that arrives during a long commit waits in the queue. If the server claims it just before the client gives up (the client `remove_file` then returns `NotFound`), the client leaves with `NoAnswer`. The server then answers into `<id>.res`, which nobody reads. The code comment says the next mount start removes it. A long-lived mount that is polled by a script every few seconds (a normal use of `stats --json`) during a stuck commit can collect one `.res` per poll in `ctl/` for the whole life of the mount. Each stale `.res` is also listed by `serve_once` on every pass.
**Fix:** Let the client remove `<id>.res` and `<id>.running` as well on the timeout path, in the same step as the `.req` removal. Alternatively, let the server remove a `.res` older than a few minutes during its normal pass.

### WR-05: The two new `[commit-*]` stderr lines print in every production daemon, on the commit path

**File:** `crates/metadata/src/store.rs:1399-1411` and `crates/metadata/src/wal/journal.rs:222-232`
**Issue:** The comments say the lines are for S7. But `mount.rs:1860` sets `LOG_SYNCS` to true for every mounted daemon. So each commit of each root prints two extra lines, with `SystemTime::now()` and `eprintln!`, from inside `commit` (the code path that the commit gate protects). A slow or blocked stderr (a full pipe to a log collector) now lengthens the commit hold. This is a change of behavior of the production daemon in a phase that must not change behavior. The new `Instant::now()` reads also bypass the injected `Clock`, which the same function uses for its lock stats. In `stress_harness.rs:2303` the S7 test sets the process-global `LOG_SYNCS` and never resets it, so other tests in the same binary also print.
**Fix:** Gate these two lines on a second flag that only S7 sets (for example `LOG_COMMIT_TIMING`), not on `LOG_SYNCS`. Or collect the split in a struct and print it after the gate is released. Reset the flag at the end of S7.

### WR-06: Tests cover only some counting sites

**File:** `crates/slicefs/src/filesystem.rs:3159`, `:4066`, `:5097`; `crates/slicefs/src/retry.rs:718-729`; `crates/slicefs/src/handlers.rs:579`, `:630`
**Issue:** `step_tries` has four sites. Only the write-path site (`filesystem.rs:3878`) has a test (`sixteen_dropped_stream_steps_give_eio`). `drain_lined_up`, the hard-cap site (which returns Ok and only reports in `after_err`) and `setattr_size_open` have none. The request-deadline exit of the first attempt in `retry_or_park` and the clamped-limit case of the two handlers (see WR-01) also have no test. `step_wait` has no test for a `STEP_WAIT_MAX` exit. A moved or deleted `fetch_add` at those sites would not fail any test, and the counters are evidence that later phases will rely on.
**Fix:** Add one test for each site with the existing hooks (`test_drop_every`, `test_set_step_wait`, a `ManualClock`): assert the exact `BusySnapshot` before and after, as the new tests do for the other sites.

---

_Reviewed: 2026-12-24_
_Reviewer: Claude (gsd-code-reviewer)_
_Depth: standard_
