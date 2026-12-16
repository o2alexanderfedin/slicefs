---
phase: 55-decoded-chunk-slot-and-cold-read-measurement
plan: 01
subsystem: storage-engine
tags: [READ-04, slots, buffers, pools, di]
status: complete
requires:
  - storage_engine::Buffers (54-01)
  - storage_engine::Fetched (54-03)
provides:
  - storage_engine::Slots, SlotOwner, SharedChunk, SlotStats, DEFAULT_SLOT_BYTES
  - Buffers::slots, Buffers::with_slot_bytes
  - Fetched::into_parts
affects: [55-02, 55-03]
tech-stack:
  added: []
  patterns: [service entry inside the composition-root Buffers, one leaf table lock with drops after unlock, LRU by a use tick under one byte cap]
key-files:
  created:
    - crates/storage-engine/src/slots.rs
  modified:
    - crates/storage-engine/src/buffers.rs
    - crates/storage-engine/src/fetch.rs
    - crates/storage-engine/src/lib.rs
decisions:
  - "The slot table is HashMap<u64 owner id, Entry>; the entries, their byte sum and the use tick are under one Mutex, so stats() reads held and held_bytes in one step and the cap check and insert are one step"
  - "Buffers::none() builds Slots::none() directly (it does not go through Buffers::new), so pools = false also turns the slot off"
  - "held_bytes is the filled length of the whole shared buffer (as the plan says); PooledBuf shows no capacity, so a class buffer with a small fill counts less than it holds"
metrics:
  duration: 8 min
  completed: 2026-12-16
actuals:
  tokens: 7300
  tasks: 2
  commits: 3
plan_head_before: 9deb6af5bca62a22864ac2b64a3047b373cf7932
plan_head_after: d8f8c3bd30e40dc809ae5b6d77a020f6bae51c15
---

# Phase 55 Plan 01: Slots service in Buffers Summary

This plan adds a byte-capped decoded-chunk slot service to `Buffers`. Each reader is a `SlotOwner` that keeps at most one checked chunk. The chunk is a `SharedChunk`, a range over an `Arc<PooledBuf>`. All owners share one cap of `DEFAULT_SLOT_BYTES` (64 MiB) with LRU eviction. `Buffers::none()` (the key `pools = false`) gives `Slots::none()`, which keeps nothing. `Fetched::into_parts` gives the buffers and the parts by value, for plan 55-02. No read path uses the slot yet.

## What was built

- `crates/storage-engine/src/slots.rs` (new)
  - `SharedChunk::{new, bytes, len, is_empty, buf, range, held_bytes}`, `Deref`. `new` asserts that the range lies inside the filled bytes, so a reused buffer shows no stale byte. `Debug` prints the range and the held bytes only.
  - `Slots::{new, none, owner, stats, cap_bytes}`. The table is keyed by owner id only, and no lookup by chunk id exists.
  - `SlotOwner::{get, put, clear}`, and `Drop` calls `clear`. `put` removes the owner's old entry first. It keeps nothing when the cap is 0 or the chunk is larger than the cap. Otherwise it evicts the entries with the smallest tick (always of other owners) until the new chunk fits. Removed chunks drop after the lock is released.
  - `SlotStats` Display: `hits={} misses={} kept={} evicted={} held={} held_bytes={}` (the positional form of the plan).
  - `DEFAULT_SLOT_BYTES = 64 << 20`, with the 4 x 16 MiB derivation in its doc comment.
- `buffers.rs`: a `slots: Arc<Slots>` field. `new` and `pooled` use 64 MiB, `with_slot_bytes(pool, n)` sets the cap, `none()` uses `Slots::none()`. There is a `slots()` accessor, and `Debug` now prints `Buffers { stats: .., slots: .. }`.
- `fetch.rs`: `Fetched::into_parts(self) -> (Vec<PooledBuf>, Vec<(usize, Range<usize>)>)`.
- `lib.rs`: `mod slots;` and `pub use slots::{SharedChunk, SlotOwner, SlotStats, Slots, DEFAULT_SLOT_BYTES};`.

Phase 54 names matched the plan facts. `Fetched` is in `fetch.rs`, as the plan says.

## Tests

