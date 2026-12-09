# Chunk store: FastCDC chunks and tagged object IDs

The `ChunkStore` of SliceFS is a front over the storage engine
(`crates/chunk-store/src/engine.rs`). Every call site of SliceFS uses it, for
file content and for metadata nodes. The engine keeps the objects in packs
(see "Where the objects go" below).

The crate has four parts: the front (`engine`), the file layer (`file`: a
stream of bytes cut into chunks, and a tree of manifests), the lock shim with
its rank check (`sync`), and the lock timing recorder (`lock_stats`). The
hashers, the chunk profile and the external sort are in the crate
`object-core`. The crate `chunk-store` re-exports them.

## Goals

- Chunks: FastCDC v2020, average 8 KiB (min 4 KiB, max 32 KiB). The minimum
  is one 4 KiB disk block. A min of 2 KiB stored less than 1 % less data on
  source trees and tars, with 5-9 % more chunks.
- One chunk profile (min/avg/max) for each store: `Options::profile` (a
  `ChunkProfile`), read back with `ChunkStore::profile`. The command `seed`
  sets it for a new store (`--chunk-profile MIN/AVG/MAX`, in KiB). The store
  header keeps it: the line `chunks` and the ro_compat flag `chunk-profile`
  (see [store-format.md](store-format.md)). The store header is the object
  under the tag `sys/format`. The default is 4/8/32 KiB. The max is at most
  16 MiB (`ChunkProfile::MAX_LIMIT`). This limit bounds the stream buffer (see
  "Memory of a stream" below). The profile is fixed when the store is made:
  `--chunk-profile` with another profile is refused. The five measured
  profiles (max up to 512 KiB) are in
  [chunk-profiles.md](../research/chunk-profiles.md).
- Metadata values (`metadata::store_io`) are cut with the same profile as
  file data. The cuts of the manifest nodes (`LEAF_ENTRIES`, `NODE_MIN`,
  `is_cut` on IDs) do not depend on the profile.
- Object ID: a hash tag byte, then the hash of the uncompressed bytes, all
  256 bits (33 bytes in all, the size of the `ObjectKey` of the metadata;
  collision strength 128 bits). The default hash is BLAKE3. The store is to be
  global and decentralized, so the IDs keep all bits of the hash and name the
  hash (see "Object IDs and the hash").
- One hash for each store, fixed when the store is made.
- Compression: zstd, per object, only when it makes the object smaller (see
  "Compression").
- A commit refers only to objects that are durable (see "Durability").

## Objects

| Kind | Content | Made by |
|---|---|---|
| chunk | file data, one FastCDC chunk | file writes |
| node | serialized metadata: a tree node of a metadata map, a manifest node, a page of a manifest list, a root record, a commit | commit |

Both kinds are content-addressed by a tagged hash (33 bytes, type
`ObjectId`). The ID is the hash of the bytes only. Thus a chunk and a node
with the same bytes are the same object.

`ChunkStore::put` stores an object with no links. `ChunkStore::put_kind`
stores an object of a kind and records its links, so that the collector of
the engine can follow them. Kind 0 is a chunk (no links). Kind 1 is a manifest
node (`K_SFM`).

### File manifest

A file is an ordered list of `(ObjectId, length u64)` entries (41 bytes
each). The file offset of an entry is the sum of the lengths before it.

- The list is split into nodes by content, like the chunks: a node ends after
  an entry whose ID matches a bit pattern (1 entry in 512), with at least 64
  and at most 4,096 entries. An index node holds
  `(ObjectId of the node, byte length of its range)`, cut the same way. The tree has as many levels as it
  needs. A read finds its range with a binary search on the start offsets at
  each level.
- Why by content: with a fixed count per node, a chunk added or removed near
  the start moves every later entry, so every later node is stored again. With
  content cuts, the nodes line up again after the next cut. A test with
  200,000 chunks checks that one entry added or removed at the start gives at
  most 6 new nodes.
- The size of the file is in the inode.

### Splice

`chunk_store::file::splice` stores a changed file as a new root without a read
of the whole file. The inputs are the old root, the length `keep` of the old
bytes that stay, the changed ranges, the new length and a source of the new
bytes. The overlay of an open file (see [write-log.md](write-log.md)) gives
these inputs.

