# Phase 49: Remote store use: seed, fixed-commit mount, names and tar view - Research

**Researched:** 2026-12-12
**Domain:** engine store format 11 (snapshot objects, packs), `seed`, read-only mount, ref names, tar byte rules
**Confidence:** MEDIUM (code facts HIGH; the tar design and the request counts are design work, not measured)

No `49-CONTEXT.md` exists, and the repo has no project `CLAUDE.md` (only `vendor/fuser/CLAUDE.md`, which is for the vendored crate). Thus this file has no copied user-constraints block. The owner rules are in "Project Constraints".

## Summary

Phase 48 gives format 11: packs keyed by the hash of their bytes, a snapshot object at `snap/<h2>/<hex>` for each seed, tag and explicit snapshot, and a reader that reads a snapshot commit from that object with no pack table read. Phase 49 puts this to use. Four parts are new: `seed` into a store that has data, a read-only mount of one fixed commit with one GET of the snapshot object, a name at create or at commit, and a `.tar` view with stable bytes.

Two parts already exist in part. `root commit --snapshot --name N` makes a named tag at commit (OBJ-06). `mount --root TAG` mounts a tag read-only, takes no store lock, and writes a hold lease (OBJ-05). Two parts do not exist at all: no tar code is in the repo (no import, no writer), and `seed` refuses a store that has a branch (M20).

The tar view is the hard part. Its bytes must stay the same for ever, so the writer rules and the way the view is stored are one-way doors. Also, the seed of today does not record what a canonical tar needs: it follows symlinks, it turns non-UTF-8 names into other names, and it stores no directory mtime. A snapshot that a seed makes cannot get these facts later.

