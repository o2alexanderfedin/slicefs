---
phase: 54-read-plan-and-pooled-buffers
plan: 03
subsystem: storage-engine, chunk-store
tags: [READ-01, READ-02, READ-03, batch-read, pooled-buffers, check-in-place]
status: complete
requires:
  - phase: 54-01
    provides: Store.buffers (Buffers, PooledBuf, Poison, POISON, ByteClasses)
  - phase: 54-02
    provides: pack::check_into, Codecs::decompress_into
provides:
  - storage_engine::Fetched (len, is_empty, bytes, part, bufs, extent_bytes, preads, decoded_bytes, into_vecs)
  - Reader::get_many_into(ids, limit)
  - Writer::get_many_into(ids, limit)
  - ChunkStore::read_many_into(ids, limit)
  - crates/storage-engine/tests/read_batch.rs (counting SharedPacks wrapper)
affects: [54-04, 54-05, 54-06]
actuals:
  tokens: 11600
  tasks: 3
  commits: 4
plan_head_before: d695abdfc1292761ce58c554c8db0ffb8031c64f
plan_head_after: 1321f3c0ea68fbd004c556e9a53f6f1b1062d526
tech-stack:
  added: []
  patterns: [parts as (buffer index, range) into pooled buffers, a new pooled buffer for each try of an extent, a lazy decode buffer for each round]
key-files:
  created:
    - crates/storage-engine/src/fetch.rs
    - crates/storage-engine/tests/read_batch.rs
  modified:
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/writer.rs
    - crates/chunk-store/src/engine.rs
key-decisions:
  - "A part of Fetched is (buffer index, byte range), never a slice; the pub(crate) builder Fetching takes parts in any order and merges a second Fetched at given indexes"
  - "One decode buffer for each LOOKS round, taken at the first kind 1 object of the round, with room for the raw sizes of all kind 1 entries of the round (a repeated id counts each time)"
  - "A kind 1 object gets exactly area(raw) (the 54-02 zstd finding) and commit(raw) only after check_into passed"
  - "The writer copies each object of a pack in RAM once into a pooled decode buffer (kind 0 copied, kind 1 decompressed); from_buffer and read_located had no caller left and are removed"
requirements-completed: []
metrics:
  duration: 15 min
  completed: 2026-12-15
---

# Phase 54 Plan 03: One batched fetch into pooled extents Summary

A batch of objects is now one call: near objects of one pack are one pread of at most `limit` stored bytes into a pooled buffer, an object as it is (kind 0) is checked and stays in that extent buffer, a kind 1 object is decompressed into one pooled decode buffer, and the old Vec calls are wrappers that give the same bytes and errors.

## What was built

- `crates/storage-engine/src/fetch.rs`: `Fetched` (owns `Vec<PooledBuf>` and, for each id, the buffer index and the byte range; `len`, `is_empty`, `bytes`, `part`, `bufs`, `extent_bytes`, `preads`, `decoded_bytes`, `into_vecs`) and the `pub(crate)` builder `Fetching` (`new`, `push`, `buf`, `set`, `missing`, `merge`, `done`). `pub use fetch::Fetched` in lib.rs.
- `reader.rs`:
  - `read_located_into(store, from, ids, limit)`: the structure of the old `read_located` (LOOKS = 8 rounds, places by pack sorted by offset, `relocate` of gone packs, the same error texts).
  - `read_pack_into`: joins objects while the `read_gap` rule holds and the extent stays at most `limit` bytes. Each try takes a new `store.buffers.take(len)`, reads into `area(len)` through `store.again` and commits only the n bytes read. A stored slice must lie inside those n bytes. 3 tries per extent and the same Corrupt text. An extent buffer goes into the `Fetched` only when a kind 0 part points into it.
  - `Decode`: the lazy decode buffer, shared with the writer.
  - `Reader::get_many_into`: the Corrupt to LeaseLost mapping. Its private `read_into` keeps the snapshot-node path: nodes go into one pooled buffer with `extend_from_slice`.
  - `Reader::get_many` is `get_many_into(ids, t.read_bytes).map(Fetched::into_vecs)`. The `vec![0; ...]` extent buffer is gone.
