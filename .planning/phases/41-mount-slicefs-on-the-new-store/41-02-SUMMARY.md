---
phase: 41-mount-slicefs-on-the-new-store
plan: 02
subsystem: storage
tags: [storage, fault-injection, mem-backend, INT-03]
requires: []
provides:
  - "storage::mem_shared::MemShared (SharedPacks + Values in RAM, 12 fault switches, fired counters)"
  - "scripts/fault-ledger.tsv and scripts/fault-ledger.sh (22-row INT-03 ledger and its name check)"
affects: [41-08, 41-28]
tech-stack:
  added: []
  patterns: ["one mutex, no I/O under it, Condvar holds", "every switch counts fired; each test asserts fired > 0"]
key-files:
  created:
    - crates/storage/src/mem_shared.rs
    - crates/storage/tests/mem_shared.rs
    - crates/storage-engine/tests/mem_shared.rs
    - scripts/fault-ledger.tsv
    - scripts/fault-ledger.sh
  modified:
    - crates/storage/src/lib.rs
key-decisions:
  - "MemShared::new() returns a plain MemShared; callers wrap it in Arc"
  - "A held call that meets crash() returns Io and is not applied; a hold waits at most 10 s so a failed test still ends"
  - "set_space_left is a byte budget that pack writes use up; removes do not give bytes back (same as MemIo)"
  - "The ledger script counts a row as pending when any item of it is pending:<plan>"
requirements-completed: []  # INT-03 is partial here: the 20 kept rows still have pending product tests (plan 41-28 closes it). The orchestrator owns requirement state.
status: complete
duration: 35min
completed: 2026-12-04
actuals:
  tokens: 9500
  tasks: 3
  commits: 5   # measured before the last summary commit; that commit is the 6th
plan_head_before: a015c6aa6a3865bcd5c3989457cfcb7b58ec7e38
plan_head_after: 549901f0555772478fa4da16400da08c9bbfd921
---

# Phase 41 Plan 02: MemShared and the fault-switch ledger Summary

An in-RAM backend of `SharedPacks` and `Values` with 12 fault switches and fired counters, the engine running on it, and the 22-row INT-03 ledger with a script that checks its test names.

## What was built

- `MemShared` passes `storage::conformance::shared` (with conditional delete) and the engine puts, commits, reads and collects a tree on it (`engine_runs_a_tree_on_mem_shared`).
- Switches: `set_space_left`, `fail_reads`, `fail_reads_after`/`clear_fail_reads_after`, `fail_read_once_after`/`take_fail_read_once_after`, `fail_writes`/`fail_next_writes`/`fail_write_after`, `fail_next_swaps`/`fail_swap_after`, `hold_writes`/`hold_swaps`/`hold_reads` with `held_*`, `fail_removes`, `crash`, `damage`, and `fired(Switch)`. The amended MemIo model rules are in the module doc and in the tsv header.
- 14 backend tests (one per switch, each asserts the effect and `fired(..) > 0`, and that the same call works with the switch off), one test for `damage`, and `damaged_pack_reads_as_corrupt_never_wrong_data` in the engine tests.
- Ledger: 22 rows, 20 kept (9 direct, 11 re-targeted), 2 retired (punch). All 20 kept rows name a backend test; the product tests are `pending:41-28` (row 7 also `pending:41-08`).

## Verification

- `cargo test -p storage --test mem_shared`: 16 passed. `cargo test -p storage-engine --test mem_shared`: 2 passed.
- `cargo test -p storage -p storage-engine`: 121 passed, 0 failed.
- `cargo clippy -p storage -p storage-engine --all-targets`: no warning from the new files.
- `bash scripts/fault-ledger.sh` prints `LEDGER ok rows=22 kept=20 retired=2 pending=20`; `--self-test` prints `LEDGER self-test ok`; `--strict` exits 1 (pending rows), as the plan wants.
- `scripts/safety/coverage.sh`: `COVERAGE floor=95.00 result=ok`, `COVERAGE merged workspace=95.41 fuse_callbacks=84.88` (tests-only: storage=98.21, storage-engine=94.85). The first run hit a timing flake of an unrelated chunk-store test (`a_spilled_idx_is_the_same_as_one_from_ram`, `StoreWaitTimeout`) on a loaded host; the second run passed.
- `scripts/storage-s3/check-daemon.sh`: `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate`.
- Failing-when-removed experiment (not committed): the effect of `fail_removes` was switched off in `mem_shared.rs`; `fail_removes_keeps_every_pack` failed. The file was restored.

## Deviations from Plan

**1. [Rule 1 - Bug] The conformance call in the plan would break the race test.** The plan text builds a new `MemShared` in each call of the handle closure. `value_race` needs all handles to see one store, so the test makes one `Arc<MemShared>` and clones it in the closure. Files: `crates/storage/tests/mem_shared.rs`.

**2. Engine test strengthened after review.** `engine_runs_a_tree_on_mem_shared` runs one tree on `MemShared` and on a `SharedDir` and compares root, object count and the collector result (`missing == 0`, `damaged == 0`); a reader opened before `collect` still reads every blob after it. The reader is opened with no hold: a held reader makes `collect` wait for its lease, which is correct engine behavior, not a bug. Write fault switches now stop at the first one that fails (short-circuit), like MemIo.

**3. Task 1 holds all switches.** The tracer task wrote the whole `mem_shared.rs`, including the switches, because they share one state and one lock. Task 2 then added the tests that pin each switch. The RED step of Task 2 was therefore a mutation check (see Verification), not a failing build.

No other deviations.

## Known Stubs

None.

## Threat Flags

None. `MemShared` is a test backend; it adds no network, auth or file access.

## Self-Check: PASSED

- Files exist: `crates/storage/src/mem_shared.rs`, `crates/storage/tests/mem_shared.rs`, `crates/storage-engine/tests/mem_shared.rs`, `scripts/fault-ledger.tsv`, `scripts/fault-ledger.sh`.
- Commits b5710c9, d3d81bb, fd87b64 are on `feature/41-02-mem-shared`.
