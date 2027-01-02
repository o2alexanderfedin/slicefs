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

## Uploads of large chunks (#709)

Issue #709 says that a first commit with the chunk profile 256/1024/4096
(the min, avg and max size of a chunk, in KiB) is about 2x slower than a
first commit with the profile 4/8/32, on a store whose requests take as long
as S3 requests. This section gives the
rules of the uploads of large chunks and the measured facts.

### Rules

- **Class.** A put of an object whose raw size is `Tuning::large_object_min`
  (1 MiB) or more makes a pack of its own, with one entry. A chunk of 1 MiB or
  more is thus one pack and one PUT request.
- **Slots.** At most `Tuning::large_slots()` of these one-entry packs are
  sealed and not durable at one time. A put of one more large object waits
  for a free slot. This wait has the same rule as the wait for the other
  slots. The put gives `Busy` only in two cases:
  - no pack upload of the store ends for `Tuning::slot_stall` (default 60 s);
  - a caller with a park gets to its hand-back (10 s on a mount), or the
    final commit thread of an unmount gets to its hand-back after a stop
    (the bound `min(stall_limit, unmount_limit)`).

  In a `StopEnds` scope, a set stop flag ends the wait with `Stopped`, not
  with `Busy`.

  This is true with background uploads on and off. One slot holds one
  buffer of at most `max_object + 102` bytes.
  Thus, the slots hold at most `large_slots() x (max_object + 102)` bytes of
  RAM for each writer.
  The packs of many objects have their own slots, `Tuning::seals_in_flight`.
- **Slot count.** The number of slots comes from a byte budget for each
  writer, `Tuning::large_seal_bytes_in_flight` (default 32 MiB):
  `max(2, large_seal_bytes_in_flight / max_object)`. A chunk store sets
  `max_object` to the max chunk of its profile, and to 1 MiB or more. The
  budget counts object bytes; each slot adds 102 bytes. A budget below
  `2 x max_object` still gives 2 slots. When the caller sets
  `Tuning::large_seals_in_flight` to `Some(n)`, the writer uses `n` slots and
  does not use the budget. `Some(0)` is refused. This rule is an owner
  decision of 2026-12-19. Until then, the default was 2 slots.

  | Max chunk of the profile | `max_object` | Slots (default budget) |
  |---|---|---|
  | 32 KiB (the default profile 4/8/32) | 1 MiB | 32 (not used: no chunk is 1 MiB or more) |
  | 1 MiB | 1 MiB | 32 |
  | 4 MiB | 4 MiB | 8 |
  | 16 MiB | 16 MiB | 2 |

- **Background uploads.** With `Tuning::background_uploads` on, the put of a
  large object returns when its pack is sealed in RAM. Threads of the writer
  (at most `large_slots()`, started on first use, ended when the
  writer closes or drops) upload the pack. A get finds the object in RAM until
  the upload ends. `Writer::flush`, and so each commit, returns only when each
  sealed pack is durable, and gives the first error of such an upload. Each
  put gives that error too, until the flush. A put that finds the large slots
  full waits until an upload ends. The upload threads of the writer hold
  these slots. Each upload ends with success or with an error. After an
  error, the put uploads the failed pack again itself. The wait gives `Busy`
  only when no pack upload of the store ends for `Tuning::slot_stall`, or at
  the hand-back of a caller with a park (or of the final commit thread after
  a stop). Thus, a thread that puts objects
  does not get `Busy` while uploads end. This is also true when many threads
  put objects, for example the file writers of one chunk store. A sealed
  large pack holds its slot until it is durable, so the RAM bound above does not change. With the switch
  off, the thread of the put uploads the pack. Packs of many objects upload on
  the thread of the put in both cases. The default is on (see the final run
  below).

### Threads that put

The number of threads that put during a first commit sets how many uploads
can run at the same time when the thread of the put uploads.

| Flow | Threads that put |
|---|---|
| `slicefs seed` | `--jobs` workers (default: the CPU count, at most 8), one regular file each; plus one thread for the metadata nodes |
| `slicefs import` | 1 (the thread that scans) |
| a writable mount | each FUSE (Filesystem in Userspace) request worker that writes a file as a stream; plus 1 flusher thread |
| `slicefs root commit` on a live mount | 1 thread uploads the open pack |

In the chunk store, `FileWriter::cut` uses one lock of the process
(`WINDOW` in `crates/chunk-store/src/file.rs`) for each chunk of a profile
whose max chunk is above 1 MiB. Before the cut takes the lock, it waits for
a free large slot. Under the lock, it copies the window, cuts the chunk and
makes one try of the put (`try_put`, a put that never waits for a slot).
When the try finds no free slot, the cut releases the lock and waits for the
next upload event outside the lock. Thus a cut never holds `WINDOW` while it
waits for a slot, and a cut that waits holds no copy. With the switch off, a
try that stores the chunk includes the upload of a large pack. Thus the
streams of `seed` workers, of `import` and of the FUSE writers of streams
upload one large chunk at a time in the whole process. With the switch on,
the put ends when the pack is sealed, and the lock is free before the
upload. Thus, with the switch on, up to `large_slots()` uploads of different
streams run at the same time. The next stream waits for a slot outside the
lock, by the rule of the slot wait (a free slot, the stall limit, the
hand-back, or a stop in a `StopEnds` scope).

### Method

- The generator is [scripts/upload-slots/ab.sh](../../scripts/upload-slots/ab.sh).
  It runs the bench example `first_commit_ab` of the `chunk-store` crate. Each
  run writes 1 GiB of random data from 1 or 4 threads (one file each) through
  the file writer of the chunk store into a new store. Then it makes the first
  commit (a sync and one tag). The time is from the first write to the end of
  the tag.
- The backend is the in-memory backend with a wrapper that waits a fixed time
  in real time for each request (0 ms or 40 ms), then forwards it. The wrapper
  counts the PUT requests and the most PUTs in flight at one time.
- The order is interleaved: in each round, for each delay and job count, the
  variants run in the listed order in odd rounds and in the reverse order in
  even rounds. Each folder has `command.txt` and `order.txt`.
- One machine: macOS x86_64, 32 cores (Intel Xeon W-3245), 192 GiB RAM. The
  machine had other work during the runs; each row gives the range of the
  1-minute load. No profile with 16 MiB chunks was run.
- Ratio = the median time of 256/1024/4096 divided by the median time of
  4/8/32, at the same delay, jobs, slots and switch value. A ratio of 1.5 or
  more is a gap.

The command of the final run (the binary is a release build of the commit
a89c6274, copied out, so the build did not change during the run):

```text
BIN=<first_commit_ab> AB_ROUNDS=3 AB_LARGE_SLOTS="2 4 8" AB_BACKGROUND="on off" \
  timeout 5400 scripts/upload-slots/ab.sh run <OUT>
```

### Before

Before the slots of plan 57-02 (commit b535b229, 3 rounds):

| delay ms | jobs | large slots | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 1 | default | 4/8/32 | 3999 [3422-4169] | 34 | 1 | 2 | 1 | 98398 | 33 | 18.1-19.0 | 3 |
| 0 | 1 | default | 256/1024/4096 | 3639 [3338-3877] | 573 | 1 | 2 | 1 | 842 | 572 | 18.1-19.0 | 3 |
| 0 | 4 | default | 4/8/32 | 1957 [1846-2001] | 35 | 1 | 5 | 4 | 98779 | 34 | 18.2-19.0 | 3 |
| 0 | 4 | default | 256/1024/4096 | 3042 [2622-3066] | 577/579 differs | 1 | 5 | 4 | 846 | 576 | 18.2-19.0 | 3 |
| 40 | 1 | default | 4/8/32 | 5705 [5153-5882] | 34 | 1 | 2 | 1 | 98398 | 33 | 17.9-18.9 | 3 |
| 40 | 1 | default | 256/1024/4096 | 30741 [30374-30746] | 573 | 1 | 2 | 1 | 842 | 572 | 17.3-18.9 | 3 |
| 40 | 4 | default | 4/8/32 | 2380 [2205-2920] | 35 | 2 | 5 | 4 | 98779 | 34 | 17.2-18.4 | 3 |
| 40 | 4 | default | 256/1024/4096 | 30019 [29845-30282] | 577 | 1 | 5 | 4 | 846 | 576 | 14.8-18.4 | 3 |

