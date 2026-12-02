# Architecture Research

**Domain:** Deduplicating FUSE file system (Rust), milestone v2.5 "Storage backends": three candidate storage abstractions, one chosen by measurement, SliceFS moved onto it with the local file-system backend.
**Researched:** 2026-12-02
**Confidence:** HIGH for what the code does today (read directly). MEDIUM for the three designs (proposals that follow from the code; the trait sketches were compiled, nothing else is built or measured). LOW for S3 and MinIO behaviour that comes from web pages only (marked `[LOW]` or `[MEDIUM]`; tiers from `classify-confidence`: one web source is LOW, cross-checked is MEDIUM).

This file replaces the v2.4 version. Paths are relative to the repository root. Scope change from the owner (2026-12-02): **NVMe KV is postponed.** Each prototype runs on three backends: local FS, S3 (MinIO or similar) and the in-memory fault mock. Section "How a later KV backend would fit" says only how each design would take one. There is no KV or simulator phase.

## The short answer

1. The live seam today is `PackIo`, and it covers about half of the storage I/O. The other half is `std::fs` in `metadata` (write-log segments, the atomic switch of the head, mount lock), in `slicefs-cli` (FORMAT header, flock locks, `ctl/` spool, GC request files, size and free-space queries) and in the temp-file code (`extsort`, `rehash/map.rs`). The fault mock `MemIo` models only `PackIo`; the log and head have no in-process fault injection today. The crash tests of the log and head run as kill tests in Docker.
2. The three designs differ in **where the line between SliceFS and the backend is drawn**:
   - **A (file-ish)** draws it at the file: the store keeps its pack, index and log code, and the backend gives files.
   - **B (blob + ref + log)** draws it at three small contracts: immutable blobs, a compare-and-swap register for the head, and a log. The store keeps pack and index code.
   - **C (chunk KV)** draws it at the object: the backend owns placement, index and GC. Today's `ChunkStore` becomes one backend.
3. They stack. `C` over `B` over `A` is real: `ChunkStore` already runs over any `PackIo`, so "C on S3" is "the existing `ChunkStore` on a blob-backed file adapter". The prototypes must therefore be built so that the lower one is reusable; the scoring then asks which layer SliceFS should call, not which is "right".
4. Hypothesis to test (not a decision): **B wins.** A leaks S3 (no append, no positional write, fsync is a PUT) through `AppendFile` and, to publish a head, has to invent B's root/log split anyway. C moves GC, index and compaction behind the trait, so every backend re-implements the hardest 4,000 lines of `chunk-store`, and the GC-versus-dedup-hit race (`docs/research/nvme2.md`) has to be solved in the trait. B keeps the proven pack format and index, gives S3 a clean crash model (immutable blobs, one CAS, an epoch) and makes the local backend nearly mechanical. The prototypes must be able to prove this wrong.
5. Four things the owner must decide, because they set the crash-semantics score (details in "Owner decisions"): the meaning of `fsync` on S3, whether the write log is part of the store, the head record shape (registry inside or beside it), and whether the S3 backend ships or stays lab code.

## What is touched today: the full storage map

Every place that touches storage, with where it goes. "Moves" = goes behind the chosen abstraction. "Local" = stays on the local disk whatever the backend (host-scoped by nature).

### `crates/chunk-store`

| File | Storage use today | Fate |
|---|---|---|
| `src/pack_io.rs` | `PackIo` (23 methods), `PackFile`, `PackRead`, `PackSync`, `PackWrite`, `SyncWait`, `Kind {Pack, Idx, Run, Manifest, Trust}`, `FileIo` (pread/pwrite, F_FULLFSYNC, punch hole, mmap `RunMap`, write-tmp-sync-rename-syncdir) | Moves. Becomes the local backend (all designs). `SyncWait` moves up to a neutral module: `metadata::wal` imports it from here. |
| `src/mem.rs` | `MemIo`: dirty and durable bytes, `crash()`, fault knobs for read/sync/durable write/remove/punch/space, hold knobs for race tests, read counters. 21+ tests use it by name (`index_tests` 56 uses, `index_crash_tests` 25, `retry_tests` 21, `gc_fault_tests` 16, ...). | Moves. Must grow into a shared fault world (see "Fault mock"). Its knobs are the specification of what the new mock must keep. |
| `src/retry.rs` | `RetryingIo`: copy of unsynced writes, background sync, re-write after a failed fsync (Linux marks pages clean) | Becomes a local-backend policy. It is only right for backends with Linux fsync semantics; S3 has no such failure mode and needs its own retry (idempotent PUT, backoff). |
| `src/lib.rs` (4,380 lines) | `ChunkStore`: `open_with` (also `remove_dir_all` of `gc_tmp_dir` and `idx_tmp_dir`: raw `std::fs`), `load` (list packs, scan the newest, cut a torn tail with `set_len`, write missing `.idx`), `create_pack`/`install_pack`/`publish`/`append_locked` (positional writes through `writer()` with the store lock released, LOCK-01), `sync` (sync handle, `sync_soon`), GC (`gc_begin`..`gc_finish_*`, `gc_punch`, compaction into the active pack, `can_punch`), `.idx` and trust floor reads, `gc_temp_space_check` (free space), `Options::gc_free_space` callback | Pack calls move behind the trait. The two `remove_dir_all` calls and `gc_tmp`/`idx-tmp` stay Local. |
| `src/index.rs`, `src/run.rs` | Index runs and MANIFEST through `PackIo` (`create_run`, `open_run`, `map_run`, `list_runs`, `write_durable(Manifest)`, `remove`, `sync_dir`) | Move in A. In B and C-on-B, runs and MANIFEST are **derived data** (the index can be rebuilt: `Index::rebuild`), so they can stay a Local cache of a remote store. This is the biggest simplification for S3 (see Pattern 3). |
| `src/locality.rs` | trust floor `Kind::Trust` through `read`/`write_durable`; `.idx` reads in windows (`read_part`, `file_len`) | Trust floor: derived, Local in B. `.idx`: moves (remote blob in B). |
| `src/extsort.rs` | `std::fs` temp runs for the GC mark sort and `.idx` sort | Local always (scratch). |
| `src/mark.rs`, `phv.rs`, `bloom.rs`, `hash.rs`, `file.rs`, `sync.rs`, `lock_stats.rs` | RAM only (`sync.rs` holds the rank-checked locks) | Untouched. |

### `crates/metadata`

