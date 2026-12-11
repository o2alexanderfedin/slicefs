# GC and rehash memory as a function of the file count

Question: does `slicefs rehash` (and the full GC that it runs at its step 6)
have bounded memory? The rule is: per-file memory is never O(file size), and
1 GiB is huge.

Short answer: no. The rewrite of the rehash engine stays below the GC step,
and its dry run has a flat heap. The GC mark is not bounded: it keeps about
385 bytes per file in RAM with one snapshot, and about 117 bytes more per
file for each extra snapshot. With one snapshot, the GC heap goes above
1 GiB at about 2.8 million files. The earlier estimate of 33 bytes per file
was too low by a factor of 10 or more.

Update (#207): the mark is now bounded. The GC heap no longer grows
with the snapshot count. From 100k to 1M files it grows by 21 to 35 MB
(measured), all outside the mark: mostly the Bloom filters of the index
runs (about 15 bytes per tiny file, by design), which adds about 135 MB
more at 10M files, plus the per-pack `.idx` part (at most about 150 MB).
See "After the fix" at the end.

## How it was measured

`scripts/gc-memory/run.sh [N ...]` (Linux, Docker, no FUSE mount). For each
N, it writes N tiny files (each has different content of 8 to 14 bytes,
1000 files per directory) and imports them with `slicefs seed`. Then it
makes 1 snapshot (`GCMEM_SNAPS` sets the count; a snapshot of the same root)
and runs, in this order: `slicefs gc`, `slicefs gc --full`,
`slicefs rehash --to sha256 --dry-run`, `slicefs rehash --to sha256`.

- Peak RSS: `/usr/bin/time` (maximum resident set). This includes the
  file pages of the mapped index runs.
- Anon: the highest `RssAnon` of a sample every 50 ms (RSS without file
  pages). A sample can miss a short peak, so this is a lower limit. For the
  real rehash, the anon peak came after the `rehash: gc` line in every row.
- Heap peak: `GCMEM_HEAPTRACK=1` also runs the commands under heaptrack
  (glibc malloc, release build with line tables). Heaptrack shows the bytes
  in live heap blocks at the peak and the code line of each block. Its
  units are MB (10^6 bytes).
- Machine: OrbStack Linux VM, 32 CPUs, 16 GiB RAM. A tiny file is 3 values
  (inode node, manifest node, content) and about 6 stored objects.

## Results

Peak RSS and anon in MiB. Heap in MB (heaptrack).

| Files | Snapshots | Store MiB | gc RSS | gc --full RSS | dry-run RSS | rehash RSS (anon) | rehash wall | heap gc --full | heap rehash |
|---|---|---|---|---|---|---|---|---|---|
| 10,000 | 1 | 9 | 36 | 38 | 11 | 48 (41) | 1.3 s | - | - |
| 100,000 | 1 | 109 | 153 | 233 | 76 | 260 (214) | 11 s | 75 | - |
| 1,000,000 | 1 | 1,110 | 562 | 559 | 258 | 832 (399) | 117 s | 385 | - |
| 1,000,000 | 4 | 1,110 | 859 | 907 | 258 | 861 (615) (1) | 68 s (1) | 735 | 764 |

(1) In the 4-snapshot row, the timed rehash ran on a store that already had
the target hash (the heaptrack run converted it first). It keeps every value
as it is, but it still runs the full GC. The heaptrack column shows the real
conversion.

Other numbers:

- Dry-run heap: 75 MB at 100k files and 95 MB at 1M files. All of it comes
  from the store open (see "Per pack" below), not from the walk. The
  dry-run RSS grows (11, 76, 258 MiB), but its anon part stays small
  (66 MiB at 1M files), so the rest is very likely file pages of the
  mapped index runs.
- At 1M files, about half of the rehash RSS is not anonymous memory
  (832 MiB RSS, at least 399 MiB anon).
- Two runs of the 1M row gave the same numbers within 3 %.
- `slicefs seed` peaks at 1.2 GiB for 1M files. That is the in-RAM metadata
  store of seed. It is not part of this question.

## Fit and extrapolation

At 100k files and below, the peak comes from a per-pack part (see below). At
1M files, the GC mark is the largest part. These are the heap peaks:

- 1 snapshot (2 roots): 385 MB for 1M files = about 385 bytes per file.
- 4 snapshots (5 roots): 735 MB for 1M files = about 735 bytes per file.
- So the heap is about N x (150 + 117 x R) bytes, with R = 1 + snapshots.
- RSS of the real rehash (1 snapshot): (832 - 260) MiB / 900k files = about
  670 bytes per file. About half of this is file pages (see above).

| Files | Heap, 1 snapshot | Heap, 4 snapshots | Rehash RSS, 1 snapshot |
|---|---|---|---|
| 1M (measured) | 0.36 GiB | 0.68 GiB | 0.81 GiB |
| 10M | about 3.6 GiB | about 6.8 GiB | about 6.4 GiB |
| 100M | about 36 GiB | about 68 GiB | about 62 GiB |

The cost depends only on the file and directory count, not on file size: a
big file adds one content key, the same as a tiny one. So the rule
"never O(file size)" holds. But "bounded" does not hold. The heap goes above
1 GiB at about 2.8 million files (1 snapshot) or 1.5 million files
(4 snapshots); the rehash RSS goes above 1 GiB at about 1.3 million files.

## Where the memory comes from

All lines are at the head of `develop` (`a882251`). Heaptrack at 1M files
showed these blocks at the peak (sizes in MB):

1. **The key list of the mark** (`metadata::gc::mark`, gc/mod.rs:112-123).
   It is one `Vec<ObjectKey>` (33 bytes per key) for all roots. It is
   sorted and deduplicated only after every root is in it. Each root adds,
   for each file, its inode node key, its manifest node key and its content
   key (3 keys = 99 bytes), and each directory adds 2 keys. A snapshot of
   the same tree adds the same keys again before the dedup. The `Vec` grows
   by doubling, so its capacity is up to 2 times the keys:
   264 MB at 1M files and 2 roots, 529 MB at 5 roots (gc/mod.rs:119-120).
2. **The per-root lists of `referenced`** (store.rs:1580-1601). For each
   root, they hold the node keys (66 MB at 1M files) and the content keys
   (35 MB) before they go into the list of (1).
3. **Whole map nodes in RAM** (`load_u64_digest_map`, store.rs:1647-1680).
   The inode, directory and manifest maps of a root are each read whole
   (41 bytes per entry) and copied into a `BTreeMap` (66 MB of tree nodes
   at 1M files).
4. **Per pack** (lib.rs:1525 at open, lib.rs:2735 `pack_entries` in the
   GC). The `.idx` file of a pack is read whole and decoded into a
   `Vec<(ObjectId, Loc)>`: 30 MB plus 43 MB for a pack of 600k tiny
   objects. This part has a limit (the pack limit of 64 MiB), but with tiny
   objects one pack can hold more than 1 million objects, so it can be
   about 150 MB. This is the peak of all commands below about 200k files.
5. **Small parts that grow with the object count**: the Bloom filter of
   each index run (about 2.5 bytes per object, 15 MB for 6M objects) and
   the Bloom filter of the normal GC (1.25 bytes per object). These are
   small and by design.

RSS is higher than the heap. One reason is the file pages of the mapped
index runs. Another likely reason (not tested) is that freed heap blocks
stay in the process: the offline commands do not call
`alloc_tune::tune_at_start` (only `mount` does).

The help of `gc --full` says "bounded RAM". That is true only for the sorted
mark of the object IDs, not for the key list (1) in front of it.

## A bounded version (sketch; items 1, 2 and 4 are done, see "After the fix")

The parts for this are already in the code: the external sorter
(`chunk_store::extsort`, used by `ExactMark`) and the windowed record
readers of the rehash engine.

1. **Stream the keys of the walk to an external sort.** Push every key from
   the walk into an `extsort::Sorter` (33-byte records) and not into a
   `Vec`. Then read the sorted, deduplicated keys back one at a time, and
   for each one run `for_each_file_object` into the mark (the exact mark or
   the Bloom filter). RAM: one sort chunk (4 MiB) and the merge buffers
   (32 x 64 KiB). Disk: 33 bytes per key per root in temp files, about
   2 GB for 10M files and 2 roots. Time: one extra sequential write and read
   of that file, a few seconds per GB.
2. **Read the map nodes in windows.** Replace `load_u64_digest_map` in the
   GC walk with a reader that gives one window of records at a time (as the
   rehash engine does for the same nodes). Nothing then holds a whole map
   or a `BTreeMap`.
3. **Decode `.idx` files in windows** at open and in `pack_entries`, so the
   per-pack part is a fixed buffer and not about 120 bytes per object of
   the pack. This is less urgent, because the pack limit already bounds it.
4. **Call `tune_at_start`** in the offline commands. This is a small change,
   and it is expected (not tested) to bring RSS closer to the heap.

Rough cost: items 1 and 2 are 2 to 4 days with tests (one counting-allocator
test at two file counts, as in `gc_full_memory_tests.rs`, but for the
metadata walk). Item 3 is 1 to 2 days. Item 4 is less than an hour. After
1 and 2, the GC and rehash heap is expected to stop growing with the file
count: the per-pack part (up to about 150 MB) stays until item 3, then a few
MB of buffers. The extra cost is temp disk space and one more sequential
pass over the key file (not measured).

The mount uses the same `mark` function for its online GC, so the same fix
also bounds the GC memory of a mount with many files.

## Recommendation

Do not accept the RAM of the GC step as "bounded". Its heap is about 385
bytes per file with one snapshot, and about 117 bytes more per file for each
extra snapshot. It goes above 1 GiB at about 2.8 million files (1 snapshot)
or 1.5 million files (4 snapshots), and the RSS of a rehash goes above 1 GiB
at about 1.3 million files. Make a separate issue for a bounded mark (items 1 and 2
above, with item 4 as a quick fix). Also correct the "bounded RAM" text of
`gc --full` and the "33-byte key per node and file" line in
`docs/design/chunk-store.md` until that issue is done. For the rehash
engine itself, the data agrees with HASH-05: the dry-run heap is flat
(75 to 95 MB, all at the store open), and the rewrite of a real run peaks
below its GC step. The rewrite was not measured alone.
For the decisions on index shards, a parallel GC walk and shards across nodes (#230), see [sharding.md](sharding.md).

## After the fix (#207)

The fix does items 1, 2 and 4 of the sketch above. Item 3 (the `.idx`
decode in windows) is not done; see below. The mark walk now gives every
key to an external sort in `<store>/gc-tmp` and reads the sorted keys
back one at a time, and it reads the map and manifest nodes in 1 MiB
windows. The offline commands call `alloc_tune::tune_at_start`.

Same script, same machine: `scripts/gc-memory/run.sh 100000 1000000`
with `GCMEM_HEAPTRACK=1`, once with `GCMEM_SNAPS=1` and once with
`GCMEM_SNAPS=4`. Heap peak in MB (heaptrack). The "before" values are
from the tables above.

| Files | Snapshots | heap gc | heap gc --full (before) | heap dry-run | heap rehash (before) |
|---|---|---|---|---|---|
| 100,000 | 1 | 74 | 75 (75) | 74 | 204 |
| 1,000,000 | 1 | 96 | 109 (385) | 95 | 258 |
| 100,000 | 4 | 75 | 75 | 75 | 204 |
| 1,000,000 | 4 | 101 | 109 (735) | 95 | 258 (764) |

Peak RSS in MiB, anon in parentheses. "Before" is from the tables above
(no 100k row with 4 snapshots was measured before).

| Files | Snapshots | Run | gc | gc --full | dry-run | rehash | rehash wall |
|---|---|---|---|---|---|---|---|
| 100,000 | 1 | before | 153 | 233 | 76 | 260 (214) | 11 s |
| 100,000 | 1 | after | 125 (98) | 200 (174) | 75 (5) | 104 (68) | 4.3 s |
| 1,000,000 | 1 | before | 562 | 559 | 258 | 832 (399) | 117 s |
| 1,000,000 | 1 | after | 387 (172) | 494 (279) | 255 (19) | 337 (103) | 51 s |
| 100,000 | 4 | after | 125 (101) | 176 (152) | 76 (5) | 100 (47) | 6.0 s |
| 1,000,000 | 4 | before | 859 | 907 | 258 | 861 (615) | 68 s |
| 1,000,000 | 4 | after | 386 (171) | 462 (246) | 256 (77) | 337 (101) | 69 s |

(The rehash rows of this table ran on a store that heaptrack had
converted first; see note (1) above. The heaptrack column is the real
conversion.)

Acceptance:

- **Snapshots.** At 1M files, the heap with 4 snapshots is the heap with
  1 snapshot within 5 MB in every command (before: +350 MB for
  `gc --full`). So the heap does not grow with the snapshot count.
- **Files.** From 100k to 1M files (10 times the files), the heap of
  `gc` and `gc --full` grows by 21 to 35 MB, and the heap of a rehash by
  54 MB (before: +310 MB for `gc --full` with 1 snapshot). Margin as
  measured: the heap at 1M files is at most 35 MB (GC) or 55 MB (rehash)
  above the heap at 100k files. This rest is not fixed: the Bloom filters
  of the index runs (item 2 below) grow with the object count, about
  15 bytes per tiny file, so about 135 MB more at 10M files.
- At the peak of every command, no allocation of the metadata walk is in
  the top sites (heaptrack): the mark keeps only its fixed buffers.

What is left, and why it grows a little from 100k to 1M files (sites at
the heap peak):

1. **Per pack: the `.idx` read and decode** (`pack_io.rs:427` and
   `decode_index`, at the open and in `pack_entries`): 73 MB at 100k
   files, 93 MB at 1M files. The packs of the 1M store are fuller (more
   tiny objects per 64 MiB pack). This part has the limit of one pack,
   up to about 150 MB with tiny objects.
2. **The Bloom filters of the index runs** (`run.rs:769`): 0.9 MB at 100k
   files, 15 MB at 1M files (about 2.5 bytes per object). By design.
3. **The mark of a normal GC**: a Bloom filter of about 1.25 bytes per
   stored object (`ChunkStore::live_filter`), so it grows with the file
   count: about 6 objects per tiny file give about 7.5 bytes per file,
   75 MB at 10M files. By design (#113); `gc --full` has no filter (its
   exact mark is in temp files).
4. **The sweep of a GC that frees much** (rehash, step 6): the plans of
   one group of up to 32 packs (`gc_prepare`, 151 MB, the same at both
   sizes) and the dead sets of the group (36 MB), and the copy of the
   memtable (`Index::snapshot`, 6 to 20 MB, bounded by the memtable
   limit). These are bounded by the group size and the pack limit, not by
   the file count.

Item 3 of the sketch is not done: the callers need the entries of a
pack as a list (the open replay, the active pack, `gc_prepare` and the
compaction keep the entries of a pack), and the CRC of an `.idx` covers
the whole file. A windowed decode alone does not remove that list, so it
is not a small change, and the pack limit already bounds this part.

The RSS stays above the heap: the file pages of the mapped index runs
(RSS minus anon), and anon memory that the allocator keeps (anon minus
heap, for example 172 MiB anon for 96 MB heap in `gc` at 1M files). The
RSS went down by 12 to 60 % from before.

Disk: while the keys fit in the 4 MiB sort buffer (about 127,000 keys,
about 40,000 tiny files with one root), the sort stays in RAM and makes
no file. Above that, the sort of the keys takes about 33 bytes per key
per root in `<store>/gc-tmp` (about 100 bytes per tiny file per root).
The peak is at the last merge, where its inputs and its output exist at
the same time: up to twice that. `gc --full` adds its exact mark, about
33 bytes per object, up to twice that at its last merge. The files are
removed at the end, also after an error or a stop. The wall time of
`gc --full` at 1M files and 1 snapshot is 73 s.

Costs of the change for every GC that needs temp files (also the online
GC of a mount): that temp disk space must be free before the GC frees
anything. Before the walk, the mark checks the free space against an
estimate (the keys from the map sizes of each root) and keeps a reserve
for the writes of the store (1 % of the file system, at least 64 MiB);
each write of a temp file checks again. A GC that does not fit does not
start or stops, and deletes nothing; the online GC logs it and backs off.
So a GC on a nearly full disk with a large store cannot free space; free
some by other means. A stop request is checked in the merge passes too
(before each merge and every 16,384 records), so an unmount does not wait
for the sort.

### Not done

- `.idx` decode in windows (item 3 of the sketch): done later, see "After
  the `.idx` read in windows" and "The writer and the full GC with no
  per-pack list" below.
- A `ChunkStore` opened with `open_with` and the default options has no
  `gc_tmp_dir`, so every GC on it (now also a normal GC) fails; no caller
  in the tree does this.
- A writable open removes all of `gc-tmp`; on a file system without
  `flock`, an offline command can remove the temp files of a running GC
  of a mount, which then fails (safely, nothing deleted).
- `slicefs scrub` kept all content keys of all roots in RAM
  (`collect_content_keys`), O(files x roots). Fixed by phase 29: scrub now
  uses the streaming walk of the mark. See "Scrub (#210)" below.

## Scrub (#210)

Phase 29 changed `slicefs scrub`. It now uses the walk of the GC mark: the
keys and the object IDs go through two external sorters, and each object
is read one time. The path pass (only after damage) walks the directories
of each root and keeps one path of the walk in RAM.

### How it was measured

`GCMEM_SCRUB_ONLY=1 scripts/gc-memory/run.sh 30000 300000`, same machine
as above (OrbStack Linux VM, 32 CPUs, 16 GiB RAM). For each N, the script
makes the store with `slicefs seed`, makes 1 snapshot, and then:

1. It runs a clean `slicefs scrub` (exit 0).
2. It changes the last digit of the stored content of file N/2 in its
   `.pack` file (the tiny content is stored as-is, so the script finds it
   by its text).
3. It runs scrub again. This scrub must exit 1 and print the path of file
   N/2 under `live:` and under `snapshot 1:`. So the path pass walked both
   roots to that file.

The steps gc, gc --full and rehash do not run in this mode. Rev of the
measured code: 5fc1a20. The log is
`.planning/phases/29-scrub-damage-report/runs/gc-memory-scrub.log`.

### Results

Peak RSS in MiB, anon in parentheses. MB/s is the store size in MB
(10^6 bytes) divided by the wall time of the clean scrub.

| N files | snapshots | store MiB | objects verified | scrub RSS (anon) MiB / wall s | scrub MB/s | damaged scrub RSS (anon) MiB / wall s | bad objects |
|---|---|---|---|---|---|---|---|
| 30,000 | 1 | 16.4 | 120,002 | 29.0 (22.1) / 0.46 | 37.5 | 29.3 (22.2) / 0.94 | 1 |
| 300,000 | 1 | 205.6 | 1,200,002 | 97.0 (45.4) / 6.39 | 33.7 | 96.7 (44.8) / 11.88 | 1 |

A second run at 300,000 files (with `GCMEM_HEAPTRACK=1`, a store of the
same size) gave anon 37.3 MiB for the clean scrub (wall 5.94 s) and
55.0 MiB for the damaged scrub (wall 10.86 s).

### The pass rule and its result

The rule was set before the run: the anon peak at 300,000 files is at most
1.25 x the anon peak at 30,000 files + 8 MiB, for the clean and for the
damaged scrub. Anon is the memory of the whole process.

| Scrub | anon 30k | limit | anon 300k (first run) | anon 300k (second run) | Result |
|---|---|---|---|---|---|
| clean | 22.1 MiB | 35.6 MiB | 45.4 MiB | 37.3 MiB | FAIL |
| damaged | 22.2 MiB | 35.75 MiB | 44.8 MiB | 55.0 MiB | FAIL |

The whole-process rule fails. The heap sites below show where the growth
comes from.

### Where the memory comes from

Heaptrack, clean scrub at 300,000 files: peak heap 60.22 MB.

- 34.7 MB: the decoded `.idx` entries of one pack, at the open of the
  store (`decode_index` in `ChunkStore::load`, `lib.rs:1579`).
- 24.1 MB: the bytes of that `.idx` file (`pack_io.rs:427`).
- 1.3 MB: the Bloom filter of an index run (`run.rs:769`).
- No site of `scrub.rs`, of `scrub_objects` or of a sorter is at the peak.

So about 58.8 MB of the 60.2 MB peak is the open of the store. This is
item 3 of the sketch above ("Decode `.idx` files in windows"): about
120 bytes per object of the pack, bounded by the pack limit (64 MiB). It
is open (see "Not done" of #207). A store of more files does not make this
part larger once the pack is at the pack limit; this was not measured
here.

Limits of the instrument:

- The anon value is a sample every 50 ms, so it can miss a short peak. On
  the same clean scrub, heaptrack saw a 60.22 MB heap peak while the
  sampler read 37.3 MiB anon.
- Two runs at 300,000 files gave values that differ by up to 10 MiB. This
  is more than the 8 MiB of the rule.
- The clean scrub at 30,000 files ran 0.46 s, so its anon value is a lower
  limit too.
- All four values at 300,000 files are above the limit, so these limits do
  not change the FAIL.

### Conclusion

- The state of scrub itself does not grow with the object count: the
  walk, the sorters and the report are not at the heap peak (SCRB-01
  holds for scrub).
- The peak of the whole process grows with the objects of one pack, up to
  the pack limit. That is the open item 3 of #207. It is not fixed in
  phase 29.
- Run time: 33.7 to 37.5 MB/s on these stores of tiny files.
- The 1,000,000-file row is not measured. It is left for a later run by
  hand.

### After the `.idx` read in windows (#207 item 3)

The open of the store now reads a `.idx` in windows of 16,384 entries
(about 0.8 MB of file bytes, 1.2 MB decoded): pass 1 checks the magic,
the CRC, the version and the count; pass 2 decodes each window and
replays it into the memtable. For the pack at the high-water mark it also
keeps the `(offset, end)` of each record below the mark (16 bytes per
record) for the gap check. The whole file and the whole decoded list are
no longer in RAM at the same time.

Same command (`GCMEM_SCRUB_ONLY=1 scripts/gc-memory/run.sh 30000 300000`),
same machine, rev b7d8ea6 plus the working tree of the fix. The log is
`.planning/debt-v2.3/gc-memory-scrub-idx-windows.log`.

| N files | scrub RSS (anon) MiB / wall s | damaged scrub RSS (anon) MiB / wall s |
|---|---|---|
| 30,000 | 28.8 (21.1) / 0.47 | 28.7 (22.5) / 0.92 |
| 300,000 | 71.6 (27.7) / 5.63 | 72.5 (28.9) / 20.50 |

| Scrub | anon 30k | limit (1.25 x + 8 MiB) | anon 300k | before the fix | Result |
|---|---|---|---|---|---|
| clean | 21.1 MiB | 34.4 MiB | 27.7 MiB | 45.4 MiB | PASS |
| damaged | 22.5 MiB | 36.1 MiB | 28.9 MiB | 44.8 MiB | PASS |

Heaptrack, clean scrub at 300,000 files (`GCMEM_HEAPTRACK=1`, log
`.planning/debt-v2.3/gc-memory-scrub-heaptrack.log`): peak heap 30.57 MB,
before the fix 60.22 MB.

- 21.4 MB: the memtable of the index, with the records above the
  high-water mark (`index.rs:654`, from the replay). A read-only open
  cannot flush it to a run. It grows with the records that the last
  writer did not flush.
- 5.6 MB: the `(offset, end)` spans of the pack at the high-water mark, for
  the gap check (16 bytes per record).
- 1.3 MB: the Bloom filter of an index run.
- 0.8 MB: one window of the `.idx` read.

The `.idx` file bytes and the decoded list of a whole pack are no longer at
the peak. The locality cache fill still reads a `.idx` whole, but only one
of at most 65,536 entries (`locality::MAX_ENTRIES`, about 3.6 MB).

### GC and rehash after the windowed read

A GC that compacts or punches a pack now reads its `.idx` in windows too,
and puts each current entry at once into the tombstones (a victim) or the
copies. Before, it held the decoded entries, then the victims and the
copies, then the tombstones of the same pack. A punch still keeps the
current entries of its pack (it needs the records between kept ones).

`GCMEM_HEAPTRACK=1 scripts/gc-memory/run.sh 300000`, same machine, one
store made by each run. Before: develop 938bea4. Logs:
`.planning/debt-v2.3/gc-memory-gc-before.log` and `-after.log`.

| Heap peak (heaptrack) | before | after |
|---|---|---|
| `gc` | 26.9 MB | 38.1 MB (1) |
| `gc --full` | 92.0 MB | 13.8 MB |
| `rehash --to sha256` | 221.3 MB | 147.1 MB (2) |

(1) `gc` compacts no pack here. Its peak site is the read of index run
pages (`run.rs:526`, 5.2 MB before, 25.3 MB after). It depends on the run
layout of each new store (background merges), not on this change.

(2) At that point the peak site of the rehash was the entry list of the
active pack (75.5 MB). The next change removed it, see below.

### The writer and the full GC with no per-pack list

- A writer (a mount, `seed`, `rehash`) puts the `.idx` entries of the pack
  that it fills now into an external sort: 4 MiB in RAM, then sorted temp
  files in `<store>/idx-tmp/`. The seal streams them into the `.idx`.
  Without a temp folder (a store in RAM, the tests) they stay in a list.
- Clearing the exact bit of a `.idx` (`gc_distrust`) reads and writes the
  file in windows.
- A full GC asks "is this ID of this pack dead?" with a merge join of the
  pack's entries (ID order) and the sorted dead records, not with a set of
  the dead IDs of the pack.

Same run, log `.planning/debt-v2.3/gc-memory-writer-spill.log`:

| Heap peak (heaptrack) | develop 938bea4 | after #223 | now |
|---|---|---|---|
| `gc --full` | 92.0 MB | 13.8 MB | 13.8 MB |
| `rehash --to sha256` | 221.3 MB | 147.1 MB | 101.8 MB |
| `seed` peak RSS (no heaptrack) | 171.6 MiB | 171.6 MiB | 119.2 MiB |
