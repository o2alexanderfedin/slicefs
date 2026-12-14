---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 04
subsystem: storage-engine
status: complete
tags: [snapshot, format, extsort, streaming-hash, bounded-ram]
requires: []
provides:
  - storage_engine::snapshot (SnapshotBuilder, SnapshotReader, Spool, Origin, SnapshotCfg, NodeIds)
  - object_core::hash::ObjectHasher::stream, StreamDigest, Blake3Stream
  - storage_engine::Loc public (no feature gate)
affects: [48-11, 48-12, 48-13, 48-16]
tech-stack:
  added: []
  patterns: [external sort of fixed records, spool file hashed while written, page index with short hashes, two-level index above a page count]
key-files:
  created:
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/tests/snapshot.rs
  modified:
    - crates/object-core/src/hash.rs
    - crates/storage-engine/src/lib.rs
    - crates/chunk-store/src/hash_tests.rs
    - crates/slicefs/src/header.rs
    - scripts/storage-inventory.sh
decisions:
  - "Snapshot object magic is slfssnap (8 bytes), not the pack magic"
  - "Every page and index page has a 16-byte short hash (BLAKE3) in its parent index entry; the tail hash covers head, roots and tail"
  - "The pack dictionary is paged like the other parts (41-byte entries, index by ordinal)"
  - "ObjectHasher::stream is a required trait method (no buffering default)"
  - "Reader caps the roots at MAX_ROOTS = 32 MiB; page size 256 B to 16 MiB"
metrics:
  duration: "16 min from the first to the last commit (12:16 to 12:32 local); reading and design before that not measured"
  completed: 2026-12-11
actuals:
  tokens: 18490    # chars/4 of git diff plan_head_before..plan_head_after
  tasks: 2
  commits: 4
plan_head_before: 34a0698e9f52e038dc4d540807e2a307996080e2
plan_head_after: 9a4ad843eb3de02ce90e129b97aa5c14196cfbbb
---

# Phase 48 Plan 04: Snapshot metadata object Summary

The snapshot metadata object as one byte stream (head, node pages, location pages, pack dictionary pages, page indexes with an optional second level, roots, fixed tail with origin). A builder writes it from unordered input through external sorts to a spool file, with the key (store hash of all bytes) computed while writing. A reader reads it by ranges and checks every range, size and page hash.

PR: #505 (`feature/48-04-snapshot-object` into `develop`), head 9a4ad843. Optional crash run: 48870544047 (dispatched, not awaited).

## Commits

| Hash | Message |
|------|---------|
| 242a9b97 | test(48-04): add the failing tracer test of the snapshot object (RED) |
| 560f9195 | feat(48-04): the snapshot metadata object, builder and ranged reader (GREEN) |
| d0d9945c | test(48-04): snapshot object RAM, two-level index, corrupt input, diff |
| 9a4ad843 | style(48-04): a reason on the clippy allow of the node id cursor |

## Public names and signatures (for 48-11, 48-12, 48-13)

`object_core::hash`:
- `trait ObjectHasher { ...; fn stream(&self) -> Box<dyn StreamDigest>; }` (required)
- `trait StreamDigest: Send { fn update(&mut self, data: &[u8]); fn finish(self: Box<Self>) -> ObjectId; }`
- `pub struct Blake3Stream` with `new(tag: u8)`, `keyed(tag: u8, key: &[u8; 32])`

`storage_engine::Loc` (re-export of `pack::Loc`, now always public). In the snapshot: ignored `pack` on input; on output `pack` = dictionary index.

