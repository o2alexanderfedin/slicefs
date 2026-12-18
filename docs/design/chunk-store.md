# Chunk store: FastCDC chunks and tagged object IDs

The `ChunkStore` of SliceFS is a front (a layer with the object calls of
SliceFS) over the storage engine
(`crates/chunk-store/src/engine.rs`). All parts of SliceFS use it to store
file content and metadata nodes. The engine keeps the objects in packs (see
"Where the objects go" below).

The crate has four parts:

- the front (`engine`);
- the file layer (`file`): it cuts a stream of bytes into chunks and keeps a
  tree of manifests;
- the lock shim, with its check of the lock rank (`sync`);
- the recorder of lock times (`lock_stats`).

The hashers, the chunk profile and the external sort are in the crate
`object-core`. The crate `chunk-store` exports them again.

## Goals

- Chunks: FastCDC v2020, average 8 KiB (min 4 KiB, max 32 KiB). The minimum
  is one 4 KiB disk block. In a measurement, a min of 2 KiB stored less than
  1 % less data on source trees and tars, and made 5-9 % more chunks.
- One chunk profile (min/avg/max) for each store: `Options::profile` (a
  `ChunkProfile`). `ChunkStore::profile` gives it back. The command
  `store create` sets it for a new store (`--chunk-profile MIN/AVG/MAX`, in
  KiB). The store
  header keeps it in the line `chunks`, with the ro_compat flag
  `chunk-profile` (see [store-format.md](store-format.md)). The store header
  is the object under the tag `sys/format`. The default is 4/8/32 KiB. The max
  is at most 16 MiB (`ChunkProfile::MAX_LIMIT`). This limit sets the largest
  size of the stream buffer (see "Memory of a stream" below). The profile is
  fixed when the store is made: SliceFS refuses `--chunk-profile` with
  another profile. The five measured profiles (max up to 512 KiB) are in
  [chunk-profiles.md](../research/chunk-profiles.md).
- SliceFS cuts the metadata values (`metadata::store_io`) with the same
  profile as file data. The cuts of the manifest nodes (`LEAF_ENTRIES`,
  `NODE_MIN`, `is_cut` on IDs) do not change with the profile.
