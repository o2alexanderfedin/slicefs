# Store header and format policy

This page gives the store header, the feature flags, the messages and the
format policy of a SliceFS store. It also gives the bytes of the metadata
maps and of the commit object. Store format 11 is frozen (see
[Stability](#stability)).

The code of the header is `crates/slicefs/src/header.rs`.

## Store format 11

The store format of this build is 11 (`FORMAT_NUMBER`). Every object of
the store is an object of the engine. The names of the store are in "Store
layout (format 11)" below.

- A store in a directory has the folders of the engine (`STORE_DIRS` in
  `crates/slicefs/src/backend/dir.rs`): `pack/`, `snap/`, `name/`, `lease/`,
  `gc/`, `branch/`, `moved/` and `temp/`, and `local/` for the files of this
  machine. The engine also makes the lock files `lock-pack`, `lock-snap` and
  one `lock-<space>` for each space of values in the store directory
  (`crates/storage/src/shared_dir.rs`). It makes all of them when it
  makes a new store. Thus a command that only reads makes no file in that
  store.
- `local/` is the default journal folder (`--local-dir`): it holds the
  write log of each branch on this machine.
- `ctl/` is the request spool of a mount (see "The request spool").
- A store `s3://BUCKET/PREFIX` has no directory. Its journal folder and the
  file of its store lock are in the folder of the store in `--local-dir`.
  Its `ctl/` folder is in the run folder of the user (the key `run_dir`, see
  "The request spool").
- The first line of the header is `slicefs-store 11 ...`. Every format 11
  header has the incompat flags `refs` and `engine` (`ENGINE_FLAG`, release
  word `ENGINE_RELEASE`, now `v2.5`). A header with no `engine` flag, or
  with another class for it, is refused (M9).
- A store of an older format is refused at every open, and nothing in it
  changes. A header object with a format number below 11 gets M2. A format
  10 store also gets M2 with the number 10, but the open cannot read its
  header object. In the tag record `sys/format` of a format 10 store, the
  commit lists its packs by writer and by number. This build cannot read
  such a record (`damaged data: a tag`). If the record has this layout and
  its kind is `K_FORMAT`, the open gives M2 with the number 10
  (`Store::format_10_tag_kind`, #621). A
  directory with a `FORMAT` file (the header file of an older SliceFS) gets
  M21, with the number in the first line of that file. No migration tool
  exists.
- The header keeps the lines `hash <name>` and `chunks <min> <avg> <max>`.
  Every open gives both to the engine front (`chunk_store::Options`).
- A store has one hash and one chunk profile for all its life. `--hash` with
  another hash than the store has is refused (M22). `--chunk-profile` with
  another profile is refused (M16). `slicefs rehash` writes a copy of the
  store with another hash or chunk profile. The max chunk of a profile is at
  most 16 MiB.
- `--compression` sets the zstd level of the new data of a mount. The
  default is `zstd:3` (`DEFAULT_COMPRESSION`). The engine has no "no
  compression": `none` gives level 0, and level 0 is the default level of
  zstd (3). A command that sets no level writes with level 3
  (`DEFAULT_ZSTD_LEVEL`). `--cache-size` is accepted and has no effect.

### Changes from format 10

| Change | Issue | Where on this page |
|---|---|---|
| The reference-count map is gone. The root record has four map roots and 164 bytes. | #165 | "Root record", "Layout" |
| The old S3 keys `PREFIX/pack/<id>` and `PREFIX/root/<key>` are gone. | #419 | "Old names" |
| The tail of a pack holds its origin (the writer id and a number) under the tail hash. | #281 | "Pack tail" |
| The key of a pack is the store hash of all bytes of the pack. Packs are at `pack/<h2>/<hex>` on all backends. A record codes a pack as its key and its length. | #281, #419 | "Store layout (format 11)", "Records" |
| Snapshot objects are at `snap/<h2>/<hex>`. `snap/` is in `STORE_DIRS`. | #281, #419 | "Snapshot object" |
| A commit record has the field `snap`. A tag and the last commit of a `seed` have a snapshot object. | #281 | "Records", "Which commits get a snapshot object" |
| The `gc/state` record has two lists of snapshot objects after `doomed`. | #281 | "Records" |
| A commit record holds no pack list. A plain commit names a pack-list object (the field `list`). A snapshot commit names only its snapshot object. | #515, #281 | "Records", "Pack-list object" |
| The head of a snapshot object has a role byte. Pack-list objects use the same form, with role 1 or 2. | #515 | "Snapshot object bytes", "Pack-list object" |
| A commit object can link a tar view. Such a commit object has version 2. | #281 | "Commit object" |
| A name of a directory entry is bytes. It can be UTF-8 or not. | #281 | "Layout" |

A format 10 store does not open in this build (M2). No migration tool
exists: [docs/user/upgrade.md](../user/upgrade.md) gives the steps to copy
the files into a new store.

## Store layout (format 11)

This section gives the names of a format 11 store. The directory backend,
the memory backend and the S3 backend use the same names under the store
root for every shared part (#419). Thus a plain copy of the files or objects
moves a store from one backend to the other. The test
`a_directory_store_moves_to_s3_and_back_by_copy`
(`crates/storage-s3/tests/layout.rs`) does this copy, and the test
`the_same_workload_gives_the_same_names` compares the names of the two
backends. The store root is the store directory, or `PREFIX/` of a store
`s3://BUCKET/PREFIX`.

### Shared names

| Name | What it holds |
|---|---|
| `pack/<h2>/<hex>` | All packs of the store: small packs, ordinary packs and one-entry packs (see "Object classes" below). |
| `snap/<h2>/<hex>` | The snapshot metadata objects (#281), the pack-list objects of commits (#515), and the objects of the store index (#709). |
| `name/`, `lease/`, `gc/`, `branch/`, `moved/` | The values. The names and the key text are the same as in format 10. A `moved/` key is the `<hex>` of a pack (in format 10 it was `<writer>/<num>-<len>`). |
| `badcopy/<pack hex>-<object hex>` | The records of bad copies (#719). There is one key for each copy that scrub found bad. The key is the key of the pack, `-`, and the ID of the object. Each part has 66 hex characters (133 characters in all). The value is empty. The engine makes the folder and its lock file `lock-badcopy` when it writes the first record, not when it opens a store. Thus a store can have no `badcopy/` folder. A writer reads all records when it opens and at each full refresh. After that, a put gives no hit on such a copy. An index build uses such a copy only when the store has no other copy of the object. The collector removes the record of a pack that is gone. Rehash does not copy the records. Releases v2.6.0 and v2.7.0 do not read the folder, and they do not change it (tested with `scripts/docker-linux-test/old-binaries.sh`). |
| `sindex/m-<n:016x>`, `sindex/d-<hex>-<len:016x>` | The keys of the store index (#709). There is one manifest key for each build of the collector. There is one delta key for each commit of a writer that found a manifest. The objects that the keys name are in `snap/`. The folder is optional. The first key write makes the folder and its lock file `lock-sindex`. A store with no `sindex/` folder reads each pack table. Releases v2.6.0 and v2.7.0 do not read the folder, and they do not change it (tested with `scripts/docker-linux-test/old-binaries.sh`). See [store-index.md](store-index.md). |
| the tag `sys/format` in `name/` | The header, as in format 10. The header has no new key. |

- `<hex>` is the lowercase hex of the 33-byte tagged id. It has 66
  characters. The first byte of the id is the tag byte, which names the hash
  of the store.
- `<h2>` is the 2 hex characters after the tag byte (characters 3 and 4 of
  `<hex>`). This gives 256 sub-folders. Thus no folder becomes very large on
  a file system, or on an S3 server that keeps each object as a file.
- A name under `pack/` or `snap/` has exactly this form: the prefix, `<h2>`,
  `/`, and 66 characters of `0-9a-f`. `<h2>` is equal to characters 3 and 4
  of `<hex>`. A name with a different form is not a pack or a snapshot
  object of the store, and the code does not read it as one.
- The key does not contain the pack length. The records and the pack-list
  objects that name a pack contain its length.
- `pack/<h2>/<hex>` and `snap/<h2>/<hex>` have 74 characters (5 + 2 + 1 +
  66). On S3, `PREFIX/` comes before them. A `moved/` key has 66 characters.
  This is much less than `MAX_KEY` (240), the maximum length of a value key.

### Per-medium parts

These parts exist only because of the medium. They are not shared names, and
a copy of a store does not copy them.

- Directory backend:
  - `temp/`: the temporary file of a value, one for each space
    (`temp/<space>`).
  - The lock files `lock-pack`, `lock-snap` and `lock-<space>` in the store
    directory.
  - `temp/<hex>.part`: a pack that a writer writes now.
    `temp/snap-<hex>.part`: a snapshot object that a writer writes now.
    Such a file is not a pack or a snapshot object of the store. The writer
    holds a lock on its part file. When the lock of a part is free, the
    process of that part is dead. A later remove of packs or snapshot
    objects removes such a part.
  - A pack file `pack/<h2>/<hex>.new` is a complete pack before its last
    rename. It is a pack of the store, not a per-medium part. A reader reads
    it, but it gives no dedup hits (see
    [storage-many-writers.md](storage-many-writers.md#a-local-directory)).
    A snapshot object has no `.new` name: its move into `snap/<h2>/` is its
    last rename.
  - `local/`: the default local folder. It holds `scratch` and the write log
    of each branch on this machine. The write log is the folder
    `<key>.journal/` with `journal`, `journal.new` and `journal.lock`, the
    lock file `<key>.lock`, and an old log that was put aside as
    `<key>.aside-<n>`.
  - `ctl/`: the request spool of a mount.
  - The store lock is a lock on the store directory. It is not a file.
- S3 backend:
  - The folder of the store in `--local-dir`. It holds `store.lock`,
    `scratch`, and the same write log files as `local/` of a directory store.
  - The folder of the store in the run folder of the user. It holds `ctl/`.

### Old names

In format 10, the directory backend wrote a pack as
`pack/<writer>/<num>-<len>`, and the S3 backend wrote a pack as
`PREFIX/packs/<writer>/<num>-<len>`. Format 11 replaces the two forms with
`pack/<h2>/<hex>` on all backends.

The storage crates had an old layer. No command of SliceFS used it. On S3,
it wrote `PREFIX/pack/<id>` and `PREFIX/root/<key>`. In a directory, it
wrote `packs/`, `parts/` and `roots/`. On S3, its `pack/` prefix was the
same as the prefix of the format 11 pack names. #419 removed the old layer.
Thus no build writes these names now.

## Pack retention and the format 11 rules

This section gives the rules of format 11 for packs, snapshot objects and
the collector. The owner decided these rules on 2026-12-11 (#281). This
build writes format 11 and uses these rules.

### Owner decisions

Each line below records one owner decision. Later work finds these lines by
their text. Thus the text of a line must not change.

- `decision retention = O1`
- `decision pack-key = B`
- `decision large-chunk = one-entry-pack`
- `decision snapshot-object = seed-tag-snapshot`
- `decision tiers = three-class`
- `decision large_object_min = 1 MiB`
- `decision d17 = accepted`

The last line accepts these points:

- The key of a snapshot object is the hash of all its bytes.
- The directory backend and the S3 backend use one layout (see "Store layout
  (format 11)" above).
- The length of a pack is in the commit record and in the pack dictionary.
  It is not in the key.
- When a snapshot object has more than about 64,000 pages, its page index
  has two levels.
- Format 11 removes the slot of the reference-count map from the root
  record. It does not set the slot to zero. (See "Root record" below: 164
  bytes, four map roots.)
- A snapshot has one snapshot object, also at 1,000,000,000 files. The store
  keeps the node bytes of the snapshot two times (see "Snapshot object"
  below).
- The format number changes from 10 to 11. Only the number changes. At that
  time, this change was not the format freeze of #156. The freeze came later
  (see [Stability](#stability)).

The owner decided the lines below on 2026-12-12 for Phase 49 (#281). They
join format 11. Format 11 was not released at that time, so the format number
did not change.

- `decision tar-view = opt-in-manifest-format-11`
- `decision tar-writer = ustar-pax-overflow-v1`
- `decision seed-non-utf8 = keep-raw`
- `decision names = tags`
- `decision one-get = snapshot-object`
- `decision snapshot-pack-list = in-snapshot-object`
- `decision seed-dedup = base-snapshot-lookup`
- `decision commit-pack-list = paged-object-all-commits`

These lines accept these points:

- `tar-view`: a seed or an import can store a tar view of the tree: a
  second manifest with the tar header blocks and the chunk ids of the files.
  No file data is stored two times. A commit object links the view, and the
  collector follows the link (see "Commit object" below and
  [tar-view.md](tar-view.md)).
- `tar-writer`: the canonical tar writer, version 1 (POSIX ustar, a pax
  header only for a value that does not fit). [tar-view.md](tar-view.md)
  gives its rules.
- `seed-non-utf8`: a seed keeps a name that is not UTF-8 as its raw bytes.
  It does not refuse the name.
- `names`: a name that a commit gets is a named tag. A name that is there
  already is a success only when its tree is the same.
- `one-get`: historical optimization for a snapshot commit; the current
  reader copies a small snapshot whole with one GET (64 MiB default
  threshold), or uses ranged reads for a larger snapshot. The snapshot
  supplies the pack dictionary without reading each pack table on open. The read of the tag record
  counts separately. The reads of the store header also count separately.
  On S3, the open of a mount reads the header 5 times (#547). Each header
  read also does one GET of the pack-list object of the commit of
  `sys/format` (in `snap/`).
- `snapshot-pack-list`: a snapshot commit keeps only the name of its
  snapshot object in its record. The dictionary of the snapshot object is
  its pack list.
- `seed-dedup`: a seed into a store with data can miss an object in its
  dedup map. Then it looks up the object in the location tables of the
  snapshot objects of `--dedup-from`.
- `commit-pack-list`: no commit record holds a pack list. A plain commit
  names a paged pack-list object. Two consecutive commits share the pages
  that did not change. One-entry packs for objects of 1 MiB or more do not
  change.

The `commit-pack-list` line changes one point of `d17`: the length of a
pack is now in the pack-list object or in the pack dictionary of a snapshot
object. It is not in the commit record.

### Kept snapshots

A kept snapshot is a snapshot object that a live commit names. A live commit
is the commit of a tag, of a branch head, of a hold, or of a tag that a lease
publishes now (`Committing`). The collector finds them in step 4 and again
in step 8 of its round (see
[storage-many-writers.md](storage-many-writers.md#collect)).

### Retention

- A pack stays whole when the pack dictionary of a kept snapshot names it.
  The collector does not copy objects out of this pack. It writes no
  `moved/` record for this pack.
- The collector deletes this pack only when no kept snapshot and no live
  commit names it.
- Thus the dead bytes in this pack stay until then. In the worst case, one
  live object keeps one full pack of dead bytes. A small pack has about
  8 MiB. The size of a pack is a `Tuning` value.
- When no kept snapshot names a pack, the rules of format 10 apply to it. The
  collector can copy its live objects into a new pack and write a `moved/`
  record.
- Thus the location table of a kept snapshot is always correct. A reader of
  this snapshot never reads a `moved/` record. This rule is also true for a
  snapshot tag that `publish_from_with_snapshot` makes from the packs of a
  held commit. That commit can be a plain commit (a commit with
  no snapshot object). Thus the collector does not keep its packs whole. The
  writer holds each pack of the dictionary from before the build to the swap
  of the tag. It holds such a pack as it holds the pack of a dedup hit (an
  object that is already in a pack of the store). A pack that a collector
  round condemned (marked for delete) or doomed (made sure for delete) before
  the hold is not in the dictionary. The build uses the packs of the `moved/`
  record of that pack. When the pack has no record, the build copies the
  objects that it needs from that pack to new packs of the writer. Then the
  dictionary names the new packs. The build does not wait for the round.
- A pack never changes, and its key is the hash of its bytes. Thus another
  host can keep a copy of a pack and check it with no other record.
- A later rule by live ratio (the part of the bytes of a pack that is live)
  needs no format change. Such a rule keeps a pack whole while most of its
  bytes are live. It copies the live objects when few bytes are live.

Options not taken:

- Retention O2 (redirect): the collector copies the live objects out of a
  sparse pack and writes `moved/<pack>`. The tables of old snapshots still
  name the old pack.
- Retention O3 (rewrite tables): the collector writes a new snapshot object.
  The key of the snapshot changes.
- Retention O4 (hybrid): O1 while the live ratio of a pack is at or above a
  limit, O2 below the limit. This option stays possible later.
- Pack key variant A (hash of the content only): two writers that write the
  same bytes get the same key. Also, a deleted key can come back.
- A large chunk as a raw object, with the chunk id as its key: this has the
  same problem as variant A.
- A snapshot object at each commit: about 1.5 GB at each commit of 30 s, at
  10,000,000 files (an estimate).
- A separate key for each chunk from the minimum chunk of the profile: about
  131,072 packs for each GiB.

### Pack keys

- The key of a pack is the hash of the store over all bytes of the pack. The
  key is a 33-byte tagged id (see `<hex>` above).
- The tail of a pack holds the writer id (16 bytes) and a number (8 bytes)
  (see "Pack tail" below). Thus two writers that write the same objects make
  two different packs with two different keys.
- After an unclear answer, the writer reads the key back. When it finds its
  own mark, its own request landed, and the write is complete. If not, it
  sends the same objects again with a new number. The new number gives new
  bytes, and thus a new key. If the first request lands later, its pack has
  no user. The collector deletes that pack, as today.
- Any other 412 on a pack key is an error. (A 412 is the HTTP answer
  "precondition failed". With `If-None-Match: *`, it tells that the key is
  already there.) This error cannot occur unless somebody wrote our bytes or
  the hash is broken. A 412 never means "the same bytes are there". The
  values keep the mark rule.
- A snapshot object also holds a writer id and a number in its tail. These
  two values are its origin. The same rules apply to `snap/` keys.
- A large chunk is a pack with one entry: a one-entry pack. It has the same
  key rule and the same reader as all other packs.

### Pack tail

A pack has the stored objects, one after the other, then a table of them,
then a tail of 56 bytes (`TAIL`). The code is
`crates/storage-engine/src/pack.rs`. All integers are little endian.

An object is stored as it is, or as one zstd frame when that is shorter. A
table entry has 46 bytes (`ENTRY`):

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 33 | object id |
| 33 | 4 | offset of the stored bytes in the pack, `u32` |
| 37 | 4 | stored length, `u32` |
| 41 | 4 | raw length (the bytes of the object), `u32` |
| 45 | 1 | kind: 0 as it is, 1 one zstd frame |

The tail, at the end of the pack:

| Offset in the tail | Bytes | Field |
| --- | --- | --- |
| 0 | 8 | magic `slfspak2` |
| 8 | 4 | count of table entries, `u32` |
| 12 | 4 | data length: the bytes of the stored objects, `u32` |
| 16 | 16 | tail hash: the first 16 bytes of BLAKE3 over the table and then the origin |
| 32 | 16 | origin: writer id, `u128` |
| 48 | 8 | origin: number, `u64` |

- The pack length is the data length + 46 × count + 56. A reader refuses a
  pack with another length, another magic, another tail hash, or an entry
  that ends after the data (`Corrupt`).
- The tail hash is BLAKE3 also in a SHA-256 store. A changed origin gives
  another tail hash. The key of the pack (the store hash of all its bytes)
  covers the tail too.
- A reader of a table reads the last 64 KiB of the pack first, and a second
  range only when the table is longer.
- A writer fixes the number when it seals the pack. A retry gets a new
  number: the writer puts the new origin and its tail hash into the same
  data and table (`set_origin`), so the retry has new bytes and a new key.

### Object classes

| Class | Objects | Where they go |
|---|---|---|
| small | objects below `small_object_max` (default: the minimum chunk of the profile, 4 KiB in the default 4/8/32 KiB profile) | small packs of up to `small_pack_bytes` (default 8 MiB) |
| middle | the other objects below `large_object_min`, and all tree nodes | ordinary packs of up to `pack_bytes` (default 32 MiB) |
| large | objects of at least `large_object_min` (default 1 MiB) | one one-entry pack for each object |

The limits are fields of `Tuning` (`crates/storage-engine/src/store.rs`):
`small_object_max`, `large_object_min`, `small_pack_bytes` and `pack_bytes`.
The writer picks the class by the raw size of the object
(`Writer::put_as` in `crates/storage-engine/src/writer.rs`). When
`small_object_max` has its default value, the chunk store sets it to the
minimum chunk of the profile, at most `large_object_min`
(`crates/chunk-store/src/engine.rs`). A tree node goes into an ordinary pack
at each size. It never goes into a small pack or a one-entry pack. A copy
of the collector also goes into an ordinary pack. To change the costs later,
change these values or the profile. This needs no format change.

### Which commits get a snapshot object

Only these write a snapshot object: `seed`, `slicefs import`, a tag,
`slicefs root clone --kind tag`, and `slicefs root commit --snapshot` (this
command makes a tag). A seed and an import each make a tag with a snapshot
object. A pin, a clone of kind branch and a timed branch commit (each
`--commit-interval`) do not write one. A branch commit writes only the nodes that it changed, into ordinary
packs. The commit record of a commit with a snapshot object has the field
`snap`. Each other commit has the field `list`: the name of its pack-list
object (see "Pack-list object" and "Records" below).

### Snapshot object

A snapshot object has these parts, in this order:

| Part | What it holds |
|---|---|
| head | the magic, the format number, the tag byte of the hash, the role, the page size |
| node pages | the tree nodes, sorted by node id, compressed page by page |
| location pages | the location table, sorted by object id |
| pack dictionary | the key and the length of each pack that the location table names |
| roots | for each part: its page index, or its top index when the part has two levels |
| tail | the counts and the root of each part, the origin (writer id and number), the hash, the magic |

- **Key.** The key is the hash of the store over all bytes of the object.
  The writer first writes the object to a scratch file and calculates the
  hash during this write. Then it sends the file. RAM holds one page at a
  time.
- **Location table.** The table lists each packed object that the snapshot
  reaches: small and large file chunks, and also the nodes. An entry has the
  object id, the index of its pack in the pack dictionary, the offset, the
  two lengths and the kind (50 bytes). Thus the pack dictionary keeps the
  packs that hold the nodes. A branch that starts at the tag can read and
  change its nodes.
- **Nodes stored two times.** The nodes of the snapshot are in packs. A copy
  of each node is also in the object.
- **Authority.** For a reader of the snapshot, the location table tells where
  an object is. The reader checks the bytes by their hash. A wrong hash is
  damage, never "does not exist". Each writer makes its index from the tables
  of the packs. This index stays the source of dedup (the reuse of an object
  that is already in the store) for that writer.
- **Size.** At 1,000,000,000 files the nodes are about 150 to 200 GB (an
  estimate, not measured), less after zstd. The location table adds 50 bytes
  for each entry. With pages of 256 KiB, 200 GB is about 800,000 node pages:
  a two-level index with a top index of about 200 entries. One object stays
  below the S3 limit of 5 TiB for one object (`MAX_SNAP`).
- **Open point.** A size limit for one object, with more than one object for
  each snapshot, is a later owner decision.

#### Snapshot object bytes

The code is `crates/storage-engine/src/snapshot.rs`. All integers are little
endian. A short hash is the first 16 bytes of BLAKE3 (also in a SHA-256
store).

The head (64 bytes, `HEAD`):

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 8 | magic `slfssnap` |
| 8 | 4 | format, `u32`: 11 (`snapshot::FORMAT`) |
| 12 | 1 | tag byte of the store hash |
| 13 | 1 | role, `u8`: 0 a snapshot object; 1 the index of a pack list; 2 a page of a pack list (`ROLE_SNAP`, `ROLE_LIST_INDEX`, `ROLE_LIST_PAGE`) |
| 14 | 2 | zero |
| 16 | 4 | page size, `u32` |
| 20 | 44 | zero |

The entries of the three parts:

| Part | Entry | Bytes |
| --- | --- | --- |
| node pages | node id 33, kind `u8` (the object kind of the node, see "Object kinds"), length `u32`, the bytes of the node | 38 + the node |
| location pages | object id 33, pack index `u32`, offset `u32`, stored length `u32`, raw length `u32`, kind `u8` (the stored form, as in a pack table: 0 as it is, 1 one zstd frame) | 50 |
| dictionary pages | pack key 33, pack length `u64`; the index of an entry is its place in the order of the keys | 41 |

- A page holds only whole entries and at most the page size of raw bytes.
  The page size is 256 KiB by default (`PAGE_BYTES`), at least 256 bytes
  and at most 16 MiB. A page is stored as one zstd frame when that is
  shorter, else as it is.
- An index entry has 65 bytes (`INDEX_ENTRY`): the first id of the page 33,
  offset `u64`, stored length `u32`, raw length `u32`, and the short hash of
  the stored bytes 16. An index page holds `page size / 65` entries and is
  never compressed.
- A part with more pages than the top limit (`TOP_AFTER`, 64,000) has two
  levels: its index pages come right after its pages, and its root is a top
  index with one entry for each index page. A part with fewer pages has one
  level: its root is the index of all its pages.
- The roots of the three parts (nodes, locations, dictionary) come after the
  last page, in this order, and end at the tail. They have at most 32 MiB in
  all (`MAX_ROOTS`).

The tail (164 bytes, `TAIL`):

| Offset in the tail | Bytes | Field |
| --- | --- | --- |
| 0 | 33 | node part: entries `u64`, pages `u64`, root offset `u64`, root length `u64`, levels `u8` (1 or 2) |
| 33 | 33 | location part, as above |
| 66 | 33 | dictionary part, as above |
| 99 | 16 | origin: writer id, `u128` |
| 115 | 8 | origin: number, `u64` |
| 123 | 4 | page size, `u32` |
| 127 | 1 | tag byte of the store hash |
| 128 | 4 | format, `u32`: 11 |
| 132 | 8 | object length, `u64` |
| 140 | 16 | short hash of the head, the roots and the tail up to this field |
| 156 | 8 | magic `slfssnap` |

- A reader (`SnapFile`) copies a small object whole into a scratch file of
  the local disk, with one GET. A small object has at most
  `Tuning::snapshot_whole_max` bytes (64 MiB by default).
- A reader opens a longer object by ranges. First it does one GET of the
  tail and the roots. This first read is 1/32 of the object length, at
  least 64 KiB (`FIRST_READ`) and at most 4 MiB. Additional reads may be needed
  for roots beyond that range; subsequent lookups read needed pages. On
  develop after v2.8.0, checked pages use LRU eviction (#784); v2.8.0 uses FIFO.
- The tail hash covers the head, the roots and the tail. A root entry has the
  hash of the page or the index page that it points to, and an index entry
  the hash of its page. Thus a changed byte in the head, an index or a page
  gives `Corrupt`. A node is also checked against its id.
- A reader checks each offset and length against the object length, the page
  size and the index before a read or an allocation.
- The tail has no role byte. The tail hash covers the head, so an open finds
  the role: it is the role whose head gives the hash
  (`SnapshotReader::role`). A reader of a snapshot commit refuses an object
  of another role.

### Pack-list object

A commit record holds no list of packs (`decision commit-pack-list`, #515).
A plain commit names one pack-list object in its field `list`. A snapshot
commit names only its snapshot object: the pack dictionary of that object is
its pack list (`decision snapshot-pack-list`). Thus a record does not get
larger when the commit has more packs. The code is
`crates/storage-engine/src/pack_list.rs`.

A pack-list object has the form of a snapshot object: the same head, parts,
roots and tail, the same checks, and the same key space `snap/<h2>/<hex>`.
The role byte of the head (offset 13) tells its kind:

| Role | Object | Part with entries | Entry |
| --- | --- | --- | --- |
| 2 | a page | the dictionary part; the node and the location parts are empty | pack key 33, pack length `u64` (41 bytes), sorted by pack key |
| 1 | an index | the node part; the location and the dictionary parts are empty | one entry for each page, in the order of the packs: a node entry with id = the first pack key of the page (33), kind 0, length `u32` = 49, and these 49 bytes: the key of the page object 33, its length `u64`, its count of packs `u64` |

Role 3 is a run or a delta of the store index. It has the same form, with version 1 in head byte 14. Role 4 is a filter of the store index. A filter has its own form: a tail of 68 bytes and the magic `slfsfilt`. [store-index.md](store-index.md) gives their bytes.

- A list with one page is that page alone. A list with more pages is its
  index. An empty list has no object.
- A page ends after a pack key when the last 4 bytes of the key (a
  little-endian `u32`), masked by `cut_one_in - 1`, are 0. A page also ends
  when it has `max_entries` packs. Thus a cut point after a key depends only
  on that key. An end at `max_entries` depends on the place of the pack in
  the list, so one new or removed pack can move such an end. The values are in `PackListCfg` (`Tuning::pack_list`): `cut_one_in`
  4096 (a power of two) and `max_entries` 65,536 by default. A reader takes
  at most 1,048,576 packs in one page (`MAX_PAGE_ENTRIES`).
- Pages are stored as they are, with no zstd.
- **Shared pages.** `ListBuilder::merge` makes the list of a commit from the
  list of the head and the packs that come and go. It names a page of the
  head again when no pack of its key range changed and a page of the new
  list starts where it starts. It also names a page again when the page
  ends at a cut key or at `max_entries`, keeps all its packs, and each new
  pack sorts after its last key. It writes again only the pages with a change,
  up to the next page start that the two lists share, and it writes a new
  index. When no page changed, the new list is the list of the head.
- **Names.** The key of an object is the store hash of all its bytes. The
  origin in its tail (writer id and number) is part of these bytes. Each
  object gets its own origin number, so two objects never have the same
  name, also with the same entries. A create-once write that finds the name
  is an error.
- **Origin floor.** The writer keeps the first origin number of a list in
  its in-flight set until the commit that names the list is in its lease.
  The later numbers are above it. Thus the floor rule of the collector keeps
  all objects of a list that a writer makes now, as for a snapshot object.
- **RAM.** A `ListBuilder` holds at most one page of packs and at most 32
  index entries (`INDEX_BUFFER`). More index entries go to a file in the
  scratch folder. A merge holds one more page of the base (two for the
  dictionary of a snapshot object). A `ListReader` holds one page of packs,
  and for an index also the roots and one page of index entries.
- A commit that a writer makes from a held commit names the object of its
  source: the pack-list object, or the snapshot object of a snapshot commit.

### Records

The values of the store (`name/`, `branch/`, `lease/`, `gc/`, `moved/`) are
records of the engine. The code is `crates/storage-engine/src/record.rs`.
All integers are little endian.

- A record is a magic of 8 bytes, the fields, and a short hash of 16 bytes
  (the first 16 bytes of BLAKE3 over the magic and the fields). A reader
  refuses a record with another magic, another hash or bytes after the last
  field.
- A short number is 1 to 10 bytes: 7 bits in each byte, the low bits first.
  A byte of 0x80 or more has a next byte.
- A byte string is its length (`u64`) and its bytes.
- A pack list is a short count, then for each pack its key (33 bytes) and its
  length (a short number). The writer sorts the packs by key and writes each
  pack one time. A list of snapshot objects has the same form. A lease, the
  record `gc/state` and a `moved/` record hold pack lists. A commit holds
  none (see "Pack-list object" above).
- An object name that can be absent is one byte: 0 (absent), or 1 and then
  the key (33 bytes) and the length (a short number).

| Record | Magic | Fields |
| --- | --- | --- |
| tag (`name/<tag>`) | `slfstag1` | one commit |
| branch (`branch/<branch>`) | `slfsbrn2` | last writer `u128`; a flag `u8` and a lease; a flag `u8` and the head commit; a short count and the marks of the last commits, `u128` each |
| lease (`lease/<id>`) | `slfslse2` | one lease |
| state of the collector (`gc/state`) | `slfsgc01` | see "Gc" below |
| moved pack (`moved/<hex>`) | `slfsmov1` | a pack list: the packs that hold the objects of the deleted pack now |

A record of a bad copy (`badcopy/`) has an empty value and no magic. All its data is in its key.

A tombstone of a tag or a branch is 24 bytes with no hash: `slfsdead` and
a mark (`u128`). For a tag, it is the mark of the commit that was there. An empty lease value is a lease that
ended.

**Commit** (in a tag, a branch, and the holds and the `Committing` tag of a
lease):

| Field | Bytes |
| --- | --- |
| mark: random, no two commits have the same | 16 (`u128`) |
| number: the count of the commits of a branch, from 1; 1 for a tag | 8 (`u64`) |
| root: the id of the root object | 33 |
| kind of the root | 1 |
| note: bytes of the caller | byte string |
| journal of the writer (0: no journal) | 16 (`u128`) |
| position in the journal that the commit covers | 8 (`u64`) |
| `snap`: the snapshot object of the commit | an object name that can be absent |
| `list`: the pack-list object of the commit | an object name that can be absent |

- The record holds no pack list. A commit with a snapshot object has `snap`
  and no `list`: the pack dictionary of the snapshot object is its list
  (D-8). A plain commit has `list` and no `snap`.
- A plain commit that a writer makes from a snapshot commit (for example a
  branch made from a tag) names the snapshot object as its `list`.
- An empty list has no object, so a commit with no packs has no `list`.
- In the test `a_commit_names_more_than_453000_packs`, a tag with 500,000
  packs has a record of less than 1 KiB.

**Lease:**

| Field | Bytes |
| --- | --- |
| writer id | 16 (`u128`) |
| seq: each swap raises it | 8 (`u64`) |
| reader: 1 for a reader | 1 |
| saw: the last round of the collector that the owner saw | 8 (`u64`) |
| floor: the first own pack number that can have unpublished data | 8 (`u64`) |
| saved: the condemned packs that must stay | pack list |
| holds: a short count, then each commit | short number and commits |
| `Committing` flag `u8`; with 1: the tag key (byte string) and its commit | 1 and more |
| branch flag `u8`; with 1: the branch key (byte string) | 1 and more |
| proof of liveness: 0 none, 1 `kernel_file` and `kernel`, 2 also `machine`; each digest 32 bytes | 1 and 0, 64 or 96 |

**Gc** (the record `gc/state`):

| Field | Bytes |
| --- | --- |
| owner: the collector that runs, or 0 | 16 (`u128`) |
| seq: each swap raises it | 8 (`u64`) |
| round | 8 (`u64`) |
| condemned packs | pack list |
| doomed packs | pack list |
| condemned snapshot objects | list of snapshot objects |
| doomed snapshot objects | list of snapshot objects |
| tombstones: a short count, then each tombstone | see below |

A tombstone of the collector has: the space (`u8`, 0 a tag, 1 a branch), the
key (byte string), the version (byte string), a short count and the writers
that lived when a collector first saw it (`u128` each), the collector
process that counts the time (`u128`), and the time when it first saw it, in
milliseconds on its own clock (`u64`).

The two lists of snapshot objects are new in format 11. A `gc/state` of a
format 10 store does not parse in this build.

## Header object

- The header is one engine object of kind `K_FORMAT` (10). The create-once
  tag `sys/format` (`FORMAT_TAG`) names it. There is no `FORMAT` file.
- The ID of the object is made with the hash of the store, so the first
  byte of the ID (the tag byte) names the hash. An open reads the tag first.
  It sets the hash of the engine store from that byte, and only then reads
  the object. A tag of another kind, or a tag byte that names no hash that
  this SliceFS knows, is refused (M24).
- The `hash` line of the text must name the hash of the ID (M23). No hash
  line means `blake3-256`.
- The header is text, one item on each line, and each line ends with `\n`.
  It is at most 64 KiB (`MAX_HEADER`); a larger object is refused (M10). An
  object that is not UTF-8 text is refused (M12).
- The tag is made one time, so the header of a store never changes. A second
  create looks at the tag first and changes nothing (M20). A create that
  loses a race to a parallel create gets `NameTaken` from the engine, and
  changes nothing too.
- The header is the first write of a new store: no tree is written before
  it. The engine open of that write makes the store directory and the
  directories above it.
- A read of a directory with no `name/` finds no header and makes nothing
  there.
- A store with a tag or a branch but no header is refused (M1). Packs alone
  are no data: a crash between the write of the header object and the
  publish of its tag leaves such a pack, and the store is still new.

Every new header has these lines, in this order:

1. the first line;
2. `node <id>`: the node ID of the store, 16 random bytes from
   `/dev/urandom`, made with the header. Every commit object of the store
   carries it;
3. `incompat refs v2.5` and `incompat engine v2.5`;
4. `hash <name>`, and for `sha256` the flag line
   `incompat hash-sha256 v2.3` right after it;
5. for a chunk profile that is not 4/8/32 KiB: `chunks <min> <avg> <max>`
   and `ro_compat chunk-profile v2.3`;
6. for a boundary salt: `boundary-salt <salt>` and
   `ro_compat boundary-salt v2.4`;
7. for the new store of `slicefs rehash`: `rehash-of <id>`, the node ID of
   the source store.

`slicefs store create` makes a new store. Its options set the header:

- `store create --hash sha256` gives the hash line `sha256`.
- `store create --chunk-profile MIN/AVG/MAX` (sizes in KiB) gives the
  profile.
- `store create --boundary-salt random` (32 bytes from `/dev/urandom`) or
  `store create --boundary-salt <64 hex digits>` gives the salt.

The hidden option `--format-line` of `store create` adds lines at the end of
the header. It is for the tests of unknown flags. The whole text is parsed
before the write, so a bad line makes no store. The flags of these lines do
not refuse the `store create` that makes the store. A `store create` on a
store that exists does not compare these lines.

`seed` and `slicefs import` have no store settings. They refuse a path with
no store (a missing path, an empty directory, or an S3 prefix with no
header): `no store at STORE; run slicefs store create STORE`. They make
nothing there. A directory with other files is refused with the text of
`store create`. A store that has the header and no ref is a valid store (a
new store, or a store of a `seed` that a crash stopped). `seed` makes a new
tag with a snapshot object and no parent. It does not change the header or
the other refs. Before it writes, a header that this build may not write is
refused (M1, M5, M6w). `slicefs import` uses the same checks. The create of
the header refuses a store whose tag `sys/format` is there (M20).

The header of a new store (`store create`; the node ID is a sample value):

```
slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
```

The header of a new store with the chunk profile 16/64/256 KiB
(`store create --chunk-profile 16/64/256`; the release word is the value of
`CHUNK_PROFILE_RELEASE`):

```
slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
chunks 16384 65536 262144
ro_compat chunk-profile v2.3
```

The header of a new store with the hash SHA-256 (`store create --hash sha256`; the
release word is the value of `HASH_SHA256_RELEASE`):

```
slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash sha256
incompat hash-sha256 v2.3
```

The header of a new store with a boundary salt (`store create --boundary-salt` with
a sample value; the release word is the value of `BOUNDARY_SALT_RELEASE`):

```
slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
boundary-salt 00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff
ro_compat boundary-salt v2.4
```

The salt is an optional key of the boundary hash of the metadata trees (see
"Boundary salt"). The default is no salt, so equal metadata gives equal tree
nodes in every store. The salt is fixed when the store is made: SliceFS has
no command to change it, and a store refuses any other salt (M18).
The salt is not a secret: it is plain text in the header.

A header with one unknown flag of each class (three `--format-line`
options; the names and the release `r-test` are samples):

```
slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)
node 000102030405060708090a0b0c0d0e0f
incompat refs v2.5
incompat engine v2.5
hash blake3-256
compat example-feature r-test
ro_compat example-read-feature r-test
incompat example-new-feature r-test
```

## Grammar and parse order

Lines are split into words at each space.

| Line | Form | Rules |
|------|------|-------|
| First line | `slicefs-store <number> [free text]` | `<number>` is decimal digits. The free text is optional and SliceFS does not read it. |
| Flag line | `<class> <name> <release>` | Exactly three words. `<class>` is `compat`, `ro_compat` or `incompat`. |
| Node line | `node <id>` | The random ID of the store. Exactly two words. `<id>` is exactly 32 digits of `0-9` and `a-f` (lowercase) and stands for 16 bytes. At most one node line. It always comes with the incompat flag `refs`, and the flag always comes with the line. A format 11 header has the line. Any other line that starts with the word `node` is an error (M9). |
| Hash line | `hash <name>` | Exactly two words. At most one hash line. No hash line means `blake3-256`. |
| Chunks line | `chunks <min> <avg> <max>` | The FastCDC chunk profile of the store. Exactly four words. The sizes are in bytes, as decimal digits. They are powers of two with min < avg < max, max at most 16 MiB (16777216), and at least the FastCDC minimums (min 64 B, avg 256 B, max 1 KiB). FastCDC must cut a run of zeros at max. At most one chunks line. It always comes with the ro_compat flag `chunk-profile`, and the flag always comes with the line. No chunks line means 4/8/32 KiB. |
| Boundary-salt line | `boundary-salt <salt>` | The key of the boundary hash of the metadata trees. Exactly two words. `<salt>` is exactly 64 digits of `0-9` and `a-f` (lowercase) and stands for 32 bytes. At most one salt line. It always comes with the ro_compat flag `boundary-salt`, and the flag always comes with the line. No salt line means no salt. Any other line that starts with the word `boundary-salt` is an error (M9). |
| Rehash-of line | `rehash-of <id>` | The node ID of the source store of a rehash copy. Exactly two words, with an `<id>` as in the node line. At most one. Any other line that starts with the word `rehash-of` is an error (M9). |
| Other line | any other text | A line that this SliceFS does not know (see the parse order). |

- `<name>`: 1 to 64 characters; lowercase letters `a-z`, digits `0-9` and
  `-`; it starts and ends with a letter or a digit; no `--` (kebab-case).
  A flag name occurs at most once in the header.
- `<release>`: 1 to 32 printable ASCII characters, with no space. It is the
  first SliceFS release that knows the flag. SliceFS shows it in messages
  and in `stats`. SliceFS never compares it.
- A `hash` line that does not have exactly two words is an other line.
- The node, hash, chunks, boundary-salt and rehash-of lines are values
  of the store, not flags. A hash name that this SliceFS does not know is
  refused.

Parse order:

1. Read the number of the first line. If the first line does not have the
   form `slicefs-store <number>`, stop (M4). If the number is below 11,
   stop (M2). If it is above 11, stop (M3). A store of another number can
   have another header layout, so SliceFS reads no more lines.
2. Read all other lines in their order. A bad flag line, a flag name that
   occurs two times, two hash lines, and a bad or second node, rehash-of,
   chunks or boundary-salt line stop the parse (M9). These errors occur also
   when a flag is unknown.
3. Check the pairs, in this order (each failure is M9):
   - a chunks line with no `chunk-profile` flag, a `chunk-profile` flag
     with no chunks line, or a `chunk-profile` flag that is not ro_compat;
   - the same three rules for the boundary-salt line and the flag
     `boundary-salt`;
   - a node line with no `refs` flag, a `refs` flag with no node line, a
     `refs` flag that is not incompat, or a header with neither;
   - no `engine` flag, or an `engine` flag that is not incompat;
   - a `hash sha256` line with no `hash-sha256` flag, or a `hash-sha256`
     flag that is not incompat. A `hash-sha256` flag with no `hash sha256`
     line is valid.
4. A rehash copy that is not done (a `rehash-of` line and no tag
   `sys/rehash-done`) is refused at every open (M25).
5. Find the unknown flags: the flags whose name is not in `KNOWN_FLAGS`.
   The strongest unknown flag decides:
   - an unknown incompat flag: refuse (M5);
   - else an unknown ro_compat flag: read-only;
   - else an unknown compat flag: continue, read and write.
   When a flag is unknown, other lines are allowed: they belong to the
   unknown feature.
6. If no flag is unknown, an other line is an error (M9, `unknown setting`).

Rule for later releases: a new kind of line always comes with a flag. Thus
an older SliceFS never finds an unknown line without an unknown flag.

## Flag classes

What a SliceFS does when the header has a flag that it does not know (a
known flag changes nothing in this table):

| Class | Decision | Commands that write (seed, gc, rehash, a ref command that writes) | Commands that read (stats, scrub) | mount |
|-------|----------|-------------------------------------------------------------------|------------------------------------|-------|
| compat | continue | run | run | read-write mount |
| ro_compat | read-only | refused (M6w) | run | read-only mount (M6), see the read-only mode |
| incompat | refuse | refused (M5) | refused (M5) | refused (M5) |

A SliceFS that knows the flag (the name is in its `KNOWN_FLAGS`) opens the
store for read and write. `rehash` reads its source, but the source must be
a store that this build can write: its unknown flags would be lost in the
copy.

If the header has more than one unknown incompat flag, the message has one
M5 text for each of them. If it has more than one unknown ro_compat flag,
the messages name the first of them in the header.

## Flag list

Store format 11 has five flags: `KNOWN_FLAGS` is `chunk-profile`,
`hash-sha256`, `boundary-salt`, `refs` and `engine`.

| Name | Class | Release | What it means |
|------|-------|---------|---------------|
| chunk-profile | ro_compat | `CHUNK_PROFILE_RELEASE` | The store has a FastCDC chunk profile that is not 4/8/32 KiB, in its `chunks` line. A build that does not know the flag can read the store, but it would write it with another profile. |
| hash-sha256 | incompat | `HASH_SHA256_RELEASE` | The store has objects with SHA-256 IDs (tag 0x12). A build that does not know the flag cannot verify these objects, so it must not open the store. SliceFS writes the flag in the first header of a store with the hash `sha256`: the store of `store create --hash sha256` and the copy of `rehash --to sha256`. |
| boundary-salt | ro_compat | `BOUNDARY_SALT_RELEASE` | The store has a boundary salt, in its `boundary-salt` line. A build that does not know the flag can read the metadata trees, because a reader follows the node keys and does not cut. It must not write them: it would cut them with another rule (no salt). |
| refs | incompat | `REFS_RELEASE` | The store has refs (branches, tags and pins) and commit objects that carry the node ID of the store, in its `node` line. A build that does not know refs would not see them, and its collector would free what they keep alive, so it must not open the store. Every new header has the flag. |
| engine | incompat | `ENGINE_RELEASE` | The store keeps its objects in the engine spaces (`pack/`, `name/`, `branch/` and the others), not in the pack files of older formats. A build that does not know the flag must not open the store. Every format 11 header has the flag. |

The release words are constants in `header.rs`. `CHUNK_PROFILE_RELEASE` and
`HASH_SHA256_RELEASE` are `v2.3`, `BOUNDARY_SALT_RELEASE` is `v2.4`, and
`REFS_RELEASE` and `ENGINE_RELEASE` are `v2.5`.

Rule to add a flag:

1. Choose the class by what a build that does not know the flag can do
   safely with a store that uses the feature:
   - it can read and write the store: `compat`;
   - it can only read the store: `ro_compat`;
   - it cannot read the store: `incompat`.
2. Choose a short kebab-case name (see the grammar).
3. The release is the first release that knows the flag.
4. Add the name to `KNOWN_FLAGS` in `header.rs`.
5. Write the flag line in the first header of a store that uses the
   feature. A header is never rewritten.
6. Add a row to the table above.

## Read-only mode

A mount of a store with an unknown ro_compat flag is read-only. The mount
does these steps in this order:

1. The header check of a mount.
2. `--chunk-profile` with another profile than the store has: refused (M16).
3. `--root`, or `--commit` with `--temp`: refused. These need a store that
   this release can write.
4. `--hash`: refused (M11).
5. `--follow-interval` with a value that is not 0: refused.
6. The store lock, shared (see "Store lock").
7. A reader opens the head commit of the branch (`--branch`; the default is
   the branch of this host). The reader keeps the commit with a hold lease.
   Any other reader writes the same record. A thread renews the lease while
   the mount runs. The unmount removes the lease. A branch that has no commit
   has nothing to hold. The lease is the only record that the mount writes.
   The rule of `ro_compat` is: write lease records only, never data. Thus a
   collector on another machine does not delete a pack that the mount needs.
8. The write log of the branch on this machine: when it has requests that
   no commit covers, the mount is refused (M7). This release cannot replay
   them.
9. M6 on stdout, then the line `Chunk store: read-only.`

The mount then:

- has the FUSE `RO` option;
- makes no `ctl/` folder and starts no request thread;
- writes no write log, and starts no flusher, no commit timer, no collector
  thread and no expiry pass;
- does no commit at unmount.

Each request that changes the store gets `EROFS` from the daemon, beside the
kernel `RO` option. A backend may not honour `RO`, so the daemon does not
rely on it. The requests are `setxattr`, `removexattr`, `write`, `create`,
`mkdir`, `mknod`, `symlink`, `link`, `unlink`, `rmdir`, `rename` and
`setattr`. An `open` with a write access mode, or with `O_TRUNC`, gets
`EROFS` too. The check comes before the request changes anything or adds a
record to the write log. Reads work as before.

Commands that read: `stats`, `scrub`, and `mount` in this read-only mode.
Commands that write: `seed`, `gc`, `rehash`, and a ref command that writes.

Two other mounts of a store that this release can write are read-only too,
but they are not this mode:

- A mount of a tag or a pin (`--root`) is a reader of its commit with a
  hold, and it has the request thread.
- A mount with `--read-only` is a reader of the head commit of its branch
  with a hold. Every `--follow-interval` seconds (default 10) it reads the
  branch record, and a new head gets a new view with its own hold. It has no
  writer lease, no journal and no `ctl/` folder.

Both write nothing to the store but the hold.

A hold lease is renewed about every 5 minutes. The period is
`Tuning::hold_renew_every`: 5 minutes, or one third of `expire` when that
value is less. A writer lease is renewed every 15 seconds with the default
values. The takeover watch of a restarted machine needs this fast renewal. A
clean close removes the hold record at once. The collector ends a hold in two
cases: its own process saw the record unchanged for `expire` (15 minutes) over
several rounds, or the lock file of its owner shows that the owner is dead. A
collector round never waits for a hold. A single `slicefs gc` that sees a hold
for the first time does not end it, unless the lock file of its owner shows
that the owner is dead.

## Store lock

- The store lock is a `flock` of the store directory. A store
  `s3://BUCKET/PREFIX` has no directory: its lock is a `flock` of the file
  `store.lock` in the folder of the store in `--local-dir`. That lock is a
  lock of this machine for this store.
- It is the mark of a reader on this machine: a read-only mount of a store
  that this release can only read, and the source of `rehash`. Each takes the
  lock as shared, with a short retry (250 ms), and keeps it until it ends.
  Many readers can hold it together. The mount also has a hold lease, which
  the collector of other machines respects. `rehash` holds nothing that a
  collector respects, so this lock is its only mark.
- It fences no writer. A writer (a mount, `seed`, a command that commits)
  holds the lease of its branch, and a reader of a tag or a pin has a hold.
  The engine collector respects both.
- `slicefs gc` and the collector thread of a mount (`--gc-interval`) look
  for this mark before a round (`refuse_beside_readers`): they take the lock
  exclusive and drop it at once. When a reader holds it, `gc` is refused
  (M27), and the collector thread runs no round and says so once.
- `stats` and `scrub` show `Mounted` as `yes` when a reader holds the lock.
- `rehash` takes no lock of the new store: the copy holds the lease of the
  branch of the new store, so a second run into the same new store stops
  with the busy text of the lease and changes no file.
- A `flock` belongs to the open handle, and a child process that another
  thread of the process starts keeps a copy of each open handle until its
  exec ends (on a busy host a spawn took up to 2 s). So each holder unlocks
  the lock before it closes the handle (`header::Flock`). A close alone
  leaves the lock to that copy, and the next take is refused.
- On a file system with no `flock`, there is no lock, and the commands run
  as with no reader.

### Rehash copy

- The new store of `rehash` has the line
  `rehash-of <node ID of the source>` in its header, from its first write.
  Until the create-once tag `sys/rehash-done` exists, every open of it is
  refused (M25). `rehash` makes that tag last.
- `rehash` keeps its temp files in the folder `rehash-tmp` of the new store
  directory (for a store `s3://BUCKET/PREFIX`: in the folder of the store in
  `--local-dir`). It removes the folder at its end, and also on an error
  that is not a crash. The map of `rehash --dry-run` goes to a new folder in
  the system temp dir (`TMPDIR`), not to the store.

## The request spool

`ctl/` is the request spool of a mount (`crates/slicefs/src/ctl.rs`). Two
requests go through it. `root commit` asks a live mount to commit. A later
`slicefs mount` of the store asks the store process to add its mount (the
request `mount`). The other ref commands need no mount. The folder is `ctl`
in the store directory. For a store `s3://BUCKET/PREFIX`, the folder is
`ctl` in a folder of the run folder of the user (the key `run_dir`; the
default is `$XDG_STATE_HOME/slicefs`, else `$HOME/.local/state/slicefs`).
The name of that folder is `store-` and a digest of the store location and
of the S3 endpoint. Thus all mounts and commands of one such store on one
machine use one `ctl/` folder, with any `--local-dir`. The journals stay in
`--local-dir`. If there is no run folder, `ctl/` is in the folder of the
store in `--local-dir`, as in v2.7.0. A mount of a store at a URL also
examines the `ctl/` folder of that old place. If a mount of an older release
holds `server.lock` or `mounted.lock` there, SliceFS refuses the new mount.
All files of `ctl/` are local to one machine. No part of them goes into the
shared store, and the store format does not change.

- A writable mount, and a mount of a tag or a pin of a store that this
  release can write, make `ctl/` with mode 0700, or set that mode. A `ctl`
  that is not a directory, or whose owner is not the user of the mount,
  refuses the mount.
- When a live mount of the store holds `ctl/mounted.lock`, a later
  `slicefs mount` starts no second store process. It sends the request
  `mount`. The first mount (the store process) removes every file in `ctl/`,
  with these exceptions: the regular files `server.lock` and `mounted.lock`,
  the lock files, the records and the ref links of live mounts, and each
  `mount-<id>.end` that is less than one hour old (its client can still read
  it). Then it takes
  the two locks as exclusive locks. The open of a lock file follows no
  symlink.
- The store process holds `ctl/mounted.lock` from its start to the end of
  the stop of its last mount, after the writers gave back the leases of
  their branches. The lock fences no writer: the lease does that. It tells
  `unmount`, `stats` and `report` that a store process of this store runs on
  this machine. A later mount of the store finds the lock and joins the
  store process.
- The file contains the pid (process ID) of the mount, or nothing. When the
  mount takes the lock, it clears the file. Then a process that ends when
  its mount ends writes its pid and a line end into the file
  (`ctl::record_pid`, with `MountOptions::record_pid`). The `slicefs mount`
  command does this. A program that embeds SliceFS through
  `slicefs_cli::run_main` also does this. A program that runs on after its
  mount (a test, a host of mounts) writes no pid.
- `unmount --store` first finds the lock `ctl/mount-<id>.lock` of the
  mount point. After the unmount, it waits until that lock is free. If
  `ctl/mounted.lock` is still held after that (the store process serves
  other mounts), it does not wait for the store process. With one mount,
  `mounted.lock` is free then, and the steps below apply.
- `unmount --store` reads the pid while a mount holds the lock
  (`ctl::mount_pid`). When the lock is free, the content is old, and it reads
  no pid. After the unmount, it waits until the lock is free. Then it waits
  until that process exits. The two waits are at most 30 s in all
  (`EXIT_WAIT`). The process can hold more than the lock until it exits.
  `unmount` also waits for the `mount` daemons of the mount point that `ps`
  shows before the unmount. The program name of such a daemon is `slicefs`
  or the file name of this program (`argv[0]`, and the path of the binary
  that runs). Without `--store`, `unmount` waits only for these daemons.
- `ctl/server.lock`: the request thread holds an exclusive `flock` on it for
  its whole life. The file is empty: only the `flock` counts. A client tests it with one shared take and no retry, and
  never makes the file.
- A request is one file, named by a UUIDv7. The client writes `<id>.req.tmp`
  and renames it to `<id>.req`. The server renames `<id>.req` to
  `<id>.running` (the claim), runs the request, writes `<id>.res.tmp` (mode
  0600, made new, so a symlink is not followed), renames it to `<id>.res`,
  and removes `<id>.running`. The client reads `<id>.res` and removes it.
- The request `mount` gives the root, the canonical mount point, the mount
  namespace of the client, and the values that the mount gives for the
  options of the whole store. The store process checks them and starts the
  root on a thread of its own. It answers only when the mount is made
  (Linux: the FUSE session exists; macOS: the volume appears, at most 30 s).
  Until then, the client waits for the reply. An older release answers that
  the request does not parse. The client then says that the store process
  is an older release.
- `ctl/mount-<id>.lock`: each mount of the store process (also the first
  mount) holds an exclusive `flock` on this file while the mount runs. The
  content of the file is the canonical mount point. `<id>` is the 32 hex
  digits of the mount ID, the same as in the record `mount-<id>.json`.
  `unmount --store` waits until this lock is free. A `--read-only` mount
  with no store process also holds one, with its record. Thus `slicefs root
  list` and `slicefs report` of this machine see it.
- `ctl/mount-<id>.ref`: the ref of the mount, for `slicefs root list` of
  this machine. Each mount that holds `mount-<id>.lock` writes this file
  after its start. It writes the file before the mounted line or before the
  answer to its join. The file is JSON with `schema` 1, `ref_id` (the ID of
  the ref, or `null` if the note of the ref cannot be read), `engine_name`,
  `kind` (`branch`, `tag`, `pin` or `temp`) and `access` (`read-write` or
  `read-only`). The mount writes a new temporary file with mode 0600. Then it
  renames that file. The first mount of a new store process keeps the file of
  a live mount and removes all other `.ref` files. At its end, a mount
  removes the file before it frees its lock. A reader does not follow a
  symlink and reads a maximum of 64 KiB. It uses the file only while the lock
  of the mount is held. The record `mount-<id>.json` does not name a ref, and
  the store format does not change.
- `ctl/mount-<id>.end`: when a joined mount ends, the store process writes
  the lines and the error of its end into this file. Then it frees the lock.
  The client that waits reads the file, prints the lines and removes the
  file. Then it exits with the status of a single mount. When the client of
  a joined mount has ended, the store process unmounts that mount. Each
  second, it examines whether the client still runs. In this case, the store
  process writes no `.end` file. The end goes to the log of the store process.
- A request and a reply are JSON with `schema` 1. The server reads at most
  1 MiB of a request (`MAX_BODY`). No request file and no reply file is
  synced: they are not durable state.
- A mount of a store that this release can only read makes no `ctl/`. A
  `--read-only` mount with no store process makes `ctl/` with mode 0700 when
  `ctl/` is not there. It takes no `server.lock` and no `mounted.lock`, and
  it removes no file.
- On a file system with no `flock`, the server takes no lock, so no client
  sees it (see [docs/user/limits.md](../user/limits.md)).

## Messages

`{store}` is the store path as given on the command line. The texts of M9,
M10 and M12 name `{store}/FORMAT`: that is the header object.

| Id | When | Text |
|----|------|------|
| M1 | The store has a tag or a branch, but no header. | `{store} has data but no store header (the tag sys/format is missing). This SliceFS does not open a store with no header.` |
| M2 | The format number of the header is below 11 (also a format 10 store). | `{store}: store format {n} is not supported: this SliceFS reads format {known}, and no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).` |
| M3 | The format number is above 11. | `{store} was made by a newer SliceFS (store format {n}). This SliceFS reads store format {known} only.` |
| M4 | The first line does not have the form slicefs-store and a number. Also the first line of a `FORMAT` file with no number. | `{store}: unknown store format {line:?}` |
| M5 | An unknown incompat flag, for any command. | `{store} uses the feature {name}, which needs SliceFS {release} or later. This SliceFS cannot open it.` |
| M6 | An unknown ro_compat flag: the mount is read-only (printed on stdout). | `Mounting read-only: {store} uses the feature {name}, which needs SliceFS {release} or later to write.` |
| M6w | An unknown ro_compat flag, for a command that writes. | `{store} uses the feature {name}, which needs SliceFS {release} or later to write. This SliceFS can only read it.` |
| M7 | A read-only mount, and the write log has requests to replay. | `{store} has {n} request(s) in its write log. They must be replayed, but this SliceFS can only mount the store read-only (feature {name} needs SliceFS {release} or later). Mount it once with SliceFS {release} or later.` |
| M9 | A line of the header is bad. | `{store}/FORMAT line {k}: {reason}: {line:?}` |
| M10 | The header object is larger than 64 KiB. | `{store}/FORMAT is larger than 64 KiB; it is not a SliceFS store header.` |
| M11 | A read-only mount with the option `--hash`. | `{store} can only be mounted read-only (feature {name} needs SliceFS {release} or later to write), so the option --hash is refused. A store has one hash for all its life.` |
| M12 | The header object is not UTF-8 text. | `{store}/FORMAT is not UTF-8 text; it is not a SliceFS store header.` |
| M16 | `mount` with `--chunk-profile` that differs from the profile of the store (also a read-only mount). Nothing in the store changes. `store create` refuses other settings with its own text: `{store}: the store exists with other settings: {diffs}. Nothing was written. These settings are fixed when the store is made.` | `{store} has the chunk profile {have}; --chunk-profile {want} is another profile. The chunk profile of a store is fixed when the store is made.` |
| M18 | A library check of a boundary salt on a store that exists and has another salt (also a store with no salt, and always for `random`). No command of the CLI gives this text now: `store create` gives its own text (see M16). Nothing in the store changes. | `{store} has {have}; --boundary-salt {want} is another salt. The boundary salt of a store is fixed when the store is made.` |
| M19 | A mount of a store whose root record fields are not prolly trees (a store of a development build with flat maps). Nothing in the store changes. | `{store} was made by a development build of SliceFS (flat metadata maps). This SliceFS reads store format 11 only, and no migration tool exists. Copy the files into a new store with the steps in docs/user/upgrade.md.` |
| M20 | A create of a header when the tag `sys/format` is there. Nothing in the store changes. A `seed` into a store is not refused: it makes a new tag. | `{store}: the store exists: sys/format is there. A store is made one time: use a new directory.` |
| M21 | A directory with a `FORMAT` file whose first line has a number. | `{store}: store format {n} in a FORMAT file is not supported: this SliceFS keeps the format in the store engine; no migration tool exists. Copy the files out with the older SliceFS, then into a new store (docs/user/upgrade.md).` |
| M22 | `--hash` with another hash than the store has (`mount`). | `{store} has the hash {have}; --hash {want} is another hash. The hash of a store is fixed when the store is made: copy the store with` `slicefs rehash --to {want}`. |
| M23 | The `hash` line names another hash than the ID of the header object. | `{store}: the header says hash {line}, but its object id is made with {id}. The store is damaged or was edited.` |
| M24 | The tag `sys/format` names an object of another kind, or its ID has a tag byte of no known hash. | `{store}: the tag sys/format is not a store header: {what}` |
| M25 | An open of a rehash copy that is not done. | `the copy of rehash into {store} is not done: run the same slicefs rehash command again` |
| M26 | A reader cannot take the shared store lock. | `{store} is in use: a command that holds the store lock runs now. Run the command again when it ends.` |
| M27 | `gc` while a reader holds the store lock. | `{store} is in use: a read-only mount or a rehash reads it and holds nothing that the collector respects. Wait until it ends, then run gc again.` |
| M28 | The header is not there after its write. | `{store}: the tag sys/format is missing after its write` |
| M29 | `rehash` opens a copy whose header has no `rehash-of` line. | `{store} is not a copy that slicefs rehash writes (its header has no rehash-of line)` |
| M30 | A new header with a hash that this SliceFS does not know. | `the hash {name} is not a hash that this SliceFS knows` |

The values in the texts:

- `{name}` and `{release}`: the words of the flag line. `{name}` in M30: the
  name of the hash.
- `{n}` in M2, M3 and M21: the format number of the store. `{known}` in M2
  and M3: 11, the format number of this SliceFS (`FORMAT_NUMBER`). `{n}` in M7: the number of
  requests in the write log.
- `{have}` in M16: the profile of the store; `{want}`: the profile of the
  option. Each is printed as `<min>/<avg>/<max> KiB`, or in bytes with `B`
  when a size is not whole KiB.
- `{have}` in M18: `a boundary salt` or `no boundary salt`; `{want}`: the
  option as given (`random`, or the 64 hex digits).
- `{have}` and `{want}` in M22: the hash names. `{line}` in M23: the name in
  the `hash` line; `{id}`: the hash of the ID.
- `{what}` in M24: `its kind is {kind}, not 10`, or
  `the id tag byte {tag} names no hash that this SliceFS knows`.
- `{k}` in M9: the line number (the first line is 1). `{line:?}` in M4 and
  M9: the line, in double quotes.
- `{reason}` in M9 is one of:
  - `bad feature flag line`
  - `the feature {name} is listed twice`
  - `two hash lines`
  - `bad node line`
  - `two node lines`
  - `bad rehash-of line`
  - `two rehash-of lines`
  - `bad chunks line`
  - `two chunks lines`
  - `bad boundary-salt line`
  - `two boundary-salt lines`
  - `chunks line with no chunk-profile flag`
  - `chunk-profile flag with no chunks line`
  - `the feature chunk-profile must be ro_compat`
  - `boundary-salt line with no boundary-salt flag`
  - `boundary-salt flag with no boundary-salt line`
  - `the feature boundary-salt must be ro_compat`
  - `node line with no refs flag`
  - `refs flag with no node line`
  - `the feature refs must be incompat`
  - `a format 11 header needs a node line` (line 1)
  - `a format 11 header needs the engine flag` (line 1)
  - `the feature engine must be incompat`
  - `hash sha256 with no hash-sha256 flag`
  - `the feature hash-sha256 must be incompat`
  - `unknown setting`

Texts of other files:

- `gc`, `rehash`, `stats`, `scrub` or a ref command on a directory with none
  of the folders `pack/`, `name/` and `branch/` and no `FORMAT` file
  (`content.rs`; the command makes nothing there):
  `store not found at {store}: no pack/, name/ or branch/ directory`
- The same commands on a store `s3://BUCKET/PREFIX` with no tag and no
  branch (`content.rs`):
  `store not found at {store}: it has no tag and no branch`
- A writable mount of a store with no header (`mount.rs`):
  `store not found at {store}: it has no header (the tag sys/format); make one with: slicefs store create`

## Stats

`slicefs stats` shows the header after the line `Mounted`. A new store
(`slicefs stats --branch host-a <store>`):

```
Mounted          : no
Store format     : 11
Chunk profile    : 4/8/32 KiB
Feature flags    : incompat refs (needs SliceFS v2.5; known here)
                   incompat engine (needs SliceFS v2.5; known here)
Access           : read-write
```

- `Mounted`: `yes` when a reader holds the store lock, when a mount of the
  store runs on this machine (`ctl/mounted.lock`), or when a branch has a
  writer (its lease).
- `Store format`: the format number, or `none (no store header yet)` for an
  empty store with no header. The read writes nothing.
- `Chunk profile`: the FastCDC min/avg/max of the store, from the `chunks`
  line, or 4/8/32 KiB when there is no chunks line (also for an empty store
  with no header).
- `Feature flags`: `none` (a store that has no flag; every format 11 store
  has `refs` and `engine`), or one line for each flag in the form
  `<class> <name> (needs SliceFS <release>; known here)` or
  `... unknown here)`. The order is compat, then ro_compat, then incompat.
  The first line has the label; the next lines start with 19 spaces.
- `Access`: `read-write`, or `read-only` for a store with an unknown
  ro_compat flag. (A store with an unknown incompat flag is refused, M5.)

With `--json`, the same data is in five fields:

```
  "mounted": false,
  "format": 11,
  "flags": {
    "compat": [],
    "ro_compat": [],
    "incompat": [
      {
        "name": "refs",
        "release": "v2.5",
        "known": true
      },
      {
        "name": "engine",
        "release": "v2.5",
        "known": true
      }
    ]
  },
  "chunk_profile": {
    "min": 4096,
    "avg": 8192,
    "max": 32768
  },
  "access": "read-write"
```

- `format`: the number, or `null` for an empty store with no header.
- `flags`: three lists. Each entry has `name`, `release` and `known`.
- `chunk_profile`: the FastCDC min, avg and max chunk sizes of the store,
  in bytes.
- `access`: `read-write` or `read-only`.

## Metadata maps

This section is the normative definition of the metadata maps of the store:
the layout, the node format, the boundary rule and its constants. The code
is `crates/prolly`. The numbers of the choices below come from runs of
`scripts/prolly-bench/layout.sh`, with the rules in
`scripts/prolly-bench/decide.py`.

### Design target

- The design target is 1,000,000,000 inodes (files and directories) or more
  in one store; this is not a qualified capacity. The store is designed to
  be part of a global, decentralized file system.
- No operation loads a whole map into RAM. This holds for mount, stats, GC
  and scrub too. Tree walks use a path of nodes rather than loading all
  entries; other working sets (such as refs, commits, packs and cache
  indexes) can grow with the store.
- Counts come from the counts in the internal entries or from the root
  record (`inode_count`, `logical_bytes`). They never come from a walk of
  all leaves.

### Layout

The layout is **a: one prolly tree for each map.** Format 11 has four maps:
`inode_data`, `dir_data`, `manifest_data` and `xattr_data`. Each map key of
the root record points to the root of its own tree. Before format 11, the
store had a fifth map, `refcounts` (a count for each content key). Format 11 removed it
(#165): no code reads or writes a count. The text below about layouts b and
c and the scale table are the record of the choice of Phase 25, when the
store had five maps.

Key grammar and value encodings (`||` joins bytes; the code is
`crates/metadata/src/inode.rs`, `dirent.rs`, `xattr.rs` and `store.rs`):

| Map | Key | Value |
| --- | --- | --- |
| `inode_data` | `ino`, 8 bytes, big endian | the inode record, inline, no tag byte (see below) |
| `dir_data` | `ino` of the directory, 8 bytes, big endian, `\|\|` the entry name bytes | child `ino` (8 bytes, little endian) `\|\|` type (1 byte, see below) |
| `manifest_data` | `ino`, 8 bytes, big endian | the 33-byte `ObjectKey` of the root page of the manifest list of the file (see "Object kinds") |
| `xattr_data` | `ino`, 8 bytes, big endian, `\|\|` the xattr name bytes | tag (1 byte) `\|\|` the inline value or the 33-byte `ObjectKey` of a spilled value (see below) |

All keys of one map compare as bytes, so the entries of one directory (or
the xattrs of one inode) are one key range: `ino BE .. (ino + 1) BE`.

**`inode_data` value.** The inode record of `serialize_inode`, little
endian, 56 or 72 bytes; the length tells the two forms apart:

| Bytes | Field |
| --- | --- |
| 0..8 | `ino`, `u64` |
| 8..12 | `mode`, `u32` |
| 12..16 | `uid`, `u32` |
| 16..20 | `gid`, `u32` |
| 20..24 | `nlinks`, `u32` |
| 24..32 | `size`, `u64` |
| 32..40 | `mtime_sec`, `i64` |
| 40..44 | `mtime_nsec`, `u32` |
| 44..52 | `ctime_sec`, `i64` |
| 52..56 | `ctime_nsec`, `u32` |
| 56..60 | `rdev`, `u32` (72-byte form only) |
| 60..68 | `atime_sec`, `i64` (72-byte form only) |
| 68..72 | `atime_nsec`, `u32` (72-byte form only) |

The 72-byte form is written only when `rdev` or the atime is not zero. No
inode is stored as an object of its own.

**`dir_data` entries.** One entry per name. The name is bytes: 1 to 255
bytes, with no 0 byte and no `/`, and not `.` or `..` for a new name
(`check_name_bytes`). It can be UTF-8 or not (`decision seed-non-utf8`, D-4).
So a key is at most 263 bytes. The value is 9 bytes: the child `ino`,
then the type (1 byte, `(mode & S_IFMT) >> 12`, the Linux `DT_*` value: 4 a
directory, 8 a regular file, 10 a symlink; 0 when the child had no inode
when the name was linked). A value of another length is corrupt.

- `.` (the directory itself) and `..` (its parent; the root's `..` is 1)
  are entries of every directory, so an empty directory has two entries.
  "Is a directory" is one read of `ino || "."`.
- A hard link is one more entry: another name with the same child `ino`.
- The byte API of `DictMetadataStore` (`lookup_name`,
  `for_each_dir_entry_after_name` and others) reads and writes every name.
  The `&str` API gives `InvalidName` for a name that is not UTF-8. A mount
  reads such names. A writable mount refuses a new name that is not UTF-8
  (#555).
- Readdir is a range scan of the directory prefix, in name byte order.
- The names of a directory decide where the node boundaries of its range
  fall, so a user who picks the names of one directory can move them. The
  cost is bounded by `NODE_MAX` and the forced cuts; the boundary salt
  (below) makes the boundaries hard to guess.

**`xattr_data` entries.** One entry per xattr name; no xattr set object
exists. The name is UTF-8, 1 to 255 bytes (Linux `XATTR_NAME_MAX`). The
value is a tag byte, then:

- tag 0 then the value bytes, when the leaf entry (4 + key + 1 + value
  bytes, that is 4 + 8 + name + 1 + value) fits `MAX_ENTRY` (2,048);
- tag 1 then the 33-byte `ObjectKey` of the value, else. The value is
  stored like file content (FastCDC chunks and a manifest) and read by
  range.

The tag depends only on the name and value lengths, so equal xattrs give
equal trees. listxattr is a range scan of the inode prefix, in name byte
order. A spilled value is metadata: the collector reaches it through the
xattr tree.

The choice came from three layouts, tested on the same edit scripts:

- **a:** one tree for each map (then five trees).
- **b:** one namespace tree, keys `0x01 || ino || kind` (kind 0 inode, 1 dir,
  2 manifest, 3 xattr) and `0x02 || content key` for refcounts.
- **c:** the same namespace tree, but the refcounts in their own tree.

Directory entries are stored by name (issue #215): one entry per name, in
place of one list object per directory. The longest key is 263 bytes, below
`MAX_KEY` (1,024). In Phase 25, the refcounts were a prolly map like the
others.

The rules were fixed before the run, and the run did not change them. Rows:
one real source (two versions of a public source tree), and synthetic
trees of 1,000,000 and 10,000,000 files; 10 commits per row, one process
per row, on disk-backed storage.
Layout b and c were measured against a at the base config (L 4,096,
`NODE_MAX` 16,384):

| Rule | Limit | Layout b | Layout c |
| --- | --- | --- | --- |
| Mean ratio of nodes read and written per commit, 6 small rows | at most 0.80 | 0.681 pass | 0.700 pass |
| Mean ratio of CPU per commit, 6 small rows | at most 1.25 | 0.825 pass | 0.948 pass |
| Largest ratio of bytes written, 6 large rows | at most 1.10 | 0.912 pass | 0.906 pass |
| Nodes at 1,000,000,000 inodes, not more than a (47,291,816) | at most 47,291,816 | 48,922,745 fail | 48,428,987 fail |

Neither b nor c qualified, so the layout is a. b and c touch about 30% fewer
nodes for a small commit, but at 1,000,000,000 inodes they need 3.4% (b) and
2.4% (c) more nodes than five separate trees. The rule says "not more", and
the rule decided. The refcount signal comes from the synthetic rows only (2
refcount keys per file). The CPU columns are noisy: the host had a high load
during the run. They only guard; the node and byte counts decided.

Effect on the collector: one walk per tree, four walks in all (five
before format 11). Each tree has
one value type, so there is no dispatch on a kind byte. Memory stays one
path of nodes per tree.

### Root record

The root record has 164 bytes (little endian, fixed width). It is one object
of kind `K_ROOT`; the tree field of a commit object names it. The offsets are
`root_rec` in `crates/metadata/src/store.rs`.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 8 | `ROOT_DIR_INO` |
| 8 | 8 | `NEXT_INO` |
| 16 | 33 | `INODE_DATA` |
| 49 | 33 | `DIR_DATA` |
| 82 | 33 | `MANIFEST_DATA` |
| 115 | 33 | `XATTR_DATA` |
| 148 | 8 | `LOGICAL_BYTES` |
| 156 | 8 | `INODE_COUNT` |

Each of the four 33-byte fields is the `ObjectId` of the root node of its
prolly tree. The empty tree is the empty leaf, so every field always has a
root. (Before format 11, with five maps, the record of layout a had 197
bytes. The Phase 25 study gives 65 bytes for layout b and 98 bytes for
layout c.)

At load, the root object of each of the four fields must start with the
node magic `SPT1` (one read per field). A record of another size (also the
197-byte record of format 10), or a field that is not a tree root, is
refused. A mount of a store whose fields are not
tree roots (a development build wrote flat maps) is refused with M19, and
nothing in the store changes. There is no read path for flat maps.

### Node format

A node is one chunk-store object. A child pointer is the child's `ObjectId`
(33 bytes), and the root of a tree is one `ObjectId`. Nodes are not cut again
by FastCDC.

Header, 10 bytes:

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 4 | magic `SPT1` |
| 4 | 1 | rule version `u8` (1) |
| 5 | 1 | level `u8` (0 for a leaf) |
| 6 | 4 | entry count `u32`, little endian |

Leaf entry (level 0): key length `u16` LE, value length `u16` LE, key, value.

Internal entry (level 1 and up): key length `u16` LE, the last key of the
child, the child `ObjectId` (33 bytes), the number of leaf entries under the
child `u64` LE.

In every node, each key is larger than the key before it. A reader checks:

- the magic, and the rule version (a node of another version is refused);
- the node size, up to 32,768 bytes (`MAX_NODE_MAX`); a writer makes nodes
  up to `NODE_MAX` (16,384 bytes);
- the key and entry limits (`MAX_KEY`, `MAX_ENTRY`) and the order of the keys;
- the count of entries against the bytes of the node (no bytes left over,
  an internal node has at least one entry);
- each child against the parent entry: its last key, its first key above the
  last key of the previous sibling, and its leaf entry count.

A node that fails a check is damaged data, never a panic.

### Boundary rule

The rule decides where a node ends. It is a size-aware key splitter with a
Weibull CDF of shape 4, in integer math only. The same input gives the same
cut points on every platform.

After an entry that grows a node in progress from `before` to `after` bytes
(the node size counts the header), in this order:

1. An internal node never ends after its first entry.
2. If `after > NODE_MAX - MAX_ENTRY`, the node ends (the forced cut).
3. If `after < NODE_MIN`, the node does not end.
4. Else the node ends if and only if `h < T(before, after)`.

`h` is the boundary hash, a 32-bit number. `T` is the threshold:

`T = 2^32 - E(delta)`, and
`delta = floor(((after^4 - before^4) * 2^32) / L^4)`, in 128-bit integers.

`E(delta)` is `e^-x * 2^32` for `x = delta / 2^32`:

- `i = delta >> 32`. If `i >= 23`, `E` is 0.
- `j` = the top 10 bits of the low 32 bits of `delta`, and `r` = the low 22
  bits.
- `frac = F[j] - (((F[j] - F[j+1]) * r) >> 22)`.
- `E = (I[i] * frac) >> 32`, with the product in 128 bits.

The tables are `I[i] = round(2^32 * e^-i)` for i = 0 to 22 and
`F[j] = round(2^32 * e^(-j/1024))` for j = 0 to 1024 (rounded half up). They
are in `crates/prolly/src/rule_table.rs`. The script
`scripts/prolly-table/gen_table.py` makes them with 60 decimal digits, and
its check mode compares the file with its output. The BLAKE3 hash of the
table bytes (`I` then `F`, each value as `u64` little endian) is
`6a72017ef6d3d7daf2ea9385afe01ac20fd4bf85610a5179c9bc7384bcc369e4`. The test
`golden_root` pins this hash.

The error of `T` against the real formula
`1 - e^-((after^4 - before^4) / L^4)` is at most 2^-22 (about 2.4e-7); the
test `fixed_point_matches_float` checks it.

The boundary hash is the first 4 bytes, little endian, of BLAKE3 over the byte
`level + 1` and then the key. The level byte makes every level cut on its own
bits. The hash never reads the value, so the boundaries depend on the keys and
on the entry lengths only. With a salt, BLAKE3 runs in keyed mode (see
"Boundary salt").

The rule has a version byte, in every node header. This text defines rule
version 1. A change of the table, the formula or the constants is a new rule
version.

### Constants

| Constant | Value |
| --- | --- |
| `WEIBULL_L` (L) | 8,192 |
| `WEIBULL_K` | 4 (the code writes `s * s * s * s`) |
| `NODE_MAX` | 16,384 bytes |
| `NODE_MIN` | 512 bytes |
| `MAX_ENTRY` | 2,048 bytes |
| `MAX_KEY` | 1,024 bytes |
| `NODE_HEADER` | 10 bytes |
| `MAX_NODE_MAX` (largest node a reader accepts) | 32,768 bytes |
| `RULE_VERSION` | 1 |

The forced cut is at `NODE_MAX - MAX_ENTRY` = 14,336 bytes.

Why L and `NODE_MAX` were chosen. Each node is one object of the store, so
the number of nodes at 1,000,000,000 inodes is a real cost. The rule
compared three configs on the layout a trees:

| Config (L / NODE_MAX) | Nodes at 1B | Ratio to base | Bytes written, ratio | CPU, ratio | Forced cuts / nodes |
| --- | --- | --- | --- | --- | --- |
| 4,096 / 16,384 (base) | 47,291,816 | 1 | 1 | 1 | 0.00000 |
| 8,192 / 16,384 | 23,479,915 | 0.4965 | 1.683 | 1.639 | 0.00011 |
| 8,192 / 32,768 | 23,479,815 | 0.4965 | 1.683 | 1.610 | 0.00000 |

A config replaces the base if its forced cuts are at most 0.5% of the nodes,
its nodes at 1B are at most 0.65 of the base, its bytes at most 2.5 times and
its CPU at most 2.0 times. Both 8,192 configs qualify. Their node counts
differ by 100 nodes, so the smaller `NODE_MAX` wins: 16,384. The price is
about 68% more bytes and about 64% more CPU for a small commit; the gain is
half the nodes.

All three configs use the same `NODE_MIN`. `MAX_ENTRY`, `MAX_KEY` and the
forced cut at `NODE_MAX - MAX_ENTRY` are SliceFS limits: SliceFS never lets a
node pass `NODE_MAX`. A key with a name suffix (263 bytes) fits under
`MAX_KEY`, and an internal entry of the longest key is below `MAX_ENTRY`.

The constants decide every node ID. Store format 11 is frozen. Thus a change
of a constant is a new rule version, with a read path for rule version 1 or
a conversion of each store (see [Stability](#stability)).

### Boundary salt

A store may have a boundary salt: the header line `boundary-salt` and the
ro_compat flag of the same name (see "Header object" and "Flag list"). The
salt is the key of keyed BLAKE3 in the boundary hash. It enters nothing else:
stored keys do not change.

- The default is no salt. Then the same metadata gives the same node IDs in
  every store.
- A reader needs no salt, because it follows the keys of the nodes and does
  not cut. A writer must use the salt of the store, so a build that does not
  know the flag must not write (the flag is ro_compat).
- The salt of a store is fixed when the store is made. `slicefs rehash`
  keeps the salt of the source in the copy.

Accepted risk. In a store with no salt, a user who can pick names or keys can
search for keys with a low boundary hash (the attack "grinding") and make
many nodes of about `NODE_MIN` bytes, so the tree has more nodes than it
should. The harm has a bound: no node is above `NODE_MAX`, no node is below
`NODE_MIN` except the last of a level, and the tree never breaks. The salt
stops a search made ahead of time for all stores. It does not stop a user who
can read the header of the store.

### Scale at 1,000,000,000 inodes

Method. A 10,000,000-file base tree of each map was built and measured. For
each tree: entries per leaf `e` = entries / leaves, and fanout `f` = leaves /
nodes of level 1. The entries are scaled to 1,000,000,000 inodes, the leaves
are `ceil(entries / e)`, and each level above is `ceil(previous / f)` until
one node is left. The nodes are the sum of the levels, and the depth is the
number of levels. No tree of 100,000,000 or 1,000,000,000 entries was built.

Result for layout a at L 8,192 and `NODE_MAX` 16,384 (measured in Phase 25,
with the five maps of that time):

| Map | Entries | Depth | Levels, leaves to root | Nodes |
| --- | --- | --- | --- | --- |
| `inode_data` | 1,000,000,000 | 5 | 6,048,100 / 40,600 / 273 / 2 / 1 | 6,088,976 |
| `dir_data` | 100,036,700 | 4 | 604,900 / 4,400 / 33 / 1 | 609,334 |
| `manifest_data` | 899,963,300 | 5 | 5,448,000 / 37,600 / 260 / 2 / 1 | 5,485,863 |
| `xattr_data` | 49,818,700 | 4 | 302,300 / 2,100 / 15 / 1 | 304,416 |
| `refcounts` | 1,799,926,600 | 5 | 10,880,200 / 110,000 / 1,113 / 12 / 1 | 10,991,326 |
| Total | | | | 23,479,915 |

The entry counts follow the mix of the synthetic base tree (2 refcount keys
per file). The table was measured with an earlier key grammar (one
`dir_data` entry per directory, 33-byte values); with the grammar above (one
entry per name, inline inode records) the node counts differ. They were not
measured again. At the base config the same method gives 47,291,816 nodes.

Format 11 has no `refcounts` map. The sum of the four rows that stay is
12,488,589 nodes. This sum comes from the same measurement; no new run was
made. The choice of L and `NODE_MAX` used the total with `refcounts`.

One change at 10,000,000 files touches 52 nodes (median of 10 commits, nodes
read and written; base config: 63).

### The maps in this build

This build keeps the four maps in the prolly trees of this section
(`crates/prolly`, used through `crates/metadata/src/pmap.rs`) in the commit,
read, GC and rehash paths. The edits of each map that are not in the tree
yet are in an overlay in RAM until a flush or a commit applies them to the
tree; reads go through a node cache with a byte cap (`--meta-cache-size`,
default 64 MiB). The protocol is in [Metadata maps](metadata-maps.md).

## Object kinds

The engine stores no kind with an object. The kind of an object comes from
the object that links to it: the record of a ref has the kind of its root (a
commit), a commit links to a root record, and the root record names the kind
of each map. `metadata::refs::SliceRefs` gives the links of an object from its
kind and its bytes. The front uses it when it writes a node, and the
collector uses it when it walks. The code is `crates/metadata/src/kinds.rs`.

The kind numbers are part of the store format: they are in the links that
the collector follows and in the `kind` field of each branch and tag record.
The test `the_kind_numbers_are_fixed` fails when one of them changes.

| Kind | Object | Links (kind of the target) |
| --- | --- | --- |
| 0 | a chunk of file data | none |
| 1 | an SFM1 node of a file (`chunk_store::file`) | level 0: chunks (0); higher levels: SFM1 nodes (1) |
| 2 | a commit object | the root record (3); in version 2 also the root of the tar view (1); the parents are weak links and are not followed |
| 3 | the root record | the four map roots: inode (7), dir (8), manifest (4), xattr (6) |
| 4 | a prolly node of `manifest_data` | internal: children (4); leaf: the value of each entry, the root page of a manifest list (9) |
| 5 | retired: a prolly node of the reference-count map, removed in format 11 (#165); the number is not used again | an object of this kind is damaged data |
| 6 | a prolly node of `xattr_data` | internal: children (6); leaf: each spilled value (1) |
| 7 | a prolly node of `inode_data` | internal: children (7); leaf: none |
| 8 | a prolly node of `dir_data` | internal: children (8); leaf: none |
| 9 | a page of a manifest list | level 0: each content key (1); higher levels: the pages of the level below (9) |
| 10 | the store header (the tag `sys/format`) | none |
| 11 | retired; the number is not used again | an object of this kind is damaged data |

An object of a kind that `SliceRefs` does not know, or bytes that do not
parse as their kind, give `Corrupt`. The collector then stops and deletes
nothing.

### Manifest list

The manifest list of a file holds the content keys of the file, 33 bytes
each. Each key is the root of an SFM1 tree (kind 1). The list is a paged tree
of objects of kind 9 (`crates/metadata/src/manifest_pages.rs`). Integers are
little endian.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 1 | level |
| 1 | 4 | count, `u32` |
| 5 | 33 × count | the keys |

- A page has at most 64 KiB (`MAX_PAGE_BYTES`), so at most 1,985 keys
  (`MAX_PAGE_KEYS`).
- Level 0 holds content keys. A page of level `n > 0` holds the keys of
  pages of level `n - 1`. The highest level is 8 (`MAX_LEVEL`); a page above
  it is damaged.
- The root of the list is one page. The empty list is one level 0 page with
  count 0. A list of one full level 0 page has no parent page.
- The key `ObjectKey::ZERO` (all zero bytes) names no object. It is no link.

## Commits and refs

All integers are little endian. A key is an `ObjectKey` of 33 bytes
(`KEY_BYTES`): the hash tag, then the 32-byte digest.

The refs are engine names. A branch is an engine branch and a tag is an
engine tag; a pin is the tag `pin/<uuid>`, and a temporary branch is the
branch `tmp/<uuid>`. The prefix `sys/` is for the store itself (the tags
`sys/format` and `sys/rehash-done`). The properties of a ref are in the note
of its engine commit. [refs.md](refs.md) gives the names, the note and the
records.

### Commit object

The root of each engine commit of a branch, a tag or a pin is one commit
object. The code is `crates/metadata/src/commit.rs` (`Commit::encode`,
`Commit::decode`). `n` is the parent count and `m` is the message length.

| Offset | Bytes | Field |
| --- | --- | --- |
| 0 | 18 | prefix: `slicefs-commit-v1` and a zero byte (`COMMIT_PREFIX`) |
| 18 | 1 | version: 1 with no view (`COMMIT_VERSION`), 2 with a view (`COMMIT_VERSION_VIEW`) |
| 19 | 33 | tree: the key of the root record of the tree |
| 52 | 1 | parent count `n`, 0 to 255 |
| 53 | 33 × `n` | the parent commit keys |
| 53 + 33`n` | 8 | time, `u64`, Unix seconds |
| 61 + 33`n` | 16 | node ID of the store that made the commit (the `node` line of the header) |
| 77 + 33`n` | 4 | message length `m`, `u32`; 0 is no message |
| 81 + 33`n` | `m` | message, UTF-8 |
| 81 + 33`n` + `m` | 1 | version 2 only: the view kind, 1 = a tar view (`VIEW_TAR_V1`) |
| 82 + 33`n` + `m` | 33 | version 2 only: the view root, the root node of the SFM1 manifest of the view |

- A commit with no view keeps the bytes of version 1. A commit with a view
  has version 2: the fields of version 1, then the view kind and the view
  root (34 bytes). `seed --tar-view` and `import --tar-view` write a view.
  [tar-view.md](tar-view.md) gives the bytes of a view.
- A commit with no parent, no message and no view has 81 bytes. The largest
  commit has 255 parents, a message of 64 KiB (`MAX_MESSAGE`, 65,536 bytes)
  and a view: 74,066 bytes (`MAX_COMMIT_BYTES`).
- An empty message is written as length 0. The decoder gives an error for a
  wrong prefix, a version that is not 1 or 2, a message over `MAX_MESSAGE`,
  a message that is not UTF-8, a view kind that is not 1, bytes after the
  last field, and an input that is too short. It reads no length before it
  checks it against the bytes that are left.
- `write_commit` stores the bytes as one object of kind `K_COMMIT`. The
  engine links the tree of the commit and the root of its view (strong
  links) and not its parents (weak links: the collector never follows
  them). The collector, the snapshot object, the closure walk of a tag of an
  older commit, scrub and rehash follow the view link. `read_commit` reads
  the object whole and refuses an object over `MAX_COMMIT_BYTES`.
- The prefix keeps commit bytes apart from every other object kind: a node of
  another kind never decodes as a commit.

## Stability

- Store format 11 is frozen. Release `v2.6.0` writes it.
- The promise: each later release reads a store of format 11 that `v2.6.0`
  made, or converts it with a documented command.
- The rule: each change of the store format after 11 comes with a read path
  or a conversion, and with a test against the `v2.6.0` fixture (a test
  store, see below).
- There is no promise that a later release writes format 11. A later
  release can write a later format.
- The fixture is a store that the official `v2.6.0` release binary made one
  time. Do not make it again. When a check of the fixture fails, fix the
  reader, not the fixture.
- The README of the fixture gives the rule:
  [store-v11/README.md](../../crates/slicefs/tests/fixtures/store-v11/README.md).
- These checks run on each PR (pull request):
  - `crates/slicefs/tests/store_v11_fixture.rs` reads the fixture in
    the test process (with no mount), in `cargo test --workspace` on Linux and on macOS.
  - `scripts/docker-linux-test/fixture-v11.sh` mounts each ref of the
    fixture read-only with Linux FUSE.
- The objects and keys of the store index (#709) are optional. A store without them reads each pack table. Releases v2.6.0 and v2.7.0 keep them. Each later change of their bytes needs a read path or a conversion, as for each other part of format 11. See [store-index.md](store-index.md).

## Format policy

- The format number changes when an older SliceFS cannot parse the
  header safely, or when the layout of the store changes as a whole.
- Any other change of the store adds a flag, by the rule of the flag list.
- The format number is separate from the release number (the flag lines
  carry the release words).
- A store of an older format (10 or before) is refused, and there is no
  migration tool for it. A store of a newer format is also refused. A later
  release reads a store of format 11 or converts it (see
  [Stability](#stability)).
- The store has other version numbers inside it: the commit object has
  version 1 (`COMMIT_VERSION`), or 2 with a tar view
  (`COMMIT_VERSION_VIEW`), a tree node has rule version 1
  (`RULE_VERSION`), and the note of a ref has its own version
  (`NOTE_VERSION`). They are part of the store format. Thus a change of one
  of them needs a flag or a new format number, by this policy.
- Store format 10 put every object into the engine spaces and the header
  into the tag `sys/format`. Store format 11 keeps this. It adds the pack
  key, the one layout of all backends, the snapshot objects, the pack-list
  objects, the commit object with a tar view, names as bytes, and the root
  record of four maps (see "Changes from format 10"). Every format 11
  header has the incompat flag `engine`.
- Store format 11 is frozen. See [Stability](#stability).
