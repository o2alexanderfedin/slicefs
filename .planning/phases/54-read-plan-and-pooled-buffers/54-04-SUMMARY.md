---
phase: 54-read-plan-and-pooled-buffers
plan: 04
subsystem: chunk-store
tags: [READ-01, READ-02, READ-03, leaf-cursor, read-into, pooled-reply, read-counters]
status: complete
requires:
  - phase: 54-01
    provides: Store.buffers (Buffers, PooledBuf, Poison, POISON, ByteClasses)
  - phase: 54-03
    provides: storage_engine::Fetched, ChunkStore::read_many_into
provides:
  - chunk_store::ReadOut (len, is_empty, segments, io_slices, to_vec, from_vec, Debug, Send)
  - chunk_store::read_out::MAX_SEGMENTS = 64
  - FileReader::read_into(store, offset, size) -> Result<ReadOut>
  - FileReader::fork() -> FileReader
  - FileReader::read as read_into in windows of at most 1 MiB
  - ChunkStore::read_counters (doc hidden) -> chunk_store::engine::ReadCounts
  - crates/chunk-store/tests/read_plan.rs
affects: [54-05, 54-06, 54-07]
actuals:
  tokens: 12200
  tasks: 3
  commits: 7
plan_head_before: ecb83505ed651c9cba2380d5be9fb0b8fadec857
plan_head_after: c8816246
tech-stack:
  added: []
  patterns: [one READ = one cursor walk + one batched fetch, reply as slices of pooled buffers, segment cap with copy of the rest]
key-files:
  created:
    - crates/chunk-store/src/read_out.rs
    - crates/chunk-store/tests/read_plan.rs
  modified:
    - crates/chunk-store/src/file.rs
    - crates/chunk-store/src/engine.rs
    - crates/chunk-store/src/lib.rs
key-decisions:
  - "read_into first makes a list of pieces (zero, slot, fetched part), then fetches once, then ReadOut::assemble decides the copies (segment cap) and takes the own buffer with the exact size of the own bytes"
  - "The slot serves a chunk only when its id and its length match the manifest entry; else the chunk is fetched and the length check gives Corrupt"
  - "The extent limit is the bytes of the READ (end - offset) plus one max chunk, not the asked size, so a READ at the end of a file asks for no more"
  - "node_loads counts cache misses of FileReader::node only; the root load of open is not counted"
  - "read_out is a pub module (chunk_store::read_out::MAX_SEGMENTS) and ReadOut is also re-exported at the crate root"
requirements-completed: []
metrics:
  duration: 16 min
  completed: 2026-12-15
---

# Phase 54 Plan 04: Leaf cursor, read_into and a pooled ReadOut Summary

One file READ is now one walk of a leaf cursor and one `ChunkStore::read_many_into` call, and the reply is a `ReadOut`: slices of the pooled extent and decode buffers of the batch, plus one own pooled buffer for zero chunks, slot bytes and bytes past the 64-segment cap. A counting backend proves at most 2 data preads per pack per 128 KiB READ on both fronts.

## What was built

- `crates/chunk-store/src/read_out.rs`:
  - `ReadOut` owns the `Fetched` of the READ, an own buffer (pooled, or a `Vec` for `from_vec`) and the segments (buffer, byte range) in byte order.
  - `pub(crate) assemble(pieces, zero, slot, fetched, buffers)`: pass 1 decides which pieces are copied. From the fetched piece that would start segment 64, all pieces are copied. Pass 2 takes one buffer of exactly the own bytes and fills it. A segment merges with the one before it when both are in the same buffer and touch.
  - `Debug` shows only sizes (`ReadOut { len, segments, own }`). A compile-time check asserts `Send`. There are 4 unit tests (from_vec, Debug, own pieces in one pooled segment, many own pieces in one segment). The cap itself is tested by `many_tiny_chunks_stay_under_the_segment_cap`.
- `crates/chunk-store/src/file.rs`:
  - `FileReader` has a cursor `path: Vec<(Arc<Node>, u64)>` and a `loads` counter.
  - `seek(pos)` climbs while `pos` is outside the node, then descends through the node cache with the old length and level checks (same Corrupt text).
  - `read_into` walks the leaf entries and skips zero-length entries. A zero chunk becomes a `Zero` piece (no fetch, no hash). A chunk whose id and length match the slot becomes a `Slot` piece. Every other chunk goes into one id list.
  - When the id list is not empty, `read_into` makes one `read_many_into(ids, (end - offset) + profile.max())` call, then checks each part length ("chunk {id:?}: {n} bytes, manifest says {len}").
  - When the READ ends inside a fetched chunk, that whole chunk is copied into the slot. The slot `Vec` is used again.
  - Each READ adds its counts to the store: reads, and preads, extent bytes and decoded bytes from `Fetched`, `own_len`, slot bytes and node loads.
  - `read` is `read_into` in windows of `READ_WINDOW = 1 MiB`. The old per-chunk loop with `store.read(&id)` is removed.
  - `fork()` clones the root, the key, the node cache and the cursor path (`Arc` clones) and starts with an empty slot.