| File | Storage use today | Fate |
|---|---|---|
| `src/wal/mod.rs`, `per_op.rs`, `flush_on_fsync.rs`, `periodic.rs`, `buffered.rs`, `no_wal.rs` | `WalStrategy` over segment files: `std::fs::File::open(dir).sync_all()` at 7 places, `remove_segments_before`, `cut`/`install_root`/`rotate`, `write_root_segment`, `WalCut`, `SyncWait` waits | Moves. In B/C the `WalStrategy` trait stays (it is the SliceFS policy layer); its segment I/O goes to `LogStore`. |
| `src/segment/writer.rs` | `SegmentWriter`: `OpenOptions`, `write_at`, `sync`, `begin_sync`/`end_sync` (sync from another thread), write-behind (#170) | Moves (A: `AppendFile`; B/C: `LogAppender`). |
| `src/segment/reader.rs`, `mod.rs` | `SegmentReader` (`File`), `scan_store` (`read_dir`, size check, replay in two passes), `RecordType`, `RootState` (owner, commit, root, registry checkpoint up to 32 MiB) | Moves. Record framing and CRC stay in SliceFS code (backend sees bytes). |
| `src/segment/switch.rs` | `write_switch_segment`: tmp file, sync, rename, sync dir, delete older, sync dir. This is the **atomic publish of the head**. | Moves. A: `put_durable(if_absent)`. B/C: `RefStore::cas`. |
| `src/mount_lock.rs` | `mount.lock` created at mount, existence means dirty mount | Local (it describes the write log of this host). |
| `src/gc/mod.rs` | tests read `gc-tmp` and `packs/`; production GC calls `ChunkStore` | Untouched except test helpers. |
| `src/rehash/map.rs` | `File`, `OpenOptions`, rename of the old-to-new map in `rehash-tmp` | Local (scratch). |
| `src/store_io.rs` | `NodeRead`/`NodeWrite` over `ChunkStore` | Untouched in A and B. In C it changes the type behind `Arc<ChunkStore>` (see C). |
| `src/store.rs`, `registry.rs`, `commit.rs` | Call segments and `ChunkStore`; `store.rs` tests use `MemIo` | Touched by the head and log API change (B/C) only. |

### `crates/slicefs-cli`

| File | Storage use today | Fate |
|---|---|---|
| `src/content.rs` | `storage(store)`: composes `RetryingIo(FileIo(store/packs))`. It is **the one integration point** for the stack. Also `GC_TMP_DIR`, `IDX_TMP_DIR`, `REHASH_TMP_DIR`, `remove_rehash_tmp`, `open_with_hasher`, `open_read_only`. | Changes: builds the chosen `Backend` (local) here. |
| `src/header.rs` | `FORMAT` file: temp file, sync, hard link (never replaces a racing create), rename, dir sync; `Flock` store lock (`flock`, with a retry window); `store_lock_held` | FORMAT is store identity and must be readable from any host: moves (A: `Ns::Header`; B/C: `RefStore` key `format`, create-if-absent). The flock lock stays Local. |
| `src/roots.rs` | `roots/<id>.lock` flock per root; fsync of the segments dir (line ~397) | Lock Local; dir sync moves. |
| `src/ctl.rs` | `ctl/` request spool: write `.req.tmp`, rename to `.req`, claim by rename to `.running`, `.res.tmp`, `.res.bin` | Local always: a client and the daemon on the same host (a rename is the claim). A remote backend would need a real control channel (#87); out of scope. |
| `src/online_gc.rs` | `gc.request`, `gc.running`, `gc.result`, `gc.active` heartbeat (mtime) | Local always (a second spool beside `ctl/`). |
| `src/gc.rs`, `stats.rs`, `scrub.rs`, `unmount.rs` | `mount.lock` checks; recursive size walk (`read_dir`, `symlink_metadata`) | Lock Local. Size walk moves to a `usage()` query of the backend (S3: sum of listed sizes). |
| `src/gc_pacing.rs`, `filesystem.rs` (statfs) | `statvfs` on the store path for free ratio and statfs | Move behind `capacity() -> Option<(avail, total)>`; S3 reports `None` and pacing uses a configured quota. Staging space stays Local. |
| `src/seed.rs` | creates `segments/`; reads the **source tree** with `std::fs` | Source tree reads stay (user data, not store). Store creation moves. |
| `src/mount.rs` | `segments/` paths, `scan_store`, `state.head` | Moves with the head/log API. |
| `tests/*` (about 45 files), `metadata/tests/*` (about 12) | Use `std::fs` to damage, count or inspect `packs/` and `segments/` files | Constraint: the **local backend keeps today's byte layout** (`packs/NNNN.pack`, `index/`, `segments/`), so these tests stay valid. Where a test needs damage on a remote backend, add `Backend::damage` to the test kit, not new `std::fs` use. |
| `examples/crash_load/*` | Docker kill tests with a ref actor | Stay as the end-to-end crash gate (local backend). |

### Dead or out of the way

`crates/slicefs-traits` (`BlockStore`, `DedupIndex`, `Chunker`): dead v1 traits; `ObjectKey` and `MetaError` stay. `crates/cas-local` (`DiskBlockStore`): unused. Delete both at integration (the word "pluggable storage backend" in PROJECT.md then points at the real seam). `benchmarks/chunk-bench`, `index-bench`, `prolly-bench` use `std::fs` and `PackIo` directly: baseline tools, adapt only if they break.

## Three designs

All three: sync API (fuser is thread-per-request; an async S3 client stays inside the S3 backend with a private runtime), object-safe (`Arc<dyn ...>`; the sketches were compiled with `cargo check` and used as `dyn`), no whole pack as `&[u8]` or `Vec<u8>` (streamed `Parts`, ranged reads, paged listing), one error type with kinds.

### Shared types (every design)

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind { NotFound, AlreadyExists, CasConflict, Unsupported, NoSpace,
                     Transient, Corrupt, TimedOut, Ambiguous, Io }
pub struct StoreError { pub kind: ErrorKind, pub op: &'static str,
                        pub source: Option<Box<dyn std::error::Error + Send + Sync>> }
pub type Result<T> = std::result::Result<T, StoreError>;
impl From<StoreError> for std::io::Error { /* kind mapping; keeps ChunkStore's Error::Io path */ }

#[derive(Clone, Copy, Default)]
pub struct Caps { pub punch: bool, pub map: bool, pub append: bool, pub cas: bool,
                  pub atomic_replace: bool, pub range_read: bool,
                  pub strong_list: bool, pub local_durable: bool }

/// Streamed pieces of a file (today `DurableParts`); a retry calls it again.
pub type Parts<'a> = dyn Fn(&mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> + 'a;
pub struct Page<T> { pub items: Vec<T>, pub next: Option<Vec<u8>> }   // paged list, never a full Vec
/// Wait of a background sync (today `pack_io::SyncWait`).
pub trait Wait: Send + Sync { fn is_done(&self) -> bool; fn wait_timeout(&self, d: Duration) -> bool; }
```

Two kinds are new and matter: `Ambiguous` (a PUT or CAS that timed out: the outcome is unknown, the caller must re-read before it retries; a local disk never returns it) and `CasConflict`. `Caps` replaces the one `can_punch()`; GC already degrades without punch (it keeps dead records in the index and compacts), and a missing `map` already falls back to `read_at`.

### Design A: low-level file-ish (keep and extend `PackIo`)

**Idea.** Keep `PackIo`'s shape, widen it from "pack directory" to "named files in a few namespaces", and put the write-log segments, the head switch and the FORMAT header on the same trait. A backend emulates files. `ChunkStore`, `Index`, `WalStrategy` stay almost as they are.

```rust
pub enum Ns { Pack, Idx, Run, Manifest, Trust, Segment, Header, Spool }
pub struct FileKey { pub ns: Ns, pub num: u64 }

pub trait FileRead: Send + Sync  { fn read_at(&self, buf: &mut [u8], off: u64) -> Result<()>; }
pub trait FileSync: Send + Sync  { fn sync(&self) -> Result<()>; }               // today PackSync
pub trait FileWrite: Send + Sync { fn write_at(&self, d: &[u8], off: u64) -> Result<()>; } // today PackWrite

pub trait AppendFile: FileRead {                                                  // today PackFile
    fn write_at(&mut self, d: &[u8], off: u64) -> Result<()>;
    fn set_len(&mut self, len: u64) -> Result<()>;
    fn sync(&mut self) -> Result<()>;
    fn sync_handle(&self) -> Option<Arc<dyn FileSync>> { None }
    fn writer(&self) -> Option<Arc<dyn FileWrite>> { None }
    fn sync_soon(&mut self) -> Option<Arc<dyn Wait>> { None }
    fn write_wait(&self, len: usize) -> Option<Arc<dyn Wait>> { None }
    fn seal(&mut self) -> Result<()> { Ok(()) }       // new: S3 publishes here
}

pub trait FileStore: Send + Sync {                                                // today PackIo
    fn caps(&self) -> Caps;
    fn prepare(&self, read_only: bool) -> Result<bool>;
    fn list(&self, ns: Ns, after: Option<u64>, limit: usize) -> Result<Page<u64>>;
    fn len(&self, k: FileKey) -> Result<u64>;
    fn read_part(&self, k: FileKey, off: u64, len: usize) -> Result<Vec<u8>>;
    fn open_read(&self, k: FileKey) -> Result<Arc<dyn FileRead>>;
    fn open_map(&self, k: FileKey) -> Result<Option<Arc<dyn AsRef<[u8]> + Send + Sync>>>;
    fn create(&self, k: FileKey) -> Result<Box<dyn AppendFile>>;                   // must not exist
    fn open_rw(&self, k: FileKey) -> Result<Box<dyn AppendFile>>;
    fn put_durable(&self, k: FileKey, if_absent: bool, parts: &Parts<'_>) -> Result<()>;
    fn remove(&self, k: FileKey) -> Result<()>;
    fn sync_dir(&self) -> Result<()>;
    fn punch(&self, k: FileKey, ranges: &[(u64, u64)]) -> Result<()>;
    fn space(&self) -> Option<(u64, u64)>;
}
```

**Durability and atomic publish.** `sync()` on an `AppendFile` makes all writes durable; `put_durable` replaces atomically (or creates if absent). The head is "the newest `Segment` file": `write_switch_segment` becomes `put_durable(Segment N+1, if_absent = true)` then `remove` of older ones. Note that `if_absent` is a compare-and-swap by name: it is the only CAS in A.

**Map of today's modules.** `pack_io.rs` becomes `FileStore` plus `FileIo` (rename of types, `Ns` replaces `Kind`); `mem.rs` and `retry.rs` follow by type rename; `index.rs`, `run.rs`, `locality.rs`, `lib.rs` change only type names and `io::Result` to `Result`. `SegmentWriter`/`SegmentReader`/`switch.rs`/`wal/*` swap `std::fs` for `FileStore` calls (about 25 call sites; all `File::open(dir).sync_all()` become `sync_dir`). `header.rs` FORMAT uses `put_durable(Header, if_absent)`.

**Local backend.** `FileIo` plus segment and header namespaces over the same directories (`packs/`, `index/`, `segments/`, `FORMAT`). Layout byte-identical.

**Always local.** gc-tmp, idx-tmp, rehash-tmp, extsort (a `scratch_dir()` outside the trait), flock locks, `mount.lock`, `ctl/`, `gc.*` spool.

**Write log and root log.** Unchanged: one ordered segment sequence where `RootUpdate` is the cut. This is A's strength (zero change to crash semantics on local) and its S3 problem: on S3 `fsync` of a segment file must be a PUT (A has no "this file is host-durable only" tier), or the `Segment` namespace is routed to the local disk, in which case the head is local and the S3 store is not self-contained. The fix is to split `Segment` into `Root` (remote, `if_absent` create) and `Log` (local): that is B's split by another name.

**Online GC.** Unchanged code: `can_punch` becomes `caps().punch`; sweep `remove`; compaction copies into the active pack. S3: no punch, so GC compacts (PUT and GET volume), `remove` of a pack that a reader still has open is a NotFound mid-read (the reader must re-resolve through the index: a new retry path).

**Crash tests and fault mock.** `MemIo` extends to all namespaces: `crash()` keeps durable bytes of every file, so the log and head get in-process fault injection (a new gain). Every existing `MemIo` test keeps working after a rename.

**Estimated impact.** Touched: about 2,500 lines (types in `chunk-store`, 25 call sites in `wal/` and `segment/`, `header.rs`). New: S3 file emulation about 800 lines (staging file, parts upload, ranged read, `seal`), `MemIo` namespaces about 300. Lowest risk for local, no test rewrite.

**Risks.** (1) S3 emulation leaks: positional out-of-order `writer()` writes need a local staging file and a contiguous-prefix rule for `sync`; one PUT per `sync` makes a pack many `part` objects (listed and merged at seal), and `fsync` of the log becomes a PUT unless routed. (2) `open_rw` + `set_len` on a half-written newest pack (torn-tail cut in `load`) has no S3 meaning. (3) The trait stays 23+ methods wide; every backend implements runs and `map_run`. (4) It does not really abstract: it renames the POSIX file model.

### Design B: object/blob store + ref store + log store

**Idea.** Three small contracts that match what S3, a KV and a disk can all do well: put-once immutable blobs with ranged reads and prefix listing; a tiny register with compare-and-swap for the head, FORMAT and registry; an ordered, generation-based log for the write log. Packs are sealed blobs. The active pack and all scratch live in a local **staging** area.

```rust
pub struct BlobName(pub String);                 // "pack/0000000000000007", "idx/..."
pub trait BlobSource { fn len(&self) -> u64; fn read_into(&mut self, off: u64, buf: &mut [u8]) -> Result<()>; }
pub trait BlobRead: Send + Sync { fn len(&self) -> u64; fn read_at(&self, buf: &mut [u8], off: u64) -> Result<()>; }

pub trait BlobStore: Send + Sync {
    fn caps(&self) -> Caps;
    fn put(&self, n: &BlobName, src: &mut dyn BlobSource) -> Result<()>;      // put-once, atomic; AlreadyExists
    fn put_parts(&self, n: &BlobName, parts: &Parts<'_>) -> Result<()>;
    fn open(&self, n: &BlobName) -> Result<Arc<dyn BlobRead>>;                 // ranged reads
    fn exists(&self, n: &BlobName) -> Result<bool>;
    fn list(&self, prefix: &str, token: Option<Vec<u8>>, limit: usize) -> Result<Page<(BlobName, u64)>>;
    fn delete(&self, n: &BlobName) -> Result<()>;
    fn punch(&self, n: &BlobName, r: &[(u64, u64)]) -> Result<()> { /* Unsupported */ }
}

pub struct Version(pub Vec<u8>);                 // ETag, generation or counter
pub trait RefStore: Send + Sync {
    fn caps(&self) -> Caps;
    fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Version)>>;
    fn cas(&self, key: &str, expected: Option<&Version>, new: &[u8]) -> Result<Version>; // CasConflict | Ambiguous
    fn delete(&self, key: &str, expected: &Version) -> Result<()>;
    fn list(&self, prefix: &str) -> Result<Vec<String>>;
}

