---
plan: fix-434
phase: 45-virtual-time-in-tests
branch: fix/434-parked-write
pr: 436
head: 3b25aa69c6236b23d85f54db639e508b54c4bc29
crash_run: 48644879603
issues: [434]
---

# fix-434 Summary: the parked-write manual-clock test drives the clock (#434)

No phase owns #434; this file sits beside fix-429-SUMMARY.md and fix-433-SUMMARY.md.

## Bisect

- `c2823430` (merge of #423): the test does not exist (grep count 0).
- `3c921905` (merge of #427): first develop merge that fails; the test is born here.
- `be180022` (#427 head, no #423): PASS, 1.36 s.
- `be180022` + `1580a1cd` only (#423 "the slot wait reads the store clock"): FAIL, 30.18 s.
- `fe208c47` (develop, with #432) with `1580a1cd` reverted: PASS, 1.36 s.
  So #432 and the unscoped slice wait are eliminated; `1580a1cd` is the commit that
  changes the outcome.

## Root cause

`rig_on` puts the engine store on the `ManualClock`. Since `1580a1cd` the
`Writer::store_new` slot wait counts on the store clock. The first attempt of each
write runs on the test thread in `write_until_parked`, and nothing moved the clock
there, so no put gave `Busy`. Each put waited until `MemShared::HOLD_MAX` (10 s real)
let the held pack writes go, then passed. Instrumented run: writes 0-2 ~50 ms, write 3
19.7 s, write 7 10.05 s, `store_busy_retries` 0 throughout. No write parked -> panic at
store_busy_tests.rs:415. The test's own doc comment said it relied on the real slot
wait "until the engine waits on the clock". Merge skew: #427's last CI run
(48543108898, `pull_request`, 12:12 UTC) tested the merge with develop of that time;
#423 merged 19:28:22 UTC and #427 five seconds later with no new run.

## Fix

`crates/slicefs-cli/tests/store_busy_tests.rs` only: `write_until_parked` runs under
`manual.drive(50 ms, STORE_WAIT * 2, ...)` (the pattern of #423's
`a_slot_wait_ends_on_the_store_clock`); the stale doc sentence is replaced. After the
drive the clock is at 150 ms and write 3 is parked; it gives up 1.3 s of clock after the
1 s advance. No limit, bound, or assertion changed. No change to `writer.rs`,
`manual_clock.rs`, or `stop.rs` (the slot wait stays unscoped; fix-431 owns scoping).

## Verification

- 50/50 PASS under `taskpolicy -b` (92 s).
- `cargo test --no-fail-fast -p slicefs-cli`: 67 binaries, 1038 passed, 0 failed,
  13 ignored. #426 (lease_tests wall-clock flake) not seen.
- `scripts/storage-inventory.sh --gate`: exit 0, unclassified=0.
- `scripts/safety/clippy.sh`: CLIPPY ok, UNSAFE ok.
- Crash gate: `crash.yml` mode=both rounds=50, run 48644879603 (dispatched on the final head).

## Deviations

- Branch named `fix/434-parked-write` as the task asked (not `feature/<PLAN>-<slug>`).
- No flake seen; no issue filed.
- Trial merge with `fix/431-scoped-slice-waits` (d5bdc8bc, WIP) does not compile on
  develop (`stop.rs:145` `slice` needs the new `InScope` argument; that WIP waits for
  #428), so the test could not be run against fix-431. `store_busy_tests.rs` is not
  touched by fix-431.