- `crates/chunk-store/src/engine.rs`: `ReadCounts { reads, preads, extent_bytes, decoded_bytes, copied_bytes, slot_bytes, node_loads }` (`Copy`, `Default`, `Debug`, `PartialEq`), private `ReadCounters([AtomicU64; 7])` (one relaxed add per field per READ), the `#[doc(hidden)] pub fn read_counters`, and `pub(crate) fn note_read`.

## Step 0: the Phase 52 read hook

The hook is `SliceFsFilesystem::test_set_read_bytes_hook` in `crates/slicefs/src/filesystem.rs` (about line 1646, also set on the follow view). It runs on the Ok bytes of `read_root`. This plan changes only `crates/chunk-store`, and `read_root` and `read_reply` do not change, so the hook stays where it is. Plan 54-05 moves the hook onto the `ReadOut` path. The fixture check passes on the new `FileReader::read`: `cargo test -p slicefs --test store_v11_fixture`, 4 passed.

## READ COUNTERS (for plan 54-07)

`cargo test -p chunk-store --test read_plan -- --nocapture`: a cold read-only front on MemShared reads each 4 MiB file with 128 KiB READs (default 4/8/32 KiB profile):

```
READ COUNTERS noise per MiB: preads=8 extent_bytes=1050323 decoded_bytes=0 copied_bytes=41381 slot_bytes=103059
READ COUNTERS text per MiB: preads=8 extent_bytes=530650 decoded_bytes=1048576 copied_bytes=58116 slot_bytes=90857
```

That is 1 pread per READ. For noise, the extent bytes are close to the file bytes, with no decode. The copies are the slot copy of the edge chunk (about 100 KiB per MiB) and the copy of its bytes from the slot into the next reply (about 40 KiB per MiB). For text, the file bytes are decoded once.

## Commits

| Task | Commit | Message |
|---|---|---|
| 1 (tracer) | c1828cf7 | feat(54-04): one READ is one cursor walk and one batched fetch into a ReadOut |
| 2 RED | 079a34f2 | test(54-04): add failing tests for preads per pack and the copy counters of a READ |
| 2 GREEN | c279c236 | feat(54-04): read counters of a READ: preads, extent, decoded and copied bytes |
| 3 RED | d8ab9889 | test(54-04): add failing tests for fork, stale bytes, changed bytes and odd trees |
| 3 GREEN | e1847992 | feat(54-04): FileReader::fork shares the cursor path and the node cache |
| - | d444bd4d | docs(54-04): complete leaf cursor, read_into and pooled ReadOut plan |
| follow-up | c8816246 | test(54-04): the slot needs the length of the entry; no scratch dirs left |

## Verification

- `cargo test -p chunk-store --test read_plan -- --nocapture`: 10 passed, and it prints the two `READ COUNTERS` lines. The tests are:
  - `read_into_gives_the_bytes_of_the_file`
  - `at_most_two_preads_per_pack_per_read`
  - `read_counters_bound_the_copies`
  - `fork_keeps_the_nodes_warm`
  - `poison_shows_no_stale_bytes_in_replies`
  - `one_changed_byte_fails_read_into`
  - `many_tiny_chunks_stay_under_the_segment_cap`
  - `a_repeated_chunk_id_reads_twice`
  - `chunks_of_16_mib_read_in_128_kib_reads`
  - `the_slot_needs_the_length_of_the_entry` (follow-up c8816246)
- `cargo test -p chunk-store` (whole crate): all pass. Results: lib 61, file_tests 10 (`zero_chunks_need_no_read_of_the_store` unchanged), file_writers_memory 1, front_bounded_memory 2 (1 ignored, long), front_faults 8, front_parity 54, profile_tests 9, put_kind_tests 7, read_plan 9 (10 after the follow-up).
- `cargo test -p slicefs --test store_v11_fixture`: 4 passed, after Task 1 and again at the end.
- `cargo test -p slicefs --lib content`: 15 passed.
- `cargo test -p slicefs-cli --test rehash_tests --test follow_tests`: 17 and 48 passed (these tests read through `FileReader::read`).
- `cargo clippy -p chunk-store --all-targets`: no warning at the end. The Task 1 commit had one dead-code warning (`own_len`), which Task 2 uses.
- `scripts/time-inventory.sh --gate`, `scripts/storage-inventory.sh --gate`, `scripts/fault-ledger.sh --strict`: exit 0.
- Acceptance greps: `pub fn read_into` 1, `read_many_into` in file.rs 2, `store.read(&id)` 0, `manifest says` 1, `pub fn read_counters` 1, `pub fn fork` 1, and each named test fn 1. `pub fn` in `storage/src/mem_shared.rs` is 25 before and after.
- Tracer gate after Task 1: the verify commands (read_plan, file_tests, profile_tests, `--lib`, store_v11_fixture) passed on the committed tree before Task 2.
- Not run: coverage measurement, the full workspace suite and Linux FUSE in Docker. The FUSE read path (`read_root`) does not call `read_into` yet (plan 54-05).

