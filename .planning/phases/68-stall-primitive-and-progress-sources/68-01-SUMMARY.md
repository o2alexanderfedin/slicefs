---
phase: 68-stall-primitive-and-progress-sources
plan: 01
subsystem: storage-engine
tags: [stall, progress-count, stop-flag, manual-clock, di]
status: complete

requires:
  - phase: 67-evidence-counters-and-red-tests
    provides: the BusyCounters path (App -> opener -> Store), used as the pattern for the stop flag
provides:
  - "storage_engine::Stall (new, observe, left, check), StallVerdict, StopFlag"
  - "Store.progress (store-wide upload-end count) and Store.stop"
  - "Writer::progress, ChunkStore::progress, ChunkStore::stop_flag, App::stop_flag"
affects: [68-04, 69, 70, 71, 72]

actuals:
  tokens: 5000
  tasks: 3
  commits: 3
plan_head_before: 7f0eee5955158d62f892595796ac8ce6e7b3c80d
plan_head_after: d74a20a42b57880a3afd3f3e7bc28de85e6e8408
commits: 3

tech-stack:
  added: []
  patterns:
    - "Pure no-progress detector on an injected clock (the rule of pool::Watch)"
    - "Count on Store, not on Core, so a replaced writer cannot reset it"
    - "Two-level stop flag behind one handle: process part from the App, own part per store"

key-files:
  created:
    - crates/storage-engine/src/stall.rs
    - crates/storage-engine/tests/progress.rs
  modified:
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/tests/seal.rs
    - crates/chunk-store/src/engine.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/opener.rs

key-decisions:
  - "The count is +1 at each pack upload end in Core::upload (inside the flight-lock block, before notify_all) and in Unwound::drop (panic), Release order; read with Acquire, no lock"
  - "Stall::check reads the stop flag before the count: the flag wins over the time"
  - "StopFlag has process and own parts; for_store shares the process part and makes a new own part, so one mount cannot end the waits of another"

patterns-established:
  - "A wait loop calls Stall::check before each sleep; a stop gives Stopped with no clock advance"

requirements-completed: [STALL-01, STALL-04]
---

# Phase 68 Plan 01: Stall and progress count Summary

`Stall`, `StopFlag` and a store-wide pack-upload count on `Store`, with accessors on `Writer`, `ChunkStore` and `App`. No wait uses them yet.

## Accomplishments

- `Stall` gives no-progress at exactly `limit` and not before; any change of the count starts the time again. It is pure: no lock, no clock read, no sleep.
- `StopFlag` has a process part and an own part. `App::open_store` gives each store `app.stop_flag().for_store()`. `stop_own` on one store does not reach another store; `stop_process` reaches all stores of the `App`.
- `Store.progress` goes up by 1 at each end of a pack upload: ok, error, and panic (`Unwound::drop`), also on an upload thread. It is on `Store`, so `set_zstd_level` (new writer) does not reset it.
- Tracer test `a_finished_upload_and_a_stop_reach_each_store_of_an_app` goes through the `App`, the opener, the engine and a `Stall` on a `ManualClock`.

## Tasks

| Task | Name | Commit |
| ---- | ---- | ------ |
| 1 (tracer) | Stall, StopFlag, count sites, accessors, App wiring | 5346a5b8 |
| 2 | Unit tests of Stall and StopFlag (5) | 61b48ed7 |
| 3 | Count tests: ok/error/upload thread/panic/new writer | d74a20a4 |

## Verification

- `cargo test -p storage-engine` (all files), `-p chunk-store --lib` (77), `-p slicefs --lib -- opener::` (10): pass.
- `stall::tests` 5 passed; `tests/progress.rs` 3 passed; panic test in `seal.rs` extended (count +1 after the failing flush, +2 after the next flush).
- `cargo check --workspace --all-targets`, `scripts/safety/clippy.sh` (ok), `scripts/time-inventory.sh --gate` (unclassified=0, fixed-wait=0): pass.
- No dependency change (`Cargo.lock`, `Cargo.toml` equal to base); `pool.rs` unchanged; no `static` in `stall.rs`.

## Deviations from Plan

None - plan executed as written. Every count assertion matched the expected number on the first run.

Note: `crates/chunk-store/src/engine.rs` has no `// real time:` comment on its test `watchdog` helper (the existing helper is the same); the time inventory gate accepts it.

## Known Stubs

None.

## Threat Flags

None. No new network, auth or file surface.

## Notes for later phases

- A real-time condvar wait does not wake on `StopFlag` alone (`SystemClock::slice` gives the full `left`). Phases 69/70 need a wake source (the `notify_all` of `Core.slot`, or a slice cap).
- Plan 68-04 sets the flag at the first signal and at `destroy` entry.

## Self-Check: PASSED

Files `stall.rs` and `tests/progress.rs` exist; commits 5346a5b8, 61b48ed7 and d74a20a4 are in the history of HEAD.
