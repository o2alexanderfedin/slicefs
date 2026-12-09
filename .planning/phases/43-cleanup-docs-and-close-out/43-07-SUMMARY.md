---
phase: 43-cleanup-docs-and-close-out
plan: 07
subsystem: docs
status: complete
tags: [qual-05, docs, chunk-store, af-plain]
requires: [43-05]
provides:
  - "docs/design/chunk-store.md describes the chunk store as built: the front over the engine, FastCDC chunks and the chunk profile, tagged object IDs with one hash for each store, manifests and splice, rehash, compression and durability"
  - "The removed pack store of the crate (from Pack files to the end of the old page) is cut"
affects: [43-09]
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - .planning/phases/43-cleanup-docs-and-close-out/43-07-SUMMARY.md
  modified:
    - docs/design/chunk-store.md
decisions:
  - "The two measurement tables of the splice (small splices, the bigwrite run in a Linux container) are cut: no value of them is in the code at the base, and the bigwrite table was measured on the removed pack store"
  - "The section Why (the blockset store and its CI numbers) is cut: it describes a store that is gone, and git keeps it"
requirements: [QUAL-05]
metrics:
  duration: "about 2 h 30 min"
  completed: 2026-12-09
actuals:
  tokens: 17000
  tasks: 3
  commits: 7
plan_head_before: f892e935005c5f473a6bb9a9e1bac2b674c3411f
plan_head_after: 84b26f22e2887bad683b6da50ecb67e836556b04
---

# Phase 43 Plan 07: chunk-store.md matches the code Summary

`docs/design/chunk-store.md` now describes the chunk store as the code at the base (`f892e935`) has it. The old page had 1,889 lines; the new page has 439 lines. Each statement that names a code item, a number, a file or a flag has a row in the fact table below. The page went through af:plain section by section.

The `commits` count and `plan_head_after` are measured before the commit of this SUMMARY.

## What changed

Kept and corrected (the part before "Pack files"):

- The title and the status banner: the page is no longer "historical". The intro says that `ChunkStore` is a front over the storage engine, and names the four parts of the crate and the re-export of `object-core`.
- Goals: the chunk profile is in the store header (the object under the tag `sys/format`), not in a `FORMAT` file. A store has one hash for its life. The goals of the removed store (append-only packs of the crate, online GC of the crate) are gone.
- Objects: the kinds of the engine (`K_CHUNK` 0, `K_SFM` 1) and `put_kind`.
- File manifest: the test claim is now what the test asserts (at most 6 new nodes, not "2 new nodes of 379").
- Splice: kept; the claims are checked against `file.rs`. The two measurement tables are cut (see below).
- Metadata on the chunk store: the `RootUpdate` record and the registry are gone; a commit is `ChunkStore::commit_branch` (objects durable first, then `BranchLog::commit`).
- Object IDs and the hash: the hashers are in `crates/object-core/src/hash.rs`. A different `--hash` is refused (`msg_hash_differs`), not a change of the write hash. The engine checks each object with the hash of the store, so the old claims "each object is verified with the hasher of its own tag", "the flag stays when the store goes back to BLAKE3-256" and "objects of the old hash stay readable" are removed.
- Rehash: the lock of the source stays; there is no lock of the copy (the lease of its branch); no `mount.lock` check; the branch-writer refusal; the hold of each kept ref and the second listing of the refs; 6 steps (the sync is part of step 3, and step 4 also makes the other refs); the temp folder of an S3 store; the RAM bound without the removed cap of refs; the current progress and report lines.

New short sections (in the place of the cut part): "Where the objects go", "Compression" (more than 1/16 smaller, default level 1), "Durability" (`ChunkStore::sync` and `Writer::flush`, `commit_branch`, `close`), "Where to read more".

## Cut sections

| Section of the old page | Why it is cut |
|---|---|
| Status banner and "Original status" | the page describes the store as built now |
| Why | the measurements of the replaced blockset store; that store is gone |
| Splice: "Small splices" table | its numbers are not in the code or the tests at the base |
| Splice: the bigwrite table (a Linux container run) and its notes | measured on the removed pack store (GC off, pack buffers) |
| Pack files | the pack files of the removed store of this crate; the engine has its own packs |
| Index on disk, Index baseline, Index results, Index size | the LSM index of the removed store |
| Idle merge | a merge of the removed index |
| Index with a cold page cache | measurements of the removed index |
| Dedup, Locality cache | the dedup path and cache of the removed store |
| Compression (old) | "zstd level 3, kept if 1/8 smaller" is not the code; new section written |
| Durability and crash safety (old) | the sync rules of the removed packs; new section written |
| Storage strategies | strategies of the removed pack store |
| GC, Full GC, GC pacing | the GC of the removed store; the engine has its collector |
| Read path, Write path | the paths of the removed store |
| Plan (one PR each) | a plan of the removed store |
| Measurements to take, Results (2026-11-18) | measurements of the removed store |

## Checks

At `84b26f22` (the base is `f892e935`):

```
$ python3 -I scripts/docs-check.py pages docs/design/chunk-store.md
pages: ok
$ python3 -I scripts/docs-check.py facts .planning/phases/43-cleanup-docs-and-close-out/43-07-SUMMARY.md docs/design/chunk-store.md
docs/design/chunk-store.md: 209 fact rows
facts: ok
$ python3 -I scripts/docs-check.py same-facts DRAFT docs/design/chunk-store.md
same-facts: ok
$ python3 -I scripts/docs-check.py inbound docs/design/chunk-store.md
inbound: ok
```

DRAFT is the page after the last fact fix and before the last af:plain pass; it is not committed. Each draft of the three passes gives `same-facts: ok` against the page after its pass. Against the first draft (commit `ffc2770b`), same-facts reports one number less: the sentence "less than 64 KiB at the default profile" is cut on purpose (no source in the code). `git diff --name-only origin/develop...HEAD` lists no `.rs` file.

## Deviations from Plan

