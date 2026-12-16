---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 02
subsystem: chunk-store
tags: [READ-04, slots, read-path, buffers, pools]
status: complete
requires:
  - storage_engine::Slots, SlotOwner, SharedChunk (55-01)
  - storage_engine::Fetched::into_parts (55-01)
  - chunk_store::read_out::ReadOut, FileReader::read_into (54-04)
provides:
  - FileReader::{with_slot, slot, drop_slot}; fork shares the slot
  - ReadOut segments over shared pooled buffers (batch and slot)
  - ReadCounts::decodes (slot_bytes removed)
  - pools::PooledBuf::capacity; Slots counts buffer capacity
affects: [55-03, 55-06]
tech-stack:
  added: []
  patterns: [shared Arc<PooledBuf> segments, slot only for a chunk larger than the READ, cap counted by buffer capacity]
key-files:
  created:
    - crates/chunk-store/tests/read_slot.rs
  modified:
    - crates/pools/src/lib.rs
    - crates/storage-engine/src/slots.rs
    - crates/storage-engine/src/buffers.rs
    - crates/chunk-store/src/file.rs
    - crates/chunk-store/src/read_out.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/tests/read_plan.rs
    - Cargo.toml
decisions:
  - "The slot cap counts the capacity of a kept buffer (PooledBuf::capacity), not its filled bytes, so the memory of all slots stays at or below the cap (64 MiB), not about 2x it"
  - "With capacity counting, three kind 0 chunks of 16 MiB always fit under 64 MiB (an extent buffer has room for read_gap, 64 KiB, too); a fourth evicts the least recently used. The cap stays 64 MiB"
  - "A slot hit whose length differs from the manifest entry is Corrupt, the same message as the length check of a fetched part"
  - "ReadOut keeps a list of Arc<PooledBuf>: the batch buffers, then the slot buffers (one index per distinct buffer), so one reply can use two slot chunks if a fork changed the slot between them"
  - "pools is built with opt-level 3 in dev, as storage-engine is: a debug zero fill of a 16 MiB buffer cost about 70 ms per READ"
metrics:
  duration: 75 min
  completed: 2026-12-16
actuals:
  tokens: 16250
  tasks: 4
  commits: 4
plan_head_before: b6f5e9b9400b8cdd5793ff55a5c2a949950a4f91
plan_head_after: db2af013738a0b15056f593be58d85db0596d13a
---

# Phase 55 Plan 02: The slot in the chunk-store reader Summary

`FileReader` now keeps a chunk that is larger than the READ in a shared slot of the store buffers. The next READs inside that chunk are slices of the shared buffer: no fetch, no hash and no copy. A fork shares the slot. `Buffers::none()` keeps nothing. The slot cap counts the real memory (the buffer capacity) of each kept chunk.

## Commits

| Commit | Task | What |
|---|---|---|
| c532a71c | extra (orchestrator) | `PooledBuf::capacity`; `SharedChunk::held_bytes` is the capacity, so `held_bytes` and the cap check of `Slots` count real memory |
| 8c7a6388 | 1 (tracer) | the slot in `FileReader`, shared segments in `ReadOut`, `ReadCounts::decodes`, `read_plan.rs` updates, first `read_slot.rs` test |
| e8e8b938 | 2 | pools off, whole-file, small-chunk, fork and trust-policy tests; `pools` at opt-level 3 in dev |
| db2af013 | 3 | global cap, Poison and pools on/off tests |

## What was built