## TDD Gate Compliance

| Task | RED | GREEN | Semantic assessment of RED |
|---|---|---|---|
| 2 | 079a34f2 | c279c236 | The stub `read_counters` returned zeros. `at_most_two_preads_per_pack_per_read` passed its pread bound (Task 1 had built the batched read) and then failed on `assert_eq!(d.reads, 1)` (left 0). `read_counters_bound_the_copies` failed on `assert_eq!(d.reads, 1)` too. |
| 3 | d8ab9889 | e1847992 | The stub `fork` had no path and no nodes. `fork_keeps_the_nodes_warm` failed on "the fork has the nodes of the reader" (node_loads above 0). The other 5 new tests passed at RED. They test `read_into` from Task 1 (Poison, changed byte, tiny chunks, repeated id, 16 MiB chunks), and Task 3 adds only `fork`. `many_tiny_chunks_stay_under_the_segment_cap` first failed on its setup (`push_chunk` of the zero chunk id gives `Missing`, because the zero chunk is never stored). The setup now uses `write_zeros`, and the test asserts the 4 zero entries. |

The `gsd check tdd-red-evidence` classifier was not run, because it has no adapter for the Rust libtest output (as in 54-01 to 54-03). The RED evidence above comes from the real test output.

## Deviations from Plan

1. **[Rule 1 - Bug] The slot also checks the length.** The old reader served a chunk from the slot when only the id matched. A crafted tree that lists one id with two lengths could then slice past the slot bytes and panic. Now the slot is used only when the id and the length both match. Otherwise the chunk is fetched, and the length check gives Corrupt. (Task 1, c1828cf7; test `the_slot_needs_the_length_of_the_entry` in c8816246.)
2. **The test seeds were chosen to give leaf edges.** With 4 MiB files, a node cut (1 in 512 after 64 entries) is not sure. Noise seed 10 and text seed 9 each give two leaf edges. The test computes the edges with the cut rule of the writer and asserts that there is at least one, so a READ crosses a leaf edge.
3. **The zero chunks of the tiny-chunk test use `write_zeros`, not `push_chunk`.** `push_chunk` of the zero id fails with `Missing`, because the zero chunk is not stored.
4. **The segment-cap test permutes the push order** (chunk `k * 7 mod 2000`). Tiny chunks in put order lie next to each other in a pack and would merge into few segments. The permuted order makes the cap cut the READ, and the test asserts `segments() >= MAX_SEGMENTS - 1`.
5. **Branch check of the executor.** The worktree is on `feature/54-read-plan-r1`, not an `agent-*` branch. The orchestrator named this branch and forbids a branch switch, so only the protected-branch check was applied (as in 54-01 to 54-03).
6. **No STATE.md / ROADMAP.md / REQUIREMENTS.md update.** The orchestrator does these updates.

## Notes

- Memory of one READ: the extents of the batch (each at most the READ bytes plus one max chunk), the decode buffer, the own buffer (exact size of the own bytes, at most the READ), and the slot (one chunk). `read` holds one window of 1 MiB at a time, plus its output `Vec` (the caller asks for that size). A direct `read_into` with a very large `size` makes one large batch, so the caller must bound `size`. The doc comment says this, and 54-05 uses 128 KiB.
- When the cap cuts a READ, the own buffer is the exact size from pass 1, so it does not grow.
- The pread test counts each read that overlaps a data range of a pack, so a table read that overlaps one also counts against the bound of 2.

## Threat model

- T-54-08 (tampering, DoS of the cursor): mitigated. `seek` keeps the length and level checks of each child, with the same Corrupt text. Each descent lowers the level, so a crafted tree cannot loop. Zero-length entries are skipped. The slot needs the same length.
- T-54-09 (disclosure): mitigated. Segments cover only `Fetched` parts (checked bytes) and bytes written into the own buffer. `poison_shows_no_stale_bytes_in_replies`: 200 interleaved unaligned READs of two files, some at end of file, over a Poison pool with `hits > 0`.
- T-54-10 (memory): mitigated. The extent clamp is the READ bytes plus one chunk, the own buffer is at most the READ, the slot is one chunk, and `read` uses 1 MiB windows. `chunks_of_16_mib_read_in_128_kib_reads` asserts `held_bytes <= DEFAULT_BUFFER_BYTES`. `front_bounded_memory` and `file_writers_memory` pass.
- T-54-SC: no new dependency.

## Known Stubs

None. The RED stubs (`read_counters` returning zeros, `fork` with no path) were replaced in the GREEN commits.

## Self-Check: PASSED

- FOUND: crates/chunk-store/src/read_out.rs, crates/chunk-store/tests/read_plan.rs
- FOUND commits: c1828cf7, 079a34f2, c279c236, d8ab9889, e1847992, d444bd4d, c8816246 (all ancestors of HEAD)
