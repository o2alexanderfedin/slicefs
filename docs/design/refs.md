# How refs are stored

This page describes how a SliceFS store keeps refs (branches, tags, pins and temp branches). It is for store format 11. The commands are in [roots.md](../user/roots.md). The parts that work together (leases, holds, journals, cleanup) are in [refs-overview.md](../user/refs-overview.md). The protocol that makes many writers safe is in [storage-many-writers.md](storage-many-writers.md). This page does not repeat that proof.

## Where the code is

| Part | File |
|---|---|
| Names and properties of refs | `crates/metadata/src/names.rs` |
| The commit object | `crates/metadata/src/commit.rs` |
| The records and their bytes | `crates/storage-engine/src/record.rs` |
| Operations on names | `crates/storage-engine/src/store.rs`, `crates/storage-engine/src/writer.rs` |
| Removal of tombstones | `crates/storage-engine/src/collect.rs` |
| Spaces, keys and the `Values` trait | `crates/storage/src/shared.rs` |
| Values on a local disk | `crates/storage/src/shared_dir.rs` |
| Values on S3 | `crates/storage-s3/src/lib.rs`, `crates/storage-s3/src/shared.rs` |

## How a ref is named

A SliceFS branch is an engine branch. A SliceFS tag is an engine tag. The engine keeps the names, so a change of a ref is one swap of one record.

| Kind | Space | Engine name |
|---|---|---|
| branch | `branch/` | the name, or the text of the ID when the ref has no name |
| tag | `name/` | the name, or the text of the ID when the ref has no name |
| pin | `name/` | `pin/<uuid>` |
| temp branch | `branch/` | `tmp/<uuid>` |
| the store | `name/` | `sys/format` (the format tag) and `sys/rehash-done` (the marker of a rehash) |

The function `engine_name_of` gives the name of a new branch or tag: the name that the user gave, or else the text of the ID. The names `pin/`, `tmp/` and `sys/` at the start are reserved, and `check_user_name` refuses them for a user.

The properties of a ref are written once, in the note of its first engine commit (`Props`). A writer copies the note of its head into each new commit, so a branch keeps its properties. The note has this layout. Integers are little endian.

| Field | Bytes |
|---|---|
| version | 1 (`NOTE_VERSION`) |
| id | 16 |
| kind | 1 |
| flags | 1 (bit 0: name, bit 1: expires, bit 2: parent; other bits must be 0) |
| created_at | 8 (Unix seconds) |
| name | length (1), then the bytes; only with bit 0 |
| expires | 8 (Unix seconds); only with bit 1 |
| parent | 16; only with bit 2 |
| property count | 2 (at most `MAX_PROPS`) |
| each property | key length (1), key, value length (2), value; keys in ascending order |

The kind of a ref comes from its space and its name (`kind_of`). A name with `tmp/` in the branch space is a temp branch. A name with `pin/` in the tag space is a pin. A name with `sys/` is no ref. If the note says another kind than the name, or the note does not read, the ref is listed as damaged. It has the ID that its name gives (or the nil ID) and no other property.

## The spaces of small values

The engine keeps small values in five spaces. A value has a version. A swap of a value works only if the caller gives the version that the value has now.

| Space | Key | Value |
|---|---|---|
| `name/` | the encoded name of a tag | a Tag record: the commit, or a tombstone |
| `branch/` | the encoded name of a branch | a Branch record: the head and the lease, or a tombstone |
| `lease/` | the ID of a writer or of a reader | a Lease record. It is the hold of a reader, or the marker of a branch writer. A branch writer keeps its lease inside the Branch record. |
| `gc/` | the key `state` | one record: the state of the collector, with its lists of condemned and doomed packs and snapshot objects |
| `moved/` | the key of a deleted pack (`<hex>`, 66 characters) | the packs where its objects are now |

A value is at most 16 MiB. A key is at most 240 bytes.

## Keys

`encode` makes a key from any text. These bytes stay as they are: `a` to `z`, `0` to `9`, `_` and `-`. A dot stays, except in the first place. Every other byte becomes `%xx` with two lower-case hex digits. So an upper-case letter and `/` are encoded. The key is a file name on every system: it has no `/`, no upper-case letter, and no dot at the start. Two texts never give two keys that differ only by case. The key of a prefix is a prefix of the key, so a list by prefix works on keys.

Two examples:

```
encode("B/x.1")   gives  %42%2fx.1
encode("ab/cd")   starts with  encode("ab/")
```

`decode` gives the text back. It refuses every key that `encode` does not give. A name is good when its key has 1 to 240 bytes (`key_of`). A character other than `a-z 0-9 . _ -` makes 3 bytes in the key.

## A local disk

The store is a folder. Each space is a folder with one file for each value. The file holds 24 bytes of version, and then the value. This is the layout:

```
pack/<h2>/<hex>             a pack
snap/<h2>/<hex>             a snapshot object
name/ branch/ lease/ gc/ moved/
                            values, each with its version before it
temp/                       values, packs and snapshot objects before their last rename
lock-pack lock-snap lock-name ...
                            held by one change at a time
```