pub struct Gen(pub u64);  pub struct Lsn(pub u64);
pub trait LogAppender: Send + Sync {
    fn append(&self, rec: &[u8]) -> Result<Lsn>;            // queue, no I/O (LOCK-04)
    fn write_out(&self, upto: Lsn) -> Result<()>;
    fn sync(&self) -> Result<()>;
    fn begin_sync(&self) -> Option<Arc<dyn Wait>>;          // sync from another thread (#108, #170)
}
pub trait LogStore: Send + Sync {
    fn caps(&self) -> Caps;
    fn open_gen(&self, g: Gen) -> Result<Arc<dyn LogAppender>>;
    fn gens(&self) -> Result<Vec<Gen>>;
    fn read_gen(&self, g: Gen, from: u64, f: &mut dyn FnMut(Lsn, &[u8]) -> Result<bool>) -> Result<()>;
    fn drop_before(&self, g: Gen) -> Result<()>;
}
pub trait Local: Send + Sync {                           // staging, scratch, locks: always the local disk
    fn scratch_dir(&self) -> &Path;
    fn try_lock(&self, name: &str, shared: bool) -> Result<Option<Box<dyn Send>>>;
    fn space(&self) -> Option<(u64, u64)>;
}
pub struct Backend { pub blobs: Arc<dyn BlobStore>, pub refs: Arc<dyn RefStore>,
                     pub log: Arc<dyn LogStore>, pub local: Arc<dyn Local> }
