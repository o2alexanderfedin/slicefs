---
phase: 67-evidence-counters-and-red-tests
plan: 04
subsystem: observability
tags: [busy-counters, request-deadline, busy-limit, parked-queue-space, retry-park, evid-01]

requires:
  - phase: 67-01
    provides: BusyCounters, SliceFsFilesystem::busy_counters
  - phase: 67-02
    provides: store_busy_tests.rs base
provides:
  - request_deadline and busy_limit counted in handle_write_retrying and busy_retrying
  - parked_queue_space counted in RetryPark::admit
  - request_deadline and busy_limit counted at the retry-thread exit and the first-attempt exit
  - the mount passes the fs counters to its retry park
affects: [67-05, 69, 72]

actuals:
  tokens: 9000
  tasks: 2
  commits: 3

plan_head_before: d2ac668ca1998f90929123f78077d646a29eeb56
plan_head_after: c86e2e72582a12312239943ad4e0dcc1b99adeea
commits: 3

key-files:
  created: []
  modified:
    - crates/slicefs/src/handlers.rs
    - crates/slicefs/src/retry.rs
    - crates/slicefs/src/fuse_callbacks.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/report.rs
    - crates/slicefs-cli/tests/store_busy_tests.rs

key-decisions:
  - "One attribution rule at all four exits: the request deadline wins, then the store-busy limit; a shutdown-only exit counts nothing"
  - "The park gets the counters by constructor injection (new last parameter of RetryPark::start and with_limits); tests read them through park.shared.busy"

requirements-completed: [EVID-01]
status: complete
completed: 2026-12-24
---

# Phase 67 Plan 04: parked_queue_space, busy-retry exits and busy_limit Summary

**All seven busy sources now have count sites: the last three (`parked_queue_space`, the busy-retry part of `request_deadline`, and `busy_limit`) count at their exits, and a real mount counts its retry park on the counters of the mounted file system.**

## Count sites

| Counter | Site | Test (delta) |
| --- | --- | --- |
| `request_deadline` / `busy_limit` | `handle_write_retrying` and `busy_retrying` (handlers.rs): the exit operands are named `at_deadline` and `at_limit`; deadline first, then limit, shutdown only counts nothing | `a_busy_retry_stops_at_the_request_deadline`: +2 `request_deadline`, whole snapshot otherwise unchanged; `a_busy_retry_at_its_limit_counts_busy_limit` (new): +2 `busy_limit`, 0 `request_deadline`, one attempt per loop; `a_busy_retry_after_shutdown_counts_nothing` (new): snapshot unchanged |
| `parked_queue_space` | `RetryPark::admit`, the `passed(deadline)` exit (the `closed` exit counts nothing) | `a_park_over_the_bound_ends_at_its_deadline_with_give_up`: `parked_queue_space` 1, `request_deadline` 0; `close_and_drain_finishes_every_item`: a closed park keeps it at 0 |
| `request_deadline` / `busy_limit` | retry thread `Step::Busy` exit | `an_item_gives_up_when_its_limit_has_passed`: `busy_limit` 1 (item 1), `request_deadline` 1 (item 2) |
| `request_deadline` / `busy_limit` | first-attempt exit of `retry_or_park`, on `park.shared.busy` | `a_busy_first_attempt_past_its_limit_counts_busy_limit` (new): EIO at once, nothing parked, `busy_limit` 1, `request_deadline` 0 |
| end to end | `store_busy_tests.rs` | `a_store_that_stays_busy_ends_the_write_with_eio_at_the_limit`: `busy_limit` +1, `request_deadline` +0; `a_parked_write_gives_up_on_the_manual_clock` (park started with `r.fs.busy_counters()`): `busy_limit` +1, `request_deadline` +0 |

Wiring: `mount.rs` now calls `RetryPark::start(progress, started.fs.clock(), started.fs.busy_counters())` (the only change in that file), `fuse_callbacks.rs` and the three `store_busy_tests.rs` callers pass `fs.busy_counters()`. The tests of `retry.rs` and the loom `park()` pass `Arc::default()`. The stderr lines `stayed busy for` are unchanged (2 in handlers.rs).

## Verification

- `cargo test -p slicefs --lib` (full run): 728 passed, 0 failed.
- The five retry tests and the three handlers tests pass; `cargo test -p slicefs-cli --test store_busy_tests`: 7 passed.
- `MODEL_CRATES=slicefs RUST_STABLE=stable scripts/safety/model.sh`: `MODEL ok`, 11 loom tests passed (run before the `report.rs` fix, which no model covers).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: exit 0 (after the fix below; on this branch the `tasks.rs` reason problem of 67-03 is fixed by the merge of develop).
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified 0, fixed-wait 0).
- `git diff --quiet e09bfb4f -- Cargo.lock`: no change.
- Greps: handlers.rs `busy_limit.fetch_add(1, Ordering::Relaxed)` 2, `request_deadline.fetch_add(1, Ordering::Relaxed)` 2, `stayed busy for` 2; retry.rs `parked_queue_space` 1, `busy_limit` 2, `request_deadline` 2; mount.rs `started.fs.busy_counters()` 1; fuse_callbacks.rs `fs.busy_counters()` 1.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] clippy `large_enum_variant` on `WalkEnd` in report.rs**
- **Found during:** Task 2, the clippy gate of the plan verification
- **Issue:** Plan 67-01 added `live: Option<LiveStats>` to `StoreStats`; `WalkEnd::Done(StoreStats)` in `report.rs` is then 272 bytes against 24 for the next variant, and `scripts/safety/clippy.sh` (`-D warnings`) fails. The cause is Phase 67 itself, so it is in scope.
- **Fix:** `WalkEnd::Done(Box<StoreStats>)`; one `Box::new` at the single construction site. No behavior change.
- **Files modified:** `crates/slicefs/src/report.rs`
- **Commit:** 93f09594

**2. [Plan text] The EVID-04 test is not in `store_busy_tests.rs` on this branch.** It lands with the #830 fix on a hotfix branch (see 67-02-SUMMARY), so nothing of it was touched here.

**3. [Test detail] `a_busy_retry_at_its_limit_counts_busy_limit` does not assert "the clock does not move".** `fresh_fs()` uses the real clock, which moves by itself; the test asserts one attempt per loop (`n == 1`), which shows that no pause ran.

## Known Stubs

None.

## Threat Flags

None. The plan adds relaxed counter increments on error exits and one constructor argument; no new surface. T-67-10 is mitigated by the required argument and the greps above.

## Self-Check: PASSED

Commits 39584e5e, 93f09594 and c86e2e72 are in the history; the files named above exist.
