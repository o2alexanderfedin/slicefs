# Sharding: index shards, a parallel GC walk, and shards across nodes

Issue #230 asks where sharding helps SliceFS and where it does not. It names
3 items: shards of the chunk index by id prefix, a parallel walk of the GC
(garbage collection), and shards across nodes. This page gives a decision for each item, and the
numbers that the decision uses. Nothing was built and nothing was measured
again for this page. All numbers come from the pages that the links show.

## The numbers

### The index before and after the redesign of #227

[index-bench/BASELINE.md](../../benchmarks/index-bench/BASELINE.md) gives the
old index. [index-bench/RESULTS.md](../../benchmarks/index-bench/RESULTS.md)
compares the old index (commit `14847162`) with the new index (commit
`875df4a8`) on one machine. The old index kept the filter and the fences of
each run in RAM. The new index keeps them in its scratch file and reads them
through a page cache of at most `Tuning::index_cache` bytes (16 MiB by
default).

Heap peak of the index, from RESULTS.md runs 2 and 3:

| Ids | Cache budget | Old: heap peak | Old: bytes per id | New: heap peak | New: bytes per id |
|----:|-------------:|---------------:|------------------:|---------------:|------------------:|
| 1,000,000 | 16 MiB | 4,859,799 | 4.86 | 3,318,158 | 3.32 |
| 4,000,000 | 16 MiB | 10,159,075 | 2.54 | 7,597,650 | 1.90 |
| 1,000,000 | 1 MiB | - | - | 3,164,444 | 3.16 |
| 4,000,000 | 1 MiB | - | - | 3,170,508 | 0.79 |

- With a 16 MiB cache, the heap grows from 1,000,000 to 4,000,000 ids by
  1.43 bytes for each id (old code: 1.77 bytes). The compare step of the
  bench gives a model ratio of 2.151 and fails on `INDEX_RAM_MARGIN` (1.25).
  This is not a failure of the RAM bound. At these sizes the whole store fits
  in the cache, so the cache grows until it gets to its budget, and then it
  stops. The bound at 16 MiB comes from the model: the cache budget, plus the
  map in RAM (32,768 entries), plus the temporary buffers of a merge. It was
  not measured above 4,000,000 ids.
- With a 1 MiB cache, the store is larger than the cache. The heap stays
  flat: the heap ratio from 1,000,000 to 4,000,000 ids is 1.002.
- The CI test `crates/storage-engine/tests/index_memory.rs` measures the
  model peak at 20,000 and at 200,000 ids with a small cache. The ratio is
  1.002 (the old code gave 2.203). Its margin is `INDEX_RAM_MARGIN` (1.25).

Lookups at the sizes of the issue with a 16 MiB cache, from RESULTS.md run 2.
These numbers are from commit `875df4a8`, before PR #499. A cell has the ns
(nanoseconds) for each lookup and the scratch reads for each lookup:

| Kind | 1,000,000 ids, old | 1,000,000 ids, new | 4,000,000 ids, old | 4,000,000 ids, new |
|------|-------------------:|-------------------:|-------------------:|-------------------:|
| `hit_warm` | 5,368.9 (1.001) | 6,481.6 (0.999) | 5,888.6 (1.026) | 7,672.3 (1.023) |
| `hit_cold` | 5,328.6 (1.001) | 27,262.4 (6.209) | 5,772.3 (1.026) | 36,466.3 (8.071) |
| `miss_cold` | 589.2 (0.034) | 18,002.4 (4.090) | 763.0 (0.041) | 23,223.2 (5.132) |

- A warm lookup reads the same count of scratch pages as before (hit: about
  1, miss: about 0.03 to 0.04).
- At commit `875df4a8`, a warm miss took more than
  `INDEX_LOOKUP_MARGIN` (2.0) times the old time. Issue #496 records this. PR #499 (open,
  it fixes #496) changes the use order of the page cache to a linked list in
  a slab with a hash map. With PR #499, a warm miss takes 1.12 to 1.63 times
  the old time at 1,000,000 and 4,000,000 ids. This is below
  `INDEX_LOOKUP_MARGIN`. See PR #499 for the numbers of each run.