- slots: `a_put_chunk_is_a_hit_for_its_owner_only`, `none_keeps_nothing`, `a_put_replaces_the_entry_of_its_owner`, `the_cap_evicts_the_least_recently_used_owner_first`, `a_chunk_larger_than_the_cap_is_not_kept`, `drop_and_clear_free_the_entry`, `the_stats_display`, `shared_chunk_shows_only_its_range`, `a_range_past_the_filled_bytes_panics` (should_panic), `many_owners_on_threads_stay_under_the_cap` (8 threads x 4 owners x 500 rounds, xorshift sizes, no sleep, about 0.6 s).
- buffers: `pooled_buffers_have_slots_of_64_mib`, `no_buffers_have_no_slot`, `with_slot_bytes_sets_the_cap`, and the updated Debug assertion of `pooled_buffers_start_empty_with_a_cap_of_2_mib`.
- fetch: `into_parts_gives_the_buffers_and_parts`.
- `cargo test -p storage-engine --lib -- slots fetch buffers`: 21 passed. `--test read_batch --test check_in_place`: 2 + 12 passed. `cargo build -p metadata` and `cargo check --workspace --all-targets` pass. Clippy on storage-engine shows no warning.
- Gates: `storage-inventory.sh --self-test` 0, `--gate` 0, `time-inventory.sh --gate` 0, `fault-ledger.sh --strict` gives `LEDGER ok rows=22 kept=20 retired=2 pending=0`.

## TDD Gate Compliance (Task 2)

- RED (d54841b7): the tests plus a stub `into_parts` that returns empty vectors. The target `fetch::tests::into_parts_gives_the_buffers_and_parts` failed on its assertion (`left: []`, `right: [[104, ...], [97, 98, 99]]`, exit 101). No other test failed. The RED classifier has no adapter for the cargo test (libtest) output, so it was not run. This is a semantic assessment only: the target ran and failed for the planned reason, which is that the method gave no buffers.
- The slot behavior tests passed at once against the Task 1 code (Task 1 is the tracer that built the behavior). Thus they are regression tests, not a RED for new code.
- GREEN (d8f8c3bd): `into_parts` returns `(self.bufs, self.parts)`. All tests pass. No REFACTOR was needed.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Wrong get count in my own thread test**
- **Found during:** Task 2, the first RED run
- **Issue:** `many_owners_on_threads_stay_under_the_cap` expected `hits + misses == 8 x 500`. The test skips a get while the picked owner has no put yet, so the run gave 3988.
- **Fix:** each thread returns the count of gets it made, and the test asserts `hits + misses == gets`. The test is not looser: the count is now exact.
- **Commit:** d54841b7

**2. [Rule 2 - Safety doc] Warning on whole-buffer accessors**
- `SharedChunk::buf()` and `Fetched::into_parts()` give the whole buffer. An extent buffer also holds unchecked bytes of other files (54-REVIEW, the `bufs()` finding). Both doc comments carry the same warning as `Fetched::bufs`: slice only the range or part. They stay `pub` and are not `doc(hidden)`, because plans 55-02 and 55-03 use them by these names.

**3. Test split**
- The plan's `shared_chunk_shows_only_its_range` has a should_panic part. A test can check only one panic, so that part is a separate test, `a_range_past_the_filled_bytes_panics`.
- In `a_chunk_larger_than_the_cap_is_not_kept`, the owner first puts a small chunk to show that the old entry goes too. So `kept` is 1 (the small chunk), and the large put adds nothing.

### Process notes

- I committed on `feature/55-chunk-slot` as instructed, and did not create or switch a branch. The agent-branch allow-list of the executor protocol (`agent-*`/`worktree-agent-*`) does not match this name. The detached-HEAD and protected-branch checks passed.
- No roadmap, state or requirements update was run, as instructed.

## Known Limits

- `held_bytes` counts the filled length of the shared buffer, not its capacity. A class buffer is at least 192 KiB, so a small chunk counts less than it holds. The count of owners bounds this (the readers map of slicefs holds at most 64 entries). The SharedChunk doc comment says so.

## Known Stubs

None. The slot is not used by a read path yet. This is the scope of the plan: plan 55-02 wires it into chunk-store, and 55-03 into slicefs.

## Threat Flags

None. The T-55-01, T-55-02 and T-55-03 mitigations are in place, and their tests pass.

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/slots.rs
- FOUND: 07b7d954, d54841b7, d8f8c3bd (ancestors of HEAD)