The S3 backend uses the same names for packs, snapshot objects and values.
The names, the per-medium parts and the byte tables are in
[store-format.md](store-format.md#store-layout-format-11).

A swap does these steps:

1. It takes the lock `lock-<space>` of the space.
2. It reads the old value and compares its version with the version that the caller gave. A different version gives CasConflict.
3. It writes a new random version and the new value to the temp file `temp/<space>`, and calls `fsync` on it.
4. It renames the temp file to the file of the key, and calls `fsync` on the folder of the space.

If a step after the rename fails, the result is Ambiguous: the value can be there. The code that calls the swap reads the value again (`swap_sure`). A read takes no lock. A list takes the lock, so no swap renames a file while the folder is read. `remove` takes the lock and deletes the file. `remove_if` takes the lock, compares the version, and deletes the file only if the version is the same.

## S3

The store is a bucket and a prefix. A value is one object with the key `<prefix>/<space>/<key>`. The object holds a mark of 24 bytes, and then the value. The mark is new for each write, so the ETag of the object is new for each write. The version of a value is its ETag.

- A create is a PUT with `If-None-Match: *`.
- A swap is a PUT with `If-Match: <ETag>`.
- A delete with a version is a DELETE with `If-Match`. Some servers compare the tag without quotes, so the client tries again without quotes. If the server cannot do a conditional delete, the call gives Unsupported and nothing changes.
- A plain delete has no condition.
- A list uses the start-after parameter of the S3 list call.

After an answer that is not clear, a swap reads the object and looks for its own mark. If the mark is there, the swap worked. If the old value is still there, the client sends the request again. If not, another writer won.

## The records

Each record, except a tombstone, starts with 8 bytes that tell the kind of record. It ends with 16 bytes of a BLAKE3 hash of the bytes before them. A reader refuses a record that has other magic bytes or a wrong hash.

| Record | Magic bytes |
|---|---|
| Tag (live) | `slfstag1` |
| Lease | `slfslse2` |
| Branch | `slfsbrn2` |
| the state of the collector | `slfsgc01` |
| moved packs | `slfsmov1` |

A tombstone is 24 bytes: `slfsdead` and the 16-byte mark of the commit that was there. A Tag record and a Branch record both use it, so a tag and a branch have the same tombstone. Each other value of a tag or a branch is longer than 24 bytes, so a list finds a tombstone by its length.

### Commit

A tag and a branch point to a Commit. The commit is in the record.

| Field | What it is |
|---|---|
| `mark` | A random number. No two commits have the same. |
| `number` | The count of the commits of a branch, from 1. It is 1 for a tag. |
| `root` | The ID of the root object (a SliceFS commit object). |
| `kind` | How to read the root, for the walk of the collector. |
| `note` | The bytes of the caller: the note of the ref. |
| `cover` | The journal of the writer and the position that the commit covers. |
| `snap` | The key and the length of the snapshot object of the commit, or none. A tag, the tag of `seed` and of `slicefs import`, a clone of kind tag and `root commit --snapshot` have one. A store of an older release can also have a branch whose last commit a seed made, with a snapshot object. |
| `list` | The key and the length of the pack-list object of the commit, or none: the packs that have all objects of the commit. A commit with `snap` has no `list`: the pack dictionary of its snapshot object is its list. |

The record holds no pack list (`decision commit-pack-list = paged-object-all-commits`, #515). Thus its size does not change with the count of packs. The bytes are in [store-format.md](store-format.md#pack-list-object).

### Branch

| Field | What it is |
|---|---|
| `last` | The last writer, also when it closed the branch. |
| `lease` | The writer that has the branch now, or none. |
| `head` | The head Commit, or none for a branch with no commit. |
| `marks` | The marks of the last 16 commits (`MARKS`). |

### Lease

| Field | What it is |
|---|---|
| `id` | The ID of the writer or of the reader. |
| `seq` | Each swap raises it. |
| `reader` | True for a reader. A reader writes no pack. |
| `saw` | The last round of the collector that the owner saw. |
| `floor` | The first own pack that can have unpublished data. |
| `saved` | The condemned packs that must stay. |
| `holds` | The commits that must stay. |
| `committing` | The tag that the writer makes now, and its key. |
| `branch` | Only in a marker: the key of the branch whose lease is in the Branch record. |
| `alive` | What an opener of the branch can use to tell that the writer is dead. It holds up to three 32-byte digests: `kernel_file`, `kernel` and `machine`. |

### Tag

A Tag is `Tag::Live` with a Commit, or `Tag::Dead` with the mark of the commit that was there (the tombstone).

## Operations

Each operation is one swap, so each is durable when the call returns.

| Operation | The swap |
|---|---|
| Make a tag | A swap in `name/` that expects no value (create-once). A writer first writes the tag in `committing` in its lease. If the writer dies, another writer finishes the tag (`finish_tag`). |
| Make a branch | A swap in `branch/` that expects no value. It makes the record with the lease and the first head. A name with any record gives NameTaken, a deleted name too. |
| Commit | A swap of the Branch record with the new head. Only this swap makes the new root visible. |
| Delete a tag | A swap of the Tag record to a tombstone. |
| Delete a branch | A swap of the Branch record to a tombstone. A branch with a lease gives BranchBusy. |
| Remove a tombstone | The collector calls `remove_if` with the version that it read. A create in between wins. |

The collector attempts to remove a tombstone only when two things are true. Each writer that was alive when the collector first saw the tombstone is now dead or closed. And the grace time (24 hours by default) is over on the clock of that one collector process. The delete must also succeed conditionally on the observed version. If the backend reports conditional deletion as unsupported, GC retains the tombstone.

## Names at a commit

A name that a commit gets is a named tag (`decision names = tags`). This needs no format change. These commands make such a tag: `slicefs root commit --snapshot --name N`, `slicefs root clone --kind tag --name N`, `slicefs seed --name N` and `slicefs import --name N`.

- A name that a tag of the same tree has already is a success. The command makes nothing. It prints the ID of that tag. `root commit --snapshot` and `root clone` write `note: the tag N exists with the same tree; nothing was made` on stderr. `seed` and `import` write `note: tag N exists with the same tree; nothing was made`. With `--json`, the output of `root clone` has `"existed": true`.
- The check compares the tree id of the commit (`RefMap::same_tree_tag`). It does not compare the commit.
- For `root commit --snapshot` and `root clone`, a tag of another tree with the name gives `NameTaken`. A deleted name in its grace time gives `NameTaken` for each command.
- `seed` and `slicefs import` make the tag of `--name`, with a snapshot object and no parent. `--name` is necessary. They do not change the other refs, and they never make a branch. They follow the #623 rules:

| The name `N` | Result of `seed` or `import` | Exit code |
|---|---|---|
| is a tag of the same tree | nothing is written; stdout `ID N`; stderr `note: tag N exists with the same tree; nothing was made` | 0 |
| is a tag of another tree | nothing is written; the error `tag N is taken by another tree` | 1 |
| is a tag that is deleted while the hash-only pass runs | nothing is written; the error `the tag N was deleted while this command ran; nothing was made` | 1 |
| is free, and an older tag `OTHER` has the same tree | a new tag `N`; stdout `ID N`; stderr `note: the tree is the same as tag OTHER` | 0 |
| is free, and no tag has the same tree | a new tag `N`; stdout `ID N` | 0 |

- `seed` and `import` read the name with `RefMap::look_tag` before any writer opens. When the tag is there, a hash-only pass computes the tree of the source on hash-only fronts (`ChunkStore::hash_only`: no writer, no lease, no write to the store; see [chunk-store.md](chunk-store.md)). Then the pass compares its tree with the tree of the tag. Thus a repeat and a refusal write nothing. The pass does not hold the tag. Thus, after the pass, the command reads the name again. The result comes from the tag that has the name at that time.
- The note of a new tag names the oldest live tag of the same tree (`RefMap::oldest_tag_of_tree`). Only tags count.
- A live tag whose note or commit does not read is an error that names the tag, for example `the tag N: its note does not read: CAUSE`. It is not a taken name.
- A seed or an import with `--tar-view` also needs a view on the tag. A tag with no view is refused. An import also compares the view root, and refuses a tag with another view. A seed does not compare the view root (see [tar-view.md](tar-view.md#the-stored-view)).
- A clone of kind tag gets a snapshot object (#525). A clone of kind branch and a pin do not.

## The commit object

The root of each engine commit of a branch, tag or pin is one object of the type `slicefs-commit-v1`.

| Field | Bytes |
|---|---|
| prefix | 18: `slicefs-commit-v1` and a zero byte |
| version | 1: 1 with no view, 2 with a view |
| tree | 33 |
| parent count | 1 |
| parents | 33 each |
| time | 8 |
| node | 16 |
| message length | 4 (0: no message) |
| message | UTF-8 |
| view kind | 1, version 2 only: 1 = a tar view (`VIEW_TAR_V1`) |
| view root | 33, version 2 only: the root node of the SFM1 manifest of the view |

A commit with no view keeps the bytes of version 1. `seed --tar-view` and `import --tar-view` make a commit with a view. [tar-view.md](tar-view.md) gives the view, and [store-format.md](store-format.md#commit-object) gives the offsets.

The tree link and the view link are strong: the collector keeps the tree and the view. The parent links are weak: the collector does not follow them, so a parent that no ref holds is freed. The commit path writes one parent, the head before it. A commit with no head before it has no parent.

## Limits

| What | Limit |
|---|---|
| A name of a ref | 255 UTF-8 bytes (`MAX_NAME`); branch/tag keys at most 240 encoded bytes, whereas a pin display name is stored in its note |
| A note | 8192 bytes (`MAX_NOTE`) |
| Properties of one ref | 64 (`MAX_PROPS`), a key of 64 bytes, a value of 1024 bytes |
| An end time (`--ttl`) | 3650 days (`MAX_TTL_SECS`) |
| A commit message | 65536 bytes |
| A small value | 16 MiB |
| A key | 240 bytes |

The code has no limit on the number of refs. `RefMap::list` returns every ref in one vector, so a call of it keeps every ref in memory.