- Object ID: one tag byte that names the hash, then the hash of the bytes
  before compression, all 256 bits. That is 33 bytes in all, the size of the
  `ObjectKey` of the metadata. The collision strength is 128 bits. The default
  hash is BLAKE3. The store must work as a global, decentralized store. Thus
  the IDs keep all bits of the hash and name the hash (see "Object IDs and
  the hash").
- One hash for each store, fixed when the store is made.
- Compression: zstd, for each object, only when the object becomes smaller
  (see "Compression").
- A commit refers only to objects that are durable (see "Durability").

## Objects

| Kind | Content | Made by |
|---|---|---|
| chunk | file data, one FastCDC chunk | file writes |
| node | serialized metadata: a tree node of a metadata map, a manifest node, a page of a manifest list, a root record, a commit | commit |

The address of an object of each kind is a tagged hash of its bytes (33
bytes, type `ObjectId`). The ID comes from the bytes only. Thus a chunk and a
node with the same bytes are the same object.

`ChunkStore::put` stores an object with no links. `ChunkStore::put_kind`
stores an object of a kind and records its links. The collector of the engine
uses these links. Kind 0 is a chunk (no links). Kind 1 is a manifest node
(`K_SFM`).

### File manifest

A file is an ordered list of `(ObjectId, length u64)` entries (41 bytes
each). The file offset of an entry is the sum of the lengths before it.

- The content sets where the list is cut into nodes, as for the chunks: a
  node ends after an entry whose ID matches a bit pattern (1 entry in 512),
  with at least 64 and at most 4,096 entries. An index node holds
  `(ObjectId of the node, byte length of its range)`, cut the same way. The
  tree has the number of levels that it needs. A read finds its range with a
  binary search on the start offsets at each level.
- The reason for cuts by content: with a fixed count per node, a chunk that
  is added or removed near the start moves all later entries, so SliceFS
  stores all later nodes again. With content cuts, the nodes are the same
  again after the next cut. A test with 200,000 chunks checks that one entry
  that is added or removed at the start gives at most 6 new nodes.
- The size of the file is in the inode.

### Splice

`chunk_store::file::splice` stores a changed file as a new root, and it does
not read the whole file. The inputs are the old root, the length `keep` of the
old bytes that stay, the changed ranges, the new length and a source of the
new bytes. The overlay of an open file (the record of the changed ranges of a
file that is changed in place, `crates/slicefs/src/filesystem.rs`) gives these
inputs.

- Restart: FastCDC starts again at the largest old cut strictly below the
  first changed byte. An old cut exactly at the first changed byte is not
  safe: a cut at a byte depends on that byte, so a write that starts there can
  move it.
- Return to the old cuts: after each new chunk end, the splice goes back to
  copy mode (it copies old entries by ID) if the end is after the changed
  bytes and is a usable old cut. The
  old cut at the end of the old content is usable only if the size and the
  tail do not change. From there, the splice copies the old entries by ID.
- Use of whole nodes: in copy mode, a whole old manifest node that ends
  before the next change goes one level up as one entry. Thus the splice does
  not read its entries one by one.
- Zero shortcut: a range of the max chunk size of the store (32 KiB at the
  default profile) that has no change and that has only zeros (after `keep`,
  or old zero chunks) becomes the zero chunk of the store, with no read and
  no hash. FastCDC cuts a run of zeros into chunks of the max size.
- The output key is always the key of a full `FileWriter` write of the same
  bytes. The cuts of the chunks do not change with the write history: the
  same bytes give the same chunks, so there is no forced cut. On long
  repeated data that is not zero, FastCDC finds no old cut where the splice
  can go back to copy mode. Then a splice can cut again up to the end of the
  file. The CPU time then increases with the file size, but the memory stays
  fixed: one piece of at most 2 x max of the store profile and one decoded
  node per tree level.

### Memory of a stream

A `FileWriter` keeps the bytes that are not cut yet in blocks of 1 MiB. It
cuts a chunk when it holds `max` bytes. The first chunk of FastCDC ends in the
first `max` bytes, and no later byte can move it. Thus a stream holds less
than `max` plus one block. This is about 17 MiB at the 16 MiB limit of `max`.

A write step makes a clone of the writer. The clone shares the full blocks.
It copies only the last block (1 MiB at most). Thus a step does not make the
buffer two times larger.

A chunk above 1 MiB is in more than one block. Thus the cut copies it into
one scratch buffer for the whole process. Only one such cut runs at a time.

`--dirty-budget` does not count this memory. The memory has a limit. It is
not O(file size). For N files that stream at the same time, the total is N
times that memory. For example, 8 streams with 16 MiB chunks use about
140 MiB, in addition to the dirty budget.

### Metadata on the chunk store

The four metadata maps (manifest, xattr, inode and directory) are
prolly trees (search trees whose node cuts come from the content, see
[metadata-maps.md](metadata-maps.md)). A tree node is one
object of the chunk store. SliceFS stores a metadata value (`put_value`) as a
file: FastCDC chunks under a manifest. The root record, the commit and the
pages of a manifest list are not values: each one is one engine object of its
own kind. The key of a directory entry is the inode number of the directory
and the name (SliceFS stores no object for it).

The metadata and the file content use the same `ChunkStore`. A commit of a
branch (`ChunkStore::commit_branch`) first makes each object that the front
put durable. Then it moves the head of the branch (see "Durability").

## The hash-only front

`ChunkStore::hash_only` makes a front that gives the object IDs of a writer
front, with no writer, no lease and no write to the store
(`crates/chunk-store/src/hash_only.rs`). The IDs come from the hash and the
chunk profile of `Options`. A put computes the ID of the object. The front
keeps the object readable only when its `Keep` asks for it:

| `Keep` | The objects that the front keeps readable |
|---|---|
| `All` | Every object. This is the front of the metadata maps, which read their nodes back while they build a tree. |
| `Nodes` | The objects of `put_kind` with a kind other than 0 (the file manifest nodes), not the plain chunks of `put`. |
| `Nothing` | No object. Each read gives `Error::Missing`. |

The kept objects are files on host scratch, one file per object, in a new
directory of the front below `Options::scratch`. A hash-only front needs this
directory. The directory is removed when the front is dropped. There is no index of
the kept objects in RAM, so the RAM of the front does not grow with the tree.

The seed repeat uses this front (#623). When the tag of `--name` is there,
`seed` and `slicefs import` build the tree of the source on two hash-only
fronts (`open::hash_only_fronts`): the front of the metadata nodes
(`Keep::All`), and the front of the file content (`Keep::Nothing`, or
`Keep::Nodes` with `--tar-view`). The hash, the chunk profile and the
boundary salt come from the store header. Then the command compares the tree
with the tree of the tag. Thus a repeat of the same tree writes nothing into
the store, and a tag of another tree is refused before any write.

## Object IDs and the hash

```
ObjectId = tag (1 byte) | digest (32 bytes)
```

- The tag names the hash: `0x1e` is BLAKE3-256 (the multihash code of BLAKE3),
  and `0x12` is SHA-256 (the multihash code of sha2-256). Every hash gives 32
  bytes; there are no digests of other lengths. The metadata key (`ObjectKey`)
  holds the same 33 bytes. Thus manifest entries and roots also name their
  hash, and a peer (another machine that reads the store) can verify the
  content that a key refers to.
- A hash is an `ObjectHasher` (name, tag, digest). The hashers are in
  `crates/object-core/src/hash.rs`, and `chunk-store` exports them again as
  `chunk_store::hash`. The build knows a fixed list of them
  (`hasher_by_name`, `hasher_by_tag`): `blake3-256` (tag `0x1e`) and `sha256`
  (tag `0x12`).
- SHA-256 comes from the `sha2` crate. At run time it uses the SHA-NI
  instructions on x86_64 or the ARMv8 SHA2 instructions on aarch64, if the CPU
  has them. On a CPU without them it uses the software code: about 250 MB/s
  per core.
- A store has one hash for all its life. The store header has the line
  `hash <name>`, and the caller gives that hasher to the front when it opens
  the store (`Options::hasher`, default BLAKE3-256). A store with the hash SHA-256 has
  the incompat header flag `hash-sha256` (see
  [store-format.md](store-format.md)). The header is written one time only.
  Thus the flag is in the header from its first write.
- SliceFS refuses `slicefs mount --hash <name>` with a hash that is not the
  hash of the store: "The hash of a store is fixed
  when the store is made: copy the store with `slicefs rehash --to <name>`".
  `slicefs store create --hash <name>` on a store with another hash is
  refused too, with the text of `store create`: `{store}: the store exists with other settings: {diffs}. Nothing was written. These settings are fixed when the store is made.`
  SliceFS refuses an unknown name and gives the list of the known names.
- Verification: the engine checks each object with the hash of the store. An
  ID with the tag of another hash is never right. An ID with a tag that the
  build does not know is the error `UnknownHash` (a damaged or newer store),
  never a panic.
- To change the hash, `slicefs rehash` writes a copy of the whole store with
  another hash (see "Rehash" below).
- Keys that are not content addresses do not change with the hash: the key of
  a directory entry is the inode number of the directory and the name.
- The cut of the manifest nodes (`is_cut`) looks at the last 4 digest bytes,
  never at the tag.

## Rehash

```
slicefs rehash --to <hash> [--chunk-profile MIN/AVG/MAX] [--dry-run] <src> [<dst>]
```

A store has one hash and one chunk profile for all its objects. Thus the
command does not change the hash or the chunk profile of a store. It writes a copy `<dst>` of the store `<src>`
with another hash, another chunk profile, or both. Before the copy, the
command completes the recovery of `<src>` that is not done yet (see "Recovery
of the source" below). Apart from that recovery, the command only reads
`<src>`. The default values of `--to` and
`--chunk-profile` are the values of `<src>`. At least one of them must be
different (if not, the command says that `<src>` already has them). `<dst>` is
a new path, an empty directory, or the unfinished copy of this `<src>` with
the same options. `<dst>` is necessary, but not with `--dry-run`.

The command writes every live value of `<src>` into `<dst>`: the tree of the
head commit and the tree of the commit of every kept ref (a branch, a tag, a
pin or a temporary branch). An expired temporary branch is also kept, so the
copy loses no data. The expiry pass of `<dst>` removes it, as in `<src>`.
`<src>` does not need a head: a store with no branch of this host has none.
Each live commit gets a new commit
object in `<dst>` with its new tree, its time, node and message, and its
parents. A parent that is a live commit gets its new hash: the copy does each
live parent before its child (parents first). A parent that is not a live
commit keeps its old hash. That object is not in `<dst>`, so a read shows it
as pruned. After the run, each object of `<dst>` has the tag of `<hash>`, its
bytes are cut with the target profile, and the files and the refs are the
same. `<dst>` keeps the node ID and the boundary salt of `<src>`: the commit
objects carry the node ID, and the salt is the key of the metadata trees.

The copy writes new packs and new snapshot objects under the hash of
`<dst>`. Each copied tag gets a new snapshot object (see "Snapshot object" in
[store-format.md](store-format.md)). A copied pin or branch gets no snapshot
object. No key of the old hash stays in `<dst>`: no name under `pack/` or
`snap/` of `<dst>` is a name of `<src>`. The engine of the copy is
`metadata::rehash` (it reads one `ChunkStore` and writes
another), and the command is `crates/slicefs/src/rehash.rs`.

### Checks

- The command holds the shared store lock of `<src>` (`header::lock_read_mount`)
  from the start to the end. Thus `slicefs gc` and the collector of a mount do
  not run a round at the same time.
- It takes no lock of `<dst>`. The copy holds the lease (the right of one
  writer to write a branch) of the branch of `<dst>`. Thus a second run into
  the same `<dst>` stops with the text of a held lease, and changes no file.
- A branch of `<src>` that a live writer holds (a mount on this or another
  machine) is in use. The command refuses with
  `<src> is in use: branch <name> is held by a live writer (a mount on this or another machine); stop that mount, then run the command again`.
- It refuses a `<src>` that this build may not write (an unknown ro_compat or
  incompat flag): the copy would lose that flag.
- It refuses an unknown target hash, a path that is not a store, a `<dst>` that
  is the source, a `<dst>` that exists and is not a copy of `<src>`
  (`<dst> exists and is not a copy of <src>`), and an unfinished copy with another
  hash or profile than the ones asked for.
- It holds the commit of each kept ref of `<src>` until the end, so that no
  collector frees what the run reads. It lists the refs again before the done
  tag (step 5); a new ref, a ref that moved or a ref that is gone stops the
  run.
- A `<dst>` that is a done copy of `<src>` is not changed: the command says so
  and stops (after the copy was done, a mount can write it).

### Recovery of the source

Before the copy, the command completes the recovery of `<src>` that is not
done yet. It examines each branch and each temporary branch of `<src>`, and
the branch of this host.

- A branch with a lease: if the writer is dead, the command ends the lease
  with the rule that the open of a branch uses (`RefMap::end_dead`). If the
  writer is live, or if it is a writer of another machine and no proof shows
  that it is dead, the command refuses the run (see "Checks").
- A branch whose write log on this machine has requests that no commit has:
  the command replays the log onto the head of the branch and commits it with
  `mount_target::recover_pending_log`. A mount start, `root commit` and
  `root keep` use the same path. Thus the commit is the commit that a mount
  would make. The line
  `Replayed N request(s) from the write log of the branch ...` goes to stderr.

A crash during the recovery leaves the write log, as a crash during a mount
start does. The next run replays it. The command does not see a write log on
another machine. `--dry-run` does no recovery.

### The unfinished copy

The header of `<dst>` has the line `rehash-of <node ID of src>` from its first
write. The create-once tag `sys/rehash-done` is made last. Each open of a store
with a `rehash-of` line and no `sys/rehash-done` tag (a mount, `scrub`,
a command) is refused with
`the copy of rehash into <dst> is not done: run the same slicefs rehash command again`.

### Steps and crash states

A run has these steps. Each row says what stays after a crash that occurs
after the step. In each case, a second run of the same command completes the
job.

| Step | What it does | A crash after it leaves |
|------|--------------|-------------------------|
| 1. Checks | lock, header, the recovery of `<src>` (live writers, replay of write logs), the state of `<dst>` | nothing in `<dst>`; a recovery commit in `<src>` is durable, and a write log that was not replayed stays for the next run |
| 2. Header | the header of `<dst>` (hash and chunks lines of the target, `rehash-of`), in one durable write | a header and no object; not done |
| 3. Copy | new objects in `<dst>`, with the temp files in `rehash-tmp`; then the commit objects; then a sync of the new chunk store | objects in `<dst>`; not done; the next run starts again from the first value, and the store keeps the objects that are there (a dedup hit) |
| 4. Switch | one commit of the branch of `<dst>` (`--branch`, default this host). The head of this commit is the new head commit. If `<src>` has no branch of this host (a store with only tags), the commit goes to the holder branch. The holder branch is the temporary branch `tmp/<uuid>`, and its UUID is the node ID of the store (the copy has the node ID of `<src>`). It is not a kept ref. Its head is then the new commit of the first ref. After the commit, each other kept ref is made from the commit of the switch. A tag writes one new snapshot object. If `<src>` has no ref, the run makes no commit and no ref | the commit and some of the refs; not done; the next run commits the branch again and makes the refs that are not there |
| 5. Done | the tag `sys/rehash-done` | a done copy |
| 6. Report | `rehash-tmp` is removed. If there is a holder branch, it is deleted. Then the report is made | done; a crash before the delete leaves the holder branch. This branch is already expired, so the next expiry pass of the copy removes it. The same command again also removes it |

The temp files of a directory store are in `<dst>/rehash-tmp/`. The temp files
of an S3 store are in the folder `rehash-tmp` of that store on this machine.

An error that is not a crash (a damaged object or a failed read in `<src>`, a
failed write in `<dst>`) removes `rehash-tmp` before the command returns. The
message says that the copy is not done and that the same command completes
it.

### Conversion

- The run reads each value (a file content, and an xattr value that is stored
  as a value of its own, a "spilled" value) from
  `<src>` with verified reads. It streams the value, in windows of 1 MiB, into
  a `FileWriter` of `<dst>`. That store is open with the target hash and the
  target chunk profile. Thus a file gets the key of a new write of its bytes
  with the target hash and profile. The run does not translate the tree node
  by node, because the cuts of the manifest nodes depend on the IDs
  (`is_cut`).
- The run translates the objects that hold keys: the pages of the manifest
  lists and the root record. It replaces each key with its new key.
- The run builds the four map trees again: it reads each old tree in key
  order with a cursor, translates each value, and puts the entries into a
  `prolly::Builder` of `<dst>` with the boundary salt of the store (see
  [metadata-maps.md](metadata-maps.md)).
- The keys of directory entries (the inode number of the directory and the
  name) and the inode records are not content addresses. The run copies them,
  and they do not change.
- The run writes each value to `<dst>`, also a value whose key already has the
  target tag: `<dst>` has none of them.
- The run verifies each read with the hasher of the tag of the object. A
  damaged object, an object that is not there, or an unknown tag stops the run
  before the switch. The error names the node kind and the cause.
- The run writes one new commit object for each live commit, parents first.

### Old-to-new map

- The map gives the new key of a (node kind, old key) that the run already
  did. Thus the run does a value that many inodes, roots or refs share only
  one time. Its keys are files and nodes, not chunks: a chunk that occurs again
  gets the same ID under the target hash, so the store keeps one copy.
- A key that is not in the map only costs a write with the same result. Thus
  a map that a crash lost or cut is safe, and each run makes a new map file.
- On disk: one file in the temp folder of the run, a hash table of 67-byte
  slots (kind, old key, new key). A key that finds its slot full goes to the
  next slot. A new file has 2^16 slots (4.4 MB). At
  half load it grows to two times the slots. Thus a distinct key uses 134 to
  268 bytes of disk.
- In RAM: a direct-mapped cache of `CACHE_SLOTS` (2^14) slots, about 1.1 MB. It
  is made once and does not grow with the number of keys.

### Memory and disk

- RAM does not grow with the object count during the copy. One path of nested
  values is open at a time (root record, map, manifest list, content), with one
  1 MiB read window, one reader and one writer each. In addition there is the
  map cache. The build of the snapshot object of a tag uses the fixed
  buffers of `Tuning::snapshot` (its pages and its external sorts). They do
  not grow with the tree. No value and no map is read into RAM as a whole.
- RAM grows with the count of refs: one live commit for the head and each
  distinct ref target, about 100 bytes each plus 4 bytes per live parent (at
  most 255 parents). The list of the refs holds, for each ref, its name, its
  note (at most 8 KiB) and its commit record. The copy of the commits
  reads each commit again, one at a time, and keeps only the old-to-new map
  of the commits (about 70 bytes each). The walk in the order "parents first"
  keeps at most one stack frame of 16 bytes per live commit, for any count of
  parents.
- Disk: `<dst>` must have space for a full copy of the live data. `<src>` keeps
  its own space (only a recovery commit can add to it). The report shows the
  disk usage of both.
- Time: a copy to SHA-256 on a CPU without SHA instructions runs at about
  250 MB/s per core for the hash, plus zstd. The copy of a large store can
  take hours. The progress lines show the position of the run.

### Dry run

`--dry-run` takes the same lock and does the same checks of `<src>`, but it
does no recovery: it ends no lease and replays no write log. Its report has
one line for each branch whose write log a real run replays. This line gives
the count of requests (the counts of the dry run do not include these
requests). The report also has one line for each branch with a lease (a real
run refuses this branch if its writer is live). Then it reads and verifies the live trees
through a read-only open, and it writes nothing: no `<dst>`, no temp files in
`<src>`. Its old-to-new map is the on-disk map of a real run, in a new
directory of the system temp dir (`TMPDIR`, not the store), removed at the end.
Thus the run reads and counts once a value that files, roots or refs share,
as a real run does. The map takes about 134 bytes per distinct key there. Where the temp
dir is a RAM file system (tmpfs), the map is in RAM: for a large store, set
`TMPDIR` to a directory on a disk. It reports the values read and verified,
and the objects of another hash with their bytes. That count is an estimate of
the number of objects that get a new hash; a real run writes each value.

### Report

Progress lines go to stderr: one line at each step (`rehash: checks passed`,
`rehash: header of the new store written`, `rehash: synced`, `rehash: switch`,
`rehash: refs: N more refs copied`, `rehash: copy done`), and a line of the
copy every 5 s (`rehash: copy: root i of n: ...`). The report on stdout has
these lines:

- `Rehash to <hash>, chunk profile <profile>: N roots (M refs), copied into <dst>.`
- `Read: ...`: the values and bytes that the run read. The run verified each
  object that it read.
- `Written: ...; objects put: ...`: the values that the run wrote, and the
  objects that it put, with their bytes before compression.
- `The source store was not changed.` If the run replayed a write log, this
  line is replaced by
  `The source store got the recovery commit of N branch(es) first, as a mount start makes it; the copy has those writes.`
- `store disk usage: ...`: the bytes and packs of the source and of the copy.

## Where the objects go

A front that writes holds one engine writer with a lease. The writer has no
branch, or it is the writer of a branch. A front that only reads holds one
engine reader of each pack, or the reader of one commit, and makes no lease.
The front keeps no cache of objects: a read gives the bytes that were asked
for, and no more.

The engine puts the objects into packs. Each pack has one writer. The
collector deletes packs (see
[What is in the store](storage-many-writers.md#what-is-in-the-store)). The
earlier pack store of this crate, with its own index, GC (garbage collection)
and compaction, is removed.

- An object is at most `Tuning::max_object` bytes: 1 MiB, or the max chunk of
  the profile when that is more (at most 16 MiB). A longer object is the error
  `TooLarge`.
- To check if the store has an object, a writer looks at its own objects and
  at the tables of the packs. It does not read the backend for this.
- The front has no GC of its own. `slicefs gc` and the mount thread run the
  collector of the engine (`storage_engine::collect`). The leases and the
  holds (the claim of a reader on a commit) of the engine make it safe to run
  the collector at the same time as the front (see
  [Collect](storage-many-writers.md#collect)).

## Compression

The engine stores each object as it is, or as one zstd frame when that frame
is more than 1/16 smaller. The ID is the hash of the bytes before
compression, so compression has no effect on dedup (the store keeps one copy
of the same bytes).

- The default zstd level of the front is 1 (`Options::zstd_level`). The level
  0 is the default level of zstd (3), not "no compression". A level that zstd
  does not know is refused.
- The engine compresses an object above 1 MiB (`BIG_OBJECT`, a chunk of a
  profile with big chunks) in one shared buffer under a lock. Thus big objects
  compress one at a time.

## Durability

- `ChunkStore::put` stores an object. The object is durable after
  `ChunkStore::sync`: after Ok, each earlier put is in a durable pack
  (`Writer::flush`).
- `ChunkStore::commit_branch` first makes each object that the front put
  durable. Then it moves the head of the branch (`BranchLog::commit`). Thus a
  commit never refers to an object that is not durable.
- `ChunkStore::close` makes the objects durable and gives the lease back.
- When the front loses its lease, each later write is an error.
- In the engine, a publish and a commit first make the data durable and prove
  that the root is there. Only then is the new commit visible (see
  [Where objects are found](storage-many-writers.md#where-objects-are-found)).

The write log of a mount and its replay are in [write-log.md](write-log.md).

## Chunk index layouts: measured (#110)

Issue #110 asks if the chunk index needs a new layout. This section gives
measured numbers for two options of the issue and the method of the runs.
Option 1 is a set of shards by id range. Option 2 reads filters and fences from
mapped run files. The product code did not change for the measurement.

This section does not decide to build an option. It does not rank the options.
The owner decides on #110. Phase 57 (the store index at scale) reads these
numbers for the shard layout and the filter layout of the store index.

### The current layout

This is the index of the engine as `crates/storage-engine/src/index.rs` has it
at the commit of the runs (`fa7ec613`).

- New entries go into a map in RAM. `Tuning::index_in_ram` sets its size. The
  value is 32,768 entries by default. A full map becomes a sorted run in a
  scratch file.
- A scratch file has no name in the folder after it is open. Nothing stays when
  the process ends. The index is made again from the pack tables at each open.
  Thus a new index layout is not a change of the store format.
- A run file has blocks of 64 entries. An entry is 54 bytes: a 33-byte id and
  21 bytes of place. A block ends with a 16-byte hash.
- The filter of a run has parts of 4 KiB, with 10 bits for each id and 7 probes
  for each id. The fences are pages of 4 KiB. Level 1 of the fences holds the
  first id of each block. Each higher level holds the first id of each page of
  the level below it. Each filter part and each fence page ends with a 16-byte
  hash.
- A lookup reads the map in RAM first. Then it reads the runs, the newest run
  first. In one run it reads the filter part, then the fence pages, then the
  block.
- The filter parts and the fence pages are read with `pread` into a page cache.
  The budget of the cache is `Tuning::index_cache` bytes for each index. The
  value is 16 MiB by default. Each page is checked by its 16-byte hash when it
  is read. Blocks are read with `pread` and are checked by their hash. They do
  not go into the page cache. Nothing is mapped.
- Two neighbouring runs are put together when the older run has fewer than
  twice the entries of the newer run. A map in RAM that is full first becomes a
  run in a file.

Some statements of #110 are not true since #227. Issue #110 says that RAM holds
about 1.36 B of Bloom filters and page fences for each object, and that the
entries stay in mapped run files. Since #227, the filter parts and the fence
pages are in the scratch file behind the budget of the page cache. The run
files are read with `pread`. They are not mapped. The sections
"Index on disk (#85)" and "Index results (#85)" that #110 names are no longer
on this page. They went away with the old pack store.

### Method

The generator is the script
[benchmarks/index-bench/layouts.sh](../../benchmarks/index-bench/layouts.sh).
It runs the `layouts` mode of `index-bench`, and `table.py` writes the tables.
The command of the result runs is:

```
IB_SIZES="10000000 100000000" IB_ROUNDS="1 2" IB_LOOKUPS=50000 IB_PASSES=3 \
  IB_BATCH=1000,100000 IB_LATENCY=0,10,40 IB_SHARDS_SMALL=16,64,256 \
  IB_SHARDS_LARGE=64 INDEX_BENCH_TIMEOUT=5400 \
  benchmarks/index-bench/layouts.sh all OUT
```

The 100M cases ran as two jobs, one for round 1 and one for round 2. The other
settings were the same. The raw JSON files, the outcome of each case, `run.log`
and `tables.md` are in the folder of the phase, under
`.planning/phases/62-chunk-index-layout-measurement/runs`.

**Machine.** The host is a Mac with an Intel Xeon W-3245 CPU (32 cores, 192 GiB
of RAM), macOS 26.2. The Linux cases ran in the Docker VM of OrbStack (cgroup
v2, kernel 7.2.12-orbstack, 32 CPUs, 15.68 GiB of RAM). Other containers share
that VM. The host was busy while the cases ran. Its load average was 20.59 to
55.70 at the start and the end of the cases. The 1-minute load of the VM was 0.58
to 2.10. MemAvailable of the VM was 14760 to 14872 MiB at the start of each case.
There was no quiet-machine gate.

**Commit.** The Linux cases ran with the bench built from the working tree of
the host. The JSON files of these cases show the commit as `unknown`, because
the container has no repository. `run.log` has the host commit of each case:
`fa7ec613` for the 10M cases and for the emulator runs, and `ee23bd50` for the
100M cases. The bench source, `crates`, `vendor` and `Cargo.lock` are the same
in the two commits (an empty `git diff`). At the start of each 100M case,
`run.log` shows one changed tracked file in the working tree. The two feasibility
runs that give the macOS rows of IDX-01 have the commit `f22f3f2e`.

**Load.** The index has 10,000,000 ids or 100,000,000 ids. The bench makes the
ids one at a time. It builds the index with the engine code (`index::settle`
and `index::find`) and the product values: 32,768 entries in the map in RAM and
a page cache of 16 MiB. A lookup pass has 50,000 hit ids (spread over the whole
id range) and 50,000 miss ids (ids that are not in the index). The Linux rows
use 50,000 lookups. The macOS rows of IDX-01 come from the feasibility runs of
plan 62-01 (20,000 lookups, 1 pass, commit `f22f3f2e`). The macOS rows of
IDX-02 and IDX-03 come from the emulator runs (the default of 200,000 lookups,
3 passes).

**Order of the cases.** For each size, there are two rounds. Each round has
three cases, one at a time in the VM. The order is: a free case (no cgroup
limit), a capped case (a cgroup memory limit), a shards case (no limit). The
free case measures the layouts, IDX-02 with 1 shard and IDX-03 with the `dir`
backend. The capped case measures the same layouts under the limit. The shards
case measures IDX-02 and IDX-03 for 16, 64 and 256 shards at 10M, and for 64
shards at 100M. Then the emulator runs follow, on the host, at 10M.

**Interleaved A/B passes.** The layouts are looked up on the same run files.
There is one warm-up pass of each layout, which is not recorded. Then there are
3 measured passes. In each pass, the layouts run one after the other, and the
order of the layouts is reversed in every second pass. Each pass has the hit ids
first and then the miss ids. Each answer is checked. A wrong answer ends the run
with an error. A value in the tables is a median with [minimum-maximum] over the
passes of all rounds. The last column, `runs`, is the count of rounds (result
files) that give the value.

**Memory limit.** A capped case uses the rule: limit = anon memory after the
passes of the free case of round 1, plus the size of the bench binary, plus half
of the filter and fence bytes (`side_bytes`). The result is rounded up to a
whole MiB. The limit is 35 MiB at 10M (anon 25493504 B) and 114 MiB at 100M
(anon 28368896 B). It is the same in both rounds. The pressure evidence is the
storage read bytes and the major faults of each lookup, which the bench reads on
Linux, and the share of the filter and fence bytes that is resident (read with
`mincore`).

The capped cases have no shard stage. A trial at 1M ids had a limit of 13 MiB by
the same rule. The shard stage (a second lookup pass and a full merge) was
killed by the OOM killer with exit 137. A limit that covers the layouts does not
cover that stage. So the capped cases measure IDX-01 only, and all rows of
IDX-02 and IDX-03 are free-RAM rows. The limit rule did not change. No limit was
made larger.

**The layouts.** `current` is the engine index (see "The current layout").
`mapped` is option 2 of #110. It is a bench reader of the same run files
through a read-only map with random-access advice. It reads the filter parts,
the fence pages and the blocks in place. It makes no copy into the heap and has
no page cache of its own. `mapped-checked` is `mapped` with the 16-byte hash check of the
product on each page and block that a lookup reads. It shows the cost of the
check apart from the cost of the copy.

**Option 1.** The bench builds S shards by the first 8 bytes of the digest of
the id (the bytes of the filter part). Each shard has its own map in RAM of
in_ram / S entries, its own runs and its own scratch folder. The sum of the maps
in RAM is the same as for the index with no shards. All shards share one page
cache of the same budget. Each shard uses the product merge rule. S = 1 is the
index with no shards. The full merge of one shard is the merge of all runs of
shard 0 into one run, with the product merge code.

**The store model (IDX-03).** Each run file is one snapshot object of a store.
A lookup batch has B sorted ids, all hits or all misses, and it starts cold.
The map in RAM answers first. Then the runs are read, the newest run first.
There is one GET for each distinct page that the batch needs in a run: a filter
part, a fence page or a block. A put of 16 MiB or less is 1 request. A larger
put is 2 requests plus 1 request for each part of 16 MiB. A ranged read and a read of a whole
object are 1 GET each. One call to remove objects is 1 request. Model time =
local time + requests x added latency of one request, for 0, 10 and 40 ms. The
requests are counted one after the other, so the model time is an upper bound.
One merge is the full merge of shard 0. Its input objects are read whole, and
its output is put as one object. The `dir` backend is a folder. The emulator
runs use a versitygw container with an S3 interface. The script makes the
container and removes it by name.

**Exact numbers and times.** Bytes, runs, pages, GETs and requests are exact.
Each exact number that differs between runs of one row is shown with all its
values. All times are measured on a busy machine. They depend on its load. The
time columns with "model" in the name are model values.

### Current layout and option 2 (IDX-01)

The table has one row for each system, size, memory condition and layout. The
columns "heap B/id" and "mapped B/id" are the bytes in the heap and in the map
for each id. "resident B" is the resident part of the mapped files, and "resident side /
side bytes" is the resident share of the filter and fence bytes. "reads/hit" and
"reads/miss" are the reads for one lookup. The "storage read" and "major faults"
columns are the reads from storage and the major page faults for each lookup, as
the kernel counts them. "runs checked" is the mean count of runs whose filter a
lookup reads. "load" is the load average of the VM for the Linux rows and of the
host for the macOS rows.

| system | ids | condition | layout | heap B/id | mapped B/id | resident B | resident side / side bytes | hit ns | miss ns | reads/hit | reads/miss | storage read B/hit | storage read B/miss | major faults/hit | major faults/miss | runs checked/hit | runs checked/miss | build runs | load | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| linux | 10000000 | free | current | 1.775 | 0 | - | - | 8474.1 [8002.6-18247.5] | 1662.9 [1347.3-1918.6] | 1.086 | 0.043 | 0 [0-2164.0] | 0 [0-27.607] | 0 | 0 | - | - | 4 | 0.580-1.010 | 2 |
| linux | 10000000 | free | mapped | 0.050 | 1.783 | 546951168 [541302784-552599552] | 1 | 2023.5 [1883.5-2932.5] | 719.8 [651.0-811.5] | 7.788 | 4.103 | 0 | 0 | 0 | 0 | 3.778 | 4 | 4 | 0.580-1.010 | 2 |
| linux | 10000000 | free | mapped-checked | 0.050 | 1.783 | 546951168 [541302784-552599552] | 1 | 29727.9 [29019.0-33458.6] | 16169.8 [14684.7-22246.4] | 7.788 | 4.103 | 0 | 0 | 0 | 0 | 3.778 | 4 | 4 | 0.580-1.010 | 2 |
| linux | 10000000 | 35 MiB | current | 1.775 | 0 | - | - | 31634.0 [27012.8-35005.4] | 2491.2 [2213.7-2969.3] | 1.086 | 0.043 | 7881.9 [7864.5-7922.9] | 263.6 [258.9-273.4] | 0 | 0 | - | - | 4 | 0.920-1.210 | 2 |
| linux | 10000000 | 35 MiB | mapped | 0.050 | 1.783 | 10999808 [10932224-11067392] | 0.159 [0.158-0.160] | 70280.6 [52041.2-91098.2] | 15250.5 [9473.3-43036.3] | 7.788 | 4.103 | 13267.7 [11347.0-17277.6] | 3552.7 [1798.0-7618.7] | 3.239 [2.770-4.218] | 0.867 [0.439-1.860] | 3.778 | 4 | 4 | 0.920-1.210 | 2 |
| linux | 10000000 | 35 MiB | mapped-checked | 0.050 | 1.783 | 10999808 [10932224-11067392] | 0.159 [0.158-0.160] | 115926.6 [101988.2-130218.8] | 34306.0 [30657.1-67429.7] | 7.788 | 4.103 | 16111.5 [14236.4-20058.5] | 3633.3 [2008.4-7652.6] | 3.933 [3.476-4.897] | 0.887 [0.490-1.868] | 3.778 | 4 | 4 | 0.920-1.210 | 2 |
| linux | 100000000 | free | current | 0.196 | 0 | - | - | 32475.3 [28802.3-40869.7] | 22374.2 [20196.0-25093.2] | 4.809 | 3.448 | 0 [0-2535.7] | 0 | 0 | 0 | - | - | 9 | 1.020-1.410 | 2 |
| linux | 100000000 | free | mapped | 0.022 | 1.780 | 954093568 [885190656-1022996480] | 0.986 [0.986-0.986] | 3794.5 [2791.9-23911.7] | 1709.6 [1375.0-2834.4] | 12.569 | 9.252 | 0 [0-4794.0] | 0 | 0 [0-1.170] | 0 | 8.377 | 9 | 9 | 1.020-1.410 | 2 |
| linux | 100000000 | free | mapped-checked | 0.022 | 1.780 | 954093568 [885190656-1022996480] | 0.986 [0.986-0.986] | 46636.5 [44356.2-83333.4] | 35554.9 [32447.5-40229.5] | 12.569 | 9.252 | 0 [0-6887.9] | 25.723 [0-509.9] | 0 [0-1.682] | 0.006 [0-0.124] | 8.377 | 9 | 9 | 1.020-1.410 | 2 |
| linux | 100000000 | 114 MiB | current | 0.196 | 0 | - | - | 79572.2 [69440.1-94284.8] | 42708.1 [36679.7-46476.1] | 4.809 | 3.448 | 20451.2 [17703.6-21049.2] | 7548.6 [7085.3-8190.9] | 0.000 [0.000-0.000] | 0.000 [0.000-0.000] | - | - | 9 | 1.020-1.620 | 2 |
| linux | 100000000 | 114 MiB | mapped | 0.022 | 1.780 | 86800384 [86638592-86962176] | 0.447 [0.443-0.450] | 49870.4 [41356.4-65370.2] | 17328.0 [12780.3-19825.6] | 12.569 | 9.252 | 11643.8 [11435.1-12547.8] | 3276.0 [2973.8-3765.9] | 2.843 [2.792-3.061] | 0.800 [0.726-0.919] | 8.377 | 9 | 9 | 1.020-1.620 | 2 |
| linux | 100000000 | 114 MiB | mapped-checked | 0.022 | 1.780 | 86800384 [86638592-86962176] | 0.447 [0.443-0.450] | 116511.7 [93563.0-125722.7] | 52397.4 [48155.5-54766.4] | 12.569 | 9.252 | 14368.4 [14132.0-15259.7] | 3469.2 [3129.0-4275.6] | 3.508 [3.450-3.726] | 0.847 [0.764-1.044] | 8.377 | 9 | 9 | 1.020-1.620 | 2 |
| macos | 10000000 | free | current | 1.775 | 0 | - | - | 9906.6 | 1906.0 | 1.101 | 0.061 | - | - | - | - | - | - | 4 | 34.130-35.380 | 1 |
| macos | 10000000 | free | mapped | 0.050 | 1.783 | 560013312 | 1 | 1768.5 | 774.4 | 7.790 | 4.102 | - | - | - | - | 3.778 | 4 | 4 | 34.130-35.380 | 1 |
| macos | 10000000 | free | mapped-checked | 0.050 | 1.783 | 560013312 | 1 | 29152.6 | 16228.6 | 7.790 | 4.102 | - | - | - | - | 3.778 | 4 | 4 | 34.130-35.380 | 1 |
| macos | 100000000 | free | current | 0.196 | 0 | - | - | 39648.4 | 28533.4 | 4.883 | 3.452 | - | - | - | - | - | - | 9 | 29.630-33.710 | 1 |
| macos | 100000000 | free | mapped | 0.022 | 1.780 | 5601660928 | 1 | 2772.1 | 1291.8 | 12.579 | 9.253 | - | - | - | - | 8.377 | 9 | 9 | 29.630-33.710 | 1 |
| macos | 100000000 | free | mapped-checked | 0.022 | 1.780 | 5601660928 | 1 | 45200.6 | 34229.6 | 12.579 | 9.253 | - | - | - | - | 8.377 | 9 | 9 | 29.630-33.710 | 1 |

Some values of the table. At 10M with free RAM, the hit time of `current` is
8474.1 ns and that of `mapped` is 2023.5 ns. The hit time of `mapped-checked` is
29727.9 ns. At 10M under the limit of 35 MiB, the resident share of the filter
and fence bytes of `mapped` is 0.159. The layout reads 13267.7 B per hit lookup
from storage, with 3.239 major faults for each lookup. The `current` layout
reads 7881.9 B per hit lookup from storage under the same limit. At 100M under
the limit of 114 MiB, the resident share of `mapped` is 0.447. The `mapped`
layout reads 11643.8 B per hit lookup, and `current` reads 20451.2 B.


## Where to read more

- [storage-many-writers.md](storage-many-writers.md): the packs, the leases,
  the journal of a machine and the collector of the engine.
- [storage-backends.md](storage-backends.md): the traits of the storage and
  the backends (the places that keep the data).
- [store-format.md](store-format.md): the store header and its flags.
- [metadata-maps.md](metadata-maps.md): the metadata maps.