- Restart: FastCDC starts again at the largest old cut strictly below the
  first changed byte. An old cut exactly at the first changed byte is not
  safe: a cut at a byte depends on that byte, so a write that starts there can
  move it.
- Resync: after each new chunk end, the splice goes back to copy mode if the
  end is past the changed bytes and is a usable old cut. The old cut at the
  end of the old content is usable only if the size and the tail stay. From
  there, the old entries are copied by ID.
- Whole-node reuse: in copy mode, a whole old manifest node that ends before
  the next change is pushed as one entry one level up, so its entries are not
  read one by one.
- Zero shortcut: a range of the max chunk size of the store (32 KiB at the
  default profile) that is known to be zeros (past `keep`, or old zero chunks)
  and has no change is pushed as the zero chunk of the store, with no read and
  no hash. FastCDC cuts a run of zeros into chunks of the max size.
- The output key is always the key of a full `FileWriter` write of the same
  bytes. Chunking stays deterministic: the same bytes give the same chunks
  whatever the write history, so there is no forced cut. On long repeated
  non-zero data, FastCDC finds no old cut to resync at, so a splice can cut
  again up to the end of the file. The CPU then follows the file size, but
  the memory stays fixed: one piece of at most 2 x max of the store profile
  and one decoded node per tree level.

### Memory of a stream

A `FileWriter` keeps the bytes that are not cut yet in blocks of 1 MiB. It
cuts a chunk as soon as it holds `max` bytes. The first chunk of FastCDC ends
within `max` bytes, and no later byte can move it. So a stream holds less than
`max` plus one block. This is about 17 MiB at the 16 MiB limit of `max`. At the
default profile, it is less than 64 KiB.

A write step clones the writer. The clone shares the full blocks. It copies
only the last block (1 MiB at most). So a step does not double the buffer.

A chunk above 1 MiB lies in more than one block. So the cut copies it into one
scratch buffer for the whole process. Only one such cut runs at a time.

`--dirty-budget` does not count this memory. The memory is bounded. It is not
O(file size). The total is N times that for N files that stream at the same
time. For example, 8 streams with 16 MiB chunks use about 140 MiB, on top of
the dirty budget.

### Metadata on the chunk store

The five metadata maps (manifest, refcount, xattr, inode and directory) are
prolly trees (see [metadata-maps.md](metadata-maps.md)). A tree node is one
chunk-store object. A metadata value (`put_value`) is stored like a file:
FastCDC chunks under a manifest. The root record, the commit and the pages of
a manifest list are not values: each one is one engine object of its own kind.
A directory entry key is the directory inode number and the name (no object
is stored for it).

The metadata and the file content share one `ChunkStore`. A commit of a branch
(`ChunkStore::commit_branch`) first makes durable each object that the front
put, then moves the head of the branch (see "Durability").

## Object IDs and the hash

```
ObjectId = tag (1 byte) | digest (32 bytes)
```

- The tag names the hash: `0x1e` is BLAKE3-256 (the multihash code of BLAKE3),
  and `0x12` is SHA-256 (the multihash code of sha2-256). Every hash gives 32
  bytes; there are no digests of other lengths. The metadata key (`ObjectKey`)
  holds the same 33 bytes, so manifest entries and roots name their hash too,
  and a peer can verify the content that a key refers to.
- A hash is an `ObjectHasher` (name, tag, digest). The hashers are in
  `crates/object-core/src/hash.rs`, and `chunk-store` re-exports them as
  `chunk_store::hash`. The build knows a fixed list of them
  (`hasher_by_name`, `hasher_by_tag`): `blake3-256` (tag `0x1e`) and `sha256`
  (tag `0x12`).
- SHA-256 comes from the `sha2` crate. At run time it uses the SHA-NI
  instructions on x86_64 or the ARMv8 SHA2 instructions on aarch64, if the CPU
  has them. On a CPU without them it runs the software code: about 250 MB/s
  per core.
- One hash for each store, for all its life. The store header has the line
  `hash <name>`, and the caller gives that hasher to the front at open
  (`Options::hasher`, default BLAKE3-256). A store with the hash SHA-256 has
  the incompat header flag `hash-sha256` (see
  [store-format.md](store-format.md)). The header is written one time, so the
  flag is there from the first write of the header.
