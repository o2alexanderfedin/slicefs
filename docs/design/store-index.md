# Store index (proposal, #709)

Status: this page is a proposal. It waits for the owner OK of Phase 57. No code reads or writes the objects that this page describes. The layout is a one-way decision: a new object type in format 11 stays readable for ever, and an old store cannot lose it. So the owner must choose the layout before any code is written.

Words used on this page:

- A **pack** is a file that holds stored chunks. Its **table** is a list at the end of the pack. The table says which object is at which place in the pack.
- A **writer** is the part of a process that adds packs and commits to a branch. A **lease** is the right of one writer to write one branch.
- **GC** is the collector (`slicefs gc`). It deletes packs that no ref uses.
- A **ref** is a branch, a tag or a pin.
- **Derived** means that the number comes from arithmetic on measured numbers or on constants of the code. It is not a measurement. The 1B rows are extrapolations.

## Why

Today a branch open reads the table of each pack. `Writer::open_marked` ends with `refresh`. `refresh` lists all packs and then reads one table for each pack, 16 at a time.

- A table read is 1 GET of the last 64 KiB of the pack. A second GET is necessary only when the pack has more than 1,423 entries.
- The #709 store has 5,037 objects. `root create` makes 5,157 GETs on it, and `mount --branch` makes 5,177 GETs. At +40 ms for each request this is about 30 s.
- With one pack for each object, the 5,037 table reads ask for about 330 MB (derived: 5,037 x 65,536 bytes). At 20,000 packs they ask for about 1.31 GB (derived).

The cost grows with the number of packs. At the size that the owner wants (1B files, many writers, no whole map in RAM) this cost is not acceptable. These designs fail at that size, and the owner rejected them:

- Read all pack tables at open. It needs O(all packs) GETs and holds the whole map in RAM.
- Write a location table of the whole snapshot at each commit. `snap_make` walks the tree and joins all pack tables, so each commit costs O(store).
- Use only the branch and some recent tags. A chunk of the own big commit of the branch is then not found. This is the #709 case.

The proposal is an optional, sharded, incremental store index. Each commit writes a small delta run of the entries that its writer already knows (O(new chunks)). GC merges the runs. A lookup reads one page of one shard on demand, through a cache with a fixed size, and a filter says "not here" at no cost. A branch open reads no pack table.

## Rules that fix the design

These rules come from the code of today. They are the same for all three layouts.

1. **The index is the read path of a writable mount, not only a hint for dedup.** A writable mount reads old data through the index of its writer, and nothing else (`Writer::place`). So a lazy writer must find the pack of each object that a read, a `pin` or a `relocate` asks for. The index can be incomplete (old stores, old writers, crash windows). Rule: on a read, a `pin` or a `relocate`, an index miss runs the full `refresh` one time, and then answers. On a put, an index miss stores a copy of the chunk. A miss is never proof that an object is absent. A lost saving is possible. A wrong read is not possible.
2. **A hit is a hint. The table read is the proof.** For a dedup hit, the writer reads the table of the named pack one time, after the lease and after `gc/state` (the same steps as `map_hit` of the lean writer). Then the normal rules of a hit apply. A pack that GC condemned gives no hit, unless the writer noted it.
3. **Run discovery is not a shared value.** One value that each commit swaps would be one value for all writers. This is against the rule of [storage-many-writers.md](storage-many-writers.md): two branches share no value. So each run has its own create-once key.
4. **Old binaries and old stores.** A header is never rewritten, so an old store cannot get a flag. The v2.6.0 and v2.7.0 writers add packs and write no delta. Their collectors delete packs and update no index. So the index can be incomplete at any time, and nothing can detect it. This is why rule 1 is a rule and not an option.
5. **An index run does not pin packs.** The collector keeps each pack that the dictionary of a kept snapshot names. A run has a dictionary of many packs. GC must treat a run as an object that it keeps itself, and it must pin nothing for it.
6. **The index keys stay out of the digest of names.** Step 8 of a GC round compares a digest of the live names, and it dooms nothing when a name changed. A delta key appears at each commit. If the keys were in the digest, no round could doom a pack.

## The proposal

Parts that all three layouts share:

**Run objects.** A run is a snapshot-form object in `snap/<h2>/<hex>`. It has a new role byte (D1). The key of the object is the store hash of all its bytes, as for any snapshot object. `SharedPacks` does not change. The writer stores the object with `store_object`, with an origin (writer, number). So the origin floor keeps a run that its writer wrote and did not yet register.

**The key list of `index/`.** A new value space `Space::Index` (a folder `index/` in a directory store, and `PREFIX/index/` on S3) holds the names of the runs. Both kinds of key are create-once (`Values::swap` with no old value). Two writers never write one key, because the object key holds the origin of the writer.