`storage_engine::snapshot`:
- consts: `FORMAT = 11`, `HEAD = 64`, `TAIL = 164`, `INDEX_ENTRY = 65`, `MIN_PAGE = 256`, `MAX_PAGE = 16 MiB`, `MAX_ROOTS = 32 MiB`, `PAGE_BYTES = 256 KiB`, `TOP_AFTER = 64_000`
- `pub struct Origin { pub writer: WriterId, pub num: u64 }`
- `pub struct SnapshotCfg { page_bytes: usize, top_after: u64, sort_bytes: usize, fan_in: usize, zstd_level: i32 }` + `Default`
- `SnapshotBuilder::new(dir: &Path, hasher: &'static dyn ObjectHasher, cfg: SnapshotCfg, origin: Origin) -> Result<Self>`
- `SnapshotBuilder::add_node(&mut self, id: ObjectId, kind: u8, bytes: &[u8]) -> Result<()>` (BadInput if 38 + len > page_bytes, or id of another hash)
- `SnapshotBuilder::add_location(&mut self, id: ObjectId, pack_key: ObjectId, pack_len: u64, loc: Loc) -> Result<()>` (BadInput if `loc.end() > pack_len`; at finish, BadInput if one pack key has two lengths)
- `SnapshotBuilder::peak_bytes(&self) -> usize`; `finish(self) -> Result<Spool>`
- `Spool { pub key: ObjectId, pub len: u64, pub peak_bytes: usize }`, `path(&self) -> &Path`, `read_at(&self, off: u64, buf: &mut [u8]) -> Result<()>`; the file and its folder go on drop
- `SnapshotReader::<R: Fn(u64, &mut [u8]) -> Result<()>>::open(read: R, len: u64, hasher: &'static dyn ObjectHasher) -> Result<Self>`
- reader: `node(&id) -> Result<Option<(u8, Vec<u8>)>>`, `location(&id) -> Result<Option<(ObjectId, u64, Loc)>>`, `pack(index: u32) -> Result<(ObjectId, u64)>`, `packs(f(u32, &ObjectId, u64))`, `each_location(f(&ObjectId, &Loc))`, `each_node_id(f(&ObjectId))`, `node_ids() -> NodeIds` (cursor, `next() -> Result<Option<ObjectId>>`), `origin()`, `node_count()`, `location_count()`, `pack_count()`, `root_bytes()`, `peak_bytes()`

Repeated ids: one of the records is kept, the first in the byte order of the sort record (the scratch offset and the pack index are little-endian, so this is not "first add" or "lowest pack index" in general). Callers should not give one id two different values.

## Byte layout as built (for 48-16 / store-format.md)

All integers little-endian. Short hash = first 16 bytes of BLAKE3.

| Part | Offset rule | Size |
|------|-------------|------|
| head | 0 | 64 B: magic `slfssnap` 8, format u32, hash tag u8, 3 zero, page size u32, 44 zero |
| node pages | from 64, in id order | each page at most page size raw; entry = id 33, kind u8, len u32, bytes |
| node index pages | right after the node pages, only when node pages > top limit | `page size / 65` index entries per page, not compressed |
| loc pages | next | entry 50 B: id 33, pack index u32, off u32, stored u32, raw u32, kind u8; `page size / 50` per page |
| loc index pages | next, two-level only | as above |
| dict pages | next | entry 41 B: pack key 33, pack len u64; `page size / 41` per page; index = place in key order |
| dict index pages | next, two-level only | as above |
| roots | node root, loc root, dict root, contiguous, ending at len - 164 | 65 B entries: first id 33, off u64, stored u32, raw u32, short hash 16; one-level root = all page entries, two-level root = one entry per index page |
| tail | len - 164 | per part (x3, 33 B): entries u64, pages u64, root off u64, root len u64, levels u8; writer id 16 (u128); number u64; page size u32; hash tag u8; format u32; object len u64; short hash 16 of head + roots + tail[..140]; magic 8 |

A data page is stored as one zstd frame when that is shorter (stored < raw), else raw (stored == raw). Object key = store hash of all bytes.

## RAM peaks

Builder model (`Spool::peak_bytes`), config `sort_bytes = 64 KiB`, `fan_in = 8`, default page 256 KiB:
- 20,000 nodes + 20,000 locations: 1,377,244 bytes
- 200,000 nodes + 200,000 locations: 1,377,244 bytes
- ratio 1.000 (margin `INDEX_RAM_MARGIN` = 1.25)

Reader: roots + at most one index page + one page (stored + raw); asserted `peak <= root_bytes + 3 * 512` at page size 512.

## Tests