- `slicefs mount --hash <name>` and `slicefs seed --hash <name>` with another
  hash than the hash of the store are refused: "The hash of a store is fixed
  when the store is made: copy the store with `slicefs rehash --to <name>`". An
  unknown name is refused with the list of the known names.
- Verification: the engine checks each object with the hash of the store. An
  ID with the tag of another hash is never right. An ID with a tag that the
  build does not know is the error `UnknownHash` (a damaged or newer store),
  never a panic.
- To change the hash, `slicefs rehash` writes a copy of the whole store with
  another hash (see "Rehash" below).
- Keys that are not content addresses do not depend on the hash: a directory
  entry key is the directory inode number and the name.
- The cut of the manifest nodes (`is_cut`) looks at the last 4 digest bytes,
  never at the tag.

## Rehash

```
slicefs rehash --to <hash> [--chunk-profile MIN/AVG/MAX] [--dry-run] <src> [<dst>]
```

A store has one hash and one chunk profile for all its objects. So the command
does not change a store: it writes a copy `<dst>` of the store `<src>` with
another hash and/or another chunk profile. `<src>` is opened read-only and is
never written. `--to` and `--chunk-profile` default to the values of `<src>`,
and at least one of them must differ (else the command says that `<src>`
already has them). `<dst>` is a new path, an empty directory, or the
unfinished copy of this `<src>` with the same options; it is required unless
`--dry-run`.

The command writes every live value of `<src>` into `<dst>`: the tree of the
head commit and the tree of the commit of every kept ref (a branch, a tag or
a pin; a temporary branch is not kept). Each live commit gets a new commit
object in `<dst>` with its new tree, its time, node and message, and its
parents. A parent that is a live commit gets its new hash: the copy does each
live parent before its child (parents first). A parent that is not a live
commit keeps its old hash; that object is not in `<dst>`, so it reads as
pruned. After the run every object of `<dst>` has the tag of `<hash>`, its
bytes are cut with the target profile, and the files and the refs are the
same. `<dst>` keeps the node ID and the boundary salt of `<src>`: the commit
objects carry the node ID, and the salt is the key of the metadata trees. The
engine of the copy is `metadata::rehash` (it reads one `ChunkStore` and writes
another), and the command is `crates/slicefs/src/rehash.rs`.

### Checks

- The command holds the shared store lock of `<src>` (`header::lock_read_mount`)
  from the start to the end, so `slicefs gc` and the collector of a mount run
  no round beside it.
- It takes no lock of `<dst>`. The copy holds the lease of the branch of
  `<dst>`, so a second run into the same `<dst>` stops with the busy text of
  the lease and changes no file.
- It refuses a `<src>` while a branch of `<src>` has a writer (its lease: a
  mount holds it, or a mount did not end cleanly), and while the write log of
  `<src>` has records that no commit has. Both refusals start with
  `<src> has changes that are not committed or a mount writes it: commit and unmount first`.
- It refuses a `<src>` that this build may not write (an unknown ro_compat or
  incompat flag): the copy would lose that flag.
- It refuses an unknown target hash, a path that is not a store, a `<dst>` that
  is the source, a `<dst>` that exists and is not a copy of `<src>` 
  (`<dst> exists and is not a copy of <src>`), and an unfinished copy with another
  hash or profile than the ones asked for.
- It holds the commit of each kept ref of `<src>` until the end, so that no
  collector frees what the run reads. It lists the refs again before the last
  step; a new ref, a ref that moved or a ref that is gone stops the run.
- A `<dst>` that is a done copy of `<src>` is not changed: the command says so
  and stops (the copy may have been mounted and written since).

### The unfinished copy

The header of `<dst>` has the line `rehash-of <node ID of src>` from its first
write. The create-once tag `sys/rehash-done` is made last. Each open of a store
with a `rehash-of` line and no `sys/rehash-done` tag (a mount, `scrub`,
a command) is refused with
`the copy of rehash into <dst> is not done: run the same slicefs rehash command again`.

### Steps and crash states

A run has these steps. Each row says what a crash after the step leaves. In
each case, a second run of the same command finishes the job.

