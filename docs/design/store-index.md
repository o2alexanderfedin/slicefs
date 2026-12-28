# Store index (#709)

Status: built in Phase 57. The owner accepted the layout on 2026-12-18 (layout B, D1 to D14, the folder `sindex/`). The owner accepted the bytes of the run, the delta and the filter on 2026-12-18 (plan 57-06), and the rebuild rule for packs with no entry on 2026-12-20. The objects and keys on this page are part of format 11. They are optional: a store with no index uses the full read of each pack table, as before.

Words used on this page:

- A **pack** is a file that holds stored chunks. Its **table** is a list at the end of the pack. The table says which object is at which place in the pack.
- A **writer** is the part of a process that adds packs and commits to a branch. A **lease** is the right of one writer to write one branch.
- **GC** is the collector (`slicefs gc`). It deletes packs that no ref uses.
- A **ref** is a branch, a tag or a pin.
- The **full refresh** is `Writer::refresh`: a LIST of all packs and a read of each pack table. Its cost grows with the number of packs.
- A **lazy writer** is a branch writer that read no pack table at its open, because the store has an index.
- **Derived** means that the number comes from arithmetic on measured numbers or on constants of the code. It is not a measurement.

## Why

Before the index, each branch open read the table of each pack. `Writer::open_marked` ended with `refresh`. `refresh` lists all packs and then reads one table for each pack, 16 at a time.

- A table read is 1 GET of the last 64 KiB of the pack. A second GET is necessary only when the pack has more than 1,423 entries.
- The #709 store has 5,037 objects. `root create` made 5,157 GETs on it, and `mount --branch` made 5,177 GETs. At +40 ms for each request this is about 30 s.
- With one pack for each object, the 5,037 table reads ask for about 330 MB (derived: 5,037 x 65,536 bytes). At 20,000 packs they ask for about 1.31 GB (derived).

The cost grows with the number of packs. At the size that the owner wants (1B files, many writers, no whole map in RAM) this cost is not acceptable. These designs fail at that size, and the owner rejected them:

- Read all pack tables at open. It needs O(all packs) GETs and holds the whole map in RAM.
- Write a location table of the whole snapshot at each commit. `snap_make` walks the tree and joins all pack tables, so each commit costs O(store).
- Use only the branch and some recent tags. A chunk of the own big commit of the branch is then not found. This is the #709 case.

The store index is optional, sharded and incremental. Each commit writes a small delta with the entries that its writer already knows (O(new chunks)). GC merges the deltas into a new base. A lookup reads one page of one shard on demand, through a cache with a fixed size. A filter says "not here" with no read of the run. A branch open reads no pack table.

## Rules that fix the design

These rules come from the code. The design keeps all of them.