The ratio:

| delay ms | jobs | large slots | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|
| 0 | 1 | default | 3999 | 3639 | 0.91 |
| 0 | 4 | default | 1957 | 3042 | 1.55 |
| 40 | 1 | default | 5705 | 30741 | 5.39 |
| 40 | 4 | default | 2380 | 30019 | 12.61 |

### Slots

With `large_seals_in_flight` = 2, 4 and 8 and the thread of the put as the
uploader (commit 0d772408, 3 rounds). The ratio did not change with the slot
value:

| delay ms | jobs | large slots | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|
| 0 | 1 | 2 | 3180 | 2852 | 0.90 |
| 0 | 1 | 4 | 3140 | 3118 | 0.99 |
| 0 | 1 | 8 | 3165 | 2866 | 0.91 |
| 0 | 4 | 2 | 1517 | 2505 | 1.65 |
| 0 | 4 | 4 | 1424 | 2466 | 1.73 |
| 0 | 4 | 8 | 1487 | 2465 | 1.66 |
| 40 | 1 | 2 | 5038 | 30220 | 6.00 |
| 40 | 1 | 4 | 5038 | 30204 | 5.99 |
| 40 | 1 | 8 | 5063 | 30269 | 5.98 |
| 40 | 4 | 2 | 2187 | 29852 | 13.65 |
| 40 | 4 | 4 | 2163 | 29881 | 13.81 |
| 40 | 4 | 8 | 2116 | 29846 | 14.11 |

### Final

With `Tuning::background_uploads` on and off, and `large_seals_in_flight` = 2,
4 and 8, as variants of one interleaved order (commit a89c6274, 3 rounds, 144
runs). The 1-minute load was 24.6 to 151.3 during the runs.

- The default of the switch: at +40 ms, 1 thread and 2 slots, the first commit
  of 256/1024/4096 took 13308 ms [13247-13435] with the switch on and 29608 ms
  [29459-29822] with it off. The ranges do not overlap, so the default is on.