| Step | What it does | A crash after it leaves |
|------|--------------|-------------------------|
| 1. Checks | lock, header, branch writers, write log, the state of `<dst>` | nothing written |
| 2. Header | the header of `<dst>` (hash and chunks lines of the target, `rehash-of`), in one durable write | a header and no object; not done |
| 3. Copy | new objects in `<dst>`, with the temp files in `rehash-tmp`; then the commit objects; then a sync of the new chunk store | objects in `<dst>`; not done; the next run starts again from the first value, and objects that are there are hits |
| 4. Switch | one commit of the branch of `<dst>` (`--branch`, default this host), whose head is the new head commit; then each other kept ref, made from the commit of the switch | the commit and some of the refs; not done; the next run commits the branch again and makes the refs that are not there |
| 5. Done | the tag `sys/rehash-done` | a done copy |
| 6. Report | `rehash-tmp` is removed; the report | done |

The temp files of a directory store are in `<dst>/rehash-tmp/`. The temp files
of an S3 store are in the folder `rehash-tmp` of that store on this machine.

An error that is not a crash (a damaged object or a failed read in `<src>`, a
failed write in `<dst>`) removes `rehash-tmp` before the command returns. The
message says that the copy is not done and that the same command finishes it.

### Conversion

- Each value (a file content, and a spilled xattr value) is read from `<src>`
  with verified reads and streamed, in windows of 1 MiB, into a `FileWriter` of
  `<dst>`. That store is open with the target hash and the target chunk
  profile. Thus a file gets the key of a fresh write of its bytes under the
  target hash and profile. The tree is not translated node by node, because
  the manifest node cuts depend on the IDs (`is_cut`).
- The objects that hold keys are translated: the pages of the manifest lists
  and the root record. Each key is replaced by its new key.
- The five map trees are rebuilt: each old tree is read in key order with a
  cursor, each value is translated, and the entries go into a
  `prolly::Builder` of `<dst>` with the boundary salt of the store (see
  [metadata-maps.md](metadata-maps.md)).
- Directory entry keys (the directory inode number and the name) and inode
  records are not content addresses. They are copied and do not change.
- Each value is written to `<dst>`, also one whose key already has the target
  tag: `<dst>` has none of them.
- Each read is verified with the hasher of the tag of the object. A damaged
  object, a missing object or an unknown tag stops the run before the switch.
  The error names the node kind and the cause.
- The refcount rows get the new keys and are sorted by them in temp files (49
  bytes per row: new key, count, row index), with fixed RAM (a 4 MiB sort
  chunk, at most 32 merge inputs of 64 KiB each). Rows that get one new key
  are merged. A row whose object is missing is dropped, and the report counts
  it.
- One new commit object is written for each live commit, parents first.

### Old-to-new map

- The map gives the new key of a (node kind, old key) that the run already
  did, so a value that many inodes, roots or refs share is done once. Its keys
  are files and nodes, not chunks: chunks dedup by themselves under the target
  hash.
- A miss only costs a write with the same result. So a map that a crash lost
  or cut is safe, and each run makes a new map file.
- On disk: one file in the temp folder of the run, an open-addressing table of
  67-byte slots (kind, old key, new key). A new file has 2^16 slots (4.4 MB). At
  half load it grows to twice the slots. So a distinct key costs 134 to 268
  bytes of disk.
- In RAM: a direct-mapped cache of `CACHE_SLOTS` (2^14) slots, about 1.1 MB. It
  is made once and does not grow with the number of keys.

### Memory and disk

- RAM does not grow with the object count during the copy. One path of nested
  values is open at a time (root record, map, manifest list, content), with one
  1 MiB read window, one reader and one writer each. In addition there are the
  map cache and the fixed buffers of the refcount sort. No value and no map is
  read into RAM whole.
- RAM grows with the count of refs: one live commit for the head and each
  distinct ref target, about 100 bytes each plus 4 bytes per live parent (at
  most 255 parents). The listing of the refs holds, for each ref, its name,
  its note (at most 8 KiB) and its commit record. The copy of the commits
  reads each commit again, one at a time, and keeps only the old-to-new map
  of the commits (about 70 bytes each). The parents-first walk keeps at most
  one stack frame of 16 bytes per live commit, whatever the count of parents.
- Disk: `<dst>` needs room for a full copy of the live data. `<src>` is not
  changed, so it keeps its own space. The report shows the disk usage of both.