- `writer.rs`: `Writer::get_many_into` reads the two open packs under the `open` lock, then the sealed packs in flight (Arc clones out of the `flight` lock), through `from_buffer_into` (`check_into` in place, one copy into a pooled decode buffer, Corrupt "object {hex}" as before). It reads the rest through `read_located_into` and merges the result in id order. `Writer::get_many` is a wrapper. `from_buffer`, `read_located` and the `Codecs` import are removed.
- `chunk-store/src/engine.rs`: `ChunkStore::read_many_into` has the guards of `read` (`assert_none_at_least(Rank::Store)`, `note_progress`, the hash tag check of each id). The write engine goes through `with_writer` and `get_many_into`. The read engine goes through `Reader::get_many_into` and `read_err`.

## Step 0: the Phase 52 read hook

The hook is `SliceFsFilesystem::test_set_read_bytes_hook` in `crates/slicefs/src/filesystem.rs:1646` (also set on the follow view at :1650). It runs on the Ok bytes of `read_root`. This plan changes only the engine and the chunk-store front, and `read_root` does not change. The hook stays where it is. `read_reply`/`ReadOut` are work for plan 54-05. The fixture check passes on this branch: `cargo test -p slicefs --test store_v11_fixture`, 4 passed.

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 (tracer) | 0c547522 | feat(54-03): a Reader reads a batch into pooled extents, checked in place |
| 2 RED | f26aa4af | test(54-03): add failing tests for Writer::get_many_into and read_many_into |
| 2 GREEN | c7c43301 | feat(54-03): Writer::get_many_into and ChunkStore::read_many_into |
| 3 | 1321f3c0 | test(54-03): the clamp, a retry into a new buffer, no stale bytes with Poison |

## Verification

- `cargo test -p storage-engine --test read_batch`: 10 passed. The tests are:
  - `contiguous_objects_of_one_pack_are_one_pread`
  - 4 writer tests
  - `the_clamp_splits_an_extent`
  - `a_retry_reads_into_a_new_buffer` (kind 0 and kind 1, Reader and Writer)
  - `poison_shows_no_stale_bytes` (50 rounds, Reader and Writer, `hits > 0`)
  - `a_batch_with_a_repeated_id`
  - `a_batch_over_two_packs_is_one_pread_per_pack`
- `cargo test -p storage-engine --test check_in_place --test writer_get --test mem_shared --test snapshot --test snapshot_store --test collect_snapshots --test big_objects --test dedup --test tiers`: all pass (big_objects 7 passed, 1 ignored as before).
- `cargo test -p storage-engine --lib`: 88 passed (incl. 2 new `fetch::tests`).
- `cargo test -p storage-engine` (whole crate): exit 0, 35 test binaries ok, no failure.
- `cargo test -p chunk-store --lib`: 57 passed (incl. `engine::tests::chunk_store_read_many_into_matches_read`); `--test file_tests --test front_parity`: 10, 54 passed.
- `cargo test -p slicefs --test store_v11_fixture`: 4 passed.
- `cargo test -p chunk-store` (whole crate): all pass. `cargo test -p slicefs --lib -- opener the_pools_line`: 8 passed. `cargo test -p slicefs-cli --test flusher_tests`: 28 passed. These are the tests that read the buffer counters and the pools line; this plan is the first that reads through `store.buffers`.
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0 after each task.
- `cargo clippy -p storage-engine -p chunk-store --all-targets`: no warning.
- Acceptance greps: in reader.rs, `pub fn get_many_into` 1, `check_into` 4, `buffers.take` 3, `vec![0; (end - first) as usize]` 0, `const LOOKS: usize = 8;` 1, `Error::LeaseLost` 3. In writer.rs, `pub fn get_many_into` 1 and `read_located_into` 2. In engine.rs, `pub fn read_many_into` 1. In read_batch.rs, `fn writer_reads_open_pack_objects_with_no_pread`, `fn poison_shows_no_stale_bytes`, `fn a_retry_reads_into_a_new_buffer` and `fn the_clamp_splits_an_extent` 1 each, and `POISON` 2.
- Tracer gate after Task 1: the verify commands passed on the committed tree before Task 2.
- Not run: coverage measurement and the full workspace suite (CI does that). No Linux FUSE run is needed: the FUSE read path (`read_root`) does not call the new functions yet (plans 54-04 and 54-05).

## TDD Gate Compliance