```
cargo test -p storage-engine --test snapshot
test two_snapshots_differ_only_in_changed_ids ... ok
test a_small_snapshot_reads_back_by_id ... ok
test corrupt_bytes_give_corrupt ... ok
test a_two_level_index_reads_back ... ok
builder peak bytes: 1377244 at 20,000 nodes, 1377244 at 200,000 nodes, ratio 1.000, margin 1.25
test the_builder_ram_does_not_grow_with_the_nodes ... ok
test result: ok. 5 passed; 0 failed

cargo test -p object-core --lib hash: 4 passed, 1 ignored (new: a_stream_of_parts_gives_the_id_of_the_whole)
cargo test -p storage-engine: all binaries ok
cargo test -p object-core: 13 passed, 1 ignored
cargo test -p chunk-store --lib hash_tests: 3 passed
cargo test -p slicefs --lib a_tag_that_is_not_a_header_is_refused: 1 passed
scripts/safety/clippy.sh: CLIPPY result=ok, UNSAFE result=ok
scripts/storage-inventory.sh --self-test and --gate: exit 0
```

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] Two test hashers outside the plan files**
- **Found during:** Task 1
- **Issue:** `stream` is a required method of `ObjectHasher`; the test-only hashers `Unknown` (crates/chunk-store/src/hash_tests.rs) and `Odd` (crates/slicefs/src/header.rs) did not compile without it. A buffering default would hide an O(size) RAM path.
- **Fix:** each gets `stream()` via `Blake3Stream::new(self.tag())` (3 lines each). Neither file belongs to 48-01 or 48-02.
- **Commit:** 560f9195

**2. [Rule 3 - Blocking] storage-inventory rule**
- **Fix:** one `host-local` rule line for `crates/storage-engine/src/snapshot.rs` (spool and scratch files of the build), as the plan's execution rule 5 asks.
- **Commit:** 560f9195

**3. [Rule 2 - Correctness] Page hashes in index entries and a paged dictionary**
- The plan named only a short hash of the indexes and dictionary in the tail. A short hash of a many-GB index or dictionary cannot be checked without reading it whole, and a changed byte of a location page would give a wrong `Loc`. Each index entry carries the short hash of its page (65-byte entry), the tail hash covers head, roots and tail, and the dictionary is paged with its own index. A changed byte anywhere gives `Corrupt`.

**4. Index entry has a raw length** (needed to bound the zstd output before allocation and to tell a compressed page).

**5. Reads at open of a large object (deviation from the D-09 truth "one ranged read for the tail and the index")**
- An object of at most 64 KiB: one read for everything (asserted).
- A larger object: one read of the last 64 KiB (tail, often the roots), one read of the 64-byte head (the tail hash covers it), and one more read when the roots do not fit in the first 64 KiB. So 2 or 3 reads at open. Plan 48-11 or 48-12 can drop the head read by keeping the head in the commit record, or accept it.

## Notes for plans 48-11 to 48-13

- Scratch disk of a build: about two times the node bytes (the node byte scratch file and the spool), plus the sort runs (46 B per node, 87 + 50 B per location) and the index scratch (65 B per page). Scratch files other than the spool are removed at the end of `finish`; the spool goes when the `Spool` is dropped.
- `SnapshotReader` is `Send` if its read closure is, but not `Sync`: its peak counter is a `Cell`. Share it per thread, or wrap it.
- Page bytes changed in `corrupt_bytes_give_corrupt` are node pages only; location and dictionary pages use the same fetch check (a test gap, not a code gap).

## Known Stubs

None. Nothing calls the module yet (by plan: 48-11 writes the object).

## Threat Flags

None beyond the plan's threat model (T-48-05, T-48-06 mitigated and tested).

## TDD Gate Compliance

RED 242a9b97 (test fails to compile: no `snapshot` module), GREEN 560f9195, then Task 2 tests d0d9945c (passed on first run except a test-helper read limit fixed in the test).

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/snapshot.rs, crates/storage-engine/tests/snapshot.rs (in worktree and PR #505)
- FOUND commits: 242a9b97, 560f9195, d0d9945c, 9a4ad843 (ancestors of the PR head)