- A cold lookup (empty cache) reads the filter part of each run, and a hit
  also reads the fence pages and the block. It costs 5.116 and 6.317 times the old
  ns for a hit, and 30.552 and 30.437 times for a miss (at 1,000,000 and
  4,000,000 ids). No margin applies to cold lookups.

The owner values stay: `INDEX_RAM_MARGIN` 1.25 and `INDEX_LOOKUP_MARGIN` 2.0.

### The time of the GC

[gc-memory.md](gc-memory.md), section "After the fix (#207)", says: "The wall
time of `gc --full` at 1M files and 1 snapshot is 73 s." This is the wall time
of the whole full GC, not of the mark walk alone. Issue #230 says "with 4
snapshots", but the page gives 1 snapshot. This number is from the old
collector of the chunk store before the storage engine. It was not measured
again on the engine. The functions that #230 names (`metadata::gc` and
`partition_of`) are no longer in the tree. The mark walk is now in
`crates/storage-engine/src/collect.rs`.

### What still grows with the store

The index RAM has a budget, but some lists have one entry for each pack, not
for each object:

- A reader keeps the packs that it knows (`known.packs`) and the packs that it
  saw (`seen`).
- A round of the collector keeps the list of packs (`packs`) and a map from
  each pack to its place (`at`).
- A writer keeps the packs of its index (`packs`).

A pack holds at most 32 MiB or 16,384 objects (the `Tuning` defaults). With
objects of 8 KiB, that is one entry for about 4,000 objects. Thus these lists
grow much more slowly than the old index, but they do grow with the store.

## Facts that limit the choice

- The index is a scratch file. Each open makes it again from the pack tables.
  Thus index shards (item 1) do not change the store format, and they need no
  migration.
- A parallel walk (item 2) reads the same trees and the same packs. It does
  not change the store format.
- Only item 3 could change the store layout.
- #230 keeps the packs out of scope: packs get no shards by id, because the
  packs keep the write order of the files.

## The decisions

### Item 1: index shards by id prefix

Decision: no

Trigger: the cache budget cannot hold the filter parts of the largest run of a store that a user has, and cold lookups cost too much.

The redesign of #227 bounds the index RAM without shards: the map in RAM,
plus the cache budget of each index, plus a few fixed bytes for each run. The
CI test shows a ratio of 1.002 against a margin of 1.25, and the bench shows
a flat heap when the store is larger than the cache. Shards would add two
things that the index does not have: parallel merges (one shard at a time)
and parallel lookups in different shards. They would also add more files,
more open runs and more fixed bytes for each run. No user needs this now. If
the trigger occurs, measure the cold lookups of that store first.

### Item 2: parallel GC walk

Decision: later

Trigger: the time of a GC round becomes a problem for a user.

No user has this problem now. The only GC time is the 73 s above, from the
old collector with 1 snapshot. A walk with threads by key range needs no
format change, so it can be built when it is necessary. Before it is built,
measure the time of a round of the engine collector at 1M and 10M files,
with 1 and 4 snapshots.

### Item 3: shards across nodes

Decision: later

Trigger: multi-node work starts.

A sketch, not a design:

- Each node owns a range of ids, by the first bytes of the BLAKE3 digest.
- The index of a node holds the ids of its range and the place of each id. A
  place can be a pack on a different node. Thus the index shards follow the
  id ranges, not the packs.
- The packs stay in write order on the node that wrote them (no pack shards).
- A GC walk sends each id that it reaches to the node that owns the id. Each
  node keeps the mark of its range.
- A pack can be deleted only when all nodes that own its ids say that the
  ids are not live.
- Open question for the store layout: today each open makes the index again
  from all pack tables. Across nodes, no node reads all pack tables. Thus the
  index shards, or a map of the packs, must stay on disk. This is a change of
  the store layout.