- With the default values of that commit (switch on, 2 slots), the ratio at
  +40 ms is 1.88 (1 thread) and 4.30 (4 threads). A gap was still there at
  both. The gap of #709 was thus smaller at those default values, but not
  closed. For the default values of now (slots from the budget), see
  [Budget](#budget).
- With the switch on and 8 slots, the ratio at +40 ms is 0.70 (1 thread) and
  1.40 (4 threads): below 1.5 at both. With 4 slots it is 1.03 and 2.38.
- With the switch off, the slot value does not change the time at +40 ms
  (29608, 29565 and 29630 ms for 1 thread), as in the run of the slots.

| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 1 | 2 | off | 4/8/32 | 4872 [4857-5113] | 34 | 1 | 2 | 1 | 98398 | 33 | 24.6-27.1 | 3 |
| 0 | 1 | 2 | off | 256/1024/4096 | 4384 [4215-4610] | 573 | 1 | 2 | 1 | 842 | 572 | 24.6-27.1 | 3 |
| 0 | 1 | 2 | on | 4/8/32 | 4940 [3960-5342] | 34/36 differs | 1 | 2 | 1 | 98398 | 33 | 25.0-26.6 | 3 |
| 0 | 1 | 2 | on | 256/1024/4096 | 3797 [3733-4245] | 573 | 1/2 differs | 3/4 differs | 2/3 differs | 842 | 572 | 24.6-26.6 | 3 |
| 0 | 1 | 4 | off | 4/8/32 | 4659 [4193-5013] | 34 | 1 | 2 | 1 | 98398 | 33 | 25.1-28.1 | 3 |
| 0 | 1 | 4 | off | 256/1024/4096 | 4121 [3859-4618] | 573 | 1 | 2 | 1 | 842 | 572 | 25.1-27.8 | 3 |
| 0 | 1 | 4 | on | 4/8/32 | 4782 [4189-4941] | 34 | 1 | 2 | 1 | 98398 | 33 | 24.6-28.8 | 3 |
| 0 | 1 | 4 | on | 256/1024/4096 | 4032 [3389-4226] | 573/575 differs | 1/2 differs | 3/4 differs | 2/3 differs | 842 | 572 | 25.5-28.8 | 3 |
| 0 | 1 | 8 | off | 4/8/32 | 5192 [4093-5470] | 34 | 1 | 2 | 1 | 98398 | 33 | 26.0-27.4 | 3 |
| 0 | 1 | 8 | off | 256/1024/4096 | 4566 [3961-4684] | 573/575 differs | 1 | 2 | 1 | 842 | 572 | 26.3-27.4 | 3 |
| 0 | 1 | 8 | on | 4/8/32 | 5039 [4197-5204] | 34 | 1 | 2 | 1 | 98398 | 33 | 25.5-27.8 | 3 |
| 0 | 1 | 8 | on | 256/1024/4096 | 3927 [3310-3956] | 573 | 1 | 3/4 differs | 2/3 differs | 842 | 572 | 26.0-27.8 | 3 |
| 0 | 4 | 2 | off | 4/8/32 | 2240 [2082-2438] | 35 | 1 | 5 | 4 | 98779 | 34 | 26.5-33.9 | 3 |
| 0 | 4 | 2 | off | 256/1024/4096 | 3448 [3162-3557] | 577/579 differs | 1/2 differs | 5 | 4 | 846 | 576 | 26.4-34.3 | 3 |
| 0 | 4 | 2 | on | 4/8/32 | 2341 [2096-2502] | 35 | 1 | 5 | 4 | 98779 | 34 | 26.6-33.4 | 3 |
| 0 | 4 | 2 | on | 256/1024/4096 | 2759 [2476-2801] | 577 | 2 | 5/6 differs | 4/5 differs | 846 | 576 | 26.5-33.9 | 3 |
| 0 | 4 | 4 | off | 4/8/32 | 2437 [2125-2610] | 35 | 1 | 5 | 4 | 98779 | 34 | 26.0-35.6 | 3 |
| 0 | 4 | 4 | off | 256/1024/4096 | 3674 [3622-3813] | 577 | 1 | 5 | 4 | 846 | 576 | 27.0-35.9 | 3 |
| 0 | 4 | 4 | on | 4/8/32 | 2250 [1988-2253] | 35 | 1 | 5 | 4 | 98779 | 34 | 26.4-34.3 | 3 |
| 0 | 4 | 4 | on | 256/1024/4096 | 2783 [2622-2947] | 577 | 2 | 6 | 5 | 846 | 576 | 26.0-35.2 | 3 |
| 0 | 4 | 8 | off | 4/8/32 | 2317 [2316-2555] | 35 | 1 | 5 | 4 | 98779 | 34 | 26.9-36.7 | 3 |
| 0 | 4 | 8 | off | 256/1024/4096 | 3768 [3428-3827] | 577/579 differs | 1/2 differs | 5 | 4 | 846 | 576 | 26.1-36.7 | 3 |
| 0 | 4 | 8 | on | 4/8/32 | 2322 [2250-2567] | 35 | 1 | 5 | 4 | 98779 | 34 | 26.9-35.9 | 3 |
| 0 | 4 | 8 | on | 256/1024/4096 | 2831 [2825-3038] | 577 | 2 | 5/6 differs | 4/5 differs | 846 | 576 | 26.9-36.7 | 3 |
| 40 | 1 | 2 | off | 4/8/32 | 6704 [6553-15221] | 34 | 1 | 2 | 1 | 98398 | 33 | 28.9-110.3 | 3 |
| 40 | 1 | 2 | off | 256/1024/4096 | 29608 [29459-29822] | 573/575 differs | 1 | 2 | 1 | 842 | 572 | 29.4-110.3 | 3 |
| 40 | 1 | 2 | on | 4/8/32 | 7096 [6469-8629] | 34 | 1 | 2 | 1 | 98398 | 33 | 27.0-37.6 | 3 |
| 40 | 1 | 2 | on | 256/1024/4096 | 13308 [13247-13435] | 573 | 3 | 4 | 3 | 842 | 572 | 27.6-86.1 | 3 |
| 40 | 1 | 4 | off | 4/8/32 | 6734 [6576-13776] | 34 | 1 | 2 | 1 | 98398 | 33 | 29.7-100.5 | 3 |
| 40 | 1 | 4 | off | 256/1024/4096 | 29565 [29298-29655] | 573 | 1 | 2 | 1 | 842 | 572 | 28.6-151.3 | 3 |
| 40 | 1 | 4 | on | 4/8/32 | 6924 [6692-7339] | 34 | 1 | 2 | 1 | 98398 | 33 | 29.4-89.9 | 3 |
| 40 | 1 | 4 | on | 256/1024/4096 | 7146 [7089-7220] | 573 | 4/5 differs | 6 | 5 | 842 | 572 | 29.4-85.4 | 3 |
| 40 | 1 | 8 | off | 4/8/32 | 6632 [6140-6962] | 34 | 1 | 2 | 1 | 98398 | 33 | 27.8-125.0 | 3 |
| 40 | 1 | 8 | off | 256/1024/4096 | 29630 [29276-29748] | 573 | 1 | 2 | 1 | 842 | 572 | 28.0-117.0 | 3 |
| 40 | 1 | 8 | on | 4/8/32 | 6426 [6379-7499] | 34 | 1 | 2 | 1 | 98398 | 33 | 27.9-144.2 | 3 |
| 40 | 1 | 8 | on | 256/1024/4096 | 4498 [4315-5000] | 573 | 8 | 10 | 9 | 842 | 572 | 27.8-134.2 | 3 |
| 40 | 4 | 2 | off | 4/8/32 | 3089 [2580-3115] | 35 | 2 | 5 | 4 | 98779 | 34 | 27.2-63.3 | 3 |
| 40 | 4 | 2 | off | 256/1024/4096 | 28675 [28161-28755] | 577 | 1 | 5 | 4 | 846 | 576 | 26.2-63.3 | 3 |
| 40 | 4 | 2 | on | 4/8/32 | 3132 [2852-3135] | 35 | 2 | 5 | 4 | 98779 | 34 | 26.4-79.9 | 3 |
| 40 | 4 | 2 | on | 256/1024/4096 | 13476 [13369-13560] | 577 | 3 | 5/6 differs | 4/5 differs | 846 | 576 | 26.4-76.0 | 3 |
| 40 | 4 | 4 | off | 4/8/32 | 2937 [2559-3390] | 35 | 2 | 5 | 4 | 98779 | 34 | 26.4-42.3 | 3 |
| 40 | 4 | 4 | off | 256/1024/4096 | 28378 [28349-28704] | 577/580 differs | 1 | 5 | 4 | 846 | 576 | 26.7-40.5 | 3 |
| 40 | 4 | 4 | on | 4/8/32 | 3016 [2576-3065] | 35 | 2 | 5 | 4 | 98779 | 34 | 26.0-46.1 | 3 |
| 40 | 4 | 4 | on | 256/1024/4096 | 7164 [7162-7175] | 577 | 4/5 differs | 8/9 differs | 7/8 differs | 846 | 576 | 26.0-43.9 | 3 |
| 40 | 4 | 8 | off | 4/8/32 | 3008 [2466-3082] | 35 | 2 | 5 | 4 | 98779 | 34 | 26.1-31.2 | 3 |
| 40 | 4 | 8 | off | 256/1024/4096 | 28455 [28142-28493] | 577 | 1 | 5 | 4 | 846 | 576 | 24.8-31.2 | 3 |
| 40 | 4 | 8 | on | 4/8/32 | 2868 [2805-3246] | 35 | 2 | 5 | 4 | 98779 | 34 | 26.6-32.2 | 3 |
| 40 | 4 | 8 | on | 256/1024/4096 | 4014 [3936-4123] | 577 | 8/9 differs | 11/12 differs | 10/11 differs | 846 | 576 | 26.2-31.2 | 3 |

The ratio:

| delay ms | jobs | large slots | background uploads | median ms 4/8/32 | median ms 256/1024/4096 | ratio |
|---|---|---|---|---|---|---|
| 0 | 1 | 2 | off | 4872 | 4384 | 0.90 |
| 0 | 1 | 2 | on | 4940 | 3797 | 0.77 |
| 0 | 1 | 4 | off | 4659 | 4121 | 0.88 |
| 0 | 1 | 4 | on | 4782 | 4032 | 0.84 |
| 0 | 1 | 8 | off | 5192 | 4566 | 0.88 |
| 0 | 1 | 8 | on | 5039 | 3927 | 0.78 |
| 0 | 4 | 2 | off | 2240 | 3448 | 1.54 |
| 0 | 4 | 2 | on | 2341 | 2759 | 1.18 |
| 0 | 4 | 4 | off | 2437 | 3674 | 1.51 |
| 0 | 4 | 4 | on | 2250 | 2783 | 1.24 |
| 0 | 4 | 8 | off | 2317 | 3768 | 1.63 |
| 0 | 4 | 8 | on | 2322 | 2831 | 1.22 |
| 40 | 1 | 2 | off | 6704 | 29608 | 4.42 |
| 40 | 1 | 2 | on | 7096 | 13308 | 1.88 |
| 40 | 1 | 4 | off | 6734 | 29565 | 4.39 |
| 40 | 1 | 4 | on | 6924 | 7146 | 1.03 |
| 40 | 1 | 8 | off | 6632 | 29630 | 4.47 |
| 40 | 1 | 8 | on | 6426 | 4498 | 0.70 |
| 40 | 4 | 2 | off | 3089 | 28675 | 9.28 |
| 40 | 4 | 2 | on | 3132 | 13476 | 4.30 |
| 40 | 4 | 4 | off | 2937 | 28378 | 9.66 |
| 40 | 4 | 4 | on | 3016 | 7164 | 2.38 |
| 40 | 4 | 8 | off | 3008 | 28455 | 9.46 |
| 40 | 4 | 8 | on | 2868 | 4014 | 1.40 |

### Budget

The run after the slot count came from the 32 MiB budget (commit 9b8f7f3b, 3
rounds, 12 runs, +40 ms only, jobs 1 and 4, no flag for slots or for the
switch: the defaults of the build). For 256/1024/4096 the max chunk is 4 MiB,
so the default is 8 slots; the column "max in flight" shows 8. For 4/8/32 no
chunk is a large object. The 1-minute load was 39.7 to 52.4 during the runs
(24.6 to 151.3 in the final run above). The binary is a release build of
9b8f7f3b, copied out before the run.

```text
BIN=<first_commit_ab> AB_ROUNDS=3 AB_DELAYS=40 AB_JOBS="1 4" \
  timeout 1800 scripts/upload-slots/ab.sh run <OUT>
```

| delay ms | jobs | large slots | background uploads | profile | first commit ms: median [min-max] | PUTs | max in flight | put threads | threads while writing | objects | packs | load1 range | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 40 | 1 | default | default | 4/8/32 | 7871 [6722-8985] | 34 | 1 | 2 | 1 | 98398 | 33 | 39.7-52.4 | 3 |
| 40 | 1 | default | default | 256/1024/4096 | 4658 [4656-4831] | 573 | 8 | 10 | 9 | 842 | 572 | 39.7-46.2 | 3 |
| 40 | 4 | default | default | 4/8/32 | 3876 [3040-3908] | 35 | 2 | 5 | 4 | 98779 | 34 | 42.1-49.9 | 3 |
| 40 | 4 | default | default | 256/1024/4096 | 4156 [4141-4208] | 577 | 8 | 11/13 differs | 10/12 differs | 846 | 576 | 41.0-52.4 | 3 |

The ratio. The range is the slowest 256/1024/4096 run over the fastest
4/8/32 run (the top), and the fastest over the slowest (the bottom):

| delay ms | jobs | median ms 4/8/32 | median ms 256/1024/4096 | ratio | range of the ratio |
|---|---|---|---|---|---|
| 40 | 1 | 7871 | 4658 | 0.59 | 0.52-0.72 |
| 40 | 4 | 3876 | 4156 | 1.07 | 1.06-1.38 |

- With the default values, the ratio at +40 ms is below 1.5 at 1 and at 4
  threads, and the full range of the ratio is below 1.5 too. This was true in
  this run; see the later rounds below.
- At 4 threads, the time of 256/1024/4096 (4156 ms) is near the time of the
  final run with 8 slots (4014 ms). The time of 4/8/32 is longer than in the
  final run (3876 ms against 2868 ms), at a higher load. With the 4/8/32
  median of the final run, the ratio is 4156 / 2868 = 1.45, below 1.5 but
  with a small margin.

Three more interleaved rounds at 4 threads (plan 57-09) gave a ratio of
1.60 [1.43-1.64], above 1.5. Over all 6 rounds at 4 threads the ratio is
1.40 [1.02-1.73]. The time of 256/1024/4096 stays near 4.1 s. The time of
4/8/32 is shorter when the machine has less load, and then the ratio is
higher.

Status of BOPEN-05: partial (owner decision). At 1 thread the ratio is
below 1.5 in all runs. At 4 threads the ratio is sometimes above 1.5 and
sometimes below it. Thus the gap of #709 is closed at 1 thread, and only
partly closed at 4 threads.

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
- Two runs that are next to each other are put together when the older run has fewer than
  twice the entries of the newer run. A map in RAM that is full first becomes a
  run in a file.

Some statements of #110 are not true since #227. Issue #110 says that RAM holds
about 1.36 B of Bloom filters and page fences for each object. It says also that
the entries stay in mapped run files. Since #227, the filter parts and the fence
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
this phase (20,000 lookups, 1 pass, commit `f22f3f2e`). The macOS rows of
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

**Memory limit.** A capped case uses this rule. The limit is the sum of three
values: the anon memory after the passes of the free case of round 1, the size
of the bench binary, and half of the filter and fence bytes (`side_bytes`). The
result is rounded up to a whole MiB. The limit is 35 MiB at 10M (anon 25493504
B) and 114 MiB at 100M (anon 28368896 B). It is the same in both rounds. The
pressure evidence has two parts. The first part is the storage read bytes and
the major faults of each lookup, which the bench reads on Linux. The second part
is the resident share of the filter and fence bytes, which `mincore` shows.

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
for each id. "resident B" is the resident part of the mapped files. "resident side / side
bytes" is the resident share of the filter and fence bytes. "reads/hit" and
"reads/miss" are the reads for one lookup. The "storage read" and "major faults"
columns are the reads from storage and the major page faults for each lookup, as
the kernel counts them. "runs checked" is the mean count of runs whose filter a
lookup reads. "load" is the load average of the VM for the Linux rows and of the
host for the macOS rows.

Some columns do not count the same thing for all layouts:

- "reads/hit" and "reads/miss": for `current`, a read is one `pread` call that
  the page cache of the bench does not hold. For `mapped` and `mapped-checked`,
  a read is one page that the lookup touches, also when that page is in memory.
  The "storage read" and "major faults" columns count the same thing for all
  layouts.
- "resident B" and "resident side / side bytes": `mincore` shows the pages of a
  file that are in the page cache of the kernel. This cache is shared, so the
  value is for the files and not for one layout. `mapped` and `mapped-checked`
  read the same files, so their values are the same.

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

These are some values of the table. At 10M with free RAM, the hit time of `current` is
8474.1 ns and that of `mapped` is 2023.5 ns. The hit time of `mapped-checked` is
29727.9 ns. At 10M under the limit of 35 MiB, the resident share of the filter
and fence bytes of `mapped` is 0.159. The layout reads 13267.7 B per hit lookup
from storage, with 3.239 major faults for each lookup. The `current` layout
reads 7881.9 B per hit lookup from storage under the same limit. At 100M under
the limit of 114 MiB, the resident share of `mapped` is 0.447. The `mapped`
layout reads 11643.8 B per hit lookup, and `current` reads 20451.2 B.

### Shards by id range (IDX-02)

Option 1 is S shards by id range. Each shard has a map in RAM of in_ram / S
entries, so the sum of the maps in RAM does not change with S. One page cache of
the same budget serves all shards. The columns show these values for each row:
the runs and the flushes for each shard, the runs checked for each hit and each
miss, the bytes written by all merges of the build, the largest merge output,
the count of files, the lookup times and the build time. The columns of the full
merge of shard 0 show the runs in, the entries, the bytes read, the bytes
written and the time. The last four columns before `runs` give the runs checked
for the ids of shard 0 before and after that merge.

| system | ids | condition | S | runs per shard min-max (mean) | flushes per shard | runs checked/hit | runs checked/miss | bytes written (build) | largest merge output B | files | hit ns | miss ns | build ms | full merge of shard 0: runs in | entries | bytes read | bytes written | ms | runs/hit before | runs/hit after | runs/miss before | runs/miss after | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| linux | 10000000 | free | 1 | 4-4 (4) | 305-305 (305) | 3.778 | 4 | 4737605632 | 470020096 | 4 | 9740.8 [8092.8-10287.4] | 1663.6 [1363.6-2056.5] | 27648.5 [27132-28165] | 4 | 9994240 | 542187520 | 559980544 | 3873.5 [3582-4165] | 3.778 | 0.999 | 4 | 1 | 2 |
| linux | 10000000 | free | 16 | 3-4 (3.812) | 304-305 (304.8) | 3.593 | 3.813 | 4790462976 | 29380608 | 61 | 21287.8 [16031.9-25015.1] | 21609.5 [16992.0-28342.1] | 30514.5 [25806-35223] | 4 | 624640 | 33886720 | 35004928 | 215.5 [178-253] | 3.775 | 1.000 | 4 | 1 | 2 |
| linux | 10000000 | free | 64 | 3-6 (3.703) | 303-306 (304.6) | 3.484 | 3.704 | 4990415744 | 7352320 | 237 | 14771.9 [12749.3-18726.5] | 16723.5 [13469.5-19099.1] | 35500 [29933-41067] | 3 | 155648 | 8443904 | 8726528 | 49 [43-55] | 2.781 | 0.998 | 3 | 1 | 2 |
| linux | 10000000 | free | 256 | 3-6 (4.242) | 300-309 (304.7) | 4.002 | 4.242 | 5897241088 | 1847296 | 1086 | 10457.5 [8460.5-12146.4] | 10668.4 [8569.4-12131.8] | 49024 [43438-54610] | 4 | 39040 | 2117920 | 2191648 | 13 [12-14] | 3.752 | 0.995 | 4 | 1 | 2 |
| linux | 100000000 | free | 1 | 9-9 (9) | 3051-3051 (3051) | 8.377 | 9 | 61937553408 | 3760087040 | 9 | 32362.3 [28877.0-34952.1] | 23822.8 [21250.1-25287.7] | 331684 [320192-343176] | 9 | 99975168 | 5423652864 | 5601566720 | 56116.5 [54342-57891] | 8.377 | 1.000 | 9 | 1 | 2 |
| linux | 100000000 | free | 64 | 7-10 (8.391) | 3045-3058 (3051.2) | 7.769 | 8.389 | 64522166400 | 58765312 | 537 | 56139.5 [50488.2-78216.3] | 74052.9 [60691.2-86156.0] | 308558 [307424-309692] | 8 | 1562624 | 84772352 | 87561728 | 687.5 [616-759] | 7.340 | 1 | 8 | 1 | 2 |
| macos | 10000000 | free | 1 | 4-4 (4) | 305-305 (305) | 3.778 | 4 | 4737605632 | 470020096 | 4 | 11607.2 [11186.9-12583.1] | 1821.1 [1677.2-1971.2] | 38790.5 [38180-39401] | 4 | 9994240 | 542187520 | 559980544 | 3788 [3235-4341] | 3.778 | 0.999 | 4 | 1 | 2 |
| macos | 10000000 | free | 64 | 3-6 (3.703) | 303-306 (304.6) | 3.481 | 3.703 | 4990415744 | 7352320 | 237 | 19237.5 [16276.9-23751.1] | 20948.9 [17120.9-25241.0] | 61572.5 [57191-65954] | 3 | 155648 | 8443904 | 8726528 | 51.500 [48-55] | 2.770 | 0.997 | 3 | 1 | 2 |

With one map of in_ram / S entries for each shard, each shard gets about as
many flushes as the index with no shards. At 10M the flushes for each shard are
305-305 (S = 1), 304-305 (S = 16), 303-306 (S = 64) and 300-309 (S = 256). Under
the product merge rule, the runs for each shard do not fall when S rises: they
are 4-4, 3-4, 3-6 and 3-6. A lookup in a shard checks fewer runs only after a
merge of that shard. At S = 1, a hit for an id of shard 0 checks 3.778 runs
before the full merge of shard 0. It checks 0.999 runs after it. The bytes written by
that merge are 559980544 (S = 1), 35004928 (S = 16), 8726528 (S = 64) and
2191648 (S = 256). The bytes written by the build are 4737605632, 4790462976,
4990415744 and 5897241088 for the same S. At 100M they are 61937553408 (S = 1)
and 64522166400 (S = 64).

### Runs and shards as store objects (IDX-03)

The model is in the Method. The first table has the count of objects, the bytes
and the put requests of the build for each system, size, shard count and
backend. The second table has the GETs, the GET bytes, the local time and the
model time of lookup batches of 1,000 ids and 100,000 ids. "all" is the batch
over all shards. "shard 0 before merge" and "shard 0 after merge" are batches
with ids of shard 0 only. They run before and after the full merge of shard 0.
The third table has the cost of one merge: the full merge of shard 0.

The hit ids of "shard 0 before merge" come only from the oldest half of the
ids. So each of these hits reads the runs down to the oldest runs, and these
rows give the highest GET counts. They do not compare directly with the "all"
rows.

| system | ids | S | backend | objects | bytes | put requests | runs |
|---|---|---|---|---|---|---|---|
| linux | 10000000 | 1 | dir | 4 | 560013312 | 42 | 2 |
| linux | 10000000 | 16 | dir | 61 | 560114176 | 109 | 2 |
| linux | 10000000 | 64 | dir | 237 | 561541248 | 237 | 2 |
| linux | 10000000 | 256 | dir | 1086 | 567250176 | 1086 | 2 |
| linux | 100000000 | 1 | dir | 9 | 5601660928 | 353 | 2 |
| linux | 100000000 | 64 | dir | 537 | 5607041920 | 857 | 2 |
| macos | 10000000 | 1 | dir | 4 | 560013312 | 42 | 1 |
| macos | 10000000 | 1 | s3 | 4 | 560013312 | 42 | 1 |
| macos | 10000000 | 64 | dir | 237 | 561541248 | 237 | 1 |
| macos | 10000000 | 64 | s3 | 237 | 561541248 | 237 | 1 |

| system | ids | S | backend | scope | batch | kind | GETs | GET bytes | local ms | model ms at 0 ms | model ms at 10 ms | model ms at 40 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| linux | 10000000 | 1 | dir | all | 1000 | hit | 2907 | 11273712 | 43.817 [41.422-46.212] | 43.817 [41.422-46.212] | 29113.8 [29111.4-29116.2] | 116323.8 [116321.4-116326.2] | 2 |
| linux | 10000000 | 1 | dir | all | 1000 | miss | 1368 | 5585232 | 19.609 [19.533-19.686] | 19.609 [19.533-19.686] | 13699.6 [13699.5-13699.7] | 54739.6 [54739.5-54739.7] | 2 |
| linux | 10000000 | 1 | dir | all | 100000 | hit | 79348 | 278211904 | 3106.9 [2903.5-3310.4] | 3106.9 [2903.5-3310.4] | 796586.9 [796383.5-796790.4] | 3177026.9 [3176823.5-3177230.4] | 2 |
| linux | 10000000 | 1 | dir | all | 100000 | miss | 6583 | 25254208 | 1349.3 [1299.8-1398.8] | 1349.3 [1299.8-1398.8] | 67179.3 [67129.8-67228.8] | 264669.3 [264619.8-264718.8] | 2 |
| linux | 10000000 | 1 | dir | shard 0 before merge | 1000 | hit | 2988 | 11604864 | 43.243 [40.413-46.073] | 43.243 [40.413-46.073] | 29923.2 [29920.4-29926.1] | 119563.2 [119560.4-119566.1] | 2 |
| linux | 10000000 | 1 | dir | shard 0 before merge | 1000 | miss | 1368 | 5585232 | 25.784 [25.149-26.419] | 25.784 [25.149-26.419] | 13705.8 [13705.1-13706.4] | 54745.8 [54745.1-54746.4] | 2 |
| linux | 10000000 | 1 | dir | shard 0 after merge | 1000 | hit | 2534 | 9757760 | 32.941 [29.800-36.082] | 32.941 [29.800-36.082] | 25372.9 [25369.8-25376.1] | 101392.9 [101389.8-101396.1] | 2 |
| linux | 10000000 | 1 | dir | shard 0 after merge | 1000 | miss | 869 | 3555056 | 8.956 [7.858-10.055] | 8.956 [7.858-10.055] | 8699.0 [8697.9-8700.1] | 34769.0 [34767.9-34770.1] | 2 |
| linux | 10000000 | 16 | dir | all | 1000 | hit | 3613 | 13218880 | 64.786 [59.424-70.148] | 64.786 [59.424-70.148] | 36194.8 [36189.4-36200.1] | 144584.8 [144579.4-144590.1] | 2 |
| linux | 10000000 | 16 | dir | all | 1000 | miss | 3898 | 14262064 | 68.559 [60.585-76.532] | 68.559 [60.585-76.532] | 39048.6 [39040.6-39056.5] | 155988.6 [155980.6-155996.5] | 2 |
| linux | 10000000 | 16 | dir | all | 100000 | hit | 88285 | 307528912 | 4499.8 [4075.9-4923.7] | 4499.8 [4075.9-4923.7] | 887349.8 [886925.9-887773.7] | 3535899.8 [3535475.9-3536323.7] | 2 |
| linux | 10000000 | 16 | dir | all | 100000 | miss | 94804 | 330162880 | 4680.3 [4342.9-5017.8] | 4680.3 [4342.9-5017.8] | 952720.3 [952382.9-953057.8] | 3796840.3 [3796502.9-3797177.8] | 2 |
| linux | 10000000 | 16 | dir | shard 0 before merge | 1000 | hit | 2075 | 7266176 | 55.887 [51.666-60.108] | 55.887 [51.666-60.108] | 20805.9 [20801.7-20810.1] | 83055.9 [83051.7-83060.1] | 2 |
| linux | 10000000 | 16 | dir | shard 0 before merge | 1000 | miss | 2102 | 7359920 | 56.265 [52.804-59.726] | 56.265 [52.804-59.726] | 21076.3 [21072.8-21079.7] | 84136.3 [84132.8-84139.7] | 2 |
| linux | 10000000 | 16 | dir | shard 0 after merge | 1000 | hit | 1040 | 3668912 | 24.002 [20.246-27.758] | 24.002 [20.246-27.758] | 10424.0 [10420.2-10427.8] | 41624.0 [41620.2-41627.8] | 2 |
| linux | 10000000 | 16 | dir | shard 0 after merge | 1000 | miss | 1051 | 3707104 | 17.624 [17.310-17.939] | 17.624 [17.310-17.939] | 10527.6 [10527.3-10527.9] | 42057.6 [42057.3-42057.9] | 2 |
| linux | 10000000 | 64 | dir | all | 1000 | hit | 3100 | 11553808 | 61.932 [58.056-65.807] | 61.932 [58.056-65.807] | 31061.9 [31058.1-31065.8] | 124061.9 [124058.1-124065.8] | 2 |
| linux | 10000000 | 64 | dir | all | 1000 | miss | 3339 | 12420432 | 53.160 [52.892-53.427] | 53.160 [52.892-53.427] | 33443.2 [33442.9-33443.4] | 133613.2 [133612.9-133613.4] | 2 |
| linux | 10000000 | 64 | dir | all | 100000 | hit | 87967 | 306620752 | 3694.7 [3405.3-3984.2] | 3694.7 [3405.3-3984.2] | 883364.7 [883075.3-883654.2] | 3522374.7 [3522085.3-3522664.2] | 2 |
| linux | 10000000 | 64 | dir | all | 100000 | miss | 94530 | 329380656 | 3948.3 [3577.3-4319.3] | 3948.3 [3577.3-4319.3] | 949248.3 [948877.3-949619.3] | 3785148.3 [3784777.3-3785519.3] | 2 |
| linux | 10000000 | 64 | dir | shard 0 before merge | 1000 | hit | 1172 | 4086656 | 40.530 [37.911-43.150] | 40.530 [37.911-43.150] | 11760.5 [11757.9-11763.1] | 46920.5 [46917.9-46923.1] | 2 |
| linux | 10000000 | 64 | dir | shard 0 before merge | 1000 | miss | 1170 | 4079712 | 37.291 [32.741-41.842] | 37.291 [32.741-41.842] | 11737.3 [11732.7-11741.8] | 46837.3 [46832.7-46841.8] | 2 |
| linux | 10000000 | 64 | dir | shard 0 after merge | 1000 | hit | 824 | 2874656 | 18.743 [17.255-20.230] | 18.743 [17.255-20.230] | 8258.7 [8257.3-8260.2] | 32978.7 [32977.3-32980.2] | 2 |
| linux | 10000000 | 64 | dir | shard 0 after merge | 1000 | miss | 839 | 2926736 | 16.328 [16.060-16.596] | 16.328 [16.060-16.596] | 8406.3 [8406.1-8406.6] | 33576.3 [33576.1-33576.6] | 2 |
| linux | 10000000 | 256 | dir | all | 1000 | hit | 3052 | 11868256 | 60.629 [45.208-76.050] | 60.629 [45.208-76.050] | 30580.6 [30565.2-30596.1] | 122140.6 [122125.2-122156.1] | 2 |
| linux | 10000000 | 256 | dir | all | 1000 | miss | 3010 | 11701216 | 54.162 [51.267-57.058] | 54.162 [51.267-57.058] | 30154.2 [30151.3-30157.1] | 120454.2 [120451.3-120457.1] | 2 |
| linux | 10000000 | 256 | dir | all | 100000 | hit | 78319 | 274052656 | 2800.3 [2652.7-2947.9] | 2800.3 [2652.7-2947.9] | 785990.3 [785842.7-786137.9] | 3135560.3 [3135412.7-3135707.9] | 2 |
| linux | 10000000 | 256 | dir | all | 100000 | miss | 73896 | 258398352 | 2953.1 [2800.1-3106.1] | 2953.1 [2800.1-3106.1] | 741913.1 [741760.1-742066.1] | 2958793.1 [2958640.1-2958946.1] | 2 |
| linux | 10000000 | 256 | dir | shard 0 before merge | 1000 | hit | 480 | 1674048 | 25.460 [24.010-26.911] | 25.460 [24.010-26.911] | 4825.5 [4824.0-4826.9] | 19225.5 [19224.0-19226.9] | 2 |
| linux | 10000000 | 256 | dir | shard 0 before merge | 1000 | miss | 466 | 1624816 | 24.963 [23.176-26.749] | 24.963 [23.176-26.749] | 4685.0 [4683.2-4686.7] | 18665.0 [18663.2-18666.7] | 2 |
| linux | 10000000 | 256 | dir | shard 0 after merge | 1000 | hit | 492 | 1712592 | 15.746 [15.341-16.150] | 15.746 [15.341-16.150] | 4935.7 [4935.3-4936.2] | 19695.7 [19695.3-19696.2] | 2 |
| linux | 10000000 | 256 | dir | shard 0 after merge | 1000 | miss | 480 | 1670928 | 17.058 [14.704-19.413] | 17.058 [14.704-19.413] | 4817.1 [4814.7-4819.4] | 19217.1 [19214.7-19219.4] | 2 |
| linux | 100000000 | 1 | dir | all | 1000 | hit | 6013 | 23975296 | 88.897 [65.720-112.1] | 88.897 [65.720-112.1] | 60218.9 [60195.7-60242.1] | 240608.9 [240585.7-240632.1] | 2 |
| linux | 100000000 | 1 | dir | all | 1000 | miss | 4501 | 18392416 | 56.231 [51.135-61.327] | 56.231 [51.135-61.327] | 45066.2 [45061.1-45071.3] | 180096.2 [180091.1-180101.3] | 2 |
| linux | 100000000 | 1 | dir | all | 100000 | hit | 144293 | 527618864 | 6500.4 [6464.4-6536.4] | 6500.4 [6464.4-6536.4] | 1449430.4 [1449394.4-1449466.4] | 5778220.4 [5778184.4-5778256.4] | 2 |
| linux | 100000000 | 1 | dir | all | 100000 | miss | 39736 | 158804992 | 3169.3 [2919.6-3419.1] | 3169.3 [2919.6-3419.1] | 400529.3 [400279.6-400779.1] | 1592609.3 [1592359.6-1592859.1] | 2 |
| linux | 100000000 | 1 | dir | shard 0 before merge | 1000 | hit | 6539 | 26120432 | 72.102 [61.938-82.266] | 72.102 [61.938-82.266] | 65462.1 [65451.9-65472.3] | 261632.1 [261621.9-261642.3] | 2 |
| linux | 100000000 | 1 | dir | shard 0 before merge | 1000 | miss | 4501 | 18392416 | 57.567 [56.414-58.719] | 57.567 [56.414-58.719] | 45067.6 [45066.4-45068.7] | 180097.6 [180096.4-180098.7] | 2 |
| linux | 100000000 | 1 | dir | shard 0 after merge | 1000 | hit | 3056 | 11893376 | 43.760 [31.758-55.763] | 43.760 [31.758-55.763] | 30603.8 [30591.8-30615.8] | 122283.8 [122271.8-122295.8] | 2 |
| linux | 100000000 | 1 | dir | shard 0 after merge | 1000 | miss | 1012 | 4138912 | 9.540 [9.390-9.689] | 9.540 [9.390-9.689] | 10129.5 [10129.4-10129.7] | 40489.5 [40489.4-40489.7] | 2 |
| linux | 100000000 | 64 | dir | all | 1000 | hit | 9408 | 35331552 | 130.8 [130.7-130.9] | 130.8 [130.7-130.9] | 94210.8 [94210.7-94210.9] | 376450.8 [376450.7-376450.9] | 2 |
| linux | 100000000 | 64 | dir | all | 1000 | miss | 10452 | 39241488 | 127.6 [125.6-129.6] | 127.6 [125.6-129.6] | 104647.6 [104645.6-104649.6] | 418207.6 [418205.6-418209.6] | 2 |
| linux | 100000000 | 64 | dir | all | 100000 | hit | 315743 | 1105345760 | 8216.6 [8087.2-8346.0] | 8216.6 [8087.2-8346.0] | 3165646.6 [3165517.2-3165776.0] | 12637936.6 [12637807.2-12638066.0] | 2 |
| linux | 100000000 | 64 | dir | all | 100000 | miss | 361226 | 1263239648 | 9604.9 [9135.0-10074.7] | 9604.9 [9135.0-10074.7] | 3621864.9 [3621395.0-3622334.7] | 14458644.9 [14458175.0-14459114.7] | 2 |
| linux | 100000000 | 64 | dir | shard 0 before merge | 1000 | hit | 4209 | 14754672 | 94.625 [92.613-96.637] | 94.625 [92.613-96.637] | 42184.6 [42182.6-42186.6] | 168454.6 [168452.6-168456.6] | 2 |
| linux | 100000000 | 64 | dir | shard 0 before merge | 1000 | miss | 4168 | 14611696 | 84.214 [76.503-91.925] | 84.214 [76.503-91.925] | 41764.2 [41756.5-41771.9] | 166804.2 [166796.5-166811.9] | 2 |
| linux | 100000000 | 64 | dir | shard 0 after merge | 1000 | hit | 1196 | 4283552 | 18.767 [18.733-18.801] | 18.767 [18.733-18.801] | 11978.8 [11978.7-11978.8] | 47858.8 [47858.7-47858.8] | 2 |
| linux | 100000000 | 64 | dir | shard 0 after merge | 1000 | miss | 1180 | 4226752 | 19.627 [19.274-19.980] | 19.627 [19.274-19.980] | 11819.6 [11819.3-11820.0] | 47219.6 [47219.3-47220.0] | 2 |
| macos | 10000000 | 1 | dir | all | 1000 | hit | 2907 | 11273712 | 153.8 | 153.8 | 29223.8 | 116433.8 | 1 |
| macos | 10000000 | 1 | dir | all | 1000 | miss | 1368 | 5585232 | 70.378 | 70.378 | 13750.4 | 54790.4 | 1 |
| macos | 10000000 | 1 | dir | all | 100000 | hit | 79348 | 278211904 | 6406.8 | 6406.8 | 799886.8 | 3180326.8 | 1 |
| macos | 10000000 | 1 | dir | all | 100000 | miss | 6583 | 25254208 | 1912.6 | 1912.6 | 67742.6 | 265232.6 | 1 |
| macos | 10000000 | 1 | dir | shard 0 before merge | 1000 | hit | 2988 | 11604864 | 164.4 | 164.4 | 30044.4 | 119684.4 | 1 |
| macos | 10000000 | 1 | dir | shard 0 before merge | 1000 | miss | 1368 | 5585232 | 72.362 | 72.362 | 13752.4 | 54792.4 | 1 |
| macos | 10000000 | 1 | dir | shard 0 after merge | 1000 | hit | 2534 | 9757760 | 122.8 | 122.8 | 25462.8 | 101482.8 | 1 |
| macos | 10000000 | 1 | dir | shard 0 after merge | 1000 | miss | 869 | 3555056 | 35.077 | 35.077 | 8725.1 | 34795.1 | 1 |
| macos | 10000000 | 1 | s3 | all | 1000 | hit | 2907 | 11273712 | 9014.2 | 9014.2 | 38084.2 | 125294.2 | 1 |
| macos | 10000000 | 1 | s3 | all | 1000 | miss | 1368 | 5585232 | 4611.8 | 4611.8 | 18291.8 | 59331.8 | 1 |
| macos | 10000000 | 1 | s3 | all | 100000 | hit | 79348 | 278211904 | 222643.3 | 222643.3 | 1016123.3 | 3396563.3 | 1 |
| macos | 10000000 | 1 | s3 | all | 100000 | miss | 6583 | 25254208 | 19623.7 | 19623.7 | 85453.7 | 282943.7 | 1 |
| macos | 10000000 | 1 | s3 | shard 0 before merge | 1000 | hit | 2988 | 11604864 | 8240.1 | 8240.1 | 38120.1 | 127760.1 | 1 |
| macos | 10000000 | 1 | s3 | shard 0 before merge | 1000 | miss | 1368 | 5585232 | 3703.2 | 3703.2 | 17383.2 | 58423.2 | 1 |
| macos | 10000000 | 1 | s3 | shard 0 after merge | 1000 | hit | 2534 | 9757760 | 6853.0 | 6853.0 | 32193.0 | 108213.0 | 1 |
| macos | 10000000 | 1 | s3 | shard 0 after merge | 1000 | miss | 869 | 3555056 | 2344.8 | 2344.8 | 11034.8 | 37104.8 | 1 |
| macos | 10000000 | 64 | dir | all | 1000 | hit | 3100 | 11553808 | 163.8 | 163.8 | 31163.8 | 124163.8 | 1 |
| macos | 10000000 | 64 | dir | all | 1000 | miss | 3339 | 12420432 | 182.9 | 182.9 | 33572.9 | 133742.9 | 1 |
| macos | 10000000 | 64 | dir | all | 100000 | hit | 87967 | 306620752 | 7442.5 | 7442.5 | 887112.5 | 3526122.5 | 1 |
| macos | 10000000 | 64 | dir | all | 100000 | miss | 94530 | 329380656 | 7944.1 | 7944.1 | 953244.1 | 3789144.1 | 1 |
| macos | 10000000 | 64 | dir | shard 0 before merge | 1000 | hit | 1172 | 4086656 | 81.172 | 81.172 | 11801.2 | 46961.2 | 1 |
| macos | 10000000 | 64 | dir | shard 0 before merge | 1000 | miss | 1170 | 4079712 | 80.399 | 80.399 | 11780.4 | 46880.4 | 1 |
| macos | 10000000 | 64 | dir | shard 0 after merge | 1000 | hit | 824 | 2874656 | 51.443 | 51.443 | 8291.4 | 33011.4 | 1 |
| macos | 10000000 | 64 | dir | shard 0 after merge | 1000 | miss | 839 | 2926736 | 46.921 | 46.921 | 8436.9 | 33606.9 | 1 |
| macos | 10000000 | 64 | s3 | all | 1000 | hit | 3100 | 11553808 | 8508.0 | 8508.0 | 39508.0 | 132508.0 | 1 |
| macos | 10000000 | 64 | s3 | all | 1000 | miss | 3339 | 12420432 | 9420.8 | 9420.8 | 42810.8 | 142980.8 | 1 |
| macos | 10000000 | 64 | s3 | all | 100000 | hit | 87967 | 306620752 | 247362.7 | 247362.7 | 1127032.7 | 3766042.7 | 1 |
| macos | 10000000 | 64 | s3 | all | 100000 | miss | 94530 | 329380656 | 279026.7 | 279026.7 | 1224326.7 | 4060226.7 | 1 |
| macos | 10000000 | 64 | s3 | shard 0 before merge | 1000 | hit | 1172 | 4086656 | 3235.0 | 3235.0 | 14955.0 | 50115.0 | 1 |
| macos | 10000000 | 64 | s3 | shard 0 before merge | 1000 | miss | 1170 | 4079712 | 3211.2 | 3211.2 | 14911.2 | 50011.2 | 1 |
| macos | 10000000 | 64 | s3 | shard 0 after merge | 1000 | hit | 824 | 2874656 | 2240.0 | 2240.0 | 10480.0 | 35200.0 | 1 |
| macos | 10000000 | 64 | s3 | shard 0 after merge | 1000 | miss | 839 | 2926736 | 2418.8 | 2418.8 | 10808.8 | 35978.8 | 1 |

| system | ids | S | backend | GETs | bytes in | put requests | bytes out | removal requests | local ms | model ms at 0 ms | model ms at 10 ms | model ms at 40 ms | runs |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| linux | 10000000 | 1 | dir | 4 | 560013312 | 36 | 559980544 | 1 | 4609.8 [4243.7-4975.9] | 4609.8 [4243.7-4975.9] | 5019.8 [4653.7-5385.9] | 6249.8 [5883.7-6615.9] | 2 |
| linux | 10000000 | 16 | dir | 4 | 35029504 | 5 | 35004928 | 1 | 287.1 [240.1-334.1] | 287.1 [240.1-334.1] | 387.1 [340.1-434.1] | 687.1 [640.1-734.1] | 2 |
| linux | 10000000 | 64 | dir | 3 | 8751104 | 1 | 8726528 | 1 | 66.100 [58.259-73.941] | 66.100 [58.259-73.941] | 116.1 [108.3-123.9] | 266.1 [258.3-273.9] | 2 |
| linux | 10000000 | 256 | dir | 4 | 2216224 | 1 | 2191648 | 1 | 17.686 [16.473-18.900] | 17.686 [16.473-18.900] | 77.686 [76.473-78.900] | 257.7 [256.5-258.9] | 2 |
| linux | 100000000 | 1 | dir | 9 | 5601660928 | 336 | 5601566720 | 1 | 76631.3 [73857.9-79404.7] | 76631.3 [73857.9-79404.7] | 80091.3 [77317.9-82864.7] | 90471.3 [87697.9-93244.7] | 2 |
| linux | 100000000 | 64 | dir | 8 | 87627264 | 8 | 87561728 | 1 | 831.3 [755.3-907.4] | 831.3 [755.3-907.4] | 1001.3 [925.3-1077.4] | 1511.3 [1435.3-1587.4] | 2 |
| macos | 10000000 | 1 | dir | 4 | 560013312 | 36 | 559980544 | 1 | 4971.4 | 4971.4 | 5381.4 | 6611.4 | 1 |
| macos | 10000000 | 1 | s3 | 4 | 560013312 | 36 | 559980544 | 1 | 13333.2 | 13333.2 | 13743.2 | 14973.2 | 1 |
| macos | 10000000 | 64 | dir | 3 | 8751104 | 1 | 8726528 | 1 | 67.543 | 67.543 | 117.5 | 267.5 | 1 |
| macos | 10000000 | 64 | s3 | 3 | 8751104 | 1 | 8726528 | 1 | 247.9 | 247.9 | 297.9 | 447.9 | 1 |

The rows with the `s3` backend are the emulator runs, next to the `dir` rows of
the same system. The counts of the two backends are the same: the objects, the
bytes, the put requests, the GETs and the GET bytes. The local times differ. For
a batch of 100,000 hit ids at S = 1 on the host, the local time is 6406.8 ms with
`dir` and 222643.3 ms with `s3`. Both runs have 79348 GETs.

At 10M, a batch of 1,000 hit ids has 2907 GETs at S = 1. It has 3613 GETs at
S = 16, 3100 at S = 64 and 3052 at S = 256. A batch of 1,000 miss ids has 1368,
3898, 3339 and 3010 GETs for the same S.

For the ids of shard 0, a batch of 1,000 hit ids has these GETs before and after
the merge of shard 0:

- S = 1: 2988 and 2534
- S = 16: 2075 and 1040
- S = 64: 1172 and 824
- S = 256: 480 and 492

The model time of the batch of 1,000 hit ids at S = 1 is 29113.8 ms at 10 ms of
added latency.

### Outcomes

There is one row for each case that ran in Docker (the outcome file of the
case) and for each emulator run on the host. All 12 Linux cases and both
emulator runs ended with exit 0. No case ended by a timeout, and the OOM killer
did not stop any case. No case ran at a smaller size. One run at 1M ids for a
trial of the method ended with exit 137 from the OOM killer, as the Method says.
It is not a result row. The macOS rows of the tables are host rows. They are
apart from the Linux rows.

| case | cap | exit | OOM killed | seconds | host load before | host load after |
|---|---|---|---|---|---|---|
| 10000000-capped-r1 | 35 MiB | 0 | false | 102 | 30.49,30.04,31.39 | 29.51,30.12,31.29 |
| 10000000-capped-r2 | 35 MiB | 0 | false | 104 | 35.36,31.47,31.52 | 40.58,34.30,32.61 |
| 10000000-free-r1 | free | 0 | false | 53 | 31.11,29.91,31.44 | 30.62,30.06,31.41 |
| 10000000-free-r2 | free | 0 | false | 56 | 31.10,30.43,31.20 | 33.65,31.07,31.38 |
| 10000000-shards-r1 | free | 0 | false | 142 | 30.43,30.30,31.35 | 31.30,30.44,31.22 |
| 10000000-shards-r2 | free | 0 | false | 184 | 41.82,34.66,32.74 | 50.27,41.64,36.05 |
| 100000000-capped-r1 | 114 MiB | 0 | false | 512 | 34.04,41.02,41.65 | 20.81,24.71,32.91 |
| 100000000-capped-r2 | 114 MiB | 0 | false | 669 | 22.77,23.39,26.76 | 26.59,27.67,27.73 |
| 100000000-free-r1 | free | 0 | false | 506 | 42.76,42.07,41.79 | 34.96,41.43,41.80 |
| 100000000-free-r2 | free | 0 | false | 490 | 24.64,23.78,29.18 | 22.87,23.44,26.84 |
| 100000000-shards-r1 | free | 0 | false | 379 | 20.59,24.60,32.82 | 25.03,23.82,29.26 |
| 100000000-shards-r2 | free | 0 | false | 376 | 26.54,27.64,27.72 | 21.90,23.53,25.73 |
| emu-10000000-dir (host, versitygw container for s3) | none | 0 (JSON written) | - | - | { 50.48 42.24 36.42 } | { 55.70 48.82 40.36 } |
| emu-10000000-s3 (host, versitygw container for s3) | none | 0 (JSON written) | - | - | { 55.70 48.82 40.36 } | { 44.40 42.30 41.87 } |

The cap reached the filter and fence pages in all four capped cases: the
resident share is below 1 in each of them (see the table of IDX-01). In the free
cases at 100M, some reads from storage happen in one round (2535.7 B per hit
lookup of `current`). The VM shares its page cache with other containers. The
table shows the range.

### Not measured

- Option 3 of #110, a prolly tree for the chunk index. It is not in this
  milestone.
- The peak RAM of a garbage-collection mark by id range. Issue #110 lists it. It
  is not in IDX-01 to IDX-03.
- A cold page cache of the current layout. The bench builds the runs with the
  product merge code. It cannot empty their page cache without a change to the
  product. All lookup times of the current layout come after a warm-up pass.
- IDX-02 and IDX-03 with a memory limit. The capped cases have no shard stage.

The owner decides on #110. Phase 57 reads these numbers.


## Where to read more

- [storage-many-writers.md](storage-many-writers.md): the packs, the leases,
  the journal of a machine and the collector of the engine.
- [storage-backends.md](storage-backends.md): the traits of the storage and
  the backends (the places that keep the data).
- [store-format.md](store-format.md): the store header and its flags.
- [metadata-maps.md](metadata-maps.md): the metadata maps.
