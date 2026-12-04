---
phase: 41-mount-slicefs-on-the-new-store
plan: 06
subsystem: storage-engine
tags: [writer, seal, upload, zstd, shared-dir, fd-cache]
requires: [41-04]
provides:
  - "Writer: a full pack uploads with no writer lock held (in-flight list, Condvar slot, retry at flush)"
  - "Tuning::seals_in_flight (default 2) and Tuning::zstd_level (default 1)"
  - "SharedDir open-file cache (OPEN_PACKS = 64)"
affects: [41-07, integration of the engine under Rank::Store locks]
tech-stack:
  added: []
  patterns: ["sealed packs shared by Arc between the uploader and readers", "buffer of the last uploaded pack is reused for the next open pack"]
key-files:
  created:
    - crates/storage-engine/tests/seal.rs
    - crates/storage-engine/tests/put_bench.rs
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/pack.rs
    - crates/storage/src/shared_dir.rs
    - crates/storage/tests/backends.rs
    - crates/storage-engine/tests/build.rs
    - scripts/fault-ledger.tsv
decisions:
  - "zstd level is checked at the first put (BadInput), not at Store::new, because Store::new cannot fail and the level is set on the public field afterwards"
  - "A put that needs a slot, and finds only failed packs in flight, uploads one of them again itself; so a failed upload can never block all puts"
  - "Sealed pack bytes and entries are Arc, so get_many copies nothing under a lock"
  - "The buffer of the last uploaded pack is kept as the next open buffer; RAM stays at most (1 + seals_in_flight) x pack_bytes"
status: complete
commits: 3
plan_head_before: a86ebdd
plan_head_after: 5a822c424c6cbbd05dab9fd9b77b4b0ed9739b38
actuals:
  tokens: 7500
  tasks: 3
  commits: 3
requirements-completed: [INT-06, INT-01]
---

# Phase 41 Plan 06: Seal outside the writer lock Summary

A full pack in `storage-engine` now uploads with no writer mutex held, at most `seals_in_flight` uploads run at once, a failed upload keeps its objects in RAM until `flush` sends them again, `SharedDir` keeps 64 pack files open, and the zstd level is a `Tuning` field.

## What was done

- **Task 1 and 2 (one commit, `6c2cf58`).** `store_new` moves the full buffer to an in-flight list (O(1) swap, table added by `pack::seal`), takes a slot, and releases `open`. The thread that filled the pack uploads it with no lock held, with the same 4-tries rule as before. A pack becomes "own" and goes into the index only after the backend said Ok, then it leaves the in-flight list (`state` update first, list second, so a reader finds an object in the list or in the index at every moment). `get_many` reads the open pack, then the in-flight packs (Arc clones), then the backend. `flush` seals the open pack the same way and waits until no pack older than its own is in flight; it uploads a failed pack again. A put that finds all slots taken uploads a failed pack again, or waits on a `Condvar`. `Tuning::zstd_level` replaces `ZSTD_LEVEL`; `pack::compress` takes the level. Tests are in `tests/seal.rs`: `put_passes_a_held_seal`, `a_third_full_pack_waits_for_a_slot`, `a_failed_upload_keeps_the_objects_and_flush_retries`, `a_failed_pack_does_not_block_the_next_put`, `no_partial_pack_after_a_drop` (a crash while the upload is parked leaves no pack), `zstd_level_is_a_tuning_value`, `a_zstd_level_that_zstd_does_not_know_is_refused`.
- **Task 3 (commit `e89b0fa`).** `SharedDir` has `open: Mutex<Vec<(PackName, Arc<File>)>>` (last used at the end, `OPEN_PACKS = 64`). `read` takes the `Arc<File>` and reads with `read_at` with the cache lock released. `remove` and `write` drop the entries of their packs. Tests: `shared_dir_reads_many_packs_with_a_bounded_file_cache` (backends.rs) and a unit test of the bound. Ignored bench `put_bench_8k_objects`. Ledger rows 12, 13, 17 list `put_passes_a_held_seal`; `LEDGER ok rows=22 kept=20 retired=2 pending=20`.
- **Follow-up (commit `5a822c4`).** First A/B showed 1 thread about 9 percent slower: `mem::take` left the new open buffer with no capacity, so each 32 MiB pack grew by doubling. The buffer of the last uploaded pack is now kept in `Flight::spare` and used for the next open pack.

## A/B of the put path (indicative, Docker, 3 runs each, 1 GiB of 8 KiB objects, MiB/s)

Medians, second set of runs (after the buffer reuse):

| threads | origin/develop | this branch |
|---|---|---|
| 1 | 172.1 | 193.6 |
| 4 | 353.3 | 504.1 |
| 8 | 342.6 | 540.9 |

The first set (before the buffer reuse) had 1 thread at 150.8 against 165.8, and 4 and 8 threads at 363.3 and 519.6 against 317.1 and 327.2.

## Verification

- `cargo test -p storage-engine` and `cargo test -p storage`: all pass (engine: model, each_step, build, writer_get, seal).
- `put_passes_a_held_seal` fails when the upload is moved back under `open` (tried locally: "a put waited", 10 s run).
- clippy `-D warnings` on `storage` and `storage-engine`: clean (only the 5 existing workspace manifest warnings).
- `COVERAGE tests workspace=95.46 ... storage=98.17 storage-engine=95.18 ...` and `COVERAGE floor=95.00 result=ok`.
- `scripts/storage-s3/check-daemon.sh`: `DAEMON ok`.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Test deleted pack files behind a live SharedDir handle**
- **Found during:** Task 3 (after the file cache)
- **Issue:** `a_damaged_pack_is_corrupt_and_not_empty` (tests/build.rs) deletes a pack file with `remove_file` and expects `Corrupt`. An open handle keeps the fd of a deleted file and reads the good bytes (a pack never changes, so the bytes are right).
- **Fix:** the test opens a new handle (`store(dir.path())`) for each case. The product behavior stays: an fd cache can serve a pack that another process deleted, until it leaves the cache.
- **Files modified:** crates/storage-engine/tests/build.rs
- **Commit:** 5a822c4

**2. [Rule 1 - Bug] 1-thread put 9 percent slower after the change**
- **Found during:** Task 3 (A/B)
- **Fix:** reuse of the last uploaded buffer (see Follow-up). Commit 5a822c4.

### Other notes

- Tasks 1 and 2 are one commit (6c2cf58), because the in-flight list, the slot wait and the failed-upload retry are one piece of code. The tests of both tasks are in it.
- The zstd level is checked at the first put, not at `Store::new` (a documented choice, see decisions).
- A panic inside a backend `write` would leave its pack marked busy and `flush` would wait for it. Not handled: a panic in the backend is a bug of its own.

## Known Stubs

None.

## Threat Flags

None. T-41-08 and T-41-09 mitigations are in place and tested (`a_failed_upload_keeps_the_objects_and_flush_retries`, `no_partial_pack_after_a_drop`, `a_third_full_pack_waits_for_a_slot`).

## Self-Check: PASSED

- crates/storage-engine/tests/seal.rs, put_bench.rs: present
- commits 6c2cf58, e89b0fa, 5a822c4: on the branch
