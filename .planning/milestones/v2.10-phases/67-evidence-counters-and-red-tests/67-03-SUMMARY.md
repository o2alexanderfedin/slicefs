---
phase: 67-evidence-counters-and-red-tests
plan: 03
subsystem: observability
tags: [busy-counters, slot-wait, step-wait, step-tries, request-deadline, evid-01]

requires:
  - phase: 67-01
    provides: BusyCounters, Store::busy, FlushCtl::busy_sources
provides:
  - slot_wait counted at the engine Busy return
  - request_deadline (two exits) and step_wait counted in wait_step
  - step_tries counted at the four STEP_TRIES sites
affects: [67-05, 69, 72]

actuals:
  tokens: 3700
  tasks: 3
  commits: 3

plan_head_before: 8c9003f5fb6e34d9a54fb93ab44f533003786d08
plan_head_after: 5781ba4acec6c29069e77c446d5ef16b497962d3
commits: 3

key-files:
  created: []
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/tests/seal.rs
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs-cli/tests/lock_free_io.rs

key-decisions:
  - "Each site is one fetch_add(1, Relaxed) before an existing return or break; no behavior change"
  - "Tests assert the whole snapshot (own counter plus the other counters unchanged), as deltas against a snapshot taken before the forced exit"

requirements-completed: [EVID-01]
status: complete
completed: 2026-12-24
---

# Phase 67 Plan 03: slot_wait, request_deadline, step_wait, step_tries Summary

**Four of the seven busy sources now count themselves at the line that makes the error, and each has a test on virtual time or with no wait that sees +1 for one forced exit.**

## Count sites

| Counter | Site | Test (delta) |
| --- | --- | --- |
| `slot_wait` | `Writer::store_in`, before `Err(Error::Busy(t.slot_wait))` | `a_put_waits_for_a_slot_no_longer_than_slot_wait_and_then_gives_busy`: 0 before, `slot_wait == 1` and all other fields 0 after the `Busy`, still 1 after the retry works |
| `request_deadline` | `CellGuard::wait_step`, both `request::expired()` exits | `wait_step_ends_at_the_request_deadline`: +1, +2, then no change for a wait with no step; `wait_step_ends_at_the_deadline_of_the_manual_clock`: +1, `step_wait` 0 |
| `step_wait` | `CellGuard::wait_step`, the no-progress / `STEP_WAIT_MAX` exit | `a_writer_waits_for_a_step_while_it_makes_progress`: a run with progress adds 0, the run with no progress adds exactly 1 `step_wait` and 0 `request_deadline` |
| `step_tries` | the four `drops >= STEP_TRIES` sites (`drain_lined_up`, `write_in_cell`, the hard-cap loop, `setattr_size_open`) | `sixteen_dropped_stream_steps_give_eio`: +1 for the write that met 16 dropped steps, +0 for the next write; all other fields unchanged |

The hard-cap site counts but the write stays Ok (only `after_err` reports); a comment says so. Only the `write_in_cell` site is forced by a test here (Phase 72 STEP-01 tests all four, as the plan says). The `wait_step` doc comment names the two counters. `busy_limit` stays 0 in every test (the whole-snapshot assertions cover it).

## Verification

- `cargo test -p storage-engine`: all pass (one slow existing test took 415 s).
- `cargo test -p slicefs --lib`: 725 passed.
- `cargo test -p slicefs-cli --test lock_free_io`: 32 passed.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified 0, fixed-wait 0).
- `git diff --quiet e09bfb4f -- Cargo.lock`: no change.
- Greps: `slot_wait.fetch_add` 1, `request_deadline.fetch_add` 2, `step_wait.fetch_add` 1, `step_tries.fetch_add` 4, `drops >= STEP_TRIES` still 4.

## Deviations from Plan

None in the code. One plan check did not pass for a reason outside this plan (see below).

## Deferred Issues

- `PATH="$HOME/.cargo/bin:$PATH" RUST_STABLE=stable scripts/safety/clippy.sh` exits 101 on `crates/storage-engine/src/tasks.rs:17`: `#[allow(unused_mut)]` has no `reason` (`clippy::allow_attributes_without_reason`). The file is not touched by this plan or by Phase 67 (last change: commit `97b2e3b0`). Not fixed here (scope boundary). Plain `cargo clippy -p storage-engine -p slicefs -p slicefs-cli --tests` shows no warning in a file of this plan. Because the script stops at `storage-engine`, the strict lint set was not run on `slicefs` and `slicefs-cli`. The owner should decide whether to fix `tasks.rs` in a separate small change.

## Known Stubs

None.

## Threat Flags

None. The plan adds relaxed counter increments on error exits only (T-67-09 accepted); no new surface.

## Self-Check: PASSED

- Commits `e8b66ec2`, `420726f8`, `5781ba4a` are on `gsd/phase-67-evidence`.
- The four modified files exist and contain the count sites listed above.
