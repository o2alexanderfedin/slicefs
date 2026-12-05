---
phase: 41-mount-slicefs-on-the-new-store
plan: 13
subsystem: chunk-store, scripts, benchmarks
tags: [delete, legacy-store, int-02, int-03, safety-scripts, coverage]
requires:
  - phase: 41-12
    provides: the switch, part 1 (ChunkStore is the engine front; the old store kept as LegacyStore)
  - phase: 41-28
    provides: the switch, part 2 (every MemIo test ported to MemShared)
provides:
  - "chunk-store has the engine front, file.rs, sync.rs, lock_stats and the re-exports of object-core only; LegacyStore, LegacyOptions and 12 modules are gone"
  - "chunk_store::sync::SyncWait and chunk_store::LOG_SYNCS (the [pack] sync line of a mount daemon) live outside the deleted modules"
  - "41-DELETED-TESTS.md lists every deleted test with its reason (277 rows of plan 41-13)"
  - "miri.sh, tsan.sh, run.sh and unsafe-review.md name no deleted module; unsafe-count.sh passes"
affects: [41-21, 41-27, 41-29]
tech-stack:
  added: []
  patterns:
    - "a helper that outlives a deleted module moves first (SyncWait, LOG_SYNCS), then the module goes"
key-files:
  created: []
  modified:
    - crates/chunk-store/src/{lib,engine,sync,hash_tests}.rs
    - crates/chunk-store/tests/{front_parity,profile_tests}.rs
    - crates/chunk-store/Cargo.toml
    - crates/metadata/src/{store,wal/mod,segment/writer}.rs
    - crates/slicefs-cli/src/{filesystem,mount}.rs
    - crates/slicefs-cli/tests/dirty_budget_tests.rs
    - scripts/safety/{miri,tsan}.sh
    - scripts/docker-linux-test/run.sh
    - docs/design/{unsafe-review,chunk-store}.md
    - benchmarks/BENCHMARKS.md
    - Cargo.toml
    - Cargo.lock
    - .planning/phases/41-mount-slicefs-on-the-new-store/{41-DELETED-TESTS,deferred-items}.md
  deleted:
    - "crates/chunk-store/src/{index,run,locality,locality_tests,bloom,pack_io,retry,mem,phv,mark,race_tests,lock_tail_tests}.rs"
    - "crates/chunk-store/tests/{gc_fault,gc_full_memory,gc_full,gc_mark,gc_no_idx,gc,index_crash,index,io,mapped_run,punch,retry,store}_tests.rs (13 files)"
    - benchmarks/index-bench (5 files)
key-decisions:
  - "SyncWait went to chunk_store::sync (it uses the rank-checked Mutex and Condvar of that module) and LOG_SYNCS to the crate root, next to the log function that the front calls."
  - "The hashers, the rehash code, and every hash, profile and rehash test stay. No deleted test file had a hash or profile test: the only hits of a grep for hasher and profile in the 25 deleted files are calls of `s.hasher().id(..)` to name an object."
  - "chunk-store has no unsafe left, so the Miri gate for the crate runs the lock shim tests (sync::tests::) and the review table says so."
status: complete
duration: one session
completed: 2026-12-05
commits: 2
plan_head_before: a3d2b8084805202627ba641357914321933f5ef2
plan_head_after: 6086c0f61620f3feafd954731f3d3d3608e13485
actuals:
  tokens: 40000
  tasks: 3
  commits: 2
---

# Phase 41 Plan 13: Delete the old chunk store Summary

The old chunk store (LSM index, run files, MANIFEST, locality cache and TRUST, Bloom filter, punch, compaction, PackIo, retry layer, MemIo, GC mark) is gone: 20,220 lines deleted and 489 added in 53 files (`git diff --shortstat origin/develop`). The workspace builds and passes without it, the safety scripts and the unsafe table match the code, and coverage is 95.43 (floor 95.00).

`commits: 2` counts the two code commits (`2dfc763`, `6086c0f`); the commit of this summary follows.

## What was done

1. **Task 1 (tracer): the old store.** `git rm` of 12 modules in `src/` and 13 test files; `lib.rs` now holds `Error`, the busy-error helpers, `with_progress`, `GcState` and the re-exports. `front_parity.rs` lost its `old` half (14 tests in two modules, and the comparison of two stores). `chunk-store/Cargo.toml` lost `crc32c` and `libc`; `blake3` is a dev-dependency (only tests use it). The verify line passes (`cargo test -p chunk-store -p metadata -p prolly`).
2. **Task 2: benchmarks, scripts, table.** `benchmarks/index-bench` and its workspace member are gone; `run.sh` lost the modes `index-bench` and `index-bench-cold`; `miri.sh` runs `sync::tests::` for chunk-store and no longer checks the RunMap test; `tsan.sh` lost the two chunk-store lib targets and its one skip (that test was in `lock_tail_tests`); `unsafe-review.md` has no chunk-store entries and no row of a deleted file. `model.sh` needed no change: its only chunk-store loom test is in `sync.rs`.
3. **Task 3: the gates and the PR.** See the table.

## Results

