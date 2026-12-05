---
phase: 41-mount-slicefs-on-the-new-store
plan: 09
subsystem: chunk-store
tags: [engine-front, parity-suite, error-mapping]
requires:
  - phase: 41-04
    provides: Writer::get, get_many, contains, Reader::open_all
  - phase: 41-06
    provides: Tuning::zstd_level and seals_in_flight
provides:
  - chunk_store::engine::EngineStore with the object API of ChunkStore, over the engine Writer and Reader
  - chunk_store::engine::map_err and the failed flag (a lost lease stops all later writes)
  - FrontOptions, a read-only front with no lease, in_memory, gc_sorter, renew, set_zstd_level
  - tests/front_parity.rs: one macro that runs the same bodies on ChunkStore and on EngineStore
affects: [41-12, 41-13, 41-18]
tech-stack:
  added: []
  patterns: ["the front takes only the read side of one RwLock around the Writer; no engine call runs under a ranked lock", "one private helper maps each engine error and sets the failed flag"]
key-files:
  created:
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/front_parity.rs
  modified:
    - crates/chunk-store/Cargo.toml
    - crates/chunk-store/src/lib.rs
    - Cargo.lock
key-decisions:
  - "The front checks the object size itself (Tuning::max_object, 1 MiB) and returns TooLarge, because the engine says BadInput."
  - "close() flushes and then calls Writer::close, because the engine close does not seal the open pack."
  - "renew() is part of the front: the engine checks the lease only in renew, commit and close, so the mount must call it at a fixed time."
  - "set_zstd_level opens a new writer with the new level (flush, open, swap, close the old one). The engine reads the level from its tuning only, and writer.rs is outside this plan."
  - "stored_len is the object length, not the stored length: the engine has no public call for the stored length, and only tests call it."
  - "map_err is total: BadInput, NotFound and CollectorBusy are Io, because metadata::node_err turns every other kind into Corrupted."
patterns-established: []
requirements-completed: [INT-01, INT-02]
duration: about 1.5 h
completed: 2026-12-04
status: complete
commits: 4
plan_head_before: 05dea78d0999196803aadfdd70f662c718cd10b8
plan_head_after: 20ffa0a36136e57e9d15fa9f66422de4fb026067
actuals:
  tokens: 9600
  tasks: 3
  commits: 4
---

# Phase 41 Plan 09: The engine front, EngineStore, beside the old store Summary

`EngineStore` gives the `ChunkStore` object API over the engine `Writer` (or a `Reader` when read-only), maps each engine error to the kind a user must see, and passes the same parity bodies as the old store.

## What was done

1. **Task 1 (tracer), commit d6cfc3f.** chunk-store depends on `storage` and `storage-engine`. `engine.rs` has `EngineStore::open_dir`, `put`, `read`, `sync`, `close`, and `map_err`. The test `engine_store_round_trip_on_a_directory` puts 1,000 objects and one empty object, syncs, closes, reopens, and reads them all back; the ids are the BLAKE3-256 ids of the bytes.
2. **Task 2, commit 205ad31.** `macro_rules! parity` expands seven bodies into `mod old` and `mod engine`: same ids, dedup hit, zero chunk, contains/try_contains/get/stored_len agree, read-your-writes before sync, the object limit, reopen after sync. One more test puts 100 objects in both stores and compares the ids.
3. **Task 3, commit d1b5aca.** Tests of the front: a backend read error is `Io`, a changed byte is `Corrupt`, an unknown id is `Missing` (and an unknown hash tag is `UnknownHash`), a lost lease fails every later write, a full store is `Io` with `StorageFull` (on `sync`, and on `put` with a small pack), the read-only front refuses writes and makes no lease, a table test of `map_err` over every variant and every `StoreError` kind, close and drop give the lease back, `in_memory`, `gc_sorter`, `set_zstd_level` (the pack sizes show level 1 and then level 19), and a bad zstd level at open.
4. **Review fix, commit 20ffa0a.** `close()` flushes with the writer still in its slot and takes it out only after the flush is Ok, so a failed flush loses nothing and the next `close()` can make the objects durable (test `a_failed_flush_in_close_keeps_the_objects_for_the_next_close`). `set_zstd_level` does nothing when the level is the same (test `the_same_zstd_level_keeps_the_writer_and_a_new_level_makes_a_new_one`).

## Results

