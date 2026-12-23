# Limits of a SliceFS store

This page lists the size and count limits of a SliceFS store and the code
that sets each one. It is the design source for the user page
[docs/user/limits.md](../user/limits.md).

Status: implementation and format-11 bounds, not measured maximum capacities. The four metadata maps are
prolly trees, and none of them is held whole in RAM. Each ref is one engine
record (see [refs.md](refs.md)).

## Summary

| Item | Limit | Set by |
| --- | --- | --- |
| Size of one file | 1 TiB (2^40 bytes) for writes/truncates through a mount; larger requests fail with `EFBIG`. On-disk size is u64 (2^64−1 bytes addressable); seed/import do not apply the mount cap. | `MAX_FILE_SIZE` in `crates/slicefs/src/filesystem.rs` |
| Inodes allocated in a fresh tree lineage | 2^64−3 normal allocations before exhausting the next-ID field (`u64`, starts at 2, never reused by that allocator); overflow is not guarded | `InodeAlloc` in `crates/metadata/src/inode_alloc.rs` |
| Files and directories (design target, not qualified capacity) | 1,000,000,000 or more, no map whole in RAM | `docs/design/store-format.md`, "Metadata maps" |
| Entries in one directory | No separate fixed entry cap for ordinary names; subject to inode and tree count bounds | `dir_data` key grammar |
| Immediate subdirectories | 2^32−3 with exact u32 nlink (starts at 2); current arithmetic can overflow | `crates/metadata/src/inode.rs` and `crates/slicefs/src/filesystem.rs` |
| Length of one name | 1 to 255 bytes; bytes, UTF-8 or not; no 0 byte, no `/`, not `.` or `..` | `NAME_MAX` and `check_name_bytes` in `crates/metadata/src/store.rs` |
| New names on a writable mount | UTF-8 only; a name that is not UTF-8 gives `EINVAL` (#555) | `write_name` in `crates/slicefs/src/handlers.rs` |
| Depth checked by a rename | 2^20 ancestor levels | `MAX_ANCESTOR_STEPS` in `crates/slicefs/src/filesystem.rs` |
| Mounts of one store on one machine | 1 store process, at most 64 mounts in it; 1 writable mount of each branch; a `--read-only` mount with no store process and a mount of a store that this release can only read run in their own process | `ctl/mounted.lock` (`crates/slicefs/src/ctl.rs`) and `MAX_ROOTS` (`crates/slicefs/src/store_host.rs`); the store lock (`lock_read_mount` in `crates/slicefs/src/header.rs`) |
| Writers of one branch | 1 at a time, on all machines | the lease in the branch record (`crates/storage-engine/src/record.rs`) |
| Refs per store (branches, tags, pins, temp branches) | no limit in the code; `root list` and `pin list` keep every ref in RAM | `RefMap::list` in `crates/metadata/src/names.rs` |
| Name of a ref | 255 UTF-8 bytes; branch/tag backend keys also at most 240 encoded bytes (including any internal prefix); pin display names live in the ref note | `MAX_NAME` in `crates/metadata/src/names.rs`, `MAX_KEY` in `crates/storage/src/shared.rs` |
| Note of a ref | 8,192 bytes; 64 properties, a key of 64 bytes, a value of 1,024 bytes | `MAX_NOTE`, `MAX_PROPS`, `MAX_PROP_KEY`, `MAX_PROP_VALUE` in `crates/metadata/src/names.rs` |
| End time of a ref (`--ttl`) | 3,650 days | `MAX_TTL_SECS` in `crates/metadata/src/names.rs` |
| Commit message | 64 KiB | `MAX_MESSAGE` in `crates/metadata/src/commit.rs` |
| Small value (a record in `name/`, `branch/`, `lease/`, `gc/`, `moved/`) | 16 MiB | `MAX_ROOT` in `crates/storage/src/lib.rs` |
| Object | 1 MiB, or the max chunk of the profile when that is more; at most 16 MiB | `Tuning::max_object`, `Tuning::MAX_OBJECT_LIMIT` in `crates/storage-engine/src/store.rs` |
| Pack | 32 MiB, or 4 x the max chunk; at most 64 MiB | `Tuning::for_chunk_max` in `crates/storage-engine/src/store.rs` |
| Small pack | 8 MiB by default, and at most the size of a pack | `Tuning::small_pack_bytes` in `crates/storage-engine/src/store.rs` |
| Snapshot object | 5 TiB (the limit of one S3 object) | `MAX_SNAP` in `crates/storage/src/shared.rs` |
| Packs of one commit | no limit in the record: the record names a pack-list object (before #515, a record of 16 MiB held about 453,000 packs) | `Commit::list` in `crates/storage-engine/src/record.rs` |
| Packs in one page of a pack list | 65,536 by default; a reader takes at most 1,048,576 | `PackListCfg`, `MAX_PAGE_ENTRIES` in `crates/storage-engine/src/pack_list.rs` |
| Max chunk of a chunk profile | 16 MiB | `ChunkProfile::MAX_LIMIT` in `crates/object-core/src/lib.rs` |
| Stores | no limit (each store is its own folder or S3 prefix) | — |
| Prolly tree entry (key and value) | 2,048 bytes | `MAX_ENTRY` in `crates/prolly/src/lib.rs` |
| Prolly key | 1,024 bytes | `MAX_KEY` |
| Prolly node | 16 KiB when written; readers accept up to 32 KiB | `NODE_MAX`, `MAX_NODE_MAX` |
| Root record | 164 bytes | `root_rec::SIZE` in `crates/metadata/src/store.rs` |
| Page of a manifest list | 64 KiB | `MAX_PAGE_BYTES` in `crates/metadata/src/manifest_pages.rs` |
| Store header (the object of the tag `sys/format`) | 64 KiB | `MAX_HEADER` in `crates/slicefs/src/header.rs` |
| Metadata of one member of a tar import (pax records, GNU long name and link) | 1 MiB | `MAX_META` in `crates/slicefs/src/tar/scan.rs` |
| Length of one xattr name | 1 to 255 bytes | `XATTR_NAME_MAX` in `crates/metadata/src/xattr.rs` |
| Xattrs per file, and their total size | no limit; memory per call is bounded | "Xattrs" below |

## Files

- A mounted write or truncate can extend a file to at most 1 TiB. The limit is checked before a write or a
  truncate: `offset + length` must fit in `u64` and be at most
  `MAX_FILE_SIZE`, else the call fails with `EFBIG`. A Kani proof covers the
  check on all inputs. This is not the theoretical format limit: file size
  and manifest lengths are u64 (2^64−1 bytes); signed platform offsets can
  impose lower limits, e.g. 2^63−1 on 64-bit Linux. See issues [#673](https://github.com/o2alexanderfedin/slicefs/issues/673)
  and [#676](https://github.com/o2alexanderfedin/slicefs/issues/676).
- The content of a file is cut into chunks with FastCDC (default 4/8/32 KiB:
  minimum, average, maximum). The chunk list of a file is a content-cut tree,
  so the daemon memory per file stays bounded at any file size (#98).
- The manifest grows with the file at about 41 bytes per chunk (an
  `ObjectId` and a length). With the default average chunk of 8 KiB, a 1 TiB
  file has about 5 GB of manifest nodes. They are read and written node by
  node.

## Files and directories in a store

- Inode numbers and the next allocator value are `u64`. The allocator starts
  at 2 and its next value lives in the tree root record. Distinct branches
  can use overlapping inode numbers; this is not a store-wide lifetime
  quota. Reserving 0 and the root inode 1, and retaining a representable
  next-ID field, gives 2^64−3 normal allocations from a fresh tree lineage.
  Deleted IDs are not recycled by this allocator; exhaustion is not yet
  handled safely ([#467](https://github.com/o2alexanderfedin/slicefs/issues/467)).
  Hard links do not allocate another inode.
- The design target is 1,000,000,000 files and directories or more in one
  store; this is not a measured maximum ([#677](https://github.com/o2alexanderfedin/slicefs/issues/677)). No operation loads a whole metadata map into RAM: not mount, not
  stats, not GC, not scrub. Counts come from the counts in the internal tree
  entries or from the root record.
- At 1,000,000,000 entries the prolly trees are 4 to 5 levels high (layout a,
  L = 8,192, NODE_MAX = 16 KiB). A change of one entry reads and writes about
  one path of nodes per changed tree.
- Directory entries are stored by name: the key is the directory inode
  number and the entry name. There is no separate fixed entry quota for
  ordinary file names, but inode IDs and the tree's entry counts remain
  bounded. One change in a directory touches one path of nodes. `.` and
  `..` are stored as entries. The exact 32-bit directory link count starts
  at 2 and grows by one per immediate subdirectory, so its arithmetic
  boundary is 2^32−3 subdirectories (ordinary files do not increase it).
  Current unchecked arithmetic does not cleanly enforce that boundary;
  see [#670](https://github.com/o2alexanderfedin/slicefs/issues/670).
  Readdir is a range scan in name byte order.
- **Readdir in pages:** each open directory handle keeps a resume cursor: the
  offset and the name of each entry of its last reply. The next readdir at
  one of those offsets resumes the range scan after that name. So a full
  list reads each entry once, and a name that is created or removed
  between two replies does not make another entry come twice or not at all.
- **Cost to note:** an offset other than 0 that is not in the last reply of
  the handle (for example a seekdir to an older offset) is an entry index:
  the scan starts at the directory start and skips that many entries. If the
  directory changed since that offset was given, an entry can be skipped or
  repeated. Memory stays bounded: one reply of names per open handle.

## Refs, mounts and the collector

The design of refs is in [refs.md](refs.md). The protocol of leases, holds
and the collector is in [storage-many-writers.md](storage-many-writers.md).

- Each ref is one record in the store: a branch in the space `branch/`, a
  tag or a pin in the space `name/`. Each branch has its own head. A commit
  changes only the record of its branch, with one compare and swap. There is
  no head of the whole store.
- **One store process of a store on one machine.** The first writable mount,
  or the first mount of a tag or a pin, becomes the store process. It holds
  an exclusive `flock` on `ctl/mounted.lock` from its start to the end of the
  stop of its last mount. A later mount of the same store sends the request
  `mount` through the request spool. The store process then serves that
  mount too (at most 64 mounts). Each mount holds its own
  `ctl/mount-<id>.lock`. A branch has one writable mount. The first mount
  sets the options of the whole store. A `--read-only` mount joins a store
  process that runs. With no store process, it runs alone in its own
  process. It then holds its own `ctl/mount-<id>.lock` and record. Thus
  `slicefs root list` and `slicefs report` of this machine see it. A mount
  of a store that this release can only read (an
  unknown `ro_compat` flag) makes no `ctl/` folder. It holds the store lock
  shared, so many such mounts can run together. On a file system with no
  `flock`, there is no lock.
- **GC beside all mounts.** The collector round of the store engine is the
  cut (one consistent view) of all writers of the store, on this machine and
  on other machines. The cut includes the leases of the writers, the holds of
  tag and pin mounts, and the branch heads (see
  [storage-many-writers.md](storage-many-writers.md#collect), section
  "Collect"). The timer of a mount (`--gc-interval`) and `slicefs gc` run
  their rounds while roots are mounted and write data. A round frees nothing
  that a mounted root uses, and no root stops during a round. The only local
  check is the readers check. This check runs before each round, and at each
  `Tuning::poll` (2 s) while a round runs. It looks for a reader of this
  machine that holds the store lock (a mount of a store that this release
  can only read, or `rehash`). If the check finds one, the round stops at its
  next safe point, and the store stays whole.
- **Sibling deduplication.** The writers of roots in one store process
  find each other's stored packs (the sibling lookup of the engine). A pack
  still buffered by a writer gives no hit. An `fsync` can flush dirty
  streamed content and manifests, then sync the branch's log, but it does
  not publish the branch head. Two writers can store duplicate content
  before the other pack is discoverable. The collector can remove the extra
  copy later.
- **One writer of a branch on all machines.** The lease of the writer is in
  the branch record. A second writer of the same branch gets `BranchBusy`.
  Two branches share no value, so their writers on other machines never wait
  for each other.
- **Refs have no count limit in the code.** `RefMap::list` gives every ref in
  one vector, so `root list`, `pin list` and the ref checks of `rehash` keep
  every ref in RAM.
- A ref is made from a commit with one create-once (a tag or a pin) or one
  create of a branch record. A pin, a tag or a temporary branch of a commit
  that is not the head of its source walks the closure of that commit
  (`keep_closure` in `crates/metadata/src/closure.rs`). It pins each object
  into the writer of the new ref, so the collector keeps the pack of each
  object. The walk streams: one path of nodes at a time, so RAM does not grow
  with the state. The time grows with the state: the walk reads every node.
  When a round of the collector condemned or doomed the pack of an
  object, that object gives no hit, and the call is refused.
- A temporary branch of `--commit <hash> --temp` has an end time 24 hours
  after the start of the mount (`TEMP_TTL_SECS` in
  `crates/slicefs/src/mount_target.rs`).
- **The collector.** `slicefs gc` and the collector thread of a mount
  (`--gc-interval`) run the engine collector (`storage_engine::collect`)
  with the links of SliceFS (`metadata::refs::SliceRefs`). It walks the
  commit of each tag, each branch head, each tag that a writer publishes now,
  and each hold. It follows the links of each object by its kind (see
  "Object kinds" in [store-format.md](store-format.md#object-kinds)). It does
  not follow the parents of a commit, so the length of a history does not add
  to the cost.
- **Collector memory.** The live set and the places of the objects are in
  sorted temp files (`object_core::extsort`: sort chunks of 4 MiB, at most 32
  merge inputs). The pack index of a round has a fixed RAM budget (see
  "Pack index memory"). The check of the live names after step 8 keeps one
  count and one 128-bit sum, not a list. One collector process keeps one
  entry in RAM for each hold that it saw (`HoldWatch`). GC payload reads use
  bounded waves of at most 256 planned objects, at most 32 concurrent ranges
  (default 16, or the lower `Tuning::parallel`), and a 64 MiB reservation for
  range, decoded and retry/result payload buffers. This is additional to the
  sorter, pack index, writer buffers, codec state and allocator overhead.
  The ordinary extent limit is 2 MiB, the gap limit 16 KiB, or the lower
  `Tuning::read_bytes` and `Tuning::read_gap`; gaps add at most one quarter
  of the useful bytes. A single valid larger object up to 16 MiB is its own
  range. The read workers finish before the collector advances its protocol.
- **Pack index memory.** Each writer, each reader and each round of the
  collector has a pack index. One index keeps at most `Tuning::index_in_ram`
  entries (32,768) in a map in RAM. It also keeps a page cache of at most
  `Tuning::index_cache` bytes (16 MiB). The other entries are in sorted runs
  in a temp file of this host. Each run has filter parts (the parts of a
  filter that tell if an id can be in the run) and fence pages (the first ids
  of the blocks, which send a lookup to the correct block). They are in the
  same temp file, and a lookup reads them through the page cache. A run in a
  temp file keeps only a few fixed bytes in RAM. The budget is for one index,
  not for one process. A process has one index for each writer, one for each
  reader, and one or two in a round of the collector. Thus the RAM of the
  indexes is the budget times the live indexes. It does not grow with the
  count of objects. Some lists have one entry for each pack (the slot table
  of the packs that a plain reader knows, the list of all stored packs of a
  round). These lists still grow with the store, but much more slowly
  (#569). A snapshot build keeps all packs of its dictionary in RAM (#557).
  The packs that live commits name are not in RAM: a round reads each pack
  list one page at a time and puts the names into an external sort (D-10). `benchmarks/index-bench` measures the RAM and
  the lookup time of the index; see
  [RESULTS.md](../../benchmarks/index-bench/RESULTS.md).
- **Collector rounds.** One `run_rounds` call does rounds until one round
  does nothing, and at most 16 rounds (`MOST_ROUNDS` in
  `crates/slicefs/src/collector.rs`).

## Metadata entries

Store format 11 keeps four metadata maps, each a prolly tree (layout a):

| Map | Key | Value |
| --- | --- | --- |
| `inode_data` | inode number (8 bytes, big endian) | the inode record, inline (56 or 72 bytes) |
| `dir_data` | directory inode number + entry name | child inode number + file type (9 bytes) |
| `manifest_data` | inode number | 33-byte `ObjectKey` of the root page of the manifest list of the file |
| `xattr_data` | inode number + xattr name | tag byte + inline value or `ObjectKey` of a spilled value |

Every entry (key and value) is at most 2,048 bytes, and every key at most
1,024 bytes. A value that does not fit in one entry is not put in the tree:
the tree holds the key of an object that holds the value.

## Xattrs

Each xattr is its own entry in `xattr_data`:

- Key: the inode number (8 bytes, big endian) and then the xattr name.
- Value: one tag byte, then either the value bytes (when key and value fit in
  one entry) or the `ObjectKey` of a spilled value.
- A spilled value is stored like file content: chunks and a manifest. It is
  read and written in parts, never whole in RAM.

What this gives:

- `getxattr`, `setxattr` and `removexattr` touch one entry, one path of nodes,
  for any number of xattrs on the file.
- `listxattr` is a range scan over the entries of one inode, read node by
  node.
- A read with an offset (on macOS, for example, the resource fork) reads only
  the chunks it needs.
- Memory per xattr call is bounded by that one call, not by the number or the
  total size of the file's xattrs. So SliceFS needs no limit of its own on
  xattrs for memory safety. On Linux the kernel limits one value to 64 KiB and
  one name list to 64 KiB.

setxattr checks the flags `XATTR_CREATE` and `XATTR_REPLACE` in the same
inode hold as the set: `XATTR_CREATE` on a name that exists is EEXIST,
`XATTR_REPLACE` on a name that does not exist is ENODATA (ENOATTR on macOS),
and both flags at once are EINVAL. So two creates of one name cannot both
succeed.