| Task | RED | GREEN | Semantic assessment of RED |
|---|---|---|---|
| 2 | f26aa4af | c7c43301 | The stubs (`Writer::get_many_into` gave a `Fetched` with no part; `read_many_into` had no guards or tag check) compiled. 3 writer tests failed on `assert_eq!(f.len(), n)` (left 0). `writer_reads_a_damaged_sealed_object_as_corrupt` failed on `unwrap_err` of an Ok value (no Corrupt). `chunk_store_read_many_into_matches_read` failed on `assert_eq!(f.len(), ids.len())` (0 vs 14). |
| 3 | none | (Tasks 1-2) | Task 3 changes only `tests/read_batch.rs`: it tests code that Tasks 1-2 built to these rules. At the first run 4 of the 5 new tests passed. `a_batch_over_two_packs_is_one_pread_per_pack` failed in its setup, not on an assertion: `Tuning { pack_bytes: 40 KiB }` gave `BadInput` at writer open. With `pack_objects: 5` it passed. The `tdd.md` case "Test doesn't fail in RED phase" says: the feature can exist already, investigate, and check that the test tests what you think. The investigation showed this: the Task 1-2 code was built for these rules. Each test asserts the bytes of every id and the read counts of the wrapper, so it cannot pass when the read path gives wrong bytes or extra reads. There is no RED commit. No test was weakened. |

The `gsd check tdd-red-evidence` classifier was not run, because it has no adapter for the Rust libtest output (as in 54-01 and 54-02). The RED evidence above comes from the real test output.

## Deviations from Plan

1. **Two-pack test uses `pack_objects`, not `pack_bytes`.** `Tuning { pack_bytes: 40 KiB }` is rejected at writer open (`an object of max_object 1048576 needs 1048678 bytes in a pack`). `pack_objects: 5` also bounds a pack (as `seal.rs` does) and gives 4 packs for 16 objects.
2. **The retry test changes one byte at a chosen pack offset, not "the first read of the extent".** The wrapper changes the byte at the middle of the stored range of a chosen object in the first read that covers it (one shot). This makes sure that the bad byte is inside an object of the batch for both kinds. The test also runs through `Writer::get_many_into`.
3. **`read_located` and `from_buffer` removed.** After Task 2 they had no caller (the plan allows the removal of `from_buffer`; `read_located` was kept as a wrapper in Task 1 while the writer still used it). `pack::check` stays for collect.rs.
4. **Branch check of the executor.** The worktree is on `feature/54-read-plan-r1`, not an `agent-*` branch. The orchestrator named this branch and forbids a branch switch, so only the protected-branch check was applied (as in 54-01 and 54-02).
5. **No STATE.md / ROADMAP.md / REQUIREMENTS.md update.** The orchestrator does these updates. READ-01 to READ-03 are only done for the engine (plans 54-04 to 54-06 complete them).

## Notes

- Peak memory of the Vec wrappers: `get_many` now holds all extent and decode buffers of a batch until `into_vecs` returns. Before, it held one extent buffer at a time. The callers bound their batches by bytes (`build.rs` `read_pages` with `READ`, the batches of `metadata/src/scrub_walk.rs`), so the peak is at most about 2x the batch, and it stays bounded.
- If a pack goes away after some of its extents were read, their buffers stay in the `Fetched` with no part until it drops. This is rare and bounded by `LOOKS`.
- No test covers the branch for a stored slice past the bytes read (a short read). The plan does not ask for one.

## Threat model

- T-54-05 (tampering): mitigated. Each try reads into a new pooled buffer. Parts checked in an earlier try keep their own buffer. `a_retry_reads_into_a_new_buffer` asserts the right bytes of all 16 ids, exactly 2 reads, and a new buffer for the object of the second try.
- T-54-06 (disclosure): mitigated. A part covers only committed bytes (n bytes read, or raw bytes after a passed check). A stored slice past the n bytes read is not checked as good. `poison_shows_no_stale_bytes` passes over a Poison pool with reuse.
- T-54-07 (memory): mitigated. Extents are clamped by `limit` (`the_clamp_splits_an_extent`). The decode buffer is sized by the raw sizes of the round. A batch holds only its extents and its decode buffers.
- T-54-SC: no new dependency.

## Known Stubs

None. The RED stubs of Task 2 were replaced in the GREEN commit.

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/fetch.rs, crates/storage-engine/tests/read_batch.rs
- FOUND commits: 0c547522, f26aa4af, c7c43301, 1321f3c0 (all ancestors of HEAD)