1. **Launcher rule over the plan: no merge.** The plan says to merge the PR when `gh pr checks` exits 0 and then to remove the worktree. The launcher said not to merge. The PR is open; the worktree and the branch stay.
2. **Launcher rule over the plan: no STATE.md, ROADMAP.md or REQUIREMENTS.md update.** These steps of the executor are skipped.
3. **Branch name.** The commits are on `docs/43-07-chunk-store` (the branch that the plan and the launcher name), not on an `agent-*` branch.
4. **[Rule 1 - Bug] Stale doc comments not used as sources.** `crates/object-core/src/hash.rs:4-7` and `crates/slicefs/src/header.rs:663-665` still say that a store can change its write hash. The code (`crates/storage-engine/src/pack.rs:115`, `crates/slicefs/src/content.rs:278`) refuses that. The page follows the code. `crates/metadata/src/store_io.rs:10-11` ("a commit syncs its active pack once, then logs the root") is stale too, and `crates/slicefs/src/content.rs:1` points at "chunk-store.md, step 2", a step of the cut plan section. These comments are not changed (no Rust change in this plan); plan 43-09 can list them in its follow-up issue.
5. **Two facts fixed after the first af:plain pass.** "It lists the refs again before the last step" is now "before the done tag (step 5)" (`crates/slicefs/src/rehash.rs:716`). The claim "less than 64 KiB at the default profile" is cut: no line of the code gives it. The overlay of an open file now points at `crates/slicefs/src/filesystem.rs`, not at `write-log.md` (plan 43-06 rewrites that page).
6. **Measurement tables cut.** The splice tables have no source in the tree, so they cannot have a fact row (see "Cut sections").

## Known Stubs

None.

## Fact check

