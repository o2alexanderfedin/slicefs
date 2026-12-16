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

## Where to read more

- [storage-many-writers.md](storage-many-writers.md): the packs, the leases,
  the journal of a machine and the collector of the engine.
- [storage-backends.md](storage-backends.md): the traits of the storage and
  the backends (the places that keep the data).
- [store-format.md](store-format.md): the store header and its flags.
- [metadata-maps.md](metadata-maps.md): the metadata maps.