```

**Durability and atomic publish.** A blob is atomic (a failed `put` leaves nothing) and immutable. The head is one `RefStore::cas("head", expected, bytes)`. The commit order is the same as today: every object durable, then publish.

```
commit:  cut log -> gen N+1            (records after the cut are not in the root; replay them)
         seal active pack -> put blob  (S3: PUT; local: write_durable)
         put .idx blob
         refs.cas("head", v, HeadRecord{ owner, commit, root, registry, log_gen: N+1 })
         log.drop_before(Gen(N+1))
recover: head = refs.get("head"); replay log gens >= head.log_gen
```

`log_gen` is the **epoch rule**. Today the root and the log are one ordered file and `RootUpdate` is the cut; splitting them (needed on any backend where the head lives apart from the log) makes a crash between the CAS and the log drop safe only because replay starts at `head.log_gen`. It replaces the `Cut`/`install_root` "root id between" scheme of #108 with a simpler rule, and it is the part of B that needs the most crash testing. After an `Ambiguous` CAS the committer re-reads `head` and compares `log_gen`.

**Map of today's modules.**
- `PackIo` splits. Sealed `Pack` and `Idx` go to `BlobStore`. The active pack is a `StagingPack` (a local file, today's `FilePack`) until `seal`, then it is `put` and reads switch to the blob. `Run`, `Manifest`, `Trust` stay Local (derived; `Index::rebuild` exists). `map_run` stays a local-file feature.
- `ChunkStore`: `create_pack`/`install_pack`/`publish`/`append_locked` keep their positional-write logic on the staging file; a new `seal` step in the pack rotation and in `sync` (see "S3 durability"); `load` lists blobs, replays only the newest unsealed staging pack; `gc_punch` is skipped when `!caps.punch`.
- `wal/*`, `segment/*`: `WalStrategy` stays; the segment writer becomes a `LogAppender`; `write_switch_segment` becomes the CAS; `RefPut`/`RefDel` records become either log records (host-durable) or a CAS of `head` (store-durable; the registry checkpoint, up to 32 MiB, rides in `head`, or only its content key does: owner decision).
- `header.rs` FORMAT becomes `refs.cas("format", None, ...)`; the hard-link no-replace create becomes "create if absent".

**Local backend.** `BlobStore`: files under `packs/` written with temp, sync, rename, dir sync (`put` is `write_durable` with `if_absent`); `RefStore`: files with the same atomic replace (the version is a counter or content hash, compare under the store flock); `LogStore`: today's segment files, one directory per generation. Layout stays byte-compatible except that the head moves out of the segments (`head` file). This is a format change; the project allows it (no store backward compatibility), and `FORMAT` gets a new `incompat` flag.

**Always local.** staging pack, scratch dirs, flock locks, `mount.lock`, `ctl/`, `gc.*` spool, index runs and MANIFEST, trust floor.

**Write log and root log.** The `Op` log is a `LogStore`; on S3 it stays on the local disk (decision D2), so `fsync` is host-durable. The root log disappears: roots are `head` versions (the commit objects already form the history, with weak parents).

**Online GC.** Mark is unchanged (RAM and extsort). Sweep: delete blobs whose records are all dead. Compaction: copy live records into the active (staging) pack, seal, then delete the old blob; today's rule already compacts small packs, which suits S3's "one small pack per commit". Punch only if `caps.punch`. Pack deletion races with readers on S3: a reader that gets `NotFound` re-resolves the object in the index.

**Crash tests and fault mock.** One `FaultWorld` holds the blob, ref, log and local stores, so `crash()` drops non-durable state of all four at once (the root-after-objects order is testable in-process). `commit_crash_tests` and `node_crash_tests` change (the head is no longer in the log); the Docker kill tests stay.

**Estimated impact.** Touched: about 4,500 lines (`chunk-store` pack paths about 60 call sites in `lib.rs` and `index.rs`, all of `wal/`, `segment/`, `header.rs`, crash tests). New: local blob/ref/log about 900, S3 about 1,200, `StagingPack` and seal logic about 500, mem world about 600. Highest local impact of the three, but each part is a small, separately testable contract.

**Risks.** (1) The epoch rule is a new correctness argument. (2) One small pack per commit on S3 (many PUTs, GC compaction needed); a commit costs at least two requests (pack PUT and head CAS). (3) Index as derived local data means a cold open of a remote store rebuilds the index from `.idx` blobs. (4) `RefStore::cas` on S3 needs conditional PUT (see S3 notes), a gap on stores without it.

### Design C: chunk-level KV (backend owns placement)

**Idea.** The trait speaks `ObjectId`: put, get, contains, scan, plus a durability barrier and a GC protocol. Packs, index, compaction and punch become implementation detail of one backend (the existing `ChunkStore` is the "local pack" backend). Root and log use the same `RefStore` and `LogStore` as B.

```rust
pub struct Barrier(pub u64);
pub enum Put { New, Dup }
pub trait LiveSet: Send + Sync { fn is_live(&self, id: &ObjectId) -> bool; }
pub trait ChunkBackend: Send + Sync {
    fn caps(&self) -> Caps;
    fn put(&self, id: &ObjectId, stored: &[u8], raw_len: u32) -> Result<Put>;   // stored = zstd or raw record body
    fn get(&self, id: &ObjectId) -> Result<Option<Vec<u8>>>;
    fn contains(&self, id: &ObjectId) -> Result<bool>;
    fn barrier(&self) -> Barrier;                                  // everything put before is durable after sync(b)
    fn sync(&self, b: Barrier) -> Result<()>;
    fn scan(&self, after: Option<ObjectId>, limit: usize) -> Result<Page<(ObjectId, u32)>>;
    fn gc_begin(&self) -> Result<Epoch>;                           // dedup hit or read after this pins the object
    fn gc_finish(&self, e: Epoch, live: &dyn LiveSet) -> Result<GcStats>;
    fn close(&self) -> Result<()>;
}
pub struct Backend { pub chunks: Arc<dyn ChunkBackend>, pub refs: Arc<dyn RefStore>,
                     pub log: Arc<dyn LogStore>, pub local: Arc<dyn Local> }
```

**Durability and atomic publish.** `barrier`/`sync` replace `ChunkStore::sync`; the head is the same CAS and epoch as B. Per-key atomicity is all the backend must give; no multi-key atomicity is needed because the head CAS is separate.

**Map of today's modules.** `ChunkStore` stays and implements `ChunkBackend` (as `LocalPackBackend`) over a `PackIo` (A or B-adapter below). `metadata::store_io` (`StoreIo`, `NodeReader`, `NodeWriter`, `get_value`, `put_value`) and `chunk_store::file::{FileReader, FileWriter}` take `&dyn ChunkBackend` instead of `&ChunkStore`. The trouble: `ChunkStore` has about 25 public methods outside put/get/contains that other crates call: `gc_begin`..`gc_finish_exact_paced`, `exact_mark`, `live_vector`, `gc_sorter`, `gc_sort_chunk_records`, `gc_temp_space_check`, `locality_stats`, `index_info`, `index_run_entries`, `merge_index_*`, `request_index_rebuild`, `stats`, `profile`, `hasher`. They either go into the trait (and every backend implements them) or into a `Maintenance` sub-trait that only the pack backend has (and `scrub`, `stats`, `rehash` cannot run on other backends). The GC mark (`metadata::gc`) must hand a `LiveSet` over the boundary: the exact mark (`ExactMark`, sorted file) and the `LiveVector` are chunk-store types today.

**Local backend.** `ChunkStore` unchanged.

**Always local / write log / online GC.** As B for log, root, scratch, locks. Online GC is entirely the backend's: `gc_begin` returns a touched-set epoch, `gc_finish` sweeps. This puts the GC-versus-dedup-hit race (an object put or read after `begin` must survive) **in the contract**, not in the backend alone; the existing "touched set" implementation of `ChunkStore` is the reference.

**Crash tests and fault mock.** The backend's own faults are internal: for the local backend the existing `MemIo` tests stay as they are (they test `ChunkStore` over `PackIo`). A chunk-level mock is a new `MemChunkBackend` with `crash()`.

**Estimated impact.** Touched: about 1,500 lines for local (extract trait, retype `StoreIo` and callers). Small now, large later: each new backend re-implements placement, index, dedup lookup, scan and sweep. Unless the S3 backend reuses `ChunkStore` (C over B, below), it is a second chunk store.

**Risks.** (1) The GC-versus-dedup-hit race and the sweep protocol are in the trait; a KV backend that cannot enumerate cheaply cannot do `scan`. (2) Leaky: dedup, compression and the 33-byte `ObjectId` are SliceFS concepts, so the "backend" is half the application. (3) The index (`Index`, runs, bloom) is invisible to the trait yet is the dominant RAM and I/O cost: the bench cannot compare backends fairly unless the index is counted. (4) `scrub`, `rehash`, `stats` need backend-specific access.

### Layering: higher on lower

```
 C  ChunkBackend      <-- ChunkStore over a PackIo (today) = "C on A" ; = "C on B" with the adapter below
 A  FileStore         <-- FilesOverBlobs: parts per sync, sealed by a manifest blob   ("A on B")
 B  BlobStore+Ref+Log <-- local: write-tmp-sync-rename = blob; flock+file = ref; segment dir = log   ("B on A")
```

- **A on B (`FilesOverBlobs`)**: a pack file is a staging file plus remote `part` blobs: each `sync()` PUTs the bytes since the last sync as `pack/N.part-K`; `seal()` writes a `pack/N` manifest (or composes with multipart copy); `read_at` maps offsets to parts. The log namespace is routed to `Local`. This is how the existing `ChunkStore` runs on S3 with no change in it, and it is the cheapest way to get an S3 number for A and C. The sketch compiles (`FilesOverBlobs: FileStore`).
- **B on A (`BlobsOverFiles`)**: `put` = `put_durable(if_absent)`; `list` = paged `list`; the ref store = a `Header`/`Segment` file with `put_durable`; this is why a local B is trivial.
- **C on B**: `ChunkBackend` = `ChunkStore` + `PackIo`-shaped adapter over `BlobStore`/`StagingPack`; no new placement or GC code.
- **C on A**: today.
- **B on C**: not sensible (a blob store from content-addressed chunks needs an object that is not content addressed).

Consequence for the roadmap: the three prototypes do not have to be three full vertical stacks. Build `FilesOverBlobs` once as the shared S3 path for A and for C-on-A, and give B its own cheaper path. That is the lever that makes a three-way comparison affordable.

### Summary table

| | A file-ish | B blob + ref + log | C chunk KV |
|---|---|---|---|
| Trait width | about 25 methods in one trait | 4 traits, about 6 methods each | 1 trait of 9 plus `Maintenance` |
| Head publish | `put_durable(if_absent)` on a name | `RefStore::cas` + epoch rule | same as B |
| Write log | one ordered segment sequence | `LogStore` generations | same as B |
| Where S3 leaks | positional write, append, fsync = PUT | active pack needs staging; commit = seal + CAS | backend re-implements index and GC |
| Local impact | lowest (rename) | highest (head leaves the log) | low now, high per backend |
| New crash argument | none | epoch rule | GC pin protocol in the trait |
| What the index is | files (Run, Manifest) | derived local cache | hidden in the backend |
| Fits a later KV | blocks as values (16-byte keys fit) | blob = value chain; CAS = one key | id = key (33-byte `ObjectId` does not fit 16 bytes) |

## Durability per design and backend

The crash-semantics score depends on three facts for each cell. The S3 columns depend on the owner decision D1 and D2 below (shown: the recommended choice).

| Design | Backend | `fsync` returns: durable where | `commit` returns: durable where | Where the `Op` log lives |
|---|---|---|---|---|
| A | local | segment file synced (disk) | pack synced, then new root segment renamed and dir synced | segments (disk) |
| A | S3 | with the log routed to `Local`: local disk only. Unrouted: one PUT per fsync | pack parts PUT, then a root file created with `if_absent`; head remote | local segments (host-durable) |
| A | mem | `MemIo` durable bytes of the segment | durable bytes of pack and root segment | mem segment |
| B | local | `LogAppender::sync`: segment synced | pack blob and `.idx` durable, `head` CAS durable | `LogStore` (disk), one dir per generation |
| B | S3 | local log only (host-durable) | seal PUT of the pack and `.idx`, then CAS of `head`: store-durable, self-contained | local `LogStore` |
| B | mem | world log durable | world blobs and head durable | mem log |
| C | local | as B local | `barrier`+`sync` of the pack backend, then `head` CAS | local `LogStore` |
| C | S3 (C on B) | local log only | as B S3 | local `LogStore` |
| C | mem | as B mem | as B mem | mem log |

What "host-durable" costs: after losing the host disk, a store on S3 rolls back to the last commit (30 s by default, `commit_timer`), losing everything fsynced since. A crash of the daemon or a power loss loses nothing that was fsynced (the local log is synced and replayed). The alternative (a commit on every fsync) makes an fsync a seal PUT plus a CAS (tens of ms on S3), and one small pack per fsync.

## Owner decisions (set the crash-semantics score; ask before the ADR)

| # | Decision | Recommendation | Why it matters |
|---|---|---|---|
| D1 | What `fsync` promises on S3: host-durable (local log) or store-durable (commit per fsync) | Host-durable by default; document it; an option for store-durable | Decides whether S3 is usable for interactive work; it is the largest term in the crash score for every design. |
| D2 | Is the write log part of the store, or a per-host journal? | Per-host journal (`LogStore` is always local in v2.5) | A remote log makes every op a PUT. Several mounts (#92) later need a lease and fencing. |
| D3 | Head record: registry checkpoint inside `head` (today, up to 32 MiB per ref change) or a content key that points to it | Content key (checkpoint becomes an object) if the scoring shows a ref change costing more than one request; else keep today's shape | Ref changes are synced before return today; on S3 each is one CAS of the whole record. |
| D4 | Does the S3 backend ship in the product, or stay lab code as a measured prototype? | Stay lab code for v2.5 (archived as a tag if it loses); the product gets the local backend only | The milestone goal says "with the local FS backend"; shipping S3 adds a support surface. The abstraction must still carry it. |
| D5 | Local layout: keep byte-identical (A, C) or accept a head move (B) | Accept, with an `incompat` flag | No store backward compatibility is required; B's head move is a format change by design. |

## Prototype harness

### Where it lives

A **separate, excluded workspace** `labs/storage-lab/` with its own `Cargo.toml` and `target/` (as `vendor/fuser` is excluded in the root `Cargo.toml`), not in the root workspace members. Reasons: prototype code never counts toward the 95.00% workspace coverage floor; it does not grow the shared `target/`; the S3 SDK and a runtime do not enter the product's `Cargo.lock` (the lab depends on `chunk-store`/`metadata` by path). Layout:

```
labs/storage-lab/
  Cargo.toml                 # [workspace], excluded from the root workspace
  lab-core/                  # shared types: StoreError, Caps, Parts, Page; Session/Candidate/World facade
  lab-world/                 # FaultWorld: mem blob + ref + log + local stores, one crash(), op counters
  lab-conformance/           # the shared suite (below), generic over Candidate
  lab-a/  lab-b/  lab-c/     # one crate each: traits, local backend, S3 backend, mem backend, facade impl
  lab-s3/                    # S3 client wrapper shared by the three (MinIO), sync API, retry, counters
  lab-bench/                 # bench driver: workloads x candidates x backends -> JSON + table
  scripts/                   # docker compose for MinIO; runs inside OrbStack
```

Prototypes live on three branches in three git worktrees (parallel agents get their own worktree). The losers are archived as tags, as the dedup-index branch was; the winning traits are rewritten into product crates at integration (do not promote lab code).

### One facade, three traits

Three different trait sets cannot share a suite at trait level. A thin **facade** that each prototype implements (about 300 lines each) states what SliceFS needs from storage:

```rust
pub trait Session: Send {
    fn put(&mut self, bytes: &[u8]) -> Result<ObjectId>;
    fn get(&self, id: &ObjectId) -> Result<Option<Vec<u8>>>;
    fn log_append(&mut self, rec: &[u8]) -> Result<()>;
    fn fsync(&mut self) -> Result<()>;                         // log durable per the candidate's stated semantics
    fn commit(&mut self, head: &HeadRecord) -> Result<()>;     // objects durable, then head published
    fn head(&self) -> Result<Option<HeadRecord>>;
    fn replay(&self, f: &mut dyn FnMut(&[u8])) -> Result<()>;
    fn gc(&mut self, live: &dyn LiveSet) -> Result<GcStats>;
    fn close(self: Box<Self>) -> Result<()>;
}
pub trait Candidate: Send + Sync { fn name(&self) -> &'static str; fn open(&self, world: &dyn World) -> Result<Box<dyn Session>>; }
pub trait World: Send + Sync { fn crash(&self); fn fail_next(&self, op: &'static str, kind: ErrorKind); fn counts(&self) -> Vec<(&'static str, u64)>; }
```

The facade is the **comparison surface** only. It must not become the product trait (a reviewer who sees it win would carry a bad abstraction). Each prototype also ships its own per-trait tests (A: `AppendFile` contract; B: blob put-once and CAS; C: GC pin protocol).

### Conformance suite (written before the prototypes)

Properties, each run on every Candidate x backend (local, MinIO, mem world):

1. Round trip and dedup: put twice, get both; `Put::Dup` (C) or one object (A, B).
2. **Root after objects**: `crash()` at every injectable point between `put` and `commit` leaves either the old head or a new head whose every object is readable (the central invariant).
3. Torn writes: a PUT or write cut at a random byte: no object is half visible.
4. `fsync` promise per D1: after `fsync` + `crash()`, the record is replayed; after `crash()` with no fsync, a prefix of the records (no gap, no reorder).
5. Head CAS: two committers, exactly one wins; `Ambiguous` after a timeout resolves by re-read; conflict leaves the old head.
6. Epoch/replay: crash between head publish and log drop replays nothing twice.
7. GC: objects put or read after `gc_begin` survive; dead objects go; a concurrent reader gets `NotFound` only for removed objects and recovers through the index; crash in the middle of GC loses no live object; no punch (`caps.punch = false`) path.
8. Listing: pages, `after` tokens, strong list after put (S3 is strongly consistent `[MEDIUM]`; the suite asserts it rather than assuming it).
9. Fault matrix: `NoSpace`, `Transient` with retry, `Corrupt` bytes detected by CRC, `TimedOut`.
10. Bounded memory: a 1 GiB sequential put, with a counter-based check that no call holds more than a fixed number of bytes (no whole file in RAM).

The CAS tests are also the **check of the MinIO conditional-write claim**: the claim (`If-Match`/`If-None-Match` on PutObject) comes from the MinIO AIStor docs and a blog that is partly out of date. AWS S3 documents both headers (`If-None-Match` since August 2024, `If-Match` since November 2024) and R2 and OVH document them `[MEDIUM]`, but the open-source MinIO build on the lab machine is `[LOW]` until test 5 passes on it. If it fails, `RefStore` on S3 falls back to an `if_absent` chain (`head/000001`, `head/000002`, newest wins) which is the A trick, and that is itself a score input.

### Bench driver and scoring

Workloads (the same code for every Candidate x backend): (W1) seed a tree (many small files plus a few large ones; Boost-like and a random-data mix), (W2) random reads of the seeded tree, cold and warm, (W3) commit-heavy small writes with `fsync` (the #170 pattern), (W4) GC with 50% dead objects (full and online), (W5) crash loop: kill at random points, reopen, run the conformance checks. Metrics, **counts first** (the arena spikes showed an 11-32% noise floor on wall time): syncs, requests by kind (PUT, GET, LIST, CAS, DELETE), bytes written and read, bytes of GC copy, peak RAM, then wall time as a secondary number with the A/A noise floor measured first (as in the arena spikes). A `Metered` decorator at each trait (like `RetryingIo`) gives backend-independent counts.

**Pre-register the scoring rule** before any prototype runs (project precedent: v2.3 Phase 25): the criteria (bench numbers, backend fit, crash semantics, code impact), the weights, and the thresholds that make a design lose outright (for example: any failed conformance property on local or mem; more than a set loss against the **baseline captured from the unmodified code** on W1-W4 on the local backend). Backend fit is scored from the S3 and mem results. The baseline (the current `main`) must be captured first; "no bench loss" cannot be checked without it.

## Recommended project structure after integration

```
crates/
  chunk-store/            # ChunkStore: packs, index, GC; talks to the chosen traits
    src/store_api/        # (new) the chosen traits: StoreError, Caps, and A|B|C types
    src/backend/local.rs  # (new, from pack_io.rs FileIo) local backend
    src/backend/mem.rs    # (from mem.rs) fault world, one crash() over all stores
    src/backend/retry.rs  # (from retry.rs) local-only policy
  metadata/               # wal/ and segment/ keep framing, CRC, replay; I/O goes through the traits
  slicefs-cli/src/content.rs  # builds the Backend once
labs/storage-lab/         # archived or kept out of the workspace
```

Not a new crate for the traits unless two crates need them without `chunk-store` (the WAL already depends on `chunk_store::pack_io::SyncWait`, so `metadata -> chunk-store` is an existing edge; putting the traits in `chunk-store` avoids a new edge). Decide in the ADR.

## Architectural patterns

### Pattern 1: Routing (placement by namespace)

**What:** One `Backend` value picks where each kind of data goes: sealed packs and `.idx` and the head remote; the active pack, runs, the log, scratch and locks local. `content.rs::storage()` is the one place that builds it.
**When to use:** Always; it is how S3 is usable at all.
**Trade-offs:** A remote store is not self-contained until the first seal; a cold open must rebuild the local index.
**Example:**
```rust
let backend = Backend { blobs: s3_blobs(cfg), refs: s3_refs(cfg), log: local_log(dir), local: local_dir(dir) };
```

### Pattern 2: Publish by compare-and-swap with an epoch

**What:** Objects first, then one CAS of the head that also names the log generation to replay from.
**When to use:** Every design except A on local.
**Trade-offs:** Needs `Ambiguous` handling (re-read the head); a lost CAS race means another committer won and this one rolls back its objects to garbage for the next GC.

### Pattern 3: Derived data stays local

**What:** The chunk index (runs, MANIFEST, trust floor, bloom) is rebuildable from `.idx` and packs. Keep it on the local disk and rebuild on open when it is missing.
**When to use:** All remote backends.
**Trade-offs:** The cold-open cost grows with the number of objects; at 1B objects this needs a shipped index checkpoint (a later decision; do not build now).

### Pattern 4: Decorators at each trait

**What:** `Metered`, `Retrying`, `FaultInjecting` wrap any implementation of one trait (the `RetryingIo` model).
**When to use:** Counting in the bench, retry policy per backend, fault injection in the mem world.
**Trade-offs:** `RetryingIo` is only valid for fsync-failure semantics; S3 gets its own idempotent-retry decorator with backoff.

## Data flow

```
write(fd) -> overlay -> FileWriter -> ChunkStore.put -> active pack (staging/local file) -> index memtable
fsync     -> WalStrategy.write_out+sync -> LogStore (local)                      [D1: host-durable]
commit    -> log.cut -> pack sync/seal -> blobs.put(idx) -> refs.cas(head) -> log.drop_before
read      -> index lookup -> pack handle (local file | blob range read | cache) -> decompress -> verify
gc        -> mark (metadata) -> LiveSet -> sweep: delete blobs / compact into active pack -> index merge
mount     -> refs.get(head) -> replay log from head.log_gen -> open index (local) or rebuild
```

## Scaling considerations

| Scale | Architecture adjustments |
|---|---|
| Boost-size tree (100k files) | One small pack per commit on S3 is fine; local backend as today |
| 10M objects | Cold open on S3 rebuilds the index from `.idx` blobs: seconds to minutes; a read cache for ranged GETs is needed (8 KiB average chunk, tens of ms per GET) |
| 1B+ objects (global goal) | Index checkpoint objects, listing by prefix shards, fewer and larger packs; C-style backends that own their index may win here; do not decide on this now, but keep the `ObjectId` full width (33 bytes) in every trait |

First bottleneck on S3: request count per commit and per cold read, not bandwidth. Second: GC compaction egress (no punch).

## Anti-patterns

### Anti-Pattern 1: A trait that mirrors POSIX

**What people do:** Add `rename`, `fsync`, `set_len`, `pwrite` to the trait because the local code uses them.
**Why it's wrong:** S3 and any KV cannot implement them honestly; the emulation hides cost and crash behaviour.
**Do this instead:** Express the **intent** (atomic replace, put-once, CAS, sync barrier), as B does; keep POSIX in the local backend.

### Anti-Pattern 2: Making the backend own GC without a protocol

**What people do:** `delete(id)` plus "backend sweeps".
**Why it's wrong:** The GC-versus-dedup-hit race (an object re-put or read during GC must survive) loses data silently (found in review of the earlier NVMe designs).
**Do this instead:** Keep GC in SliceFS (mark) and give the backend a sweep that takes a live set and an epoch, or keep sweep in SliceFS and give the backend only `delete`.

### Anti-Pattern 3: A conformance suite written after the prototypes

**What people do:** Tests follow the code of the first working prototype.
**Why it's wrong:** The suite then encodes its accidents; the comparison is biased to whoever wrote first.
**Do this instead:** Facade and suite first, scoring rule pre-registered.

### Anti-Pattern 4: `std::fs` in new code paths of the store

**What people do:** Add a file for a new feature next to the store.
**Why it's wrong:** It bypasses fault injection and the backend; the log and head already do this today.
**Do this instead:** Everything under the store goes through `Backend` or is declared Local scratch.

## How a later KV backend would fit (not planned)

- **B**: best fit. A value store maps `BlobStore` as `(blob number, block number)` keys (two u64 = 16 bytes, which fits the NVMe KV limit of 16-byte keys `[MEDIUM]` from `docs/research/nvme2.md` and a vendor page) with a block table in a head value; `RefStore::cas` is one key (per-key atomicity is enough); `LogStore` stays Local or becomes blocks.
- **A**: the same `(pack number, block)` keys fit naturally; the cost is emulating `AppendFile`.
- **C**: `ObjectId` is 33 bytes and the NVMe KV key is at most 16, so C needs a truncated key plus a header check on every hit (rejected in `nvme2.md`), and the GC protocol must run in the device-facing backend.
- Simulator facts for the future milestone: NVMeVirt is a Linux kernel module with a KV mode (FAST 2023), and a kernel module is a harness risk in Docker on macOS; the limits of its KV mode are **not verified**. A user-space shim with the same limits (16-byte keys, no cross-key atomicity, unordered list) is the fallback. All of this is a later-milestone task.

## Integration points

### External services

| Service | Integration pattern | Notes |
|---|---|---|
| S3 / MinIO | `BlobStore` + `RefStore` via a sync wrapper over an async SDK in `lab-s3` (the crate is a STACK.md choice) | Conditional PUT for CAS `[MEDIUM]` on AWS, `[LOW]` on MinIO until test 5; multipart parts have a minimum size (5 MiB on AWS `[LOW]`, check), so small commits are one PUT, not multipart; read-after-write and list are strongly consistent on AWS `[MEDIUM]` |
| MinIO in Docker | compose file in `labs/storage-lab/scripts`, run in OrbStack | The MinIO open-source project status and licence must be checked in STACK.md; alternatives exist |
| FUSE-T / libfuse | unchanged | The abstraction is below `filesystem.rs` |

### Internal boundaries

| Boundary | Communication | Notes |
|---|---|---|
| `slicefs-cli::content` -> `Backend` | builds the stack, injects it | the only composition point |
| `ChunkStore` -> blobs / files | the chosen trait | positional writes stay on the local staging pack |
| `WalStrategy` -> `LogAppender` / segments | `append`, `write_out`, `sync`, `begin_sync` | `SyncWait` moves to a neutral module |
| `metadata::segment` -> head | `RefStore::cas` (B, C) or `put_durable` (A) | epoch rule in B and C |
| `metadata::gc` -> `ChunkStore` | `LiveSet`, `gc_sorter`, temp-space check | C changes these types |
| `header.rs` -> FORMAT | `RefStore` key or `Ns::Header` | flock stays Local |

## Build order for the milestone

Dependencies drive the order: the baseline and the scoring rule come before anything is measured; the facade, world and suite come before the prototypes; the prototypes run in parallel; the ADR waits for all of them; integration is split so each step keeps the tests green.

1. **Research and baseline** (no code risk). Capture the baseline bench of the unmodified code: `benchmarks/chunk-bench`, `index-bench`, the Boost mount run, `crash_load`, `cargo test` wall times, coverage. Read S3 semantics and crates (STACK.md). Pre-register the scoring rule and the three owner decisions D1-D5.
2. **Lab skeleton, facade, fault world, conformance suite.** `lab-core`, `lab-world` (extends the `MemIo` model: dirty and durable bytes, one `crash()` over blob, ref, log, local), `lab-conformance`, `lab-s3` against MinIO (CAS check), `lab-bench` with counters and the baseline workload. Also `FilesOverBlobs`, the shared S3 path for A and C.
3. **Three prototypes in parallel worktrees** (A, B, C), each: traits, local backend, S3 backend, mem backend, facade impl, own per-trait tests, passes the suite.
4. **Bench and score.** Run W1-W5 for 3 designs x 3 backends, measure the A/A noise floor, apply the pre-registered rule, write the scores.
5. **ADR.** Decision, rejected options, the owner decisions, archive the losers as tags.
6. **Integrate, in three steps that keep tests green.** (6a) Add the chosen traits to `chunk-store`; local backend from `FileIo`; `mem.rs` as the fault world; `content.rs::storage()` builds the `Backend`; all existing `MemIo` tests pass with renames. (6b) Move the write log, the head and FORMAT behind the traits (the step with a format change in B and C: `FORMAT` flag, crash tests rewritten, Docker kill tests green). (6c) Delete `slicefs-traits` `BlockStore`/`DedupIndex` and `cas-local`, adapt benchmarks, `statfs`/size queries behind `capacity()`/`usage()`. Gate: same tests green, no bench loss against the baseline, coverage at or above 95.00%, crash tests in Docker.
7. **Docs.** `docs/design/storage-backends.md` (new), `store-format.md` (head, log, FORMAT flag), `write-log.md` (epoch rule if B/C), update PROJECT.md "Pluggable storage backend" (Pending to done).

Parallelism: 3 prototypes in parallel only after step 2; step 6a before 6b; docs can start after step 5.

## Gaps and open questions

- **S3 behaviour** in the three areas below is from web search only: conditional writes on MinIO (AIStor docs say yes; community edition unverified), multipart minimum sizes, and the status of the MinIO open-source project. Test 5 and a short MinIO check in STACK.md settle them.
- **Registry size in `head`** (up to 32 MiB per commit, 16,384 refs): measure the CAS cost on S3 before D3.
- **Cold-open cost of a remote store** (rebuild the local index): not measured; one number needed for the 10M-object row.
- **Read cache for S3** is not designed (RAM versus a local disk cache); the bench reports uncached numbers and a cache is a later decision.
- **`RetryingIo`** semantics under a new fault world: the retry tests (21 uses of `MemIo`) must be re-expressed on the local backend only.
- **Multi-host and leases** (#92, #87) are out of scope; D2 keeps the log local so nothing here blocks them.
- The compile check covered trait shape and object safety only; the sketches are not semantically checked.

## Sources

- Code read for this file: `crates/chunk-store/src/{pack_io,mem,retry,lib,index,run,locality,extsort}.rs`, `crates/metadata/src/{wal/mod,segment/mod,segment/switch,segment/writer,mount_lock,store_io}.rs`, `crates/slicefs-cli/src/{content,header,roots,ctl,online_gc,gc_pacing,mount}.rs`, `crates/slicefs-traits/src/*`. HIGH.
- `docs/design/chunk-store.md`, `store-format.md`, `write-log.md`; `docs/research/nvme2.md`, `arena-spikes.md`. HIGH (project documents, dated 2026-11).
- [Amazon S3 conditional writes (AWS docs)](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html), [AWS What's New, August 2024](https://aws.amazon.com/about-aws/whats-new/2024/08/amazon-s3-conditional-writes), [AWS What's New, November 2024](https://aws.amazon.com/about-aws/whats-new/2024/11/amazon-s3-functionality-conditional-writes), [Cloudflare R2 conditional operations](https://developers.cloudflare.com/r2/api/s3/conditional-operations/), [OVHcloud S3 conditional writes](https://docs.ovhcloud.com/en/guides/storage-and-backup/object-storage/s3-conditional-writes). MEDIUM (cross-checked).
- [MinIO S3 API compatibility](https://docs.min.io/aistor/developers/s3-api-compatibility/), [MinIO conditional write blog](https://www.min.io/blog/leading-the-way-minios-conditional-write-feature-for-modern-data-workloads). LOW (AIStor docs and a partly out-of-date blog; not verified on the build used in the lab).
- [NVMeVirt, FAST 2023](https://www.usenix.org/conference/fast23/presentation/kim-sang-hoon). LOW for KV-mode limits (not found).
- Compile check of the trait sketches: scratch crate with its own target dir (not part of the repository); `cargo check` passes, traits used as `dyn`.

---
*Architecture research for: SliceFS v2.5 Storage backends*
*Researched: 2026-12-02*