| Check | Result |
|---|---|
| `cargo test --workspace` (macOS host, debug) | 2263 passed, 0 failed, 28 ignored |
| the count against plan 41-28 (2535 passed, 28 ignored) | 2535 - 274 deleted tests + 2 moved tests = 2263; the 3 renames change no count; the ignored count is the same |
| `rehash_tests`, `hash_change_tests`, `chunk_profile_tests` (slicefs-cli) | 37, 5 and 10 passed |
| `cargo check --workspace --all-targets` | clean |
| `scripts/safety/clippy.sh` | `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=34 tokens=137 result=ok` |
| `scripts/storage-s3/check-daemon.sh` | `DAEMON ok: slicefs-cli has no async, TLS, HTTP or S3 crate` |
| `bash scripts/fault-ledger.sh` | `LEDGER ok rows=22 kept=20 retired=2 pending=3` |
| `run.sh all` (Docker, Linux) | exit 0; 2379 passed, 0 failed, 28 ignored; `roots-smoke` `pack-lines: ok` |
| `run.sh verify` | `RESULT verify-phases: PASS` |
| coverage (`scripts/safety/coverage.sh`, floor 95.00) | `COVERAGE tests workspace=95.43 ... chunk-store=96.49 ... storage-engine=95.38`, `COVERAGE floor=95.00 result=ok` |
| `dirty_budget_tests`, peak heap, 3 runs | 6112 to 6125 KiB (bound 12288 KiB) |

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] `SyncWait` moves to `chunk_store::sync`.** Three users outside chunk-store (the WAL and the segment writer of `metadata`, the write log of `slicefs-cli`) used `chunk_store::pack_io::SyncWait`. Files outside the plan list: `crates/chunk-store/src/sync.rs`, `crates/metadata/src/{store,wal/mod,segment/writer}.rs`, `crates/slicefs-cli/src/filesystem.rs`.

**2. [Rule 3 - Blocking] `LOG_SYNCS` and `log` move to the crate root** (hand-off of plan 41-28). `crates/slicefs-cli/src/mount.rs` sets `chunk_store::LOG_SYNCS`. The `roots-smoke` step `pack-lines` stays green in Docker.

**3. [Rule 1 - Bug] `dirty_budget_tests` named `chunk_store::retry::KEEP_CAP`.** That constant went with the retry layer. The bound was `BUDGET + 24 MiB + 4 MiB` for the unsynced bytes of the old store. The engine front holds one open pack and two packs in upload, and the test packs are 512 KiB, so the new bound is `BUDGET + 4 MiB + 4 MiB` (12 MiB). Measured peak: 6.1 MiB in 3 runs, so the margin is 5.9 MiB.

**4. [Rule 2 - Missing critical test] Two store-free tests are moved, not deleted.** `chunks_cover_the_input_and_have_the_configured_sizes` and `one_inserted_byte_changes_only_the_chunks_near_it` tested `chunk_ranges` (the profile cut), not the store. They are now in `profile_tests.rs` with seeded data from the xorshift helper of that file. Per the owner order, no profile test is lost.

**5. Files the plan did not list.** `docs/design/chunk-store.md` has a status note at the top (the page describes the deleted store; its benchmark results stay as history). `Cargo.lock` follows the dependency removal. `GcState` stays in `lib.rs` with a new doc: `metadata` still reads it through `ChunkStore::gc_state`, and the front returns a constant.

**6. `front_parity.rs` changes.** The parity macro lost its type and limit-option parameters (one store left); three tests are renamed (`same_bytes_give_the_same_id`, `an_object_larger_than_the_limit_is_refused`, `the_front_gives_the_id_of_its_hasher_for_each_hash_and_profile`). The old names are in the deleted list as renames.

### Tests deleted

All 277 rows are in `41-DELETED-TESTS.md` (plan 41-13): 237 in the deleted chunk-store files, 5 in `lib.rs`, 14 in the `old` and `old_sha256` modules of `front_parity.rs`, 3 renames, 18 in `index-bench`. 3 rows (`a_crash_keeps_every_synced_object_and_no_wrong_data`, `a_full_disk_fails_the_put_and_the_store_works_again_after`, `a_read_error_gives_no_data_not_wrong_data`) say that a test of the same name exists in `front_faults.rs`. Rows of tests with a front equivalent of another name give that name.

## Deferred

- `scripts/storage-inventory.sh`, `scripts/baseline/check-phase37.sh` and `scripts/baseline/run-all.sh` (Phase 37 files) still name `mem.rs`, `pack_io.rs` and `-p index-bench`. They are not run by any workflow and the plan forbids editing Phase 37 files. See `deferred-items.md`: the deferred baseline runs need an owner decision on what they measure on the engine store.
- The read cost of a writable front (found by plan 41-28) is still open for plan 41-27.

## Known Stubs

None.

## Threat Flags

None. T-41-21: the scripts name no deleted target (`grep -cE 'pack_io|race_tests|lock_tail_tests|run::tests|index::tests'` gives 0 for `miri.sh` and `tsan.sh`), `unsafe-count.sh` passes against the new table, and the Miri script still fails on a module with no passed test.

## Self-Check: PASSED

- `test ! -e` for `mem.rs`, `index.rs`, `run.rs`, `pack_io.rs`, `retry.rs` in `crates/chunk-store/src`, and for `benchmarks/index-bench/Cargo.toml`: true. `grep -c LegacyStore crates/chunk-store/src/lib.rs`: 0. `grep -c 'index-bench' Cargo.toml`: 0. `grep -c '| 41-13 |' 41-DELETED-TESTS.md`: 277.
- `test -e` for `crates/metadata/src/rehash/mod.rs`, `crates/slicefs-cli/src/rehash.rs` and `crates/slicefs-cli/tests/rehash_tests.rs`: true (rehash is kept).
- Commits 2dfc763 and 6086c0f are ancestors of HEAD.