| id | page | claim | source | token |
|---|---|---|---|---|
| 1 | docs/design/chunk-store.md | the ChunkStore is a front over the storage engine; every call site uses it | crates/chunk-store/src/lib.rs:1 | `[`ChunkStore`] is the store of SliceFS: a` |
| 2 | docs/design/chunk-store.md | the front over the engine is crates/chunk-store/src/engine.rs | crates/chunk-store/src/engine.rs:10 | `This is the store of every call site of SliceFS.` |
| 3 | docs/design/chunk-store.md | the crate parts: engine, file, sync, lock_stats | crates/chunk-store/src/lib.rs:8 | `with its rank check (`sync`) and the lock timing recorder (`lock_stats`).` |
| 4 | docs/design/chunk-store.md | hashers, chunk profile and external sort are in object-core and re-exported | crates/chunk-store/src/lib.rs:9 | `The hashers, the chunk profile and the external sort are in `object-core`` |
| 5 | docs/design/chunk-store.md | FastCDC v2020 default min 4 KiB | crates/object-core/src/lib.rs:63 | `pub const CHUNK_MIN: u32 = 4 * 1024;` |
| 6 | docs/design/chunk-store.md | FastCDC default avg 8 KiB | crates/object-core/src/lib.rs:64 | `pub const CHUNK_AVG: u32 = 8 * 1024;` |
| 7 | docs/design/chunk-store.md | FastCDC default max 32 KiB | crates/object-core/src/lib.rs:65 | `pub const CHUNK_MAX: u32 = 32 * 1024;` |
| 8 | docs/design/chunk-store.md | min is one 4 KiB disk block; 2 KiB stored less than 1 % less, 5-9 % more chunks | crates/object-core/src/lib.rs:61 | `min 2 KiB stored less than 1 % less data on source` |
| 9 | docs/design/chunk-store.md | Options::profile is the chunk profile of the store, a ChunkProfile | crates/chunk-store/src/engine.rs:70 | `pub profile: ChunkProfile,` |
| 10 | docs/design/chunk-store.md | ChunkStore::profile reads the profile back | crates/chunk-store/src/engine.rs:623 | `pub fn profile(&self) -> ChunkProfile` |
| 11 | docs/design/chunk-store.md | seed --chunk-profile MIN/AVG/MAX in KiB sets the profile of a new store, default 4/8/32 | crates/slicefs-cli/src/cli.rs:333 | `The FastCDC chunk sizes of a new store: MIN/AVG/MAX in KiB,` |
| 12 | docs/design/chunk-store.md | the --chunk-profile argument of seed | crates/slicefs-cli/src/cli.rs:338 | `chunk_profile: Option<ChunkProfile>,` |
| 13 | docs/design/chunk-store.md | the header line chunks with the ro_compat flag chunk-profile | crates/slicefs/src/header.rs:13 | ``chunks <min> <avg> <max>` (the chunk profile,` |
| 14 | docs/design/chunk-store.md | the ro_compat flag chunk-profile | crates/slicefs/src/header.rs:59 | `pub const CHUNK_PROFILE_FLAG: &str = "chunk-profile";` |
| 15 | docs/design/chunk-store.md | the store header is the object under the tag sys/format | crates/slicefs/src/header.rs:45 | `pub const FORMAT_TAG: &str = "sys/format";` |
| 16 | docs/design/chunk-store.md | ChunkProfile::MAX_LIMIT is 16 MiB and bounds the stream at about 17 MiB | crates/object-core/src/lib.rs:94 | `pub const MAX_LIMIT: u32 = 16 << 20;` |
| 17 | docs/design/chunk-store.md | the profile is fixed when the store is made: another profile is refused | crates/slicefs/src/content.rs:73 | `when the store is made: another profile is an error, never a rewrite.` |
| 18 | docs/design/chunk-store.md | five measured profiles are in docs/research/chunk-profiles.md | docs/research/chunk-profiles.md:42 | `two inputs and five profiles.` |
| 19 | docs/design/chunk-store.md | the largest measured profile has a max of 512 KiB | docs/research/chunk-profiles.md:24 | `32/128/512 KiB), but zstd compresses a larger object better` |
| 20 | docs/design/chunk-store.md | metadata values of metadata::store_io are stored like a file in FastCDC chunks | crates/metadata/src/store_io.rs:4 | `A value (`put_value`) is stored like a file: FastCDC chunks under a` |
| 21 | docs/design/chunk-store.md | LEAF_ENTRIES is 4096 | crates/chunk-store/src/file.rs:33 | `pub const LEAF_ENTRIES: usize = 4096;` |
| 22 | docs/design/chunk-store.md | NODE_MIN is 64 | crates/chunk-store/src/file.rs:37 | `pub const NODE_MIN: usize = 64;` |
| 23 | docs/design/chunk-store.md | is_cut looks at the ID | crates/chunk-store/src/file.rs:44 | `fn is_cut(id: &ObjectId) -> bool` |
| 24 | docs/design/chunk-store.md | the ID is a tag byte then the 32-byte digest of the uncompressed bytes, the size of ObjectKey | crates/object-core/src/lib.rs:14 | `then the 32-byte digest of the uncompressed bytes. The` |
| 25 | docs/design/chunk-store.md | the full 2^128 collision bound for a global, decentralized store | crates/object-core/src/lib.rs:16 | `global, decentralized store needs the full 2^128 collision bound` |
| 26 | docs/design/chunk-store.md | the default hash is BLAKE3 | crates/object-core/src/hash.rs:89 | `pub const DEFAULT_HASHER: &dyn ObjectHasher = &Blake3_256;` |
| 27 | docs/design/chunk-store.md | an ObjectId is ID_LEN (33) bytes | crates/object-core/src/lib.rs:25 | `pub const ID_LEN: usize = 1 + DIGEST_LEN;` |
| 28 | docs/design/chunk-store.md | the ID is the hash of the bytes only | crates/object-core/src/hash.rs:24 | `ObjectId::new(self.tag(), self.digest(data))` |
| 29 | docs/design/chunk-store.md | ChunkStore::put stores an object | crates/chunk-store/src/engine.rs:404 | `pub fn put(&self, data: &[u8]) -> Result<ObjectId>` |
| 30 | docs/design/chunk-store.md | ChunkStore::put_kind stores an object of a kind and records its links | crates/chunk-store/src/engine.rs:408 | `Stores an object of `kind`, and records its links. Kind 0 is a plain` |
| 31 | docs/design/chunk-store.md | the collector uses the same Refs to follow links | crates/chunk-store/src/engine.rs:410 | ``refs.refs(kind, data)`, with the `Refs` that the front got at open (the` |
| 32 | docs/design/chunk-store.md | kind 1 is a manifest node, K_SFM | crates/chunk-store/src/file.rs:53 | `pub const K_SFM: u8 = 1;` |
| 33 | docs/design/chunk-store.md | kind 0 is a chunk with no links | crates/chunk-store/src/file.rs:56 | `pub const K_CHUNK: u8 = 0;` |
| 34 | docs/design/chunk-store.md | an entry is ObjectId plus length u64: 41 bytes | crates/chunk-store/src/file.rs:59 | `const ENTRY: usize = ID_LEN + 8;` |
| 35 | docs/design/chunk-store.md | the node format: entries of ObjectId and byte length u64 | crates/chunk-store/src/file.rs:5 | `of `ObjectId` (`ID_LEN` = 33 bytes: tag + digest) + byte length `u64 LE`. Level 0 entries are` |
| 36 | docs/design/chunk-store.md | a level k entry is a level k-1 node and the bytes it covers | crates/chunk-store/src/file.rs:6 | `chunks; a level `k > 0` entry is a level `k - 1` node and the bytes it` |
| 37 | docs/design/chunk-store.md | a node ends after about 1 entry in 512 | crates/chunk-store/src/file.rs:40 | `pub const NODE_CUT_ONE_IN: u32 = 512;` |
| 38 | docs/design/chunk-store.md | a read finds its chunk with a binary search on the start offsets | crates/chunk-store/src/file.rs:435 | `let i = node.starts.partition_point(` |
| 39 | docs/design/chunk-store.md | the test with 200,000 chunks: at most 6 new nodes | crates/chunk-store/src/file.rs:989 | `assert!(added <= 6, "insert: {added} new nodes of {nodes}");` |
| 40 | docs/design/chunk-store.md | the test of 200,000 chunks | crates/chunk-store/src/file.rs:980 | `let base = fake(200_000);` |
| 41 | docs/design/chunk-store.md | chunk_store::file::splice makes the key of edited content without a full re-chunk | crates/chunk-store/src/file.rs:769 | `pub fn splice(` |
| 42 | docs/design/chunk-store.md | splice inputs: base, keep, changed, new_len, src | crates/chunk-store/src/file.rs:772 | `keep: u64,` |
| 43 | docs/design/chunk-store.md | the overlay of an open file calls splice | crates/slicefs/src/filesystem.rs:4510 | `content::splice(cs, old_root.as_ref(), ov.visible, &[], new_size, &mut src)` |
| 44 | docs/design/chunk-store.md | restart at the largest old cut strictly below the first changed byte | crates/chunk-store/src/file.rs:764 | `old cut strictly below the first changed byte (a cut at a byte depends on` |
| 45 | docs/design/chunk-store.md | the old cut at the end of the base is usable only if the size and the tail stay | crates/chunk-store/src/file.rs:766 | `cut. The old cut at the end of the base is usable only if the size and` |
| 46 | docs/design/chunk-store.md | whole old node pushed as one entry | crates/chunk-store/src/file.rs:22 | `writer and an old complete node start together, it copies the whole node` |
| 47 | docs/design/chunk-store.md | known zeros are pushed as the zero chunk with no read and no hash | crates/chunk-store/src/file.rs:841 | `// Zero shortcut: FastCDC cuts `max` zeros into one chunk, so` |
| 48 | docs/design/chunk-store.md | FastCDC cuts a run of zeros into chunks of the max size | crates/object-core/src/lib.rs:126 | `if lens != [m, m, 1] {` |
| 49 | docs/design/chunk-store.md | the key is the key of a full write of the same bytes | crates/chunk-store/src/file.rs:25 | `The key is the key of a full write of the same bytes.` |
| 50 | docs/design/chunk-store.md | a splice reads one piece of at most 2 x max | crates/chunk-store/src/file.rs:866 | `let n = want.min((2 * max - buf.len()) as u64).min(new_len - at) as usize;` |
| 51 | docs/design/chunk-store.md | a FileWriter keeps the bytes in blocks of 1 MiB | crates/chunk-store/src/file.rs:147 | `const BLOCK: usize = 1 << 20;` |
| 52 | docs/design/chunk-store.md | a clone shares the full blocks and copies the last one only | crates/chunk-store/src/file.rs:165 | `The bytes that are not cut yet are kept in blocks of 1 MiB. A clone shares` |
| 53 | docs/design/chunk-store.md | a stream holds at most max + 1 MiB, about 17 MiB at 16 MiB chunks | crates/chunk-store/src/file.rs:171 | `So a stream holds at most `max` + 1 MiB (about 17 MiB at 16 MiB chunks),` |
| 54 | docs/design/chunk-store.md | a chunk above 1 MiB is copied into one scratch buffer for the process | crates/chunk-store/src/file.rs:160 | `static WINDOW: Mutex<Vec<u8>> = Mutex::new(Vec::new());` |
| 55 | docs/design/chunk-store.md | the FileWriter type | crates/chunk-store/src/file.rs:174 | `pub struct FileWriter {` |
| 56 | docs/design/chunk-store.md | --dirty-budget is the budget of dirty file data; this memory is outside it | crates/slicefs-cli/src/cli.rs:232 | `dirty_budget: usize,` |
| 57 | docs/design/chunk-store.md | the stream memory is outside the dirty budget of a mount | crates/object-core/src/lib.rs:92 | ``FileWriter` outside the dirty budget of a mount, so this limit bounds` |
| 58 | docs/design/chunk-store.md | the five map trees manifest_data, refcounts, xattr_data, inode_data, dir_data | crates/metadata/src/rehash/mod.rs:26 | ``xattr_data`, `inode_data` and `dir_data` prolly trees). A tree` |
| 59 | docs/design/chunk-store.md | the root record, the commit and the pages of a manifest list are each one engine object | crates/metadata/src/store_io.rs:7 | `of a manifest list are not values: each is one engine object of its own` |
| 60 | docs/design/chunk-store.md | a directory entry key is the inode number and the name | crates/metadata/src/rehash/mod.rs:36 | `directory keys (inode number and name) do not change, so their order` |
| 61 | docs/design/chunk-store.md | ChunkStore::commit_branch: objects first (flush), then the head of the branch moves | crates/chunk-store/src/engine.rs:464 | `makes everything that it put durable (`Writer::flush`), then` |
| 62 | docs/design/chunk-store.md | the tag 0x1e is BLAKE3-256, the multihash code | crates/object-core/src/hash.rs:34 | `/// BLAKE3, the full 256-bit output. Tag 0x1e: the multihash code of BLAKE3.` |
| 63 | docs/design/chunk-store.md | the tag 0x12 is SHA-256, the multihash code of sha2-256 | crates/object-core/src/hash.rs:50 | `/// SHA-256. Tag 0x12: the multihash code of sha2-256. The `sha2` crate` |
| 64 | docs/design/chunk-store.md | every hash gives 32 bytes | crates/object-core/src/hash.rs:13 | `/// (32) bytes; there are no variable-length digests.` |
| 65 | docs/design/chunk-store.md | the ObjectKey of the metadata has the same size | crates/object-core/src/lib.rs:15 | `same size as the `ObjectKey` that the metadata uses for content keys. A` |
| 66 | docs/design/chunk-store.md | ObjectHasher: name, tag, digest | crates/object-core/src/hash.rs:14 | `pub trait ObjectHasher: Send + Sync {` |
| 67 | docs/design/chunk-store.md | the hashers are in crates/object-core/src/hash.rs | crates/object-core/src/hash.rs:1 | `//! Hash strategies for object IDs.` |
| 68 | docs/design/chunk-store.md | chunk-store re-exports the hash module as chunk_store::hash | crates/chunk-store/src/lib.rs:30 | `pub use object_core::{extsort, hash};` |
| 69 | docs/design/chunk-store.md | hasher_by_name | crates/object-core/src/hash.rs:104 | `pub fn hasher_by_name(name: &str)` |
| 70 | docs/design/chunk-store.md | hasher_by_tag | crates/object-core/src/hash.rs:109 | `pub fn hasher_by_tag(tag: u8)` |
| 71 | docs/design/chunk-store.md | the name blake3-256 | crates/object-core/src/hash.rs:40 | `"blake3-256"` |
| 72 | docs/design/chunk-store.md | the name sha256 | crates/object-core/src/hash.rs:58 | `"sha256"` |
| 73 | docs/design/chunk-store.md | SHA-NI or ARMv8 SHA2 at run time | crates/object-core/src/hash.rs:51 | `/// picks SHA-NI (x86_64) or the ARMv8 SHA2 instructions at run time when` |
| 74 | docs/design/chunk-store.md | the soft path is about 250 MB/s | crates/object-core/src/hash.rs:172 | `/// check): over 1,000 MB/s means a hardware path, about 250 MB/s the` |
| 75 | docs/design/chunk-store.md | the header line hash name | crates/slicefs/src/header.rs:12 | ``hash <name>` (the hash of the store; it must be the hash of the id of the` |
| 76 | docs/design/chunk-store.md | Options::hasher is the hash of the store, taken from the header | crates/chunk-store/src/engine.rs:67 | `pub hasher: &'static dyn ObjectHasher,` |
| 77 | docs/design/chunk-store.md | the default of Options::hasher is DEFAULT_HASHER | crates/chunk-store/src/engine.rs:100 | `hasher: DEFAULT_HASHER,` |
| 78 | docs/design/chunk-store.md | the incompat flag hash-sha256 of a SHA-256 store | crates/slicefs/src/header.rs:66 | `pub const HASH_SHA256_FLAG: &str = "hash-sha256";` |
| 79 | docs/design/chunk-store.md | the flag is incompat for the SHA-256 hasher | crates/slicefs/src/header.rs:103 | `class: Class::Incompat,` |
| 80 | docs/design/chunk-store.md | the header is never rewritten, so the flag must be there from the first write | crates/slicefs/src/content.rs:283 | `object of `hasher`. Returns `false`: the header has the flag, or `hasher`` |
| 81 | docs/design/chunk-store.md | slicefs mount --hash with another hash is refused | crates/slicefs-cli/src/cli.rs:211 | `/// Refuse the mount when the store has another hash (`blake3-256` or` |
| 82 | docs/design/chunk-store.md | slicefs seed --hash: a store with another hash is refused | crates/slicefs-cli/src/cli.rs:329 | `/// made; a store with another hash is refused. `slicefs rehash`` |
| 83 | docs/design/chunk-store.md | the text of the refusal of another hash | crates/slicefs/src/header.rs:498 | `The hash of a store is fixed when the store is made: copy the store with `slicefs rehash --to {want}`.` |
| 84 | docs/design/chunk-store.md | the refusal is made for another hash | crates/slicefs/src/content.rs:278 | `Err(std::io::Error::other(header::msg_hash_differs(store, current.name(), new.name())))` |
| 85 | docs/design/chunk-store.md | an unknown name is refused with the known names | crates/slicefs/src/content.rs:246 | `unknown hash {n:?}; known: {}` |
| 86 | docs/design/chunk-store.md | the engine checks each object with the hash of the store; another tag is never right | crates/storage-engine/src/pack.rs:115 | `if id.tag() != hasher.tag() {` |
| 87 | docs/design/chunk-store.md | an unknown tag is UnknownHash | crates/chunk-store/src/engine.rs:519 | `hasher_by_tag(id.tag()).ok_or(Error::UnknownHash(*id))?;` |
| 88 | docs/design/chunk-store.md | UnknownHash text: a damaged or newer store | crates/chunk-store/src/lib.rs:43 | `uses a hash tag that this SliceFS does not know (a damaged or newer store)` |
| 89 | docs/design/chunk-store.md | is_cut reads the last 4 digest bytes | crates/chunk-store/src/file.rs:45 | `let w = u32::from_le_bytes(id.digest()[DIGEST_LEN - 4..].try_into().unwrap());` |
| 90 | docs/design/chunk-store.md | the usage line of rehash | crates/slicefs/src/rehash.rs:5 | `//! slicefs rehash --to <hash> [--chunk-profile MIN/AVG/MAX] [--dry-run] <src> [<dst>]` |
| 91 | docs/design/chunk-store.md | the --to argument of rehash | crates/slicefs-cli/src/cli.rs:397 | `/// The target hash, for example sha256 or blake3-256 (default: the` |
| 92 | docs/design/chunk-store.md | --dry-run of rehash | crates/slicefs-cli/src/cli.rs:393 | `command run again finishes it. --to and --chunk-profile default to the` |
| 93 | docs/design/chunk-store.md | the same hash and profile is refused | crates/slicefs/src/rehash.rs:306 | `already has the hash {} and the chunk profile {src_profile}: give --to or --chunk-profile with another value` |
| 94 | docs/design/chunk-store.md | a real run needs dst | crates/slicefs/src/rehash.rs:282 | `rehash writes a new store: give the path of the new store after the path of the source` |
| 95 | docs/design/chunk-store.md | the kept refs: branch, tag, pin; no temporary branch | crates/slicefs/src/rehash.rs:536 | `const KEPT: [RefKind; 3] = [RefKind::Branch, RefKind::Tag, RefKind::Pin];` |
| 96 | docs/design/chunk-store.md | a live parent gets its new hash; a parent not live keeps its old hash | crates/slicefs/src/rehash.rs:685 | `commit_map.get(p).copied().unwrap_or(*p)` |
| 97 | docs/design/chunk-store.md | parents first | crates/slicefs/src/rehash.rs:682 | `for i in parents_first(&old.commits) {` |
| 98 | docs/design/chunk-store.md | dst keeps the node ID and the boundary salt of src | crates/slicefs/src/rehash.rs:23 | `//! The new store keeps the node ID and the boundary salt of the source: the` |
| 99 | docs/design/chunk-store.md | the engine is metadata::rehash | crates/metadata/src/rehash/mod.rs:1 | `//! The rehash engine: copy every live value of a store into a new store under` |
| 100 | docs/design/chunk-store.md | the command is crates/slicefs/src/rehash.rs | crates/slicefs/src/rehash.rs:1 | `//! `rehash` subcommand: write a copy of a store with another hash and/or` |
| 101 | docs/design/chunk-store.md | the shared store lock of src, header::lock_read_mount | crates/slicefs/src/rehash.rs:291 | `let _src_lock = header::lock_read_mount(app, src)` |
| 102 | docs/design/chunk-store.md | the lock is held to the end, so gc and the collector of a mount run no round | crates/slicefs/src/rehash.rs:33 | `//! end (so `slicefs gc` and the collector of a mount run no round beside it).` |
| 103 | docs/design/chunk-store.md | no lock of dst; the lease of the branch of dst; a second run stops with the busy text | crates/slicefs/src/rehash.rs:34 | `//! It takes no lock of `<dst>`: the copy holds the lease of the branch of` |
| 104 | docs/design/chunk-store.md | refuse while a branch of src has a writer | crates/slicefs/src/rehash.rs:312 | `if let Some(name) = branch_with_writer(app, src)? {` |
| 105 | docs/design/chunk-store.md | refuse while the write log has records that no commit has | crates/slicefs/src/rehash.rs:326 | `the write log has requests that no commit has; mount and unmount the store once` |
| 106 | docs/design/chunk-store.md | the text of the refusal of a busy src | crates/slicefs/src/rehash.rs:173 | `format!("{} has changes that are not committed or a mount writes it: commit and unmount first ({why}).", src.display())` |
| 107 | docs/design/chunk-store.md | a src that this build may not write is refused | crates/slicefs/src/rehash.rs:297 | `header::decide(app, src, h, Want::Write)?;` |
| 108 | docs/design/chunk-store.md | an unknown target hash is refused | crates/slicefs/src/rehash.rs:278 | `Some(n) => Some(app.hasher_by_name(n)` |
| 109 | docs/design/chunk-store.md | a path that is not a store is refused | crates/slicefs/src/rehash.rs:276 | `content::require_store(app, src)?;` |
| 110 | docs/design/chunk-store.md | a dst that is the source is refused | crates/slicefs/src/rehash.rs:289 | `is the source store: rehash writes a copy, so give another path` |
| 111 | docs/design/chunk-store.md | the text of a dst that is not a copy | crates/slicefs/src/rehash.rs:178 | `exists and is not a copy of {}. Give a new path, or an empty directory.` |
| 112 | docs/design/chunk-store.md | an unfinished copy with other options is refused | crates/slicefs/src/rehash.rs:184 | `is an unfinished copy with another hash or chunk profile than the ones that you ask for.` |
| 113 | docs/design/chunk-store.md | each kept ref is held until the end | crates/slicefs/src/rehash.rs:323 | `let held = hold_live(app, src, &infos)?;` |
| 114 | docs/design/chunk-store.md | the refs are listed again before the done tag; a change stops the run | crates/slicefs/src/rehash.rs:716 | `let moved = changed_refs(infos, &list_kept(refs_src)?);` |
| 115 | docs/design/chunk-store.md | a done copy is not changed | crates/slicefs/src/rehash.rs:348 | `The copy in {} is done already (the tag {} is there); it is not changed. Remove it first to copy again.` |
| 116 | docs/design/chunk-store.md | the line rehash-of node of the old store | crates/slicefs/src/header.rs:153 | `format!("{}rehash-of {}\n", marker_with_salt(hasher, profile, salt, node), node_hex(&node))` |
| 117 | docs/design/chunk-store.md | the create-once tag sys/rehash-done | crates/slicefs/src/header.rs:49 | `pub const REHASH_DONE_TAG: &str = "sys/rehash-done";` |
| 118 | docs/design/chunk-store.md | the refusal of an open of an unfinished copy | crates/slicefs/src/header.rs:512 | `the copy of rehash into {} is not done: run the same slicefs rehash command again` |
| 119 | docs/design/chunk-store.md | the opens that are refused: a mount, scrub, a command | crates/slicefs/src/rehash.rs:42 | `//! object under the tag `sys/format`) has the line `rehash-of <node of src>`` |
| 120 | docs/design/chunk-store.md | step 1 checks; nothing written | crates/slicefs/src/rehash.rs:48 | `//! 1. Checks (lock, header, branch writers, write log, the state of` |
| 121 | docs/design/chunk-store.md | step 2 in the code: the header of the copy is written | crates/slicefs/src/rehash.rs:359 | `header::create_copy(app, dst, target, target_profile, tree_salt, node)?;` |
| 122 | docs/design/chunk-store.md | step 3 in the code: the sync of the new chunk store | crates/slicefs/src/rehash.rs:694 | `cs_dst.sync().map_err(` |
| 123 | docs/design/chunk-store.md | step 5 in the code: the done tag is written last | crates/slicefs/src/rehash.rs:728 | `header::write_done(&cs_dst)?;` |
| 124 | docs/design/chunk-store.md | the overlay of an open file in crates/slicefs/src/filesystem.rs gives the splice inputs | crates/slicefs/src/filesystem.rs:2966 | `content::splice(cs, src.base.as_ref(), src.visible, &ranges, size, &mut src_io)` |
| 125 | docs/design/chunk-store.md | step 2 the header in one durable write | crates/slicefs/src/rehash.rs:51 | `//! 2. The new header of `<dst>`: the hash and chunks lines of the target and` |
| 126 | docs/design/chunk-store.md | step 3 the copy, the commit objects, a sync | crates/slicefs/src/rehash.rs:54 | `//! 3. The copy of the values, with the temp files in `<dst>/rehash-tmp/`;` |
| 127 | docs/design/chunk-store.md | step 4 the switch, default this host | crates/slicefs/src/rehash.rs:57 | `//! 4. The switch: one commit of the branch of `<dst>` (the branch that` |
| 128 | docs/design/chunk-store.md | step 4 the other refs follow the switch | crates/slicefs/src/rehash.rs:63 | `//!    The other refs follow the switch: each is made under its engine name,` |
| 129 | docs/design/chunk-store.md | step 5 the tag sys/rehash-done | crates/slicefs/src/rehash.rs:70 | `//! 5. The tag `sys/rehash-done`, made last (it is durable when it exists).` |
| 130 | docs/design/chunk-store.md | step 6 rehash-tmp removed and the report | crates/slicefs/src/rehash.rs:72 | `//! 6. `rehash-tmp` is removed and the report is made.` |
| 131 | docs/design/chunk-store.md | a run again finishes the job | crates/slicefs/src/rehash.rs:74 | `//! The same command again after a crash at any step finishes the job: the` |
| 132 | docs/design/chunk-store.md | the switch commits the branch after the sync | crates/slicefs/src/rehash.rs:702 | `cs_dst.commit_branch(&log, chunk_store::ObjectId(new_head.0)` |
| 133 | docs/design/chunk-store.md | the --branch of the switch | crates/slicefs-cli/src/cli.rs:89 | `pub branch: Option<String>,` |
| 134 | docs/design/chunk-store.md | the temp folder of a directory store is dst/rehash-tmp | crates/slicefs/src/content.rs:314 | `store.join(REHASH_TMP_DIR)` |
| 135 | docs/design/chunk-store.md | the temp folder of an S3 store is in the folder of the store on this machine | crates/slicefs/src/content.rs:312 | `return home.join(REHASH_TMP_DIR);` |
| 136 | docs/design/chunk-store.md | the name rehash-tmp | crates/slicefs/src/content.rs:305 | `pub const REHASH_TMP_DIR: &str = "rehash-tmp";` |
| 137 | docs/design/chunk-store.md | an error that is not a crash removes rehash-tmp | crates/slicefs/src/rehash.rs:372 | `let _ = remove_tmp(app, dst);` |
| 138 | docs/design/chunk-store.md | the error text says to run the command again | crates/slicefs/src/rehash.rs:623 | `The copy in {} is not done and is refused at open; run the same slicefs rehash command again to finish it.` |
| 139 | docs/design/chunk-store.md | a value is streamed in windows of 1 MiB | crates/metadata/src/rehash/mod.rs:80 | `pub const WINDOW: usize = 1 << 20;` |
| 140 | docs/design/chunk-store.md | into a FileWriter of the target store with the target hasher and profile | crates/metadata/src/rehash/mod.rs:14 | `//!   verified, a read window of [`WINDOW`] bytes) into a [`FileWriter`] of` |
| 141 | docs/design/chunk-store.md | the tree is not translated node by node because of is_cut | crates/metadata/src/rehash/mod.rs:19 | `//!   (`is_cut`), so only the real writer gives the fresh-write key.` |
| 142 | docs/design/chunk-store.md | the manifest list pages and the root record are translated | crates/metadata/src/rehash/mod.rs:20 | `//! - **Translation of a key-carrying object.** The manifest lists (paged` |
| 143 | docs/design/chunk-store.md | the map trees are rebuilt with prolly::Builder and the boundary salt | crates/metadata/src/rehash/mod.rs:33 | `//!   hold no key), and the entries go into a `prolly::Builder` of the` |
| 144 | docs/design/chunk-store.md | inode records and directory entries are copied | crates/metadata/src/rehash/mod.rs:32 | `//!   inline one copied; an inode record and a directory entry copied, they` |
| 145 | docs/design/chunk-store.md | each value is written to the target, also one with the target tag | crates/metadata/src/rehash/mod.rs:46 | `//! Every value is written to the target store, also one whose key already has` |
| 146 | docs/design/chunk-store.md | a refcount row is new key, count, row index; KEY_BYTES + 16 = 49 bytes | crates/metadata/src/rehash/mod.rs:167 | `const REF_ROW: usize = KEY_BYTES + 16;` |
| 147 | docs/design/chunk-store.md | a 4 MiB sort chunk, 32 merge inputs of 64 KiB | crates/metadata/src/rehash/mod.rs:59 | `//! of the sorter (a 4 MiB sort chunk, 32 merge inputs of 64 KiB). No value` |
| 148 | docs/design/chunk-store.md | rows of one new key are merged | crates/metadata/src/rehash/mod.rs:39 | `//!   store, and rows that get one new key are merged (saturating sum).` |
| 149 | docs/design/chunk-store.md | a row of a missing object is dropped and counted | crates/metadata/src/rehash/mod.rs:567 | `self.stats.stale_refcounts += 1;` |
| 150 | docs/design/chunk-store.md | the map: (node kind, old key) to new key, a value shared is done once | crates/metadata/src/rehash/map.rs:1 | `//! The old-to-new map of a rehash run: (node kind, old key) -> new key, so` |
| 151 | docs/design/chunk-store.md | a miss is a rewrite with the same result; a new directory each run | crates/metadata/src/rehash/map.rs:7 | `//! never trusted across runs: the caller gives a new directory each run.` |
| 152 | docs/design/chunk-store.md | a slot is 67 bytes: kind, old key, new key | crates/metadata/src/rehash/map.rs:28 | `pub const SLOT: usize = 1 + 2 * KEY_BYTES;` |
| 153 | docs/design/chunk-store.md | a new file has 2^16 slots (4.4 MB) | crates/metadata/src/rehash/map.rs:34 | `pub const START_SLOTS: u64 = 1 << 16;` |
| 154 | docs/design/chunk-store.md | at half load it grows to twice the slots | crates/metadata/src/rehash/map.rs:11 | `//! probing, read and written at offsets. At half load it grows to twice the` |
| 155 | docs/design/chunk-store.md | CACHE_SLOTS is 2^14, about 1.1 MB | crates/metadata/src/rehash/map.rs:31 | `pub const CACHE_SLOTS: usize = 1 << 14;` |
| 156 | docs/design/chunk-store.md | RAM does not grow with the object count | crates/metadata/src/rehash/mod.rs:54 | `//! RAM does not grow with the object count: per value one read window, one` |
| 157 | docs/design/chunk-store.md | a live commit is about 100 bytes plus 4 per live parent, at most 255 parents | crates/slicefs/src/rehash.rs:430 | `/// a [`LiveCommit`] of about 100 bytes plus 4 bytes per live parent (at most` |
| 158 | docs/design/chunk-store.md | a note is at most 8 KiB | crates/slicefs/src/rehash.rs:432 | `/// listing of the refs (`infos`) holds, for each ref, its name, its note (at` |
| 159 | docs/design/chunk-store.md | the map of the commits is about 70 bytes each; a 16-byte frame per commit | crates/slicefs/src/rehash.rs:435 | `/// commit, about 70 bytes) and the stack of [`parents_first`] (at most one` |
| 160 | docs/design/chunk-store.md | each commit is read again, one at a time | crates/slicefs/src/rehash.rs:676 | `// read again here, one at a time (review IN-03): only the old-to-new map` |
| 161 | docs/design/chunk-store.md | the report shows the disk usage of both | crates/slicefs/src/rehash.rs:745 | `"store disk usage: source {} bytes ({} packs), copy {} bytes ({} packs)",` |
| 162 | docs/design/chunk-store.md | --dry-run takes the shared lock and the same checks, writes nothing | crates/slicefs/src/rehash.rs:83 | `//! `--dry-run` takes the shared lock, makes the same checks of `<src>`, then` |
| 163 | docs/design/chunk-store.md | the dry-run map is in the system temp dir (TMPDIR), about 134 bytes per key | crates/slicefs/src/rehash.rs:86 | `//! the system temp dir (`TMPDIR`) that is removed at the end, so each shared` |
| 164 | docs/design/chunk-store.md | the dry-run map dir is a new temp dir | crates/slicefs/src/rehash.rs:767 | `let map_tmp = tempfile::Builder::new().prefix("slicefs-rehash-dry-").tempdir()?;` |
| 165 | docs/design/chunk-store.md | the dry-run report of objects of another hash | crates/slicefs/src/rehash.rs:787 | `"Objects of another hash: {}, about {} bytes. A real run writes every value into the new store; this is an estimate of how many objects change their hash.",` |
| 166 | docs/design/chunk-store.md | progress: checks passed | crates/slicefs/src/rehash.rs:336 | `progress("rehash: checks passed");` |
| 167 | docs/design/chunk-store.md | progress: header of the new store written | crates/slicefs/src/rehash.rs:360 | `progress("rehash: header of the new store written");` |
| 168 | docs/design/chunk-store.md | progress: synced | crates/slicefs/src/rehash.rs:695 | `progress("rehash: synced");` |
| 169 | docs/design/chunk-store.md | progress: switch | crates/slicefs/src/rehash.rs:703 | `progress("rehash: switch");` |
| 170 | docs/design/chunk-store.md | progress: refs | crates/slicefs/src/rehash.rs:711 | `progress(&format!("rehash: refs: {refs_done} more refs copied"));` |
| 171 | docs/design/chunk-store.md | progress: copy done | crates/slicefs/src/rehash.rs:729 | `progress("rehash: copy done");` |
| 172 | docs/design/chunk-store.md | the copy line | crates/slicefs/src/rehash.rs:229 | `"rehash: copy: root {} of {}: {} values read ({} bytes), {} written",` |
| 173 | docs/design/chunk-store.md | every 5 s | crates/slicefs/src/rehash.rs:130 | `pub const PROGRESS_EVERY: Duration = Duration::from_secs(5);` |
| 174 | docs/design/chunk-store.md | progress on stderr, report on stdout | crates/slicefs/src/rehash.rs:810 | `println!("{report}");` |
| 175 | docs/design/chunk-store.md | report line 1 | crates/slicefs/src/rehash.rs:740 | `format!("Rehash to {name}, chunk profile {profile}: {} roots ({} refs), copied into {}.", stats.roots_total, infos.len(), dst.display()),` |
| 176 | docs/design/chunk-store.md | report line Read | crates/slicefs/src/rehash.rs:741 | `format!("Read: {} values, {} bytes; each object read was verified.", stats.values_read, stats.bytes_read),` |
| 177 | docs/design/chunk-store.md | report line Written | crates/slicefs/src/rehash.rs:742 | `format!("Written: {} values; objects put: {} ({} bytes before compression).", stats.values_written, stats.objects_written, stats.stored_bytes_written),` |
| 178 | docs/design/chunk-store.md | report line Stale | crates/slicefs/src/rehash.rs:743 | `format!("Stale refcount rows dropped: {}. The source store was not changed.", stats.stale_refcounts),` |
| 179 | docs/design/chunk-store.md | a writer front holds one engine writer with a lease and no branch; a reader front a reader of every pack and no lease | crates/chunk-store/src/engine.rs:5 | `holds one engine [`Writer`] (tag-less: it has a lease, and no branch). A` |
| 180 | docs/design/chunk-store.md | a front can also be over the writer of a branch | crates/chunk-store/src/engine.rs:286 | `/// A front over the writer of a branch. `store` is the one that` |
| 181 | docs/design/chunk-store.md | a front that only reads can hold the reader of one commit and no lease | crates/chunk-store/src/engine.rs:298 | `/// A front that only reads a commit: the reader of a branch or of a tag` |
| 182 | docs/design/chunk-store.md | a pack is created once by its writer and deleted by the collector | docs/design/storage-many-writers.md:65 | `created once by its writer, deleted by the collector` |
| 183 | docs/design/chunk-store.md | the front caches no object | crates/chunk-store/src/engine.rs:7 | `lease. Nothing here caches an object: a read gives the bytes that were` |
| 184 | docs/design/chunk-store.md | the earlier pack store of this crate is gone | crates/chunk-store/src/lib.rs:12 | `//! The old store of this crate (append-only pack files with an LSM index, GC` |
| 185 | docs/design/chunk-store.md | Tuning::max_object is 1 MiB by default | crates/storage-engine/src/store.rs:92 | `max_object: 1 << 20,` |
| 186 | docs/design/chunk-store.md | Tuning::max_object follows the max chunk of the profile | crates/storage-engine/src/store.rs:139 | `max_object: d.max_object.max(chunk),` |
| 187 | docs/design/chunk-store.md | a longer object is TooLarge; 1 MiB or the max chunk, at most 16 MiB | crates/chunk-store/src/engine.rs:28 | `//! - An object is at most `Tuning::max_object` bytes (1 MiB, or the max chunk` |
| 188 | docs/design/chunk-store.md | the error TooLarge | crates/chunk-store/src/lib.rs:38 | `TooLarge(usize),` |
| 189 | docs/design/chunk-store.md | a writer looks at its own objects and the tables of the packs, no backend read | crates/chunk-store/src/engine.rs:533 | `looks at its own objects and at the tables of the packs: no read of the` |
| 190 | docs/design/chunk-store.md | the collector of the engine, storage_engine::collect, run by slicefs gc and the mount thread | crates/chunk-store/src/engine.rs:507 | `/// the engine (`storage_engine::collect`, run by `slicefs gc` and by the` |
| 191 | docs/design/chunk-store.md | the collector function | crates/storage-engine/src/collect.rs:118 | `pub fn collect(store: &Store, refs: &dyn Refs, o: &CollectOptions)` |
| 192 | docs/design/chunk-store.md | stored as it is or as one zstd frame | crates/storage-engine/src/pack.rs:9 | `//! An object is stored as it is, or as one zstd frame when that is smaller.` |
| 193 | docs/design/chunk-store.md | used only when shorter than len - len/16 (more than 1/16 smaller) | crates/storage-engine/src/pack.rs:91 | `let worth = data.len() - data.len() / 16;` |
| 194 | docs/design/chunk-store.md | the ID is the hash of the uncompressed bytes | crates/object-core/src/lib.rs:14 | `then the 32-byte digest of the uncompressed bytes. The` |
| 195 | docs/design/chunk-store.md | Options::zstd_level is the zstd level of new objects | crates/chunk-store/src/engine.rs:59 | `pub zstd_level: i32,` |
| 196 | docs/design/chunk-store.md | the default level of the front is 1 | crates/chunk-store/src/engine.rs:97 | `zstd_level: 1,` |
| 197 | docs/design/chunk-store.md | level 0 is the default level of zstd (3) | crates/chunk-store/src/engine.rs:31 | `//! - The zstd level 0 is the default level of zstd (3), not "no compression".` |
| 198 | docs/design/chunk-store.md | a level out of range is refused | crates/chunk-store/src/engine.rs:251 | `the zstd level is out of range` |
| 199 | docs/design/chunk-store.md | BIG_OBJECT is 1 MiB | crates/storage-engine/src/pack.rs:75 | `pub const BIG_OBJECT: usize = 1 << 20;` |
| 200 | docs/design/chunk-store.md | a big object is compressed in one shared buffer under a lock | crates/storage-engine/src/pack.rs:84 | `/// compressed into one shared buffer under a lock, and only a result that is` |
| 201 | docs/design/chunk-store.md | big objects compress one at a time | crates/storage-engine/src/pack.rs:88 | `/// buffers. The cost is that big objects compress one at a time.` |
| 202 | docs/design/chunk-store.md | ChunkStore::put: durable after ChunkStore::sync | crates/chunk-store/src/engine.rs:403 | `/// Stores an object. It is durable after [`ChunkStore::sync`].` |
| 203 | docs/design/chunk-store.md | after Ok each earlier put is in a durable pack | crates/chunk-store/src/engine.rs:561 | `/// After Ok each earlier put is in a durable pack. In a mount daemon` |
| 204 | docs/design/chunk-store.md | sync calls Writer::flush | crates/chunk-store/src/engine.rs:569 | `w.flush());` |
| 205 | docs/design/chunk-store.md | ChunkStore::commit_branch: Writer::flush, then BranchLog::commit moves the head | crates/chunk-store/src/engine.rs:465 | `/// `BranchLog::commit` moves the head of the branch. The commit covers the` |
| 206 | docs/design/chunk-store.md | the commit_branch function | crates/chunk-store/src/engine.rs:468 | `pub fn commit_branch(&self, log: &BranchLog` |
| 207 | docs/design/chunk-store.md | ChunkStore::close makes the objects durable and gives the lease back | crates/chunk-store/src/engine.rs:591 | `/// Makes the objects durable and gives the lease back. Calls again are` |
| 208 | docs/design/chunk-store.md | a lost lease makes each later write an error | crates/chunk-store/src/engine.rs:23 | `//! `Corrupt`: `metadata` turns each other kind into "damaged". A lost lease` |
| 209 | docs/design/chunk-store.md | the engine makes the data durable and proves the root before a publish or commit | crates/storage-engine/src/writer.rs:1190 | `/// Ends the generation, makes its data durable, and proves that the root` |

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/chunk-store.md | rewritten | yes | ok |

The page went through the af:plain skill in three passes. The first pass had six calls, one per part (title to Objects; File manifest to Metadata on the chunk store; Object IDs and the hash; Rehash to Steps and crash states; Conversion to Report; Where the objects go to Where to read more); some calls had a summary of the text, not the full text. The second pass had four calls with the full text of the parts 2, 4, 5 and 6, but the Report part was in short form again. The third pass had one call with the full text of "Object IDs and the hash", the second paragraph of the rehash intro and Report. The call for part 1 had its full text, with the table in short form. The STE edits of each call are in the page.

## Self-Check: PASSED

- `docs/design/chunk-store.md` and this SUMMARY exist.
- The commits `a3f69c1a`, `ffc2770b`, `8406401d`, `aed38149`, `92957e4a`, `ae9cba58` and `84b26f22` are in the branch.