- **Extra task (cap honesty).** `pools::PooledBuf::capacity()` gives the capacity of the `Vec`. `SharedChunk::held_bytes()` returns it, and `SlotOwner::put` uses `held_bytes()` for the cap check and for the sum. So a chunk of 4 KiB in a 1152 KiB class buffer counts 1152 KiB. The new test `a_chunk_counts_the_capacity_of_its_buffer` shows this, and shows that a cap of one byte less than the capacity keeps nothing. The worst case of all slots is the cap (64 MiB). The `DEFAULT_SLOT_BYTES` doc comment now says that three 16 MiB kind 0 chunks always fit and a fourth one evicts (the extent buffer has room for `read_gap` too). A kind 1 chunk of 16 MiB holds exactly 16 MiB.
- **`file.rs`.** `FileReader` has `slot: Arc<SlotOwner>` from `store.buffers().slots().owner()` in place of `chunk: Option<(ObjectId, Vec<u8>)>` and `fills_slot`. New: `with_slot`, `slot`, `drop_slot`. `fork` clones the `Arc`. In `read_into`, only a chunk with `len > size` is looked up (one `get`). A hit is a `Piece::Slot` over the shared chunk. A hit with a wrong length is `Corrupt`. A miss goes into the batch. After the fetch and the length check, the counts are read from `Fetched`, the batch becomes a `Batch` (shared buffers), and the last fetched chunk with `len > size` goes into the slot as `SharedChunk` over its checked range (no copy).
- **`read_out.rs`.** `Batch::new(Fetched)` uses `into_parts` and keeps each buffer in an `Arc<PooledBuf>`. `ReadOut` keeps `shared: Vec<Arc<PooledBuf>>` (batch buffers, then the slot buffers, one index per distinct buffer). A slot piece is a slice of its buffer. Past `MAX_SEGMENTS`, slot pieces are copied into the own buffer. `ReadOut::fetched()` is gone. New unit tests: `slot_pieces_point_into_the_shared_buffer`, `slot_pieces_past_the_segment_cap_are_copied`.
- **`engine.rs`.** `ReadCounts::decodes` (ids sent to `read_many_into` by READs) replaces `slot_bytes`.

Name mapping: the Phase 54 names matched the plan facts (`ReadCounts`, `MAX_SEGMENTS`, `chunk`, `fills_slot`). There is no Phase 52 test-only read hook in the read path of chunk-store or storage-engine (`grep test_set_` finds only slicefs hooks), so nothing to keep there.

## Counts for plan 55-06

From `cargo test -p chunk-store --test read_slot -- --nocapture` (16 MiB chunks, 128 READs of 128 KiB in one chunk):

```
SLOT write noise: reads=128 decodes=1 hits=127 misses=1 kept=1 copied_bytes=0
SLOT write text: reads=128 decodes=1 hits=127 misses=1 kept=1 copied_bytes=0
SLOT read-only noise: reads=128 decodes=1 hits=127 misses=1 kept=1 copied_bytes=0
SLOT read-only text: reads=128 decodes=1 hits=127 misses=1 kept=1 copied_bytes=0
SLOT pools off noise: reads=128 decodes=128 hits=0 misses=128 kept=0 held_bytes=0
```

The `READ COUNTERS` line of `read_plan.rs` no longer has `slot_bytes=`.

## Tests

- `read_slot.rs` (9): `sequential_reads_in_one_big_chunk_decode_once` (also checks that the reply slice is at the address of the slot bytes), `pools_off_decodes_each_read`, `each_chunk_of_a_big_chunk_file_is_decoded_once`, `small_chunks_never_use_the_slot`, `a_fork_shares_the_slot` (also covers `with_slot` and the free by the last holder), `a_slot_hit_is_not_checked_again_but_a_fetch_is`, `the_slot_bytes_stay_under_the_global_cap`, `poison_shows_no_stale_bytes_through_the_slot`, `pools_off_and_pools_on_give_the_same_bytes`. All 9 pass. The cap, Poison and pools on/off tests also assert `kept > 0` and `hits > 0`, so they do not pass with a slot that keeps nothing.
- `cargo test -p chunk-store --test read_slot --test read_plan --test file_tests --test profile_tests`: 9 + 11 + 10 + 9 passed.
- `cargo test -p chunk-store --lib --test front_bounded_memory --test file_writers_memory --test front_parity --test front_faults`: 63, 1, 2 (1 ignored), 8, 54 passed.
- `cargo test -p slicefs --test store_v11_fixture`: 4 passed (format 11 fixture).
- `cargo test -p pools -p storage-engine --lib`: all pass (slots, buffers, fetch, capacity).
- `cargo test -p slicefs --lib -- read content pools`: 71 passed. `cargo test -p slicefs-cli --test multi_handle_posix --test flusher_tests`: 28 + 14 passed.
- `cargo clippy --workspace --all-targets`: compiles; no warning in a changed file (the warnings are in benchmarks, vendor/fuser and an untouched slicefs-cli test).
- Gates: `storage-inventory.sh --self-test` 0, `--gate` 0, `time-inventory.sh --gate` 0, `fault-ledger.sh --strict` `LEDGER ok rows=22 kept=20 retired=2 pending=0`.

## TDD Gate Compliance