- Time: a copy to SHA-256 on a CPU without SHA instructions runs at about
  250 MB/s per core for the hash, plus zstd. A large store can take hours. The
  progress lines show where the run is.

### Dry run

`--dry-run` takes the same lock and makes the same checks of `<src>`, so it
refuses what a real run refuses. Then it reads and verifies the live trees
through a read-only open and writes nothing: no `<dst>`, no temp files in
`<src>`. Its old-to-new map is the on-disk map of a real run, in a new
directory of the system temp dir (`TMPDIR`, not the store), removed at the end.
So a value that files, roots or refs share is read and counted once, as in a
real run. The map takes about 134 bytes per distinct key there. Where the temp
dir is a RAM file system (tmpfs), the map is in RAM: for a large store, set
`TMPDIR` to a directory on a disk. It reports the values read and verified,
and the objects of another hash with their bytes. That count is an estimate of
how many objects change their hash; a real run writes each value.

### Report

Progress lines go to stderr: one line at each step (`rehash: checks passed`,
`rehash: header of the new store written`, `rehash: synced`, `rehash: switch`,
`rehash: refs: N more refs copied`, `rehash: copy done`), and a line of the
copy every 5 s (`rehash: copy: root i of n: ...`). The report on stdout has
these lines:

- `Rehash to <hash>, chunk profile <profile>: N roots (M refs), copied into <dst>.`
- `Read: ...`: the values and bytes read. Each object read was verified.
- `Written: ...; objects put: ...`: the values written, and the objects put
  with their bytes before compression.
- `Stale refcount rows dropped: ... The source store was not changed.`
- `store disk usage: ...`: the bytes and packs of the source and of the copy.

## Where the objects go

A front that writes holds one engine writer: it has a lease, and no branch. A
front that only reads holds one engine reader of each pack, and makes no
lease. The front keeps no cache of objects: a read gives the bytes that were
asked for, and no more.

The engine puts the objects into packs. Each pack has one writer, and the
collector deletes it (see
[What is in the store](storage-many-writers.md#what-is-in-the-store)). The
earlier pack store of this crate, with its own index, GC and compaction, is
removed.

- An object is at most `Tuning::max_object` bytes: 1 MiB, or the max chunk of
  the profile when that is more (at most 16 MiB). A longer object is the error
  `TooLarge`.
- A writer finds an object in its own objects and in the tables of the
  packs, with no read of the backend.
- The front has no GC of its own. The collector of the engine
  (`storage_engine::collect`, run by `slicefs gc` and by the mount thread) is
  safe beside the front because of the leases and the holds of the engine
  (see [Collect](storage-many-writers.md#collect)).

## Compression

Each object is stored as it is, or as one zstd frame when that frame is more
than 1/16 smaller. The ID is the hash of the uncompressed bytes, so
compression has no effect on dedup.

- The default zstd level of the front is 1 (`Options::zstd_level`). The level
  0 is the default level of zstd (3), not "no compression". A level that zstd
  does not know is refused.
- An object above 1 MiB (`BIG_OBJECT`, a chunk of a big-chunk profile) is
  compressed in one shared buffer under a lock, so big objects compress one at
  a time.

## Durability

- `ChunkStore::put` stores an object. The object is durable after
  `ChunkStore::sync`: after Ok, each earlier put is in a durable pack
  (`Writer::flush`).
- `ChunkStore::commit_branch` first makes durable each object that the front
  put, then moves the head of the branch (`BranchLog::commit`). Thus a commit
  never refers to an object that is not durable.
- `ChunkStore::close` makes the objects durable and gives the lease back.
- When the lease is lost, each later write is an error.
- In the engine, a publish and a commit first make the data durable and prove
  that the root is there. Only then is the new commit visible (see
  [Where objects are found](storage-many-writers.md#where-objects-are-found)).

The write log of a mount and its replay are in [write-log.md](write-log.md).

## Where to read more

- [storage-many-writers.md](storage-many-writers.md): the packs, the leases,
  the journal of a machine and the collector of the engine.
- [storage-backends.md](storage-backends.md): the traits of the storage and the
  backends.
- [store-format.md](store-format.md): the store header and its flags.
- [metadata-maps.md](metadata-maps.md): the metadata maps.