| Gate | Result |
|---|---|
| `cargo test -p chunk-store --test front_parity` | 32 passed, 0 failed |
| `cargo test -p chunk-store` (old tests too) | exit 0 |
| `cargo clippy --locked --workspace --all-targets -- -D warnings -D clippy::allow_attributes_without_reason` | clean; `UNSAFE files=37 tokens=169 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok` |
| `scripts/safety/coverage.sh` | `COVERAGE floor=95.00 result=ok`, tests workspace 95.25 (was 95.23), chunk-store 94.57, storage-engine 95.40; run on the head after the merge of 41-11 |

## Deviations from Plan

**1. [Rule 1 - Plan conflict] An object above the limit.** The plan says both stores return the same error kind. The old store refuses only objects near 4 GiB; the engine limit is 1 MiB. The body `an_object_larger_than_the_limit_is_refused_the_same_way` asserts `TooLarge` on the front, and on the old store it asserts that the same object (1 MiB + 1 byte) is accepted. The difference is in the test and in the module doc.

**2. [Rule 2 - Missing] `renew()` added.** The plan has no renew call, but the engine checks the lease only in `renew`, `commit` and `close`, and the plan's lost-lease test needs a call that returns `LeaseLost`. The test removes the lease value from `MemShared` and calls `renew()`.

**3. [Rule 3 - Blocking] `ChunkStore::zero_chunk` is now `pub`** (was `pub(crate)`) so the parity test in `tests/` can call it on both stores. No other change in the old store, and no caller changed.

**4. [Rule 1] `close()` flushes first.** `Writer::close` only gives the lease back. The old `close` seals the open pack. The flush runs before the writer leaves its slot, so a failed flush keeps the objects.

**5. [Rule 1] `set_zstd_level` reopens the writer.** The engine has no way to change the level of a live writer, and `writer.rs` is not in this plan. The front flushes, opens a new writer with the new level, swaps it in, and closes the old one. The same level as now does nothing. An error or a level that zstd does not know keeps the old writer and logs a warning. In the engine, level 0 is the zstd default level (3), not "no compression" as in the old store.

**6. [Rule 2] `stored_len` is the object length.** The engine does not give the stored length. The only callers are tests of the old store (`gc_tests`, `store_tests`, `index_tests`, `gc_full_tests`), so no non-test code depends on the old meaning.

**7. A first coverage run on the merged head failed with three old chunk-store tests that timed out (`StoreWaitTimeout`) while the host ran clippy and tests at the same time. The old store code is unchanged. The second run, with nothing else running, passed.**

**8. `commits:` is 4** (the three task commits and the review fix). The SUMMARY commit comes after `plan_head_after`.

## Known follow-ups (not done here)

- The mount (plan 41-12 or later) must call `EngineStore::renew()` every `Tuning::renew` (30 s) and unmount with a clear message when `is_failed()` is true.
- Objects of a tag-less writer are in no commit, so they stay only while no collector runs (the engine collector is off in this phase). Plan 41-12 must keep it that way, or commit the objects to a branch.
- `BranchBusy` and `NameTaken` map to `Io` with a clear message; plan 41-18 maps them in the mount.
- The `StoreWaitTimeout` / store-busy path of the old store has no front form yet (research table, last row).

## Known Stubs

None.

## Threat Flags

None. T-41-14 (a transient backend failure must never be Corrupt) is mitigated and tested by `a_backend_read_error_is_io_not_corrupt`, `a_changed_byte_is_corrupt` and `map_err_gives_the_kind_that_a_user_must_see`. T-41-15 (writes after a lost lease, and writes on a read-only front) is mitigated and tested by `a_lost_lease_fails_every_later_write` and `the_read_only_front_refuses_writes_and_makes_no_lease`.

## Self-Check: PASSED

- `grep -c 'pub struct EngineStore' crates/chunk-store/src/engine.rs`: 1.
- `grep -c 'pub fn map_err' crates/chunk-store/src/engine.rs`: 1.
- `grep -c 'pub fn gc_sorter' crates/chunk-store/src/engine.rs`: 1.
- `grep -c 'macro_rules! parity' crates/chunk-store/tests/front_parity.rs`: 1.
- `cargo tree -p chunk-store -e normal --prefix none --format '{p}' | grep -c '^storage-engine '`: 1.
- Commits d6cfc3f, 205ad31, d1b5aca and 20ffa0a are ancestors of HEAD (checked with `git merge-base --is-ancestor`).