1. **The index is the read path of a writable mount, not only a hint for dedup.** A writable mount reads old data through the index of its writer, and nothing else (`Writer::place`). So a lazy writer must find the pack of each object that a read, a `pin` or a `relocate` asks for. The index can be incomplete (old stores, old writers, crash windows). Rule: on a read, a `pin` or a `relocate`, an index miss runs the full refresh one time, and then answers. On a put, an index miss stores a copy of the chunk. A miss is never proof that an object is absent. A lost saving is possible. A wrong read is not possible.
2. **A hit is a hint. The table read is the proof.** For a hit, the writer reads the table of the named pack one time, after the lease and after `gc/state` (the same steps as `map_hit` of the lean writer). Then the normal rules of a hit apply. A pack that GC condemned gives no hit, unless the writer noted it.
3. **Run discovery is not a shared value.** One value that each commit swaps would be one value for all writers. This is against the rule of [storage-many-writers.md](storage-many-writers.md): two branches share no value. So each run has its own create-once key.
4. **Old binaries and old stores.** A header is never rewritten, so an old store cannot get a flag. The v2.6.0 and v2.7.0 writers add packs and write no delta. Their collectors delete packs and update no index. So the index can be incomplete at any time. Rule 1 makes this safe, and the rebuild rule of GC makes it short (see [GC rules](#gc-rules)).
5. **An index run does not pin packs.** The collector keeps each pack that the dictionary of a kept snapshot object names. A run has a dictionary of many packs. GC keeps a run as an object of its own, and it pins nothing for it.
6. **The index keys stay out of the digest of names.** Step 8 of a GC round compares a digest of the live names, and it dooms nothing when a name changed. A delta key appears at each commit. If the keys were in the digest, no round could doom a pack.

## Decisions as built

The owner answered D1 to D14 on 2026-12-18 ("B, D1-D14 as proposed", the folder `sindex/`, the shard bits in the manifest, D14 yes if measured). Later answers changed or added the values in the column "Later owner answers".

| # | Decision | Value as built | Later owner answers |
|---|---|---|---|
| D1 | Object home and form | `snap/<h2>/<hex>`, snapshot form, role byte 3 for a run and a delta, role byte 4 for a filter | Run and delta head byte 14 = 1 (version); the filter in its own form (2026-12-18, plan 57-06) |
| D2 | Run discovery, key order and folder | `Space::Index`, folder `sindex/`. One delta key for each commit. One manifest key for each GC build, written last by the collector | The manifest value has a version byte; the key number is the build number (2026-12-18, plan 57-05). The delta key value is empty (plan 57-06) |
| D3 | Entry content | A full `Loc` and a pack dictionary in each run: 50 bytes for each entry and 41 bytes for each pack | - |
| D4 | Shards | `bits` is a parameter of each build, stored in the manifest value. A build picks it so that a run is about 32 MiB. The shard of an id is the first `bits` bits of its digest | The filter part of an id uses the digest with the shard bits shifted out (plan 57-06) |
| D5 | Filter | One filter object for each shard: 10 bits and 7 probes for each id, in pages of 4 KiB, kept on the local disk | A lookup reads only the 4 KiB page of its id (plan 57-09) |
| D6 | Delta | One unsharded object for each commit, and one key | Deltas are read in the order of the origin number, the highest first (plan 57-06) |
| D7 | Merge | GC builds a new base from the sorted file of the round (see [GC rules](#gc-rules)) | A pack with objects that the base and the deltas do not name also makes GC build (2026-12-20) |
| D8 | How an old store gets an index | The first GC of this build | - |
| D9 | Page size | 16 KiB (327 entries of 50 bytes) | - |
| D10 | Put path | One lookup for each put. Batches later (issue #715) | - |
| D11 | When to write the delta | At commit, before the swap that names the commit | Tag writers write deltas too (2026-12-19) |
| D12 | Index writes on or off | On when a manifest exists. The switch is `Tuning::store_index` | - |
| D13 | Pins of links at a commit | Pin as before, and measure the first commit after an open | Measured (plan 57-09, see [Measured counts](#measured-counts)) |
| D14 | Uploads of large chunks | A background upload of sealed one-entry packs, bounded by a slot count | The slot count comes from a budget of 32 MiB for each writer, with no cap (2026-12-19). See [Uploads of large chunks (#709)](chunk-store.md#uploads-of-large-chunks-709) |

## Objects and keys

All numbers are little endian. A name of an object is a key of 33 bytes and a length of 8 bytes.

**Run and delta.** A run is a snapshot-form object (see [store-format.md](store-format.md#snapshot-object)) in `snap/`, under the store hash of all its bytes:

- Head byte 13 (role) is 3. Head byte 14 (version) is 1. A run of another version gives no tail hash, so this build reads it as damage: the index falls back, and GC keeps the object.
- The node part is empty.
- The location part has one entry of 50 bytes for each object: id 33, pack index u32, offset u32, stored length u32, raw length u32, kind u8. The pack index points into the dictionary.
- The dictionary part has one entry of 41 bytes for each pack that an entry names: pack key 33, pack length u64.
- Pages hold at most 16 KiB of raw bytes.
- The tail has the origin (writer id, number) of the writer. So the floor rule of GC keeps a run that its writer wrote and that no key names yet.

A base run holds the entries of one shard. A delta has the same form. It holds the entries of the packs that one writer stored since its last delta, for all shards.

**Filter.** One filter object for each shard of a base, role 4, in `snap/` under the store hash of all its bytes. It is not a snapshot-form object:

```text
pages     P x 4096 B: 4080 bytes of filter bits, then the short hash (the
          first 16 bytes of BLAKE3) of those bits
tail      68 B: version u8 (1), role u8 (4), hash tag u8, shard bits u8,
          writer id u128, number u64, ids u64, pages u64 (P), the short
          hash of the tail bytes before it, magic "slfsfilt"
```

An id sets 7 bits in one page. The page of an id comes from its digest with the shard bits shifted out, because all ids of a shard have the same first bits.

**Manifest key.** `m-<n:016x>` in `Space::Index`, where `n` is `u64::MAX` minus the build number. So the newest manifest sorts first, and a LIST with a limit of 1 gives it. The build number is the newest listed number plus 1 (the round number of the collector for the first build). Only the collector writes a manifest key, once, after all objects that it names are durable.

The value: byte 0 is the version (1). Byte 1 is `bits` (at most 16). Then come `2^bits` shards of 82 bytes each: the name of the run and the name of the filter. A name of 33 zero bytes and length 0 means none. The length of the value must be exactly `2 + 82 x 2^bits` bytes: 1,314 bytes at 16 shards.

**Delta key.** `d-<key hex 66>-<len:016x>` in `Space::Index`, with an empty value. The text names the delta object, so a LIST gives it with no GET.

**Versions.** A reader that finds a manifest of an unknown version does not fail and does not trust the value. For it the store has no manifest, and the branch open uses the full refresh. GC does not delete, overwrite or hide such a manifest: it builds no index and keeps every run object. Each later change of a manifest, a run, a delta, a filter or a key needs a read path or a conversion for every older version. This is the store rule since v2.6.0: a new version comes next to the old one, never in its place.

## Read path

**Open.** A branch writer with `Tuning::store_index` on makes 1 LIST of `m-` with a limit of 1 and 1 GET of the newest manifest. With no manifest that reads, it runs the full refresh and writes no delta. With a manifest, it lists the `d-` keys (at most `Tuning::index_keys_max`). Above the cap, it runs the full refresh and counts it. It still writes deltas. Else the writer is lazy: it reads no pack table and makes no LIST of the packs. An indexed branch open makes 6 requests at every size: 3 LISTs (the manifest key, the delta keys, the records of bad copies of #719) and 3 GETs (the branch record, `gc/state`, the manifest).

**Lookup.** The order is: the local index of the writer, then the deltas (the highest origin number first), then the run of the shard of the id.

- The first lookup reads each listed small delta whole, one GET each, with bounded parallelism; large deltas are read by ranges.
- For the base, the filter page of the id says "no" with no read of the run. The first lookup in a shard reads the filter tail (68 bytes, 1 ranged GET), then the 4 KiB page of the id (1 ranged GET). Pages stay on the local disk.
- On "maybe", the run opens with one ranged read of its tail and roots (a run of 64 KiB or less is whole in this read). A lookup then reads one 16 KiB page of locations and one page of the dictionary.
- Lookups that need the same page share one GET.

**Hit and miss.** A hit names a pack. The writer reads the table of that pack one time before it uses the hit (rule 2). On a read, a `pin` or a `relocate`, a miss looks for a newer manifest, and then runs the full refresh one time (rule 1). On a put, a miss stores the chunk. A run that is gone or damaged gives a miss for its shard, and is counted.

## Commit order and crash rules

The order at a commit and at a tag: the packs are durable, then the pack-list object or snapshot object, then the delta object, then the delta key, then the swap of the branch record or of the lease. The origin number of the delta stays in the in-flight set of the writer until its key is written, so the floor rule of GC keeps the object.

- A failed delta write does not fail the commit. The writer counts it (`Writer::delta_errors`) and goes on. Its entries are not written again.
- A writer with a lost lease writes no delta.
- A crash between the pack writes and the delta loses entries, not safety. The packs are whole, and the commit never named the delta. An orphan delta names durable packs.
- The write log replay runs the puts again after a crash. A lazy writer finds the durable packs of the crashed writer only through a delta. So a replay can store copies of the data of up to one commit interval (30 s by default; see [write-log.md](write-log.md)). This costs space and bandwidth, not correctness. GC drops the copies later.

## GC rules

GC is the only process that builds and merges the index. A GC round does these steps for the index:

1. **Keys first.** It lists the manifest keys and the delta keys (at most 1,000) before the LIST of the packs. A delta in this list names packs that are in the pack list of the round, so a build of the round merges it.
2. **Keep without pins.** The objects that a manifest key or a delta key names stay. They are not unnamed snapshot objects, and they pin no pack. A round keeps the objects of at most `CollectOptions::index_keep_keys` delta keys by name. An index object that no key names follows the floor rule of snapshot objects.
3. **Out of the names digest.** The index keys are not live names (rule 6).
4. **Rebuild rule (D7).** The round builds a new base in these conditions:
   - The store has no base that reads.
   - The round dooms a pack.
   - The listed deltas hold at least 1/8 of the bytes of the base runs (`index_rebuild_part`), or there are at least 64 delta keys (`index_rebuild_keys`).
   - A listed pack has an object that the base and the deltas do not name (owner answer of 2026-12-20).
5. **Build.** It writes one run and one filter for each shard from the sorted file of the round, one shard at a time. It leaves out the packs that it dooms and the places that are not durable for sure. It names a bad copy (#719) only when the object has no other copy. Then it writes the manifest key last, after a swap of `gc/state` that proves that this collector still owns the round.
6. **Delete.** After the manifest, it removes the delta keys that step 1 listed and the older manifest keys, then the objects that they name. A key goes before its object, so a crash leaves an object with no key, which a later round collects. An object goes only when it reads as an index object and no live commit names it. A delta that came after the list of step 1 stays. A round with no build also removes an older base that an earlier round left.

A writer that writes no delta makes packs that the index does not name: a v2.6.0 or v2.7.0 writer, a writer with `Tuning::store_index` off, and a writer that opened before the first base. GC finds them from the pack dictionaries of the base runs and of the listed deltas. It reads no location page for this. An object is named when one of its places is in a pack that a dictionary names. The packs of a live writer do not count, because its next commit writes their delta. When packs are left, GC lists the delta keys again. This finds the delta of a commit that came between the key list and the pack list. After a build the base names every object, so the next round does not build again for this rule. In each round with no other reason to build, the check costs one open and the dictionary pages of each base run and of each listed delta. A dictionary entry is there only when its pack has at least one object in its shard. Thus the dictionaries hold at most one entry of 41 bytes for each object. A round already reads the pack tables (46 bytes for each object), and this check reads less than that. At 1B objects in packs of 16,384 objects (`Tuning::pack_objects`) and 2,048 shards, the dictionaries hold about 125M entries (derived). That is 5.1 GB before compression, against 46 GB of tables. A base run that is gone makes GC build. A base run whose tail or dictionary does not read also makes GC build. GC does not use the coverage count for this rule. The reason is that when the index has more than one shard, the runs of the other shards name the same packs. Thus the count can be 0 when one run is lost. This check does not find damage that is only in a location page.

`slicefs gc` prints one `store index:` line. [roots.md](../user/roots.md) lists the lines and what they mean.

## Settings

| Field | Default | What it does |
|---|---|---|
| `Tuning::store_index` | true | On: a writer uses the index when the store has a manifest, and writes deltas. Off: the full refresh at a branch open, no LIST of index keys, no delta (the behavior of a v2.6.0 or v2.7.0 writer) |
| `Tuning::index_keys_max` | 640 | The most delta keys that a branch open reads. Above it: the full refresh. 0 is refused. Issue #729 tracks a merge of deltas with no full GC |
| `Tuning::index_page_cache` | 64 MiB | The RAM of the page caches of one index handle: half for the open runs (at most 8), half for the deltas |
| `Tuning::index_filter_disk` | 256 MiB | The bytes of filter pages that one handle keeps on the local disk. 0: no filter is read |
| `CollectOptions::index_build` | true | GC builds the index (D8) |
| `CollectOptions::index_shard_bytes` | 32 MiB | The target size of one run |
| `CollectOptions::index_rebuild_part` | 8 | Rebuild when the deltas hold 1/8 of the base run bytes. 0 counts as 1 |
| `CollectOptions::index_rebuild_keys` | 64 | Rebuild at this many delta keys. 0: each round rebuilds |
| `CollectOptions::index_keep_keys` | 10,000 | The most delta keys whose objects a round keeps by name |

## Measured counts

All counts are requests on the memory backend or a counting user backend, with a virtual clock. `requests` is the sum of GETs and LISTs.

Engine level (plan 57-05, the open step only):

| Path | Index | Packs | Table reads | Pack LISTs | Requests |
|---|---|---|---|---|---|
| `root create` and `mount --branch` | none | 101 | 101 | 1 | 105 |
| `root create` and `mount --branch` | none | 5,001 | 5,001 | 1 | 5,005 |
| `root create` and `mount --branch` | built by one GC round | 101 and 5,001 | 0 | 0 | 4 |

Two LISTs came later: the LIST of the delta keys (plan 57-09) and the LIST of the records of bad copies (#719). Thus an indexed open now makes 6 requests (see the next table).

Through `App` (plan 57-10, files of 5,000 bytes, one pack each):

| Path | Index | Packs | Table reads | Pack LISTs | Requests |
|---|---|---|---|---|---|
| `root create` | none | 103 | 104 | 1 | 117 |
| `root create` | none | 5,003 | 5,005 | 1 | 5,018 |
| `BranchLog::open_with` (`mount --branch`) | none | 103 | 104 | 1 | 109 |
| `BranchLog::open_with` | none | 5,003 | 5,005 | 1 | 5,010 |
| `root create` | after `slicefs gc` | 103 | 2 | 0 | 19 |
| `root create` | after `slicefs gc` | 5,003 | 2 | 0 | 22 to 24 |
| `root create` | after `slicefs gc` | 40,007 | 3 | 0 | 26 |
| `BranchLog::open_with` | after `slicefs gc` | 103 to 40,007 | 0 | 0 | 6 |

`root create` reads two small objects of older commits. For each, the index gives the pack, and a read of the pack table proves it. Issue #730 tracks a check by the hash of the object in place of the table read, and a scrub check of index objects.

The first commit after a lazy open (plan 57-09, D13): K = 1,000 one-entry objects among about 100 or about 5,000 other packs.

| Test | Packs | Table reads | Pack LISTs | Requests |
|---|---|---|---|---|
| A put of 1,000 old objects in 1,000 packs | 1,101 | 1,000 | 0 | 1,010 |
| same | 6,001 | 1,000 | 0 | 1,039 |
| The first commit after a lazy open | 1,101 | 1,000 | 0 | 1,012 |
| same | 6,001 | 1,000 | 0 | 1,040 |
| The pin loop of `adopt_older` | 1,101 | 1,000 | 0 | 1,015 |
| same | 6,001 | 1,000 | 0 | 1,044 |

The cost follows the objects of the commit, not the packs of the store. Only the run GETs grow with the pages of the run that the ids touch.

A writer that writes no delta (plan 57-11, 200 one-entry packs and 10 new objects): before the next GC round, a lazy writer needs the full refresh for those objects (228 requests, 212 table reads). The next round builds a new base. After it, the branch open makes 6 requests and no table read, and the reads of the 10 objects make no pack LIST.

A GC round with no build (100 one-entry packs, the pack of the tag, and 1 shard) made 2 snapshot GETs (17,623 bytes) to check the dictionaries. The same round read 101 pack tables.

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
- **L4.** No Phase 62 row measures a lookup with a filter on the local disk, a page of 16 KiB or a delta run. Phase 57 counted these as requests (see [Measured counts](#measured-counts)).

## Old binaries

| Actor | What it does with `sindex/` keys and index objects | Result |
|---|---|---|
| v2.6.0 or v2.7.0 reader or writer | Does not read `Space::Index`. Adds packs with no delta. | The index is incomplete. This build falls back (rule 1), and its next GC round builds a new base (D7). |
| v2.6.0 or v2.7.0 collector | Lists `snap/`. A role 3 object fails `SnapshotReader::open` with `Corrupt`, and a role 4 object is not a snapshot object. The collector counts `snaps_damaged` and keeps the object. | The runs, deltas and filters stay. The keys stay. No wrong delete. |
| v2.6.0 or v2.7.0 collector, pack delete | Updates no index. | The entries name deleted packs. A table read gives `NotFound`, so there is no hit. The next build of this build names only the packs that it lists. The run on a real index below shows this with the release binaries (`old-gc-deletes-indexed-pack`). |
| v2.7.0 `store create` on a store with `sindex/` | Treats the folder as more entries of the user: the folder has all engine folders, so it is a store. | Exit 0 and "store exists, same settings: nothing was written". The tree is the same after it. |
| v2.6.0 `store create` | The command does not exist in v2.6.0. | Exit 2, "unrecognized subcommand 'store'". |

### Probe of plan 57-01

The first probe (plan 57-01) ran before any code wrote an index object. It used a folder with one junk key as a stand-in. Each step passed for v2.6.0 and v2.7.0: `root create`, a branch write, `gc`, `rehash --dry-run` and a read back by this build. The old collector did not delete or change the junk key.

### Run on a real index (plan 57-11, run again after the phase 57 review)

The run is `INDEXED=1 scripts/docker-linux-test/run.sh old-binaries`. It ran on Linux in Docker. The script `old-binaries.sh` ran the release binaries of v2.6.0 and v2.7.0. Each binary is the gnu tar of its release. The host checked each tar against its own line of the `SHA256SUMS` of the release before the run.

This build made the base store with the default settings: `store create`, `seed` of a small tree (one file above 1 MiB) as the tag `base`, and `root clone` of the tag as the branch `main`. Then this build ran `gc`, which built the index. Then this build mounted `main` writable, wrote one file and unmounted. Its commit wrote a delta. Then this build cloned the tag `base` as the branch `idx-doomed`, wrote the file `doomed.bin` on it in the same way, and kept the names of the packs that this write added. Its commit wrote a second delta, which names these packs. For each tag, the script made a fresh copy of the base store, with one record of a bad copy in `badcopy/` (#719).

A step line has the form `<tag> <step>: ok` or `<tag> <step>: FAIL`. A fact line has the form `fact <tag> <name> ...`. These are the lines of the run, word for word:

```text
base store: made by the new binary
base store: indexed by the new binary (1 keys in sindex/)
fact base gc store index: built 1 shards, merged 0 deltas, deleted 0 old index objects
base store: a write of this build on main wrote a delta
base store: a write of this build on idx-doomed wrote a second delta
fact base index-keys manifests=1 deltas=2 snap-files=8 doomed-packs=1
== v2.6.0: slicefs 2.6.0
fact v2.6.0 store-create-control exit=2 line=error: unrecognized subcommand 'store'
fact v2.6.0 store-create exit=2 line=error: unrecognized subcommand 'store' tree=same
v2.6.0 root-create: ok
v2.6.0 branch-write: ok
v2.6.0 scrub: ok
v2.6.0 gc: ok
v2.6.0 old-gc-keeps-index: ok
v2.6.0 old-delete-indexed: ok
v2.6.0 old-gc-deletes-indexed-pack: ok
fact v2.6.0 old-gc-deleted-indexed the old gc deleted 1 of 1 packs that the index names
v2.6.0 new-write-after-old-delete: ok
fact v2.6.0 rehash-dry-run-control exit=1 line=slicefs rehash error: no committed state found on the branch of /tmp/old-bin/work/v2.6.0.ctl
v2.6.0 rehash-dry-run: ok
v2.6.0 read-back: ok
v2.6.0 new-gc-after-old: ok
fact v2.6.0 new-gc store index: built 1 shards, merged 3 deltas, deleted 5 old index objects
== v2.7.0: slicefs 2.7.0
fact v2.7.0 store-create-control exit=0 line=store exists, same settings: nothing was written
fact v2.7.0 store-create exit=0 line=store exists, same settings: nothing was written tree=same
v2.7.0 root-create: ok
v2.7.0 branch-write: ok
v2.7.0 scrub: ok
v2.7.0 gc: ok
v2.7.0 old-gc-keeps-index: ok
v2.7.0 old-delete-indexed: ok
v2.7.0 old-gc-deletes-indexed-pack: ok
fact v2.7.0 old-gc-deleted-indexed the old gc deleted 1 of 1 packs that the index names
v2.7.0 new-write-after-old-delete: ok
fact v2.7.0 rehash-dry-run-control exit=0 line=Objects of another hash: 197, about 1969149 bytes. A real run writes every value into the new store; this is an estimate of how many objects change their hash.
v2.7.0 rehash-dry-run: ok
v2.7.0 read-back: ok
v2.7.0 new-gc-after-old: ok
fact v2.7.0 new-gc store index: built 1 shards, merged 3 deltas, deleted 5 old index objects
```

What the steps did:

- `root-create` ran the old `root create` (an empty branch) and `root clone` of the tag `base`. Both exit 0.
- `branch-write` mounted the clone writable with the old binary, wrote a new file, and unmounted. The daemon ended with status 0 within 15 s. The old writer wrote no delta.
- `scrub` ran the old `scrub` with exit 0. The files of `sindex/` and the records of `badcopy/` stayed.
- `gc` ran the old collector with exit 0.
- `old-gc-keeps-index` checked the store after the old `gc`: `sindex/` had the same files as before, no file of `snap/` that was there before was gone, and each record of `badcopy/` stayed.
- `old-delete-indexed` mounted `idx-doomed` writable with the old binary, removed `doomed.bin`, and unmounted. After this, the packs of `doomed.bin` held no live object.
- `old-gc-deletes-indexed-pack` ran the old `gc` with exit 0. It deleted the pack that the second delta names (the fact line gives the count). The files of `sindex/` did not change.
- `new-write-after-old-delete` mounted `idx-doomed` writable with this build. At that time the index (the second delta) still named the deleted pack. The mount wrote `doomed.bin` again with the same bytes and unmounted. Then a read-only mount of this build checked the sha256 of `doomed.bin` and of each seeded file. The step checks only these sums. The engine test `an_entry_that_names_a_deleted_pack_stores_a_copy_and_reads_after_the_refresh` shows that such a put stores a new copy.
- `rehash-dry-run` ran the old `rehash --branch <branch> --dry-run --to sha256`. It exited 0, and the tree of the copy (names, kinds and sizes) was the same after it.
- `read-back` mounted the branch of the old binary read-only with this build, and checked the sha256 of the new file and of each seeded file.
- `new-gc-after-old` mounted `main` and the branch of the old binary read-only with this build. It checked the sha256 of each seeded file, of the file of this build on `main`, and of the file of the old binary. Then this build ran `gc` with exit 0. Its line said that it built a new base and merged the deltas. This run does not show which rule of D7 caused the build. The delta of this build can also hold 1/8 or more of the bytes of the small base. The engine test `a_commit_of_an_old_writer_makes_the_next_round_rebuild` and the v2.6.0 fixture test `an_old_writer_on_an_indexed_copy_loses_no_data` show the build for packs with no entry alone.

A `rehash` of v2.6.0 without `--branch` stops with "no committed state found on the branch of ...". The control line shows that this is the answer on the base store alone. It is a v2.6.0 behavior and not a cost of the index.

## Rehash

- The source of `rehash` is opened read-only. That open reads all tables (`Reader::open_all`) and never looks at the index. So `rehash` and `--dry-run` work for a store with no index, a complete index, a partial index or a damaged index object. `scrub` uses the same open.
- `--dry-run` writes nothing. The read-only open makes no `sindex/` folder and no key.
- The target of a copy is opened with `Writer::open`, which uses the full refresh. The new store has no base, and it gets one at its first GC. The index of the source is not copied, because `rehash` is a logical copy and the ids can change.
- Before the copy, `rehash` can replay a pending write log of the source. That open writes a recovery commit and can write a delta. This is allowed.
- Tests (plan 57-10, `rehash_tests.rs`): `rehash` and `--dry-run` on 9 store states with a complete index (empty, tags only, pins only, branches of other hosts, mixed refs with and without the branch of the host, a kept temporary branch, many refs, a rich store), and on 2 of them with a partial index and with a damaged run object. Each run checks that the dry run changes no file of the source, that the copy has the same refs and files, and that the copy has no `sindex/` folder.

## Where to read more

- [chunk-store.md](chunk-store.md) has the Phase 62 measurement and the engine index.
- [storage-many-writers.md](storage-many-writers.md) has the rules for leases, GC and the lean writer.
- [store-format.md](store-format.md) has the object formats and the stability rules.
- [write-log.md](write-log.md) has the write log and its replay.
- [roots.md](../user/roots.md) has the `store index:` line of `slicefs gc`.
- Follow-up issues: #714 (a two-level manifest), #715 (a tree index and batched lookups), #717 (merged data reads), #729 (a merge of deltas with no full GC, and the RAM of each delta), #730 (a check by the object hash in place of the table read, and a scrub check of index objects).

### Bounded delta maintenance (issue #729)

`slicefs gc --index-only STORE` (or `storage_engine::compact_index`) runs one
bounded, delta-only maintenance pass. It takes the same ownership CAS and
writer lease as the full collector but does not run expiry, advance the GC
round, list packs, inspect pack tables, or doom/delete packs. Run it between
full GC rounds; it does not replace garbage collection or the coverage check
for old writers.

The pass examines up to 1,000 delta keys, picks 8–16 approximately equal-sized
runs from a single power-of-two size tier (total serialized input at most
64 MiB), reads their checked location and dictionary pages, and externally
sorts the entries using the existing delta log. Like a commit delta, the
replacement records one candidate per ID, preferring a candidate not marked
bad by scrub when the input contains several copies. No candidate is a proof of data:
writers still check the actual pack table and the lease / GC exclusion rules,
and a required read miss still refreshes. The replacement is a normal
format-11 index run and a normal create-once `d-` key, not a new manifest
version. After publishing the replacement durably and fencing collector
ownership again, the maintainer removes only the input keys that it read.
It leaves the input run objects for GC, including for readers that listed
their keys before maintenance. A failed source read or replacement
publication removes no input key; a crash after publication can leave both
old and new keys and is harmless. Concurrent writers' keys are not selected
for removal after the initial list. An old writer can still create an
unindexed pack; full GC remains the repair path.

One successful pass replaces K keys with one (K−1 fewer), where 8 ≤ K ≤ 16.
It needs one bounded LIST, O(K) input reads (one GET per whole small run,
additional range reads for longer ones), one replacement snapshot PUT and
one key PUT, K key deletes, a list of known bad copies (normally empty),
and O(1) lease/ownership requests, with additional
heartbeats on long operations. The merge is externally sorted, not a scan
of all repository packs. Inputs too large for the bound and stores without
a readable base are left to full GC. This is one maintenance primitive, not
a guarantee that an arbitrarily large delta backlog will always stay below
the branch-open cap. Operators must schedule passes at an adequate rate. To opt in to
best-effort automatic passes, set `SLICEFS_INDEX_COMPACT_AT=64` (or another
threshold of at least eight keys). A branch open with at least that many
keys or above the open cap, and every min(threshold, 64) successful delta
writes of a long-lived writer, can start one background pass. At most one
pass runs per process; contention never waits for a live collector, and
the foreground open or commit does not depend on the maintenance outcome.
An interrupted GC's condemned and doomed sets and its round are preserved.
A full GC or manual maintenance command can recover a remote owner after
the normal expiry interval. The switch is off by default to avoid changing
existing request budgets; lazy filtered delta pages and a scalable base
manifest remain follow-up work.

The first lookup now opens the listed deltas with up to `Tuning::parallel`
concurrent reads. All handles in one process share a cap of 16 extra
delta-open helpers; foreground opens always retain their own lane. A single
unnamed scratch file is reserved before the reads;
workers write non-overlapping offsets. The read count remains D GETs for D
small deltas, but the idealized added-RTT contribution falls from D×RTT
to ceil(D/parallel)×RTT: at D=640, parallel=16, RTT=40 ms that is 25.6 s vs
1.6 s, excluding transfer, retries, scheduling, page processing and all
other work. These are projections, not measured mount results.

### Single-entry validation range (issue #730)

An index hit now retains the location hint. If the candidate's offset is
zero and its stored length plus the entry and tail equals the pack length,
the first table range is exactly 102 bytes instead of up to 64 KiB.
The table hash, count, origin and bounds are still verified; a wrong hint
reads the actual table with a second range. No payload is accepted on the
strength of the index. For a valid one-entry pack this remains one request
and saves up to 65,434 transferred bytes (99.84% of the old 64 KiB range).
This is a byte-volume optimization, not an RTT reduction. It does not
introduce payload hashing on the dedup path or batched validation of many
different packs.


### Local delta paging and sorted write batches

After copying a small delta to scratch, the reader needs only a 4 KiB
initial read from that local file, plus roots if needed. It keeps the same
checked snapshot pages and page cache. For the small-object copies alone
the worst old bound of 640 × 64 KiB (40 MiB) falls to 640 × 4 KiB (2.5 MiB);
roots, page caches, scratch storage and in-flight I/O must be accounted
separately. Remote ranged fallback deliberately keeps the existing 64 KiB
initial range to avoid adding a GET. The model is not a measured RSS value.

For the opt-in adaptive chunk batch path (`Writer::put_chunks`), advisory
checks of IDs already in the batch are now sorted by ID when a store index
exists. This improves shard/page locality without holding or delaying
additional calls. The actual per-hit lease protection and pack-table check
stay in place; misses are sorted back into the original stream order before
compression and acceptance. This is the bounded first step of the sorted
read batch proposal in #715; it does not yet coalesce neighbor page ranges
or parallelize the pack-table validation itself. When the adaptive task
pool is enabled, a window of at most four index probes shares the existing
process-wide READ admission limit; the coordinator consumes the results,
rechecks lease/GC exclusions, and authenticates pack membership through
the table as before. A lost run triggers the ordinary manifest-refresh
path, and a changed index handle makes speculative results advisory misses
that are looked up again.

### Delta negative filters and durable scrub repair

For deltas copied to scratch (at most 64 KiB), the open checks every location
page locally once to build an optional 1 KiB in-memory Bloom filter. A filter
is used only if the entire walk succeeded. It skips negative probes, never
proves a hit, and adds no backend GETs. At most 1 MiB of filters is retained
per handle. Ranged remote deltas do not incur an eager scan; durable per-delta
filters that could eliminate the initial whole-object copies are future work.
`delta_filter_bytes` and `delta_filter_skips` expose the actual overhead and
negative probes.

Scrub's streaming content verification checks the configured hash of each
referenced run, filter, and delta. On writer-compatible stores a confirmed
missing or corrupt object also creates a unique immutable advisory `r-`
repair request. A normal GC lists these keys in its cut and forces an index
rebuild, then removes only the listed requests after a replacement manifest
is durable. Index-only compaction does not acknowledge requests. Unknown
manifest versions are not interpreted. Read-only scrub never writes repair
requests; transient I/O and malformed unrecognized keys are diagnostics, not
automatic evidence of repairable index damage. Explicit
`gc --rebuild-index` remains available.

### Why payload-only validation is unsafe in format 11

A payload hash proves that bytes match an object ID; it does not prove
membership in a pack's authenticated table. An advisory location may name
an offset inside an unrelated entry (including raw bytes of identical
content), or an obsolete pack. If a writer accepts that location as a
dedup hit, subsequent GC and a cold reader enumerate the actual pack table
and cannot find the ID. Format 11 authenticates the table as a whole, not
each table entry through an independent Merkle proof. Therefore a
multi-entry pack must still be validated by its actual table, unless an
equivalent authenticated membership proof or validated immutable table
cache is available. The one-entry optimization and bounded index probes
preserve this invariant. No payload-only fast path is enabled.