**Primary recommendation:** First close the Phase 48 leftovers that the new reader depends on (#532, 48-16, #531, #524, #525). Then build seed-into-store as a lean bare writer that publishes one snapshot tag. Store the tar view at seed time as a second content manifest over the same chunks (no data stored twice). The owner decides the items in "Decisions for the owner" before the tar and name plans start.

## Dependencies from Phase 48 (state on `develop` 6bc6cba8, 2026-12-12)

| Item | State | Why Phase 49 needs it |
|---|---|---|
| PR #532 (format 11 header, rehash copies a tag with a new snapshot object) | OPEN, not merged [VERIFIED: `gh pr view 532` gives `OPEN`] | `develop` still writes `slicefs-store 10`. All Phase 49 tests must run on format 11. |
| Plan 48-16 (design docs of format 11) | no SUMMARY, not done | The tar view and the name rules extend these pages. |
| #531 `publish_from_with_snapshot` can name a doomed pack | OPEN | The fixed-commit reader relies on "a reader of this snapshot never reads a `moved/` record". |
| #524 one lock over each backend read of the snapshot object | OPEN | Read speed of the fixed-commit mount. #514 had the same shape (12x slower reads). |
| #525 a tag made by `root clone --kind tag` has no snapshot object | OPEN | Such a tag cannot be mounted with one GET. |
| #515 a commit record names at most about 453,000 packs | OPEN | It caps the size of one seed (see owner decision D-8). |

The retention rule as written [VERIFIED: docs/design/store-format.md:169-181]: "A pack stays whole when the pack dictionary of a kept snapshot names it." and "Thus the location table of a kept snapshot is always correct. A reader of this snapshot never reads a `moved/` record." #531 is the known exception.

## Project Constraints (owner rules from project memory; no project CLAUDE.md)

- No whole file in RAM: per-file memory of the daemon is bounded.
- Design for 1B+ files; no whole map in RAM.
- Tests use virtual time (`ManualClock`, tokio pause); no real sleep; every wait loop has a bound.
- FUSE tests run only in Docker (Linux). macOS backend is FSKit only (through FUSE-T today).
- No backward compatibility for stores is needed (no deployments). A format change before the #156 freeze is allowed; the freeze is an owner call.
- Merge gate: `gh pr checks N` exits 0 and the PR head contains the current `develop`. `crash.yml` is optional.
- Every docs page goes through the af:plain skill.
- Each commit ends with the trailer `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Never name the first user or the owner's work-side projects; say "a program that embeds SliceFS". No licence talk in public GitHub text.
- Reversible technical choices: decide and report. One-way doors: ask the owner.

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| OBJ-04 | `seed` can write into an existing store as a new root and commit, and chunks files in parallel. | R-1, R-2, R-3, pitfalls 3, 4, 5; owner decisions D-4, D-8, D-9 |
| OBJ-05 | A read-only mount of one fixed commit from a remote store reads its metadata with one GET, takes no store lock, and uses kernel caching with no expiry. | R-5, R-6, R-7; owner decision D-7; pitfalls 1, 2, 8, 9 |
| OBJ-06 | A name can be given when a root is created or only at commit. | owner decision D-6; R-1; pitfall 10 |
| OBJ-07 | A `.tar` view of a snapshot gives the same bytes every time: an imported tar keeps its original headers, padding and end blocks; a tree from a directory uses a canonical tar writer. | owner decisions D-1 to D-5; R-8, R-9; pitfalls 6, 7, 11, 12 |
</phase_requirements>

## Architectural Responsibility Map

| Capability | Primary tier | Secondary tier | Rationale |
|---|---|---|---|
| Seed into an existing store, parallel chunking | `crates/slicefs` (`seed.rs`) | `chunk-store`, `storage-engine` (`Writer::open_lean`, `publish_with_snapshot`) | The walk, inode order and the ref are product rules; the writer and the dedup map are engine parts. |
| Snapshot picker for the dedup map | `crates/slicefs` | `storage-engine` (`DedupMap`) | The caller picks the snapshots; the engine builds the map (48-13). |
| Fixed-commit mount, kernel cache | `crates/slicefs` (`mount.rs`, `fuse_callbacks.rs`) | `storage-engine` (`Reader`, `Snap`) | TTL and open flags are FUSE replies; the one-GET read is in the reader. |
| One GET of the snapshot object | `storage-engine` (`reader.rs`) | `storage`/`storage-s3` (`snap_read`) | The reader decides how many ranged reads it makes. |
| Names at create or commit | `crates/metadata` (`names.rs`) | `crates/slicefs` (`roots.rs`, CLI) | Names are engine names in `name/` and `branch/`. |
| Canonical tar writer, tar import scanner | new module in `crates/slicefs` (or a small new crate) | `chunk-store` (`file.rs` SFM1 manifest) | Byte rules are product format; the view is a content manifest. |
| `.tar` view read | `crates/slicefs` | `chunk-store` (`FileReader`) | A stored view reads as one file content. |

## Decisions for the owner (one-way doors)

Each item fixes bytes in the store or a rule that users depend on for ever. Door rating as in 48-CONTEXT: **one-way** (bytes or a contract that cannot change after users have them). A recommendation is given; the planner must put a `checkpoint:decision` plan before the plans that depend on each answer.

### D-1. How the tar view is stored (one-way)

| Option | What it is | Cost | Byte stability |
|---|---|---|---|
| T1 Stored manifest (recommended) | At seed or import time, build a second SFM1 content manifest (the tree format of `chunk-store/src/file.rs`). Its level-0 entries are: literal objects (tar headers, padding, end blocks) and the chunk ids of each file, in tar order. | No file data is stored twice. New: about one small literal object and some manifest entries per file. At 1B files this is roughly 100-600 GB raw before zstd [ASSUMED: estimate, not measured]. | The bytes of an existing snapshot never depend on later code. |
| T2 Generate on read | A canonical writer makes the headers when the view is read. A random read needs an offset index (entry -> offset), stored or built at first open. | No header storage. The index costs about as much as T1's manifest at 1B files. | The writer code becomes format for ever. An imported tar with non-canonical headers still needs stored header bytes, so T2 needs T1 for imports anyway. |
| T3 Whole tar as a file | Store the `.tar` as ordinary file content beside the tree. | FastCDC shares most chunks of large files, but small files (below the 4 KiB minimum chunk) are stored twice. | Stable. |

**Recommendation: T1.** It is the only option that gives stable bytes for both imports and directory seeds with one mechanism, and it reuses the manifest reader. Random reads are O(log n) through the SFM1 tree. The view can be made optional at seed (`--tar-view`) so a user who does not need it pays nothing.

Which snapshots have a stored view under T1: only a seed or an import that asks for it. A tag of a mounted branch (`root commit --snapshot`) and a clone get no stored view. For those, `slicefs root tar` streams the canonical writer from the stored tree (sequential only, no random access, no mount view). The canonical writer (D-3) is a function of the stored tree, never of the source directory. Thus a test can compare a stored view with a fresh stream of the same tree, byte for byte. The owner can instead ask for a view at each tag (cost: one view build per tag).

### D-2. Where the link to the view lives (one-way)

The collector must keep the view, so the link must be a strong link that the collector follows.

| Option | Notes |
|---|---|
| L1 New optional field in the commit object (recommended) | The commit object `slicefs-commit-v1` has a version byte [CITED: docs/design/refs.md "The commit object"]. A version 2 adds one optional strong link "views" (kind, key). A commit with no view is unchanged. |
| L2 A reserved hidden entry in the tree | No new record, but a name in the tree can clash with a user file, and `readdir` must hide it. |
| L3 A property in the ref note | Not followed by the collector: the view would be deleted. Not safe. |
| L4 A field in the snapshot object | Only snapshot commits have one; a view would not survive a clone to a plain ref. |

**Recommendation: L1.** Note: D-03 of Phase 48 said "no other plan of the milestone changes the format after it". #532 is not merged, so the owner can let this change join format 11 (no store of format 11 is released) or allow a bump to 12.

### D-3. The canonical tar writer, version 1, byte rules (one-way)

Two seeds of the same directory must give the same tar, also across SliceFS releases. Recommended rules (reproducible-builds practice: name order, no atime/ctime, numeric owners [CITED: reproducible-builds.org/docs/archives/]):

1. Format: POSIX ustar headers (magic `ustar\0`, version `00`). A pax extended header (typeflag `x`) only when a value does not fit: name over 100 bytes, link target over 100 bytes, size of 8 GiB or more, uid or gid over 0o7777777, mtime with a nanosecond part or outside the octal range. The ustar `prefix` field is never used (one rule, not two).
2. Pax header: fixed name `././@PaxHeader`, uid/gid 0, mode 0o644, mtime 0. Records in this fixed order: `path`, `linkpath`, `size`, `uid`, `gid`, `mtime`. `mtime` is `sec` or `sec.fraction` with the trailing zeros of the 9-digit fraction removed. Never `atime`, `ctime` or `SCHILY.*`.
3. Numeric fields: octal digits with leading zeros, then one NUL (mode, uid, gid: 7 digits; size, mtime: 11 digits). Checksum: 6 octal digits, NUL, space. `devmajor`/`devminor`: 7 zeros and NUL for each type except devices.
4. Owner: numeric uid and gid of the inode; `uname` and `gname` empty (all NUL). Mode field: permission bits only (`mode & 0o7777`).
5. Order: depth-first; the entries of a directory in byte order of their names; a directory entry comes before its children. No entry for the root directory. Paths are relative with no `./` at the start. A directory name ends with `/`.
6. Types: file `0`, hard link `1` (each later path of an inode with more than one link, in tar order, points to the first path), symlink `2`, char device `3`, block device `4`, directory `5`, FIFO `6`. Sockets are not written.
7. Data: file bytes, then NUL bytes to the next 512-byte block. End: two 512-byte zero blocks. No padding to a 10,240-byte record (blocking factor 1).
8. No extended attributes in version 1.
9. A test file of golden vectors (input tree, expected SHA-256 of the tar) is part of the spec. Any change makes a version 2 writer, never a change of version 1.
10. A pax record is `"<len> <key>=<value>\n"`, where `<len>` is the decimal length of the whole record, its own digits included. The size field of the pax header is the sum of its records; its data is padded with NUL to 512 bytes.
11. When a pax record holds a value, the ustar field holds: `name` = the first 100 bytes of the path; `linkname` = the first 100 bytes of the target; `size`, `uid`, `gid`, `mtime` = all octal zeros. A reader that ignores pax thus gets a safe wrong value, never a wrong length.
12. `size` is 0 for a directory, a symlink, a hard link, a device and a FIFO. A symlink target goes in `linkname` (or pax `linkpath`).
13. Hard links are a function of the stored tree: the first path of an inode in tar order is a file entry; each later path is a `1` entry. The seed finds hard links with no count limit (D-4), so the tar does not depend on a RAM limit.

**Sub-choice: mtime nanoseconds.** Seed stores `mtime_nsec`. Under rule 1, almost every file then gets a pax header: about 1,024 more bytes per file (one header block and one record block). Option M1 (recommended): the view writes whole seconds only (rounded toward minus infinity); a pax `mtime` only for a time outside the octal range. Option M2: write the nanoseconds through pax for each file. The tree keeps the nanoseconds in both options.

**Recommendation:** accept rules 1-13 and M1. The owner may prefer GNU format or ustar-only (refuse names over 100 bytes); both are less portable or less complete.

### D-4. What a seed records from a directory (one-way for the tar contract)

The seed of today [VERIFIED: crates/slicefs/src/seed.rs:202-219]: `entries.sort_by_key(|e| e.file_name());`, `let name = file_name.to_string_lossy();`, `let fs_meta = std::fs::metadata(&path)?;`, and the comment `// Symlinks and other special files are skipped.` In fact `std::fs::metadata` follows a symlink: a link to a file is stored as a copy, a link to a directory is walked (a loop is possible), and a broken link stops the seed. Directory inodes get no mtime (`dir_inode_meta` sets mode, uid, gid only).

Recommended for the seed of Phase 49 (and the canonical tar depends on it):
- `symlink_metadata` (lstat): store a symlink as a symlink, never follow it.
- Hard links: detect them by (device, inode) and store them as links. The map of seen inodes holds only files with more than one link. It has no count limit: past a RAM budget it goes to a sorted scratch file, so the tree (and the tar) never depends on a RAM limit.
- Directory mtime: store it.
- Names that are not UTF-8: refuse the seed with a clear error (the metadata store takes `&str`). The option to keep raw bytes needs a metadata change.
- FIFOs and devices: store them (`InodeMeta` has `rdev`); sockets: skip and print a note.
- xattrs: not in this phase.

### D-5. What an imported tar becomes (one-way)

- The view keeps every byte of the input: all headers (also pax global `g`, GNU `L`/`K`, sparse `S`), all padding, the end blocks, and all bytes after them to the end of the input.
- The tree gets the extract rule of tar: the last entry of a path wins; a hard link entry becomes a link; types the tree cannot hold (sparse, multi-volume) make the import fail.
- An entry with an absolute path, a `..` part, or a hard link to a path not seen before: the import fails (no "store in the view only" mode). Reason: the tree must equal what a safe extract gives.

**Recommendation:** accept. The alternative (keep unsafe entries in the view only) makes the tree and the view differ.

### D-6. How names are given (one-way for the name contract)

Today a name is the engine name of the ref (the name, else the text of the ID) [VERIFIED: crates/metadata/src/names.rs:1310-1313]: `props.name.clone().unwrap_or_else(|| props.id.to_string())`. Properties are written once (`SET_REFUSAL`: "not supported on this store: properties are written once, when the ref is made"). `RefMap::tag(name, commit, from, fresh)` already makes a named tag with a snapshot object [VERIFIED: names.rs:1073-1078].

| Option | Notes |
|---|---|
| N1 Name at commit = a named tag at commit (recommended) | No format change. A root is made with a name or with no name (ID text). At commit, `root commit --snapshot --name N` or `seed --name N` publishes a tag named N. The name points to a fixed commit. |
| N2 Rename a branch at commit | Breaks "properties are written once"; the engine name is the key of the record, so a rename is a new record and a delete. |
| N3 A new alias space (`alias/<name>` -> ref ID) | A new space in the store: a format change and one more read per lookup. |

**Recommendation: N1.** Also needed (reversible detail, listed here because users depend on it): a second publish of the same name. Today it gives NameTaken, also for a deleted name until the grace time (24 h) ends. For names made from a content hash, recommend: when the tag exists and its commit has the same tree id, report success ("already there"); else NameTaken.

### D-7. What "one GET" means in OBJ-05 (requirement wording)

Facts: the snapshot object does not hold the commit root id or kind (its head, roots and tail have only page data, the origin, the page size, the hash tag, the format and the length) [CITED: crates/storage-engine/src/snapshot.rs module text, lines 11-45]. So a mount must read the tag record first. A tag mount with a hold costs "1 read of its pointer; with a hold also 1 create of a lease, 1 second read, and 1 swap each 5 minutes" [CITED: docs/design/storage-many-writers.md:41]. The store header (`sys/format`) is a plain tag whose object is in a pack, so its read costs a pack table read [ASSUMED: from 48 summaries and `header::read`; count it in the test].

| Option | Notes |
|---|---|
| G1 (recommended) | "One GET" = exactly one GET of the `snap/` object at open (the whole object when it is small, else tail and roots), zero pack table reads. The test also prints and bounds the other requests: the header, the tag record, the hold lease. |
| G2 | One request in total. Needs the root id in the snapshot object (format change), no hold (unsafe when the tag is deleted), and a local copy of the header. Not recommended. |

### D-8. The pack list of a big seed (#515) (one-way)

A commit record lists each pack in 37 bytes; a record is at most 16 MiB, so about 453,000 packs [CITED: #515]. With 1 MiB+ chunks as one-entry packs this is about 1.7 TiB per commit (48-09 summary). A seed of a large tree fails.

| Option | Notes |
|---|---|
| P1 Keep the list; seed refuses above the limit with a clear message | No format change; does not meet the 1B-file goal. |
| P2 (recommended) A snapshot commit keeps only the snapshot name in its record; the pack list is the dictionary of the object (paged) | Format change of the commit record; the collector reads the dictionary pages. Cheap now, before the freeze. |

**Recommendation: P2, as its own plan in Phase 49 or in the next format change; P1 message in any case.**

### D-9. Dedup of a seed into a store with data (costly, not a format door; owner because dedup is the core value)

Facts: the advisory map keeps only "objects whose raw size is below `t.small_object_max`" [VERIFIED: crates/storage-engine/src/dedup.rs:53-56], and `small_object_max: 4 << 10` [VERIFIED: store.rs:304]. With the default 4/8/32 KiB profile, most chunks are 4 KiB or more. Thus a lean seed stores again almost every chunk that the store has already, and finds only small files. A full `Writer::open` finds all, but "An open reads all tables, 16 at a time: about 1 minute when a read takes 30 ms" for 1 TB (about 32,000 packs) [CITED: docs/design/storage-many-writers.md:497-510]; at 61 TiB (the 1B-file goal) that is about one hour per seed open [ASSUMED: linear from the doc].

| Option | Dedup | Open cost | RAM |
|---|---|---|---|
| S1 Lean writer, small-object map (as built in 48-13) | small files only, from the given snapshots | low | `dedup_map_bytes` (16 MiB) |
| S2 Lean writer, map of all sizes | all sizes, but only as many entries as the budget holds (40 B each; a 1 TiB snapshot has about 134M chunks) | low | budget |
| S3 Full `Writer::open` | all objects of the store | O(packs) table reads | engine index (scratch files) |
| S4 (recommended) Lean writer; a miss asks the location table of the base snapshot objects directly (sorted, paged, local copy on disk) | all sizes in the given snapshots, no RAM limit on entries | one snapshot object read per base | one page per base |

**Recommendation: S4**, with the same safety rules as `map_hit` (the first hit in a pack reads that pack's table after the lease, A7). It needs no format change. S1 is the fallback if S4 does not fit in this phase; then the owner must accept that a seed into a store with data dedups only small files against older snapshots.

## Reversible choices (recommended; no owner call needed)

- **R-1 Seed into an existing store = a lean bare writer that publishes one tag.** Open with `Writer::open_lean(store, snaps)` [VERIFIED: crates/storage-engine/src/writer.rs:429]. Put all data and nodes, then `publish_with_snapshot(tag, root, K_COMMIT, note, refs)` from the same writer. The tag name comes from `--name` (at start) or is given at the end (for example from the SHA-256 of the tar view: `--name-from tar-sha256`); with no name, the ID text. Reasons: no branch, no journal; the writer's own packs are in its lease, so the #531 path (`publish_from_with_snapshot`) is not used; one snapshot object, not two (a branch commit plus a tag would build two). A user who wants to write on it runs `root clone --kind branch`. A seed into a new store keeps today's host-branch behavior. Work this needs: the chunk-store front opens a full writer today (`Engine::Write(... Writer::open(&store) ...)`, `crates/chunk-store/src/engine.rs:260`), and seed commits through a branch log (`commit_branch_with_snapshot`). So a plan must add a front mode over `Writer::open_lean` and a tag publish of the front (`publish_with_snapshot` through `ChunkStore`), and give `DictMetadataStore::attach_refs` a note for a tag.
- **R-2 Renew thread during a seed.** Seed has no renew today; the lease expires after 15 min (`expire: Duration::from_secs(15 * 60)`, `renew: Duration::from_secs(30)` [VERIFIED: crates/storage-engine/src/store.rs:299-300]). Into a store with a live collector, a long seed must run `crate::lease::RenewThread` (as a mount does), or a collector can delete its unpublished packs.
- **R-3 Parallel chunking.** `std::thread` workers (no rayon or crossbeam is in `Cargo.lock`), `--jobs N` (default: available parallelism, capped). One thread walks in sorted order and makes the inodes in walk order; workers only stream file content through `content::put_reader`; results are applied in walk order from a bounded reorder buffer. RAM = jobs x (`READ_BUF` + chunker state) + the in-flight results. One file per worker (no split of one big file in this phase). Test: 1 and 8 workers give the same tree root id. In `Writer::put_as` the id hash and `pack::compress` run before the class pick and with no long lock (read in `writer.rs:858-871`), so workers can scale; the open-pack append is still one lock, so measure 1, 4 and 8 workers.
- **R-4 Snapshot picker.** `--dedup-from REF` (repeatable, newest first), read after the lease; default: none (the map is advisory, so none is still correct). Under D-9 option S4 these are the base snapshots that a miss asks. Defaults: `dedup_snapshots: 2`, `dedup_map_bytes: 16 << 20` [VERIFIED: store.rs:310-311]. An automatic "newest N tags" picker costs a LIST of all tags and one read per tag: leave it out until a user needs it.
- **R-5 #531 first.** Take option 1 of the issue: the writer of `publish_from_with_snapshot` keeps the packs of the dictionary (in its lease, as saved packs) from the build to the tag swap; add the simulator check "a snapshot tag never names a doomed pack". The doc line stays true.
- **R-6 One GET and #524.** When the object is at most a `Tuning` limit (recommend 64 MiB), read it whole in one GET into a local scratch file (disk, not RAM), check it, and serve all pages from that file with positional reads (no lock over a backend read). Above the limit: one ranged GET of tail and roots, then pages on demand, with the lock only around the page cache. Today: `object: Mutex<Option<SnapshotReader<SnapRead>>>` and "A `SnapshotReader` is not `Sync`: one call at a time." [VERIFIED: crates/storage-engine/src/reader.rs:73-76]. Measure with the pool bench before and after.
- **R-7 Kernel cache for a fixed commit.** Today `pub(crate) const TTL: Duration = Duration::from_secs(1);` [VERIFIED: crates/slicefs/src/filesystem.rs:2538]. For a mount of a tag or pin (not a following or writable mount): a long entry and attribute TTL (recommend 365 days), `FopenFlags::FOPEN_KEEP_CACHE` on open and `FOPEN_CACHE_DIR` on opendir (`FOPEN_KEEP_CACHE = 1 << 1`, `FOPEN_CACHE_DIR = 1 << 3` [VERIFIED: vendor/fuser/src/ll/flags/fopen_flags.rs:12,16]).
- **R-8 Hold lease and "no store lock".** They are different things. The store lock is a local flock (the store folder, or `<home>/store.lock` for S3); a tag mount already sets `reader_lock = None`. The hold lease is a value in `lease/` that a collector on any host respects. Keep the hold (it makes O1 freeze the packs while the mount runs, also when the tag is deleted). Consequence: the mount needs write access to `lease/` on S3. A `--no-hold` mode for read-only credentials can come later (a deleted tag then gives read errors). The `ro_compat` case (CORR-02): on a store that this release can only read (`Access::ReadOnly`), `--root` is refused today ("a mount of a ref (--root) ... needs a store that this release can write", `mount.rs:868-869`), and the read-only mount of such a store takes the shared store lock and a hold. Recommendation: OBJ-05 applies to stores that this release can write; on an `ro_compat` store the fixed-commit mount stays refused (the CORR-02 path is unchanged). The test states both cases.
- **R-9 Tar code.** An in-repo writer and an in-repo block scanner (about 300-500 lines), with golden vectors; no new runtime dependency, so a crate update can never change bytes. The `tar` crate (0.4.46) may be a dev-dependency to cross-check that the output parses; also check with GNU tar in Docker and `bsdtar` on macOS.
- **R-10 Where the view shows.** A CLI command that streams the view to stdout (`slicefs root tar STORE REF`), and a mount option that shows one read-only file (`<ref>.tar`) in place of the tree. No name inside the user tree.
- **R-11 #525.** Do it as the issue says (a tag made by clone gets a snapshot object). The rehash part is in #532.

## Standard Stack

| Part | Version | Purpose |
|---|---|---|
| Rust std threads + `std::sync::mpsc::sync_channel` | toolchain of the repo (clippy gate 1.100.0) | parallel chunking with a bound |
| `sha2` | 0.11.3 (already in `Cargo.lock`) | SHA-256 of the tar view for a name |
| `chunk-store` SFM1 manifest (`file.rs`) | in repo | the stored tar view |
| `storage-engine` `Writer::open_lean`, `DedupMap`, `publish_with_snapshot`, `SnapshotReader` | in repo (Phase 48) | seed, dedup, one GET |
| vendored `fuser` `FopenFlags` | in repo | kernel cache |

**No new runtime crate.** Optional dev-dependency: `tar` 0.4.46 [ASSUMED: found on crates.io, not confirmed through its docs this session].

## Package Legitimacy Audit

| Package | Registry | Age | Downloads | Source repo | Verdict | Disposition |
|---|---|---|---|---|---|---|
| `tar` | crates.io | since 2014-11-11 | 7.67M/week, 327M total | github.com/composefs/tar-rs | OK (`gsd-tools package-legitimacy`) | dev-dependency only, optional; planner adds a `checkpoint:human-verify` because the name came from training data |

Packages removed: none. Packages flagged SUS: none.

## Architecture Patterns

```mermaid
flowchart LR
  SRC[source dir or .tar] --> WALK[walk in sorted order / tar block scanner]
  WALK -->|files| POOL[N chunk workers]
  POOL -->|content keys, in walk order| META[metadata tree]
  WALK -->|headers, padding, end blocks| VIEW[tar view manifest SFM1]
  POOL -->|chunk ids| VIEW
  META --> PUB[lean writer: publish_with_snapshot tag]
  VIEW --> PUB
  PUB --> S3[(snap/ + pack/ + name/)]
  S3 -->|tag record, then 1 GET snap/| MNT[fixed-commit mount, long TTL, keep cache]
  S3 -->|view key| TAR[.tar read]
```

### Anti-patterns
- Building a branch commit and then a tag of it for a seed: two snapshot objects and the #531 path.
- Letting worker finish order give inode numbers: the tree changes from run to run.
- Using a third-party tar writer for the canonical bytes.
- A long TTL on a following or writable mount.

## Don't Hand-Roll

| Problem | Don't build | Use instead |
|---|---|---|
| Random access into the view | a new offset index | the SFM1 manifest tree and `FileReader` |
| Dedup of chunks of the view | a second store | chunk ids of the files in the view manifest |
| Lease renew during seed | a new timer | `lease::RenewThread` |
| Request counts on S3 | a proxy | `Stub::seen()` ("The requests since the last look", `crates/storage-s3/tests/common/stub.rs:395`) and the emulator job |

## Common Pitfalls

1. **#531 `moved/` exception.** A fixed-commit reader that never follows `moved/` gives read errors for a tag made by `publish_from_with_snapshot` in a collector round. Fix #531 first, or keep the `moved/` path in the reader.
2. **#524 lock.** One lock per lookup over a backend read makes reads slow and not parallel. Measure first.
3. **Seed lease expiry.** A seed longer than 15 min without renew loses its lease.
4. **#515.** A big seed fails at the commit record.
5. **Non-determinism in seed.** Parallel finish order, `to_string_lossy`, symlink follow, no directory mtime, a ctime or atime in a header.
6. **Tar bytes.** pax `atime`/`ctime`, `uname`/`gname` from the host, checksum format, base-256 against octal, record padding to 10,240 bytes, `/` at the end of directory names, the ustar prefix split. All fixed in D-3.
7. **Imported tars.** pax global headers, GNU long names, a missing end block, bytes after the end blocks, sparse files. D-5.
8. **FUSE-T on macOS.** It is not known if the FSKit backend of FUSE-T honors a long TTL and `FOPEN_KEEP_CACHE` [ASSUMED]. Test the cache only on Linux in Docker; on macOS check only that the mount works.
9. **Header read on S3.** The `sys/format` tag reads a pack table; it is not part of the "one GET", but it adds requests at open.
10. **Name reuse.** A deleted name stays taken for the grace time (24 h); two builders of the same content hash publish the same name.
11. **Huge directories.** `walk_dir` keeps all names of one directory in a `Vec` [VERIFIED: seed.rs:196-202]. One directory with many millions of entries breaks the RAM bound; the canonical order then needs an external sort.
12. **View size at 1B files.** About one literal object per file; make the view optional.

## Code Examples

The tag path that a seed must not use (it builds from a held source; #531):

```rust
// crates/metadata/src/names.rs:1073-1078 (as on develop 6bc6cba8)
pub fn tag(&self, name: Option<&str>, commit: ObjectKey, from: &RefInfo, fresh: Fresh) -> Result<RefInfo, RefError> {
    let props = self.new_props(RefKind::Tag, name, BTreeMap::new(), None, Some(from.id), fresh)?;
    let engine_name = engine_name_of(&props);
    self.adopt_commit(from, commit, false, true, &engine_name, &props)?;
    self.get(RefKind::Tag, &engine_name)
}
```

## Assumptions Log

| # | Claim | Section | Risk if wrong |
|---|---|---|---|
| A1 | Size of the stored view at 1B files: 100-600 GB raw | D-1 | The view must be optional or smaller |
| A2 | The `sys/format` header read costs a pack table read on S3 | D-7 | The request count test needs other bounds |
| A3 | FUSE-T FSKit honors long TTL and keep cache | Pitfall 8 | No cache gain on macOS |
| A4 | The metadata store can hold symlinks, FIFOs and devices from a seed (the mount supports `symlink`; `InodeMeta` has `rdev`) | D-4 | More metadata work in Phase 49 |
| A5 | `tar` crate is the right cross-check tool | R-9 | Use GNU tar in Docker only |
| A6 | A commit object version 2 with an optional link is small work in `metadata::commit` and the collector walk | D-2 | A bigger format plan |
| A7 | A full writer open at 61 TiB takes about one hour (linear from the 1 TB doc figure) | D-9 | S3 may be acceptable |

## Open Questions

1. Do the owner answers of D-1 and D-2 let the view link join format 11, or does it need format 12? (D-03 of Phase 48 said one bump.)
2. Must OBJ-05 work with read-only S3 credentials now? (R-8 says no for this phase.)
3. Is `--name-from tar-sha256` wanted, or does the caller compute the name?

## Environment Availability

| Dependency | Required by | Available | Version | Fallback |
|---|---|---|---|---|
| Docker (OrbStack) | FUSE tests, GNU tar check, pool bench | yes | 29.8.2 | none needed |
| `bsdtar` (macOS) | cross-check of tar bytes | yes | 3.5.3 (libarchive 3.7.4) | GNU tar in Docker |
| S3 emulators (versitygw, rustfs) | one-GET test on a real server | through `storage-s3.yml` (`workflow_dispatch`) | - | the in-repo stub on every PR |

## Validation Architecture

| Property | Value |
|---|---|
| Framework | `cargo test` (Rust), Docker scripts in `scripts/docker-linux-test/` |
| Quick run | `cargo test -p slicefs-cli --test <new test>` |
| Full suite | `cargo test --workspace --no-fail-fast` |

| Req | Behavior | Type | Command | File |
|---|---|---|---|---|
| OBJ-04 | seed into a store with data makes a new tag; old refs read | integration | `cargo test -p slicefs-cli --test seed_existing_tests` | new |
| OBJ-04 | 1 and 8 workers give the same root id; RAM bound | integration | same file | new |
| OBJ-04 | seed renews its lease against a collector (ManualClock) | integration | `cargo test -p storage-engine --test seed_lease` or slicefs-cli | new |
| OBJ-05 | open of a fixed commit: 1 `snap/` GET, 0 pack table reads | integration (S3 stub) | `cargo test -p storage-s3 --test fixed_commit_requests` | new |
| OBJ-05 | same on versitygw and rustfs | emulator | `storage-s3.yml` dispatch | extend `emulator.rs` |
| OBJ-05 | long TTL and keep cache on a tag mount | FUSE in Docker | `scripts/docker-linux-test/run.sh` | new |
| OBJ-05 | no store lock: `gc` on the same host runs during the mount | integration | slicefs-cli | new |
| OBJ-06 | name at create; name at commit; same name twice | integration | `cargo test -p metadata --test names_tests` | extend |
| OBJ-07 | golden vectors of the canonical writer | unit | `cargo test -p slicefs --lib tar` | new |
| OBJ-07 | import keeps every byte (SHA-256 equal) | integration | slicefs-cli | new |
| OBJ-07 | two seeds of one directory give the same SHA-256 | integration | slicefs-cli | new |
| #531 | a snapshot tag never names a doomed pack | simulator | `cargo test -p storage-engine --features conformance` | extend `model.rs` |
| #524 | reads scale with workers | bench | `scripts/docker-linux-test/run.sh pool-bench` | existing |

Wave 0 gaps: a tar fixture set (GNU, bsdtar, pax global header, long names, trailing bytes); a helper that counts stub requests by key class.

## Security Domain

| ASVS category | Applies | Control |
|---|---|---|
| V5 Input validation | yes | tar scanner: checksum check; size fields octal or base-256 with overflow checks; pax header size limit (recommend 1 MiB); entry name limits of the metadata store |
| V12 Files and resources | yes | refuse absolute paths, `..`, hard links to unknown paths (D-5); seed never follows symlinks (D-4) |
| V4 Access control | yes | hold lease needs write access to `lease/` only (R-8) |
| V6 Cryptography | no new | SHA-256 from `sha2`; store hash as is |

| Threat | STRIDE | Mitigation |
|---|---|---|
| Path traversal in an imported tar | Tampering | refuse (D-5) |
| Huge pax record or entry count | Denial of service | size limits, streaming scan, bounded RAM |
| Symlink loop in a seed source | Denial of service | lstat, no follow |
| Wrong bytes from a damaged view object | Tampering | every object read is checked by its hash |

## Sources

- Code on `develop` 6bc6cba8: `seed.rs`, `roots.rs`, `mount.rs`, `filesystem.rs`, `names.rs`, `reader.rs`, `snapshot.rs`, `writer.rs`, `store.rs`, `fopen_flags.rs`, `file.rs`, stub `common/stub.rs`.
- `docs/design/store-format.md` (retention, layout), `storage-many-writers.md` (Costs, Where objects are found, Times, The mount and the lease), `storage-backends.md` (S3, The lifecycle rule), `refs.md`.
- Phase 48 CONTEXT, RESEARCH (headings and "Which commits get a metadata object"), SUMMARY 01-15, 17, 18; 44-02 SUMMARY.
- GitHub #281, #514, #515, #516, #524, #525, #531; PR #532.
- reproducible-builds.org/docs/archives/ (deterministic tar rules).

## Metadata

- Standard stack: HIGH (all in repo).
- Architecture: MEDIUM (design, not built).
- Tar byte rules: MEDIUM (proposal for the owner).
- Valid until: 2027-01-11, or until #532 merges (re-check line numbers).