- A **delta key** for each commit: `d-<snap hex 66>-<len:016x>`. The text of the key names the delta object, so a LIST gives it with no GET.
- A **round manifest** for each GC build: `m-<inverse round:016x>`. Only the collector writes it, and it writes it last, after all shard and filter objects are durable. The value starts with one byte of format version (1) and one byte `bits`. Then it lists the shard objects of the round: for each shard, the name of the run and of its filter (82 bytes for each shard: key 33 bytes and length 8 bytes, twice). The length of the value must be 2 + 82 x 2^bits bytes. The size is 1.3 KB at 16 shards, 21 KB at 256 and 168 KB at 2,048 (derived). All are far below `MAX_ROOT` (16 MiB). The number in the key is the build number: the newest listed number plus 1. The inverse of it makes the newest manifest sort first, so `Values::list(Space::Index, "m-", None, 1)` returns it.
- A key has at most 100 characters. The limit is `MAX_KEY` = 240.

**Versions of the manifest.** A reader that finds a manifest of another version does not fail. It does not trust the value. It treats the manifest as absent, and the branch open uses the full `refresh` of today. The collector does not delete, overwrite or hide a manifest of a version that it does not know. With such a newest manifest, it builds no index and it keeps all run objects. Each later change of the manifest needs a read path or a conversion for every older version. This is the store rule since v2.6.0.

**Shard key.** The shard of an id is the first `bits` bits of the digest bytes of the id, after the tag byte. Ids are hashes, so no other hash is necessary. An order by id is then also an order by shard, so the base build can write one shard at a time. `bits` is a parameter of each build (D4), so a rebuild can change the shard count.

**Delta at commit.** The delta is one unsharded object for each commit. It holds the entries of the packs that this writer sealed since its last commit, sorted by id. At the end of each upload, the writer pushes one record for each entry into an external sorter with a fixed RAM size. At commit it finishes the sort into the builder. The cost is 1 `snap_write` and 1 `Values::swap` for each commit that has new packs. Per-shard deltas would cost up to S PUT requests for each commit.

**Order at commit.** Packs durable, then the pack-list object, then the delta object, then the delta key, then the swap of the branch record. A failed delta write does not fail the commit: the writer counts it and goes on. The index is advisory, so this order is not a safety matter.

**Reader side (open and use).**

1. At open: 1 LIST of `m-` with limit 1 gives the newest round manifest. If there is none, the store has no usable index. The writer runs `refresh` as today and writes no delta. This is the whole read path of a v2.6.0 or v2.7.0 store.
2. With a manifest, the writer is in indexed mode. It makes 1 GET of the manifest value and 1 LIST of `d-` (the deltas, with a cap from D7). It makes no `packs.each` and no table read. The open costs 2 LIST requests and 1 value GET, for any number of packs. A base shard run and its filter open on the first use of the shard.
3. `put`: first the local index. Then the deltas, newest first, and then the base shard of the id. A filter can say "no" with no GET. On "maybe", the writer reads one page (1 ranged GET), and the entry names a pack. The pack goes through the steps of `map_hit` (one table read, then the rules of a hit). A miss stores the chunk.
4. `place` (reads): the local index, then the same lookup, then `refresh` one time if the id is still unknown (rule 1).
5. `pin` on a miss: the same lookup, then `refresh`, then `Missing`.
6. `relocate(gone)`: first the `moved/` records of the gone packs, as `Reader::relocate` does. If no record answers, list the index keys again and drop the caches. The full `refresh` is the last step.
7. A run that is gone or damaged is dropped and counted (as `BaseLookup` does), and the keys are listed again one time.

**GC: build, merge, delete.**

- Where: in the round that already has the sorted (id, pack) file, and in both exits of `Collector::run`. `Collector::run` returns early when nothing is condemned and no snapshot object is unnamed. The first GC of a clean store takes that exit, so the index step must run before it.
- Order: list the index keys first. Then list the packs and read the tables (this is step 3 today). Then build the shard and filter objects from the sorted file, one shard at a time. Then create the round manifest last. Then delete the deltas that the first list showed, and the older rounds. A delta that came later is not deleted.
- When: GC builds a new base in these conditions (D7):
  - The store has no base.
  - The round deletes a pack.
  - The deltas hold at least a fraction of the base bytes.
  - The number of deltas is above a cap.
  - A listed pack has an object that the base and the deltas do not name (owner answer of 2026-12-20).

  A writer that writes no delta makes such packs. Examples are a v2.6.0 or v2.7.0 writer, a writer with `Tuning::store_index` off, and a writer that opened before the first base. GC finds these packs from the pack dictionaries of the base runs and of the deltas. For this check, GC reads no location page. An object is named when one of its places is in a pack that a dictionary names. The packs of a live writer do not count, because its next commit writes their delta. After a build, the base names every object. Thus the next round does not build again for this rule. With a threshold of f x base bytes, the amortized write amplification is 1 + 1/f (derived): 9 at 1/8, 5 at 1/4, 3 at 1/2.
