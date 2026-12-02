# Limits of a SliceFS store

This page lists the size and count limits of a SliceFS store and the code
that sets each one. It is the design source for the user page
`docs/user/limits.md` (milestone v2.3, issue #158).

Status: the numbers are true for store format 9 with the prolly metadata
maps of Phase 26 (#215). The five metadata maps are prolly trees; none is
held whole in RAM.

## Summary

| Item | Limit | Set by |
| --- | --- | --- |
| Size of one file | 1 TiB (2^40 bytes); a larger write or truncate fails with `EFBIG` | `MAX_FILE_SIZE` in `crates/slicefs-cli/src/filesystem.rs` |
| Inodes created in one store | 2^64 (inode numbers are `u64`, only go up, never reused) | `InodeAlloc` in `crates/metadata/src/inode_alloc.rs` |
| Files and directories in one store (design target) | 1,000,000,000 or more, no map whole in RAM | `docs/design/store-format.md`, "Metadata maps (store format 9)" |
| Entries in one directory | no limit (one tree entry per name) | `dir_data` key grammar |
| Length of one name | 255 bytes | `NAME_MAX` in `crates/metadata/src/store.rs` |
| Depth checked by a rename | 2^20 ancestor levels | `MAX_ANCESTOR_STEPS` in `crates/slicefs-cli/src/filesystem.rs` |
| Head per store | 1: the last `RootUpdate` names one head commit and the ref that owns it (no ref after a delete of that ref) | `RootState` in `crates/metadata/src/segment/mod.rs` |
| Mounts of one store at a time | 1; mounts of a store that this release can only read share the lock | the store lock (`lock_write_mount`, `lock_read_mount` in `crates/slicefs-cli/src/header.rs`) |
| Refs per store (branches, tags, pins, temp) | 16,384 (`MAX_REFS`); soft limit 10,000, measured ([ref-scale.md](../research/ref-scale.md)); see "Roots and refs" below | `crates/metadata/src/registry.rs` |
| Registry checkpoint | 32 MiB | `MAX_CHECKPOINT_BYTES` in `crates/metadata/src/registry.rs` |
| Stores | no limit (each store is its own folder) | — |
| Prolly tree entry (key and value) | 2,048 bytes | `MAX_ENTRY` in `crates/prolly/src/lib.rs` |
| Prolly key | 1,024 bytes | `MAX_KEY` |
| Prolly node | 16 KiB when written; readers accept up to 32 KiB | `NODE_MAX`, `MAX_NODE_MAX` |
| Root record | 197 bytes | `crates/metadata/src/store.rs` |
| Store header (`FORMAT` file) | 64 KiB | `MAX_HEADER` in `crates/slicefs-cli/src/header.rs` |
| Length of one xattr name | 1 to 255 bytes | `XATTR_NAME_MAX` in `crates/metadata/src/xattr.rs` |
| Xattrs per file, and their total size | no limit; memory per call is bounded | "Xattrs" below |

## Files

- A file can be at most 1 TiB. The limit is checked before a write or a
  truncate: `offset + length` must fit in `u64` and be at most
  `MAX_FILE_SIZE`, else the call fails with `EFBIG`. A Kani proof covers the
  check on all inputs.
- The content of a file is cut into chunks with FastCDC (default 4/8/32 KiB:
  minimum, average, maximum). The chunk list of a file (its manifest) is a
  content-cut tree, so the daemon memory per file stays bounded at any file
  size (#98).
- The manifest grows with the file at about 33 bytes per chunk. With the
  default average chunk of 8 KiB, a 1 TiB file has about 4 GB of manifest
  nodes. They are read and written node by node.

## Files and directories in a store

- Inode numbers are `u64`. The allocator only goes up and never reuses a
  number, so a store can create about 1.8 x 10^19 inodes in its life.
- The design target is 1,000,000,000 files and directories or more in one
  store. No operation loads a whole metadata map into RAM: not mount, not
  stats, not GC, not scrub. Counts come from the counts in the internal tree
  entries or from the root record.
- At 1,000,000,000 entries the prolly trees are 4 to 5 levels high (layout a,
  L = 8,192, NODE_MAX = 16 KiB). A change of one entry reads and writes about
  one path of nodes per changed tree.
- Directory entries are stored by name: the key is the directory inode
  number and the entry name. One directory can have any number of entries,
  and one change in a directory touches one path of nodes. `.` and `..` are
  stored as entries. Readdir is a range scan in name byte order.
- **Readdir paging:** each open directory handle keeps a resume cursor: the
  offset and the name of each entry of its last reply. The next readdir at
  one of those offsets resumes the range scan after that name. So a full
  listing reads each entry once, and a name that is created or removed
  between two replies does not make another entry come twice or not at all.
- **Cost to note:** an offset other than 0 that is not in the last reply of
  the handle (for example a seekdir to an older offset) is an entry index:
  the scan starts at the directory start and skips that many entries. If the
  directory changed since that offset was given, an entry can be skipped or
  repeated. Memory stays bounded: one reply of names per open handle.

## Roots and refs

The design is in [registry.md](registry.md).

- A store has one head: the commit of the last `RootUpdate` record and the
  ref that owns it (no ref after an offline delete of that ref). A mount that opens another branch first moves the head
  to that branch (a switch record). GC keeps the head and the commit of
  every ref, with their trees.
- One mount at a time can use a store: a writable mount, and a tag or a pin
  mount, hold the exclusive store lock. The one exception is a store that
  this release can only read: its mounts are read-only and share the lock.
- A tag is a ref to a commit. A commit names its tree root, and trees
  share nodes with each other until they change. `slicefs root` and
  `slicefs pin` make and remove refs, offline or through the mount of the
  store (the `ctl/` spool). `slicefs mount --root <ref>`
  mounts a branch writable, and a tag or a pin read-only.
- **Limit to note:** the ref registry is held whole in RAM
  (`Registry` in `crates/metadata/src/registry.rs`). It is stored whole in
  each `RootUpdate` record of the write log (the registry checkpoint). The
  soft limit is 10,000 refs, measured in
  [docs/research/ref-scale.md](../research/ref-scale.md): with 10,000 refs
  that have short names a commit takes 95 to 104 ms (85 ms with 1 ref). The
  run measured a checkpoint of 768,900 bytes with the checkpoint version 1;
  version 2 has a fixed part 7 bytes larger, so the same refs now give
  768,907 bytes. The hard caps are 16,384 refs and a 32 MiB checkpoint. More refs would break the rule that no list grows without
  limit in RAM. A registry as a prolly tree is later work.
- GC gets its roots from the registry, plus the head. The mark keeps an
  exact visited set of tree nodes for each map (internal nodes and leaves,
  with leaves at most a quarter of it), at most 262,144 entries. That is
  about 18 MiB of RAM when full, and up to about 27 MiB for a short time
  while a hash table grows (the old and the new table exist together). A node that
  an earlier root of the same mark has walked is skipped before it is read.
  So refs whose trees share nodes cost one walk plus their changed paths.
  Measured on a 1,000,000-file state whose files share their content (so
  the time is the tree walk): the mark takes 3.95 s with 1 root,
  4.03 s with 100 roots and 11.24 s with 10,000 roots, which is less than
  1 ms for each extra root. The leaves fit in the set only up to about
  2,000,000 files, and all refs of one mark share that leaf quota. Past it,
  an extra ref reads again the leaves under the level-1 nodes that its
  changes reach. The temp-space check of the mark counts the leaves of the
  largest ref and about 3 new leaves for each other ref. The refs that fit
  in the quota count 4,096 sorter keys each, and the other refs count about
  131,072 each. At 1,000,000 files, 10,908 extra refs fit.
  Past the caps of the set, the cost grows toward one walk per ref. Scrub
  does not skip nodes.
- A GC copies the registry once for each part, inside the gate hold of its
  start. It keeps the first copy for the whole run, so a ref that is deleted
  during a GC keeps its objects until the run ends. A ref or a head commit
  that is made between parts is rooted too.
- A ref made from a raw commit hash is verified first (its commit and the
  whole state it names must read). It is refused while a GC runs
  (`GcRunning`; retry after the GC). If a GC began during each of its two
  verifies and none runs at the end, it is refused with
  `GcChangedDuringVerify` (retry later). A target that is not whole is refused
  (`TargetUnresolved`). A ref to the head or to a commit that a ref already
  names is made as before. `root create` makes its commit after it reads the
  GC state, and it writes the ref only when the GC state is the same
  (`put_ref_fresh`), so it works during a GC; when a GC began in between, it
  makes the commit again once. The verify of a state of 1,000,000 files took
  7142.1 ms (a ref at the head: 19.9 ms); see
  [Raw-hash ref verify](../research/ref-scale.md#raw-hash-ref-verify).
- `GcRoots::push_commit` is quadratic in the number of distinct commits:
  445 ms for 10,000 and 1,193 ms for 16,384 synthetic pairs (measured). It
  runs once for each GC part. It is not fixed; the hard cap of 16,384 refs
  bounds it.
- One namespace over many stores (a global root) does not exist yet.

## Metadata entries

Store format 9 keeps five metadata maps, each a prolly tree (layout a):

| Map | Key | Value |
| --- | --- | --- |
| `inode_data` | inode number (8 bytes, big endian) | the inode record, inline (56 or 72 bytes) |
| `dir_data` | directory inode number + entry name | child inode number + file type (9 bytes) |
| `manifest_data` | inode number | 33-byte `ObjectKey` of the file's manifest |
| `xattr_data` | inode number + xattr name | tag byte + inline value or `ObjectKey` of a spilled value |
| `refcounts` | 33-byte content key | 8-byte count |

Every entry (key and value) is at most 2,048 bytes, and every key at most
1,024 bytes. A value that does not fit in one entry is not put in the tree:
the tree holds the key of an object that holds the value.

## Xattrs

Each xattr is its own entry in `xattr_data` (owner decision of Phase 26,
2026-11-27):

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

This replaces the earlier design, where all xattrs of a file were one
serialized set, inline or spilled as one object. With that design a file with
many or large xattrs had to be read and written whole in RAM.

setxattr checks the flags `XATTR_CREATE` and `XATTR_REPLACE` in the same
inode hold as the set: `XATTR_CREATE` on a name that exists is EEXIST,
`XATTR_REPLACE` on a name that does not exist is ENODATA (ENOATTR on macOS),
and both flags at once are EINVAL. So two creates of one name cannot both
succeed.