Tasks 2 and 3 are `tdd="true"`, but they only add tests of the behavior that Task 1 (the tracer) built, as the plan orders. Their tests passed at the first run. This is no RED: the tests are regression tests for the Task 1 code. No `gsd_run check tdd-red-evidence` record exists, for the same reason as in 55-01 (no libtest adapter).

## Deviations from Plan

### Auto-fixed Issues

**1. [Orchestrator task] The slot cap counts the buffer capacity**
- The open item of 55-01. Added `PooledBuf::capacity` and used it in `SharedChunk::held_bytes`. Slot tests that asserted filled bytes now assert the capacity. `the_cap_evicts_the_least_recently_used_owner_first` sets its cap from the measured capacity (3 x 1152 KiB + 1). `a_put_replaces_the_entry_of_its_owner` has a cap of 2 MiB because its 300 KiB chunk is in a 1152 KiB buffer.
- Commit: c532a71c

**2. [Rule 1 - Bug] Two Phase 54 bounds assumed a slot for small chunks**
- **Found during:** Task 1
- **Issue:** `read_counters_bound_the_copies` asserted `extent_bytes <= READ + max`, and `interleaved_files_read_at_most_the_needed_chunks_plus_read_gap` asserted `READ + 1 x max + gap` for a sequential reader. Both assumed that the head chunk comes from the slot. The plan rule ([Slot] when) keeps no chunk that is not larger than the READ, so with the default 4/8/32 KiB profile a sequential 128 KiB READ fetches its head chunk again (one run gave 167252 > 163840).
- **Fix:** both bounds are now `READ + 2 x max` (plus `read_gap` in the interleaved test), the bound of a READ that fetches its head and tail chunks. `fork_keeps_the_nodes_warm` asserts `copied_bytes == 0` for the reader too.
- **Note for 55-06:** with the default profile, a sequential READ now preads and checks up to one more small chunk (at most 32 KiB) where Phase 54 copied it from the owned slot. The cold-read rows should show whether this costs anything.
- Commit: 8c7a6388

**3. [Rule 2 - Correctness] A slot hit with a wrong length is Corrupt**
- The old slot checked `b.len() == e.len`. The new hit rule returns `Corrupt("chunk ..: n bytes, manifest says len")` for a crafted manifest with the right id and a wrong length, so it never slices out of range.
- Commit: 8c7a6388

**4. [Rule 3 - Blocking] `pools` at opt-level 3 in dev**
- `pools_off_decodes_each_read` took 11 s. A `sample` showed the time in `Vec::extend_with` of `pools` (the zero fill of `PooledBuf::area` in a debug build) for each new 16 MiB buffer. `Cargo.toml` now builds `pools` with opt-level 3 in dev, as it does `storage-engine`. The test is not smaller; the read_slot file now runs in about 9 s (mostly the 1000 random READs, which hash about 8 GB in all).
- Commit: e8e8b938

**5. Test shapes**
- `poison_shows_no_stale_bytes_through_the_slot`: the two readers take turns in runs of five READs. With a strict alternation under a one-chunk cap, each put evicts the other reader, and the slot never gives a hit.
- `the_slot_bytes_stay_under_the_global_cap`: with four readers in a strict round robin and room for two chunks, every READ misses. So the test makes one more READ on the last reader to show a hit, then checks the drop of an evicted reader (no change) and of a held reader (frees its capacity).

### Process notes

- Commits are on `feature/55-chunk-slot` as instructed (not an `agent-*` branch); the detached-HEAD and protected-branch checks passed.
- No roadmap, state or requirements update was run, as instructed.
- `file_writers_memory` took 104 s inside the batch run and 14.6 s alone; the sample showed FastCDC and disk sync, not the read path.

## Known Stubs

None.

## Threat Flags

None. T-55-04 (fill only from checked parts after the length check, and the trust-policy test), T-55-06 (segments only over checked ranges, buffers return when the last `Arc` drops, the Poison test with EOF and chunk-edge reads) and T-55-07 (one entry per reader, the global cap by capacity, the cap test) are in place. T-55-05 (memory trusted at a hit) is accepted by the owner and the test records it.

## Self-Check: PASSED

- FOUND: crates/chunk-store/tests/read_slot.rs
- FOUND: c532a71c, 8c7a6388, e8e8b938, db2af013 (ancestors of HEAD)
