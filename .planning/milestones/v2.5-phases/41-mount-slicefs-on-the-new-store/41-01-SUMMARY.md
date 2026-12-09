---
phase: 41-mount-slicefs-on-the-new-store
plan: 01
subsystem: storage
tags: [object-core, chunk-store, storage-engine, crate-graph]
requires: []
provides:
  - "crate object-core: ObjectId, ID_LEN, DIGEST_LEN, ChunkProfile, CHUNK_MIN/AVG/MAX, chunk_ranges, hash, extsort"
  - "storage-engine with no dependency on chunk-store (blocker B1 removed)"
affects: [41-02, chunk-store front over the engine]
tech-stack:
  added: []
  patterns: ["thin re-export of a moved module keeps old paths working"]
key-files:
  created:
    - crates/object-core/Cargo.toml
    - crates/object-core/src/lib.rs
    - crates/chunk-store/src/hash_tests.rs
  modified:
    - Cargo.toml
    - Cargo.lock
    - crates/chunk-store/Cargo.toml
    - crates/chunk-store/src/lib.rs
    - crates/storage-engine/Cargo.toml
    - crates/storage-engine/src/*.rs
  moved:
    - crates/chunk-store/src/hash.rs -> crates/object-core/src/hash.rs
    - crates/chunk-store/src/extsort.rs -> crates/object-core/src/extsort.rs
decisions:
  - "chunk-store re-exports object_core::{extsort, hash} and the moved root items, so no call site changed"
  - "The hash tests that need a ChunkStore stay in chunk-store (hash_tests.rs); the pure hasher tests moved"
  - "extsort::Cursor became pub (it was pub(crate)), because chunk-store is now another crate"
status: complete
commits: 1
plan_head_before: a015c6aa6a3865bcd5c3989457cfcb7b58ec7e38
plan_head_after: e73913a2ba6c968435420c062b18e30b03ff36cb
actuals:
  tokens: 14000
  tasks: 2
  commits: 1
requirements-completed: [INT-01]
---

# Phase 41 Plan 01: object-core Summary

New crate `object-core` holds the object id, the hashers, the chunk profile and the external sort; `storage-engine` now depends on it instead of `chunk-store`, which removes the cargo cycle (research blocker B1) that blocked a `ChunkStore` front over the engine.

## What was done

- Task 1 (tracer): made `crates/object-core`, moved `hash.rs` and `extsort.rs` with `git mv`, moved `ObjectId`, `ID_LEN`, `DIGEST_LEN`, `ChunkProfile`, `CHUNK_*` and `chunk_ranges` out of `chunk-store/src/lib.rs`. `chunk-store` re-exports all of them (`pub use object_core::{extsort, hash}` and the root items). `storage-engine` imports from `object_core`. Feature `test-hasher` is on `object-core`; the `chunk-store` feature forwards to it. Commit `e73913a`.
- Task 2: whole-workspace check, tests, clippy, check-daemon, coverage, PR (see below).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Hash tests that need a ChunkStore cannot live in object-core**
- **Found during:** Task 1
- **Issue:** the `tests` module of `hash.rs` mixed pure hasher tests with tests that open a `ChunkStore` (write-hash change, GC with two hashes, unknown tag, old pack format).
- **Fix:** the pure tests (lookup, SHA-256 vectors, Debug, SHA-256 speed) moved with `hash.rs`; the store tests moved unchanged into `crates/chunk-store/src/hash_tests.rs`. `chunk-store` has a dev-dependency on `object-core` with `test-hasher`, so `TestKeyedBlake3` stays available to its tests.
- **Files modified:** crates/chunk-store/src/hash_tests.rs, crates/chunk-store/src/lib.rs, crates/chunk-store/Cargo.toml

**2. [Rule 3 - Blocking] extsort::Cursor visibility**
- **Found during:** Task 1
- **Issue:** `chunk-store` uses `extsort::Cursor`, which was `pub(crate)`.
- **Fix:** made it `pub`.

**3. [Rule 2 - Missing tests] No unit tests for ObjectId and ChunkProfile existed to move**
- **Fix:** added four small tests in `object-core/src/lib.rs` (id tag/digest/hex, default profile, bad profiles, ranges cover the data). Keeps the crate above the coverage floor (object-core 95.94).

**4. Plan text mismatch (not a code deviation):** `crates/chunk-store/src/hash.rs` and `extsort.rs` are listed in the plan as modified. Both are deleted from chunk-store (moved), not kept as thin modules, because `pub use object_core::{extsort, hash}` is the one-line form the plan allows.

No file outside the plan list changed except the new `crates/chunk-store/src/hash_tests.rs`. `git diff origin/develop -- crates/metadata crates/prolly crates/slicefs-cli benchmarks` is empty.

## Verification

- `cargo test -p object-core -p storage-engine -p chunk-store`: all ok (object-core 12 passed, 1 ignored speed test).
- `cargo tree -p storage-engine -e normal`: no `chunk-store` (count 0).
- `cargo check --workspace --all-targets`: ok.
- `cargo test --workspace`: all ok (134 "test result: ok" lines, no failure).
- `scripts/storage-s3/check-daemon.sh`: `DAEMON ok`.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE files=39 tokens=179 result=ok`.
- `scripts/safety/coverage.sh` (Docker): `COVERAGE floor=95.00 result=ok`, workspace 95.44, object-core 95.94, chunk-store 95.64, storage-engine 94.83.

## Known Stubs

None.

## Threat Flags

None. T-41-01 mitigated: id bytes and hasher tests are unchanged and pass; engine and chunk-store id tests pass with no edit. T-41-SC accepted: no new external crate; Cargo.lock only gains the `object-core` entry.