- Delete: no condemn-and-doom pair is necessary. A reader that loses a run treats it as a miss, and a run never comes back under the same key.
- First build for an old store (D8): the first GC of the new build writes the first base. A store that has no GC run keeps the full read. There is no new command, and there is no build at commit.
- A GC round is refused while a reader holds the store lock. So a store that always has a read-only mount of a store that this release can only read does not get its first index from the CLI.

**Crash rules.**

- The index data is advisory. A crash between the pack write and the delta write loses entries, not safety. The packs are whole, and the commit never named the delta. An orphan delta names durable packs. A hit in such a pack gets the normal rules.
- The write log replay runs the puts again after a crash. With the full `refresh`, a new writer finds the durable packs of the crashed writer. With the index it finds them only if their delta was written. So a replay can store copies of the data of up to one commit interval (30 s by default; see [write-log.md](write-log.md)). This costs space and bandwidth. It never costs correctness, and GC drops the copies later. The alternative is a delta at each `flush` (D11).
- A writer with a lost lease writes no delta.

## Three layouts

All three share the rules and the parts above. They differ in the form of the run, in the filter, and in the cost of a miss. N is the number of indexed objects.

**Layout A: snapshot-form shards, no filter.**

| Item | Value |
|---|---|
| Object | Snapshot form, new role byte (D1). Empty node part. Location part: entries of 50 bytes (id, pack index, offset, stored length, raw length, kind). Dictionary part: entries of 41 bytes. Page of 16 KiB (327 entries; D9). |
| Base | S = 2^bits shard objects, with a target of 32 MiB each, so `bits` grows with N (D4). The round manifest names them (D2). |
| Delta | One unsharded object for each commit, same form. |
| Filter | None. |
| Cold hit | 1 GET of the roots for each shard run (first read: one 32nd of the length, at least 64 KiB and at most 4 MiB), 1 page GET (plus 1 dictionary page GET until it is cached), and the table GET of the pack (rule 2). |
| Cold miss | 1 page GET. The page is read to learn that the id is not there. |
| Code reuse | `SnapshotBuilder::add_location`, `SnapshotReader::place` and `location`, `SnapFile`, the page cache, `store_object`. |
| Weakness | A miss costs a GET. On the default profile 4/8/32 there are about 131,072 chunks for each GiB of new data (derived: 2^30 / 8,192). So a put of new data costs about 131,072 GETs for each GiB (derived). |

**Layout B: layout A plus one filter object for each base shard. This is the recommended layout.**

| Item | Value |
|---|---|
| Filter object | Bloom pages of 4 KiB, with 10 bits and 7 probes for each id (as in Phase 62). Each page ends with a 16-byte hash. A tail holds the origin and the counts. It is stored with `snap_write` and named in the round manifest next to its shard. A reader fetches it whole (1 GET) on the first lookup of the shard, and keeps it in a scratch file on the local disk behind a page cache with a fixed RAM size. |
| Delta filter | None. A delta is small. A reader fetches it whole (1 GET) and keeps it locally. |
| Cold hit | As A, plus 1 filter GET one time for each shard. |
| Cold miss | 0 GETs. The expected cost from false positives is 0.0082 GETs (derived: the standard Bloom formula (1 - e^(-7/10))^7 = 0.82%; the code does not state it). |
| Local disk | The sum of the filters: 1.25 bytes for each id (derived: 10 bits). |
| Weakness | The filters of all shards are on the local disk: 125 MB at 100M ids and 1.25 GB at 1B ids (derived). The RAM bound holds (page cache). The disk bound is a `Tuning` value. |

**Layout C: the Phase 62 run layout as store objects.**

| Item | Value |
|---|---|
| Object | A new object form: blocks of 64 entries, filter parts of 4 KiB and fence pages of 4 KiB in the object, and a tail with counts and the origin. (The Phase 62 form does not describe itself: its offsets come from the maximum entry count.) Entries are 87 bytes inline, or 50 bytes with a dictionary. |
| Base | S shard objects, with several runs for each shard under the Phase 62 merge rule (mean 8.391 runs for each shard at 100M ids and S = 64; the IDX-02 table of `chunk-store.md`, line 733). |
| Cold hit and miss | The rows in [What Phase 62 measured](#what-phase-62-measured). |
| Weakness | 1.4 to 10 GETs for each id at batch 1,000. Many small objects (537 at 100M ids and S = 64; line 771). A new reader and a new builder. |

### Sizes (derived)

N = 5,037 is the #709 store. It has one pack for each entry, so the dictionary does not save space there. The other three rows use the default profile, with about 4,096 entries for each pack (the dictionary is then 0.01 bytes for each entry and is left out). The 1B row is an extrapolation.

| N | A and B entries at 50 B | Inline at 87 B | Pages of 16 KiB | Roots at 65 B a page | Shards S (32 MiB target) | Bytes for each shard | Filter (1.25 B/id) | Filter for each shard |
|---|---|---|---|---|---|---|---|---|
| 5,037 (#709) | 252 KB (+ 207 KB dictionary = 458 KB) | 438 KB | 16 | 1.04 KB | 1 | 458 KB | 6.3 KB | 6.3 KB |
| 10M | 500 MB | 870 MB | 30,582 | 1.99 MB | 16 | 31.2 MB | 12.5 MB | 781 KB |
| 100M | 5.0 GB | 8.7 GB | 305,811 | 19.9 MB | 256 | 19.5 MB | 125 MB | 488 KB |
| 1B (extrapolation) | 50 GB | 87 GB | 3,058,104 | 199 MB | 2,048 | 24.4 MB | 1.25 GB | 610 KB |

For N = 5,037 the whole index is one object of 458 KB. It is smaller than `snapshot_whole_max` (64 MiB), so one GET reads it into a scratch file, and each later lookup is local.

### Costs (derived)

| Cost | Today | A | B (recommended) | C (as measured) |
|---|---|---|---|---|
| Open (BOPEN-01: a branch open makes a number of GETs that does not grow with the pack count) | `ceil(P/1000)` LIST + `gc/state` + P to 2P GETs (P = number of packs) | 2 LIST requests + 1 manifest GET (D2); 0 run GETs | Same as A | The same manifest: 2 LIST + 1 GET. The manifest lists about 8.4 x S objects (82 bytes each). |
| First lookup in a shard | - | 1 GET (roots) | 2 GETs (roots, filter) | The rows in [What Phase 62 measured](#what-phase-62-measured) |
| Hit, cold | 1 table GET for each pack, in the open | 1 page GET (+ 1 dictionary page GET until cached) + 1 table GET for each distinct pack | Same as A | 2.9 to 9.4 GETs for each id in the "all" rows, 0.5 to 3.1 after a shard merge, + 1 table GET for each pack |
| Miss, cold | - | 1 page GET | 0 GETs (0.0082 expected) | 1.4 to 10.5 GETs for each id in the "all" rows, 0.5 to 1.2 after a shard merge |
| Commit | Pack-list object + swap | + 1 `snap_write` + 1 key | Same as A | + 1 object + 1 key (unsharded). Up to S objects if sharded as in Phase 62. |
| GC rebuild | - | Write N x 50 B in S objects (100M: 5.0 GB in about 256 objects of 19.5 MB) | A + filters (100M: +125 MB in 256 objects) | Phase 62: 11.06 to 11.51 bytes written for each byte kept (derived from the bytes written in lines 732-733 and the run bytes in lines 770-771), 857 put requests at 100M ids and S = 64 (line 771) |
| First commit after open | 0 (pins are local hits) | About 576 table GETs on average, at most 4,096, for each re-put manifest leaf of a file of one-entry packs, + up to the same number of page GETs | Same as A | Not measured |
| #709 case | 5,157 GETs | 1 LIST + 1 GET (458 KB, one object) | The same + 1 GET for a filter of 6.3 KB | Not measured |

The row "First commit after open" has a reason. `put_node` pins each link of a node. A manifest leaf has at most 4,096 links (`LEAF_ENTRIES`) and about 576 on average (derived: `NODE_MIN` 64 + one cut in 512 ids). Today these pins are local hits after the full `refresh`. In indexed mode, a link to an object that this writer did not load is a lookup. With one-entry packs, each link is its own pack, so each link costs one table GET. The cost is bounded by the leaf size and not by the pack count, so BOPEN-01 still holds. The plan must measure it (D13).

## What Phase 62 measured

Phase 62 measured the chunk index layouts for issue #110. The section [Chunk index layouts: measured (#110)](chunk-store.md#chunk-index-layouts-measured-110) of `chunk-store.md` has the method and all rows. The rows below are copied from it as whole rows. No number is changed. Each lookup row is for a cold batch of 1,000 sorted ids, as store objects.

Read the rows with these caveats:

- Batches are cold. Nothing is kept between batches. In a batch, only the last page of each kind is kept.
- A "model ms" is the local time plus the requests times the added latency, counted one after the other. It is a serial upper bound.
- The rows "shard 0 before merge" hit only the oldest half of the ids. They are a worst case. This page copies only the rows "all" and "shard 0 after merge".
- The 100M rows use the `dir` backend that counts requests, and modeled latency. The S3 emulator rows are at 10M only.
- The capped-RAM cases have no shard or store rows.

Lookup rows (system, ids, S, backend, scope, batch, kind, GETs, GET bytes, local ms, model ms at 0, 10 and 40 ms, runs):

| system | ids | S | backend | scope | batch | kind | GETs | GET bytes | local ms | model ms at 0 ms | model ms at 10 ms | model ms at 40 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| linux | 10000000 | 1 | dir | all | 1000 | hit | 2907 | 11273712 | 43.817 [41.422-46.212] | 43.817 [41.422-46.212] | 29113.8 [29111.4-29116.2] | 116323.8 [116321.4-116326.2] | 2 |
| linux | 10000000 | 1 | dir | all | 1000 | miss | 1368 | 5585232 | 19.609 [19.533-19.686] | 19.609 [19.533-19.686] | 13699.6 [13699.5-13699.7] | 54739.6 [54739.5-54739.7] | 2 |
| linux | 10000000 | 1 | dir | shard 0 after merge | 1000 | hit | 2534 | 9757760 | 32.941 [29.800-36.082] | 32.941 [29.800-36.082] | 25372.9 [25369.8-25376.1] | 101392.9 [101389.8-101396.1] | 2 |
| linux | 10000000 | 1 | dir | shard 0 after merge | 1000 | miss | 869 | 3555056 | 8.956 [7.858-10.055] | 8.956 [7.858-10.055] | 8699.0 [8697.9-8700.1] | 34769.0 [34767.9-34770.1] | 2 |
| linux | 10000000 | 64 | dir | all | 1000 | hit | 3100 | 11553808 | 61.932 [58.056-65.807] | 61.932 [58.056-65.807] | 31061.9 [31058.1-31065.8] | 124061.9 [124058.1-124065.8] | 2 |
| linux | 10000000 | 64 | dir | all | 1000 | miss | 3339 | 12420432 | 53.160 [52.892-53.427] | 53.160 [52.892-53.427] | 33443.2 [33442.9-33443.4] | 133613.2 [133612.9-133613.4] | 2 |
| linux | 10000000 | 64 | dir | shard 0 after merge | 1000 | hit | 824 | 2874656 | 18.743 [17.255-20.230] | 18.743 [17.255-20.230] | 8258.7 [8257.3-8260.2] | 32978.7 [32977.3-32980.2] | 2 |
| linux | 10000000 | 64 | dir | shard 0 after merge | 1000 | miss | 839 | 2926736 | 16.328 [16.060-16.596] | 16.328 [16.060-16.596] | 8406.3 [8406.1-8406.6] | 33576.3 [33576.1-33576.6] | 2 |
| linux | 10000000 | 256 | dir | shard 0 after merge | 1000 | hit | 492 | 1712592 | 15.746 [15.341-16.150] | 15.746 [15.341-16.150] | 4935.7 [4935.3-4936.2] | 19695.7 [19695.3-19696.2] | 2 |
| linux | 10000000 | 256 | dir | shard 0 after merge | 1000 | miss | 480 | 1670928 | 17.058 [14.704-19.413] | 17.058 [14.704-19.413] | 4817.1 [4814.7-4819.4] | 19217.1 [19214.7-19219.4] | 2 |
| linux | 100000000 | 1 | dir | shard 0 after merge | 1000 | hit | 3056 | 11893376 | 43.760 [31.758-55.763] | 43.760 [31.758-55.763] | 30603.8 [30591.8-30615.8] | 122283.8 [122271.8-122295.8] | 2 |
| linux | 100000000 | 1 | dir | shard 0 after merge | 1000 | miss | 1012 | 4138912 | 9.540 [9.390-9.689] | 9.540 [9.390-9.689] | 10129.5 [10129.4-10129.7] | 40489.5 [40489.4-40489.7] | 2 |
| linux | 100000000 | 64 | dir | all | 1000 | hit | 9408 | 35331552 | 130.8 [130.7-130.9] | 130.8 [130.7-130.9] | 94210.8 [94210.7-94210.9] | 376450.8 [376450.7-376450.9] | 2 |
| linux | 100000000 | 64 | dir | all | 1000 | miss | 10452 | 39241488 | 127.6 [125.6-129.6] | 127.6 [125.6-129.6] | 104647.6 [104645.6-104649.6] | 418207.6 [418205.6-418209.6] | 2 |
| linux | 100000000 | 64 | dir | shard 0 after merge | 1000 | hit | 1196 | 4283552 | 18.767 [18.733-18.801] | 18.767 [18.733-18.801] | 11978.8 [11978.7-11978.8] | 47858.8 [47858.7-47858.8] | 2 |
| linux | 100000000 | 64 | dir | shard 0 after merge | 1000 | miss | 1180 | 4226752 | 19.627 [19.274-19.980] | 19.627 [19.274-19.980] | 11819.6 [11819.3-11820.0] | 47219.6 [47219.3-47220.0] | 2 |

Merge rows (one full merge of shard 0):

| system | ids | S | backend | GETs | bytes in | put requests | bytes out | removal requests | local ms | model ms at 0 ms | model ms at 10 ms | model ms at 40 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| linux | 100000000 | 1 | dir | 9 | 5601660928 | 336 | 5601566720 | 1 | 76631.3 [73857.9-79404.7] | 76631.3 [73857.9-79404.7] | 80091.3 [77317.9-82864.7] | 90471.3 [87697.9-93244.7] | 2 |
| linux | 100000000 | 64 | dir | 8 | 87627264 | 8 | 87561728 | 1 | 831.3 [755.3-907.4] | 831.3 [755.3-907.4] | 1001.3 [925.3-1077.4] | 1511.3 [1435.3-1587.4] | 2 |

Other numbers of the same section, with their rows in `chunk-store.md`: at 10M ids and S = 1, a batch of 100,000 hit ids costs 79,348 GETs (0.79 for each id), and a batch of 100,000 miss ids costs 6,583 GETs (0.066 for each id) (lines 781-782). At 100M ids and S = 64, a batch of 100,000 ids costs 315,743 GETs for hits and 361,226 for misses (lines 821-822).

What the rows say (L1 to L4):

- **L1.** A cold lookup of one id costs 1.4 to 10 GETs. This is too slow for a put that waits for it at +40 ms. The model time of 1,000 cold hits at S = 1 and 10M ids is 116,323.8 ms (model ms at 40 ms, line 779).
- **L2.** A bigger batch cuts the GETs for each id by a factor of 4 (hits) to 20 (misses) at S = 1 and 10M ids. The put path of the engine takes one object at a time. A batch needs a new deferred dedup path (D10).
- **L3.** A merge of shard 0 to one run cuts the GETs for 1,000 hit ids from 1,172 to 824 (S = 64, 10M ids) and from 4,209 to 1,196 (S = 64, 100M ids). For 1,000 miss ids it cuts them from 1,170 to 839 and from 4,168 to 1,180. (Lines 799-802 and 823-826 of `chunk-store.md`.) The "before" rows are a worst case, so the gain is smaller for a uniform set. The bytes that one merge writes scale with 1/S: 87.6 MB at S = 64, against 5.6 GB at S = 1, at 100M ids (the merge rows above; lines 866-867).
- **L4.** No Phase 62 row measures a lookup with a filter on the local disk, a page of 16 KiB or a delta run. The numbers for these in this page are derived, not measured.

## Decisions for the owner

D1 to D14 are open questions until the owner answers them. The column "One-way" says if a wrong answer needs a store migration later. The format policy does not allow such a migration, so "yes" means: choose with care.

| # | Decision | Recommendation | Alternatives | One-way |
|---|---|---|---|---|
| D1 | Object home and form | `snap/<h2>/<hex>`, snapshot form, new role byte 3 for a run, and role byte 4 for a filter | Role 0 (an ordinary snapshot object): an old collector can read its origin, so it would delete a run that no commit names after its writer is gone. A new `index/` prefix with new `SharedPacks` methods. | Yes (role byte and bytes) |
| D2 | Run discovery, key order and folder name | A new `Space::Index`. Delta keys `d-<snap hex>-<len>` (one for each commit, found by LIST). One immutable manifest value for each GC round, `m-<inverse round>` (written last by the collector; the newest sorts first; 1 LIST with limit 1 + 1 GET at open). The folder is named `index/`. | One manifest value that each commit swaps (a shared compare-and-swap). Keys under `name/` (the collector reads them as tags). All names in the key (`b-`, `f-`, `d-` only), listed by kind: 2S keys at open and 4,096 keys (5 LIST pages) at 1B, which grow with the store. This is rejected for the open. Another folder name, for example `sindex/`: see the note below the table. | Yes (key order, space name, manifest bytes) |
| D3 | Entry content | A full `Loc` with a dictionary for each run: 50 bytes + 41 bytes for each pack. A plain read can skip the table GET. A hit cannot (rule 2). | The pack name only: 37 bytes + dictionary. Inline: 87 bytes. | Yes |
| D4 | Shards | `bits` is a parameter of each build in the manifest. GC picks it so that a shard is about 32 MiB: 1, 16, 256 and 2,048 shards at 5K, 10M, 100M and 1B ids. The shard of an id is the first bits of its digest. | A fixed 64 or 256 | Key syntax and shard rule: yes. Policy: no. (This page puts `bits` in the manifest value, as the shared proposal says. The owner can decide to put it in the key instead.) |
| D5 | Filter | A separate filter object for each shard, with 10 bits and 7 probes as in Phase 62, cached on the local disk | None (layout A: it fails the default profile). In the object (layout C). | Yes (filter hash and probes) |
| D6 | Delta | One unsharded object for each commit, plus one key | Per-shard deltas | Yes (key kind) |
| D7 | Merge | GC rebuilds from the sorted file when the deltas reach 1/8 of the base bytes or 64 objects. (The 1/8 and the 64 are assumed values. The amortized write amplification is 9.) | The Phase 62 rule that halves the runs, run by writers (amplification 11). A rebuild of one shard only: a delta holds ids of all shards, so a one-shard policy rewrites all shards anyway. One shard at 100M ids and S = 64 costs 8 GETs, 87.6 MB in and out, and 831.3 ms, so all 64 cost about 5.6 GB (derived; the merge rows above). | No |
| D8 | How an old store gets an index | The first GC of the new build | A new command. The first commit. | No |
| D9 | Page size | 16 KiB (327 entries). The roots stay in the first read. | 256 KiB, the default of the snapshot form (5,242 entries) | No (a header field of each object) |
| D10 | Put path | One lookup for each put now. Batches later. | A deferred dedup batch now (a new path) | No |
| D11 | When to write the delta | At commit | At each `flush` (more small objects) | No |
| D12 | Index writes on or off | On when a manifest exists. A `Tuning` switch turns them off. The switch is also the way to make an "old writer" in tests. | Off by default | No |
| D13 | Pins of links at a commit | Pin as today. Measure the first commit after an open on a big file of one-entry packs. | Skip the table read for a link whose pack is in the pack list of the head. This changes what `hit` notes and so `prepare` and `delta`, and it needs its own proof. | No |
| D14 | Mechanism for BOPEN-05 (large chunks fill the upload slots) | If the measurement of plan 57-02 shows that the first commit of the #709 case has one or two putting threads, so that a slot count cannot raise the uploads in flight, may the phase add a background upload of sealed one-entry packs, bounded by the new slot count? Plan 57-02 measures first: it reproduces the 2x gap with one file and with several files, and it counts the putting threads. | A separate slot count only. It helps only with 3 or more putting threads. | No |

The reason for D14: uploads run on the thread that puts. A large object is sealed and uploaded by the caller. The slot check stops a third thread when two packs are sealed and not yet durable. So the uploads in flight are at most the number of threads in `put`. For the #709 case (one file, one worker) there is one putting thread, so the slot count cannot change the time of that run. Plan 57-07 then added the background upload of these packs; see [Uploads of large chunks (#709)](chunk-store.md#uploads-of-large-chunks-709).

**Note on the folder name (D2).** `index` was the name of a folder of the store before format 11 (the old pack store). Two layout tests (`engine_layout_tests.rs`, lines 97 and 114) assert that a new store and a read make no `index/` folder. The proposal uses `index/` for the new key list. One other name is `sindex/`. It does not have this history. The later plans use the name that the owner picks.

**Note on `store create` of a store with an `index/` folder.** An early reading of the code inferred that an old `store create` on an existing store with an `index/` folder could answer "not a store" in place of "exists". The probe in [Old binaries](#old-binaries) ran it. v2.7.0 answers "exists" with exit 0, and v2.6.0 has no `store create`. So the note has no cost for a store that has all engine folders. v2.6.0 has no `store create`; it refuses foreign entries only in a crashed `rehash` target. The owner must say: accept this, or place the keys elsewhere. The new build lists `index` in its own `STORE_DIRS`, and it does not require the folder in `has_engine_spaces`.

Open questions:

1. Does the owner accept a new `Space::Index` and the note on `store create`? Recommendation: yes.
2. One lookup for each put, or a deferred batch (D10)? Phase 62 shows a factor of 4 to 20 fewer GETs for each id at batch 100,000 than at batch 1,000. Recommendation: one lookup for each put now, with the filters local, and a batch in a later phase.
3. How much local disk may the filters use (D5)? 125 MB at 100M ids and 1.25 GB at 1B ids (derived). Recommendation: a `Tuning` budget, with ranged reads of filter pages (a GET for each miss) above it.

## Old binaries

| Actor | What it does with `index/` keys and role-3 objects | Result |
|---|---|---|
| v2.6.0 or v2.7.0 reader or writer | Does not read `Space::Index`. Adds packs with no delta. | The index is incomplete. The new binaries fall back (rule 1). |
| v2.6.0 or v2.7.0 collector | Lists `snap/`. A role-3 object fails `SnapshotReader::open` with `Corrupt`. The collector counts `snaps_damaged` and keeps the object (both tags have the same lines in `collect.rs`). | The runs stay. The keys stay. No wrong delete. |
| v2.6.0 or v2.7.0 collector, pack delete | Updates no index. | The entries name deleted packs. A table read gives `NotFound`, so there is no hit. |
| v2.7.0 `store create` on a folder with `index/` and a file `lock-index` | Treats them as more entries of the user, as it does for `.DS_Store`: the folder has all engine folders, so it is a store. | Exit 0 and "store exists, same settings: nothing was written". The tree is the same after it. See the probe below. |
| v2.6.0 `store create` | The command does not exist in v2.6.0. A check of v2.6.0 that refuses a folder with a foreign entry (`only_store_dirs`) has one caller: the target of a `rehash` that a crash left (`rehash.rs`). It does not run on a store that is open. | Exit 2, "unrecognized subcommand 'store'". The refusal for a crashed `rehash` target with `index/` was not run. See the probe below. |
| Probe | v2.6.0 and v2.7.0 on a copy of a store with an `index/` folder: a branch write, `gc`, `rehash --dry-run` and a read back by this build. | Each step passed. See the probe below. |

### Probe

The probe ran on Linux in Docker (`scripts/docker-linux-test/run.sh old-binaries`). The script `old-binaries.sh` ran the release binaries of v2.6.0 and v2.7.0. Each binary is the x86_64 gnu tar of its release. The host checked each tar against its own line of the `SHA256SUMS` of the release before the run.

The base store was made by this build with the default settings: `store create`, `seed` of a small tree (one file above 1 MiB) as the tag `base`, and `root clone` of the tag as the branch `main`. For each tag, the script made a fresh copy of the base store. It then made a folder `index/` in the copy with one file `d-probe` of a few junk bytes, and an empty file `lock-index` in the store root (the engine keeps a `lock-<space>` file beside each space folder). This is a location probe only. It is a stand-in for the key list of `index/`. It is not a layout choice, and no index object exists in this build. A later plan repeats the run on the real layout.

A step line has the form `<tag> <step>: ok` or `<tag> <step>: FAIL`. A fact line has the form `fact <tag> <name> key=value`. These are the lines of the run, word for word:

```text
fact v2.6.0 store-create-control exit=2 line=error: unrecognized subcommand 'store'
fact v2.6.0 store-create exit=2 line=error: unrecognized subcommand 'store' tree=same
v2.6.0 root-create: ok
v2.6.0 branch-write: ok
v2.6.0 gc: ok
fact v2.6.0 rehash-dry-run-control exit=1 line=slicefs rehash error: no committed state found on the branch of /tmp/old-bin/work/v2.6.0.ctl
v2.6.0 rehash-dry-run: ok
v2.6.0 read-back: ok
fact v2.7.0 store-create-control exit=0 line=store exists, same settings: nothing was written
fact v2.7.0 store-create exit=0 line=store exists, same settings: nothing was written tree=same
v2.7.0 root-create: ok
v2.7.0 branch-write: ok
v2.7.0 gc: ok
fact v2.7.0 rehash-dry-run-control exit=0 line=Objects of another hash: 165, about 1575539 bytes. A real run writes every value into the new store; this is an estimate of how many objects change their hash.
v2.7.0 rehash-dry-run: ok
v2.7.0 read-back: ok
```

What the steps did:

- `store-create-control` and `store-create` ran the old `store create` on the copy, before and after the folder `index/` was made. v2.7.0 answered "exists" both times, with exit 0, and the tree of the copy was the same after it. v2.6.0 has no `store create`, so it gave a usage error both times.
- `root-create` ran `root create` (an empty branch) and `root clone` of the tag `base` (the branch with the seeded files). Both exit 0.
- `branch-write` mounted that branch writable with the old binary, wrote a new file, and unmounted. The daemon ended with status 0 within 15 s.
- `gc` ran the old collector. It exited 0, and `index/d-probe` was still there with the same bytes. The old collector did not delete or change the probe file.
- `rehash-dry-run` ran the old `rehash --branch <branch> --dry-run --to sha256`. It exited 0, and the tree of the copy (names, kinds and sizes) was the same after it.
- `read-back` mounted the branch read-only with this build, and checked the sha256 of the new file and of each seeded file.

Findings:

1. The inferred risk of `store create` is not real for a store that has all engine folders. v2.7.0 answers "exists" and changes nothing. v2.6.0 has no `store create`. Its only refusal of foreign entries is for the target of a crashed `rehash` (`only_store_dirs`, one caller in `rehash.rs`). The probe did not run that case. The other steps (`root create`, a branch mount, `gc`) open the store in v2.6.0 and passed.
2. The old binaries did not refuse or change the store because of `index/`. A `rehash` of v2.6.0 without `--branch` stops with "no committed state found on the branch of ...". The control line shows that this is the answer on the base store alone, with no `index/` folder. It is a v2.6.0 behavior and not a cost of the index. The step used `--branch` to avoid it.
3. What the probe does not show: it has no role-3 object, because no code writes one. The answer for an old collector and a role-3 object comes from the code of both tags (see the table above).

## Rehash

- The source of `rehash` is opened read-only. That open reads all tables (`Reader::open_all`) and never looks at the index. So `rehash` and `--dry-run` work for a store with no index, a complete index, a stale index or a damaged role-3 object. `scrub` uses the same open.
- `--dry-run` writes nothing. The read-only open must not make the `index/` folder or any key. A test must compare the tree of the store before and after `--dry-run`.
- The target of a copy is opened with `Writer::open`, which keeps the full `refresh`. The new store has no base. It runs in full mode and builds no index until its first GC. The index of the source is not copied, because `rehash` is a logical copy and the ids can change.
- Before the copy, `rehash` can replay a pending write log of the source. That open writes a recovery commit and can run in indexed mode and write a delta. This is allowed.
- Test matrix: each store state (empty, tags only, pins only, branches of other hosts, mixed refs, temporary branches, names in grace) against each index state (none, complete, partial, one damaged object).

## Where to read more

- [chunk-store.md](chunk-store.md) has the Phase 62 measurement and the engine index.
- [storage-many-writers.md](storage-many-writers.md) has the rules for leases, GC and the lean writer.
- [store-format.md](store-format.md) has the object formats and the stability rules.
- [write-log.md](write-log.md) has the write log and its replay.
