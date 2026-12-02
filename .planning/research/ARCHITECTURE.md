# Architecture Research

**Domain:** Deduplicating FUSE file system (Rust), milestone v2.5 "Storage backends": three candidate storage abstractions, one chosen by measurement, SliceFS moved onto it with the local file-system backend.
**Researched:** 2026-12-02
**Confidence:** HIGH for what the code does today (read directly). MEDIUM for the three designs (proposals that follow from the code; the trait sketches were compiled, nothing else is built or measured). LOW for S3, MinIO and NVMe behaviour that comes from web pages or from my own text extraction of the NVMe PDFs (marked `[LOW]` or `[MEDIUM]`; tiers from `classify-confidence`: one web source is LOW, cross-checked is MEDIUM).

This file replaces the v2.4 version. Paths are relative to the repository root. Scope from the owner (2026-12-02): each prototype runs on three backends: local FS, S3 (MinIO or similar) and the in-memory fault mock. **NVMe is postponed as an implementation but shapes the contract now**: the stock KV command set is only one possible lower layer, and the contract must allow a store that runs on the device as a computational program (section "NVMe 2.0 fit"). There is no NVMe backend phase and no simulator phase; two small user-space mocks in the lab prove the fit.

## The short answer

1. The live seam today is `PackIo`, and it covers about half of the storage I/O. The other half is `std::fs` in `metadata` (write-log segments, the atomic switch of the head, mount lock), in `slicefs-cli` (FORMAT header, flock locks, `ctl/` spool, GC request files, size and free-space queries) and in the temp-file code (`extsort`, `rehash/map.rs`). The fault mock `MemIo` models only `PackIo`; the log and head have no in-process fault injection today. The crash tests of the log and head run as kill tests in Docker.
2. The three designs differ in **where the line between SliceFS and the backend is drawn**:
   - **A (file-ish)** draws it at the file: the store keeps its pack, index and log code, and the backend gives files.
   - **B (blob + ref + log)** draws it at three small contracts: immutable blobs, a compare-and-swap register for the head, and a log. The store keeps pack and index code.
   - **C (chunk KV)** draws it at the object: the backend owns placement, index and GC. Today's `ChunkStore` becomes one backend.
3. They stack. `C` over `B` over `A` is real: `ChunkStore` already runs over any `PackIo`, so "C on S3" is "the existing `ChunkStore` on a blob-backed file adapter". The prototypes must therefore be built so that the lower one is reusable; the scoring then asks which layer SliceFS should call, not which is "right".
4. Hypothesis to test (not a decision). Before the NVMe criterion: B wins (A leaks S3 through `AppendFile` and has to invent B's root/log split; C moves GC, index and compaction behind the trait). **With the NVMe criterion** (device-resident store, batch contract, host/device split): C in its **batch form (`ObjectEngine`)** is the only design whose contract can live on a device, B is the right layer below it and the smallest local change, and A scores lowest. The realistic ADR options are B alone, **C over B**, or C over today's `PackIo`. The prototypes must be able to prove this wrong.
5. Seven things the owner must decide (details in "Owner decisions"): the meaning of `fsync` on S3, whether the write log is part of the store, the head record shape, whether the S3 backend ships or stays lab code, the layout of the local store, the trust model for device-side verify and ingest (D6), and the weight of the NVMe criterion plus whether this milestone integrates the engine layer (D7).
6. **Rules that apply to every design now** (from the NVMe section): batch calls, no host-only assumptions in the contract (mmap, host locks, paths, per-object callbacks), a fencing epoch on mutating calls, durability by `barrier`, `append -> offset`, the live set as sorted batches, structured binary keys, limits from `info()`, and a host fallback for every offloadable operation. The first sketches below are single-item and file-shaped; the batch forms are in the NVMe section and must replace them in the prototypes.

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

**Note (NVMe 2.0 fit):** these shared types and the three sketches are the first, single-item cut. Rules R1-R10 in "NVMe 2.0 fit" change them: batch forms, `Epoch`, `barrier`, `append -> offset`, structured `BlobId`, `info()` limits instead of boolean `Caps` only, and no `open_map`/`Local::try_lock` in the contract (they stay in the local implementation).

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

**Idea.** The trait speaks `ObjectId`: put, get, contains, scan, plus a durability barrier and a GC protocol. (This single-item sketch is superseded by the batch `ObjectEngine` in "NVMe 2.0 fit", which a prototype of C must use; `LiveSet::is_live` below becomes a sorted `gc_feed` stream.) Packs, index, compaction and punch become implementation detail of one backend (the existing `ChunkStore` is the "local pack" backend). Root and log use the same `RefStore` and `LogStore` as B.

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
| Unit of a call | one file range | one blob range (batch form added) | a batch of objects |
| Device-resident store (NVMe 2.0 fit) | level F at best, POSIX-shaped | level F; O only if the index moves behind it | level O, P with `ingest` |
| Host/device split | none (host owns everything) | host owns index and packing | policy on host, mechanism behind the trait |
| Stock KV as a lower layer | blocks as values; `put_durable` not atomic | blob = parts + manifest key; head = single-writer key (fits well) | 33-byte id needs a truncated key and a header check; sweep is O(objects) commands |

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
| D6 | Trust model for device-side work: may the host rely on a device that says "verified" or "chunked"? | No for integrity: the device result is checked by sampled host re-verify and by bit-exact host replay of a sample of ingest results; the device may never be the only verifier of scrub | A wrong device result must not delete or lose data (criterion N4). |
| D7 | Weight of the NVMe criterion in the score, and whether this milestone integrates the engine layer (C over B) or only the layer that the local backend needs | Weight 20% of the total with a knock-out on N2 and N4; integrate the top trait over today's `PackIo` first, the lower traits only if the ADR picks C over B | Integrating both layers is the largest cost; the contract rules R1-R10 apply either way. |

## Prototype harness

### Where it lives

A **separate, excluded workspace** `labs/storage-lab/` with its own `Cargo.toml` and `target/` (as `vendor/fuser` is excluded in the root `Cargo.toml`), not in the root workspace members. Reasons: prototype code never counts toward the 95.00% workspace coverage floor; it does not grow the shared `target/`; the S3 SDK and a runtime do not enter the product's `Cargo.lock` (the lab depends on `chunk-store`/`metadata` by path). Layout:

```
labs/storage-lab/
  Cargo.toml                 # [workspace], excluded from the root workspace
  lab-core/                  # shared types: StoreError, Caps, Parts, Page; Session/Candidate/World facade
  lab-world/                 # FaultWorld: mem blob + ref + log + local stores, one crash(), op counters;
                             # DeviceMock (SLM, zones, programs, refuse/fail/wrong-result knobs) and KvLowerMock (spec limits)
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
11. Batch equivalence: every batch call returns what the single-item calls return, for batch sizes 1, `max_batch_items` and over the limit (the wrapper splits).
12. Sweep tolerance: GC with a scan that skips and repeats keys (the `KvLowerMock` list reorders after every write) never deletes a live object and never loses a put made after `gc_begin`.
13. Offload equivalence and refusal: for every op bit in `info().ops` (verify, sweep, compact, mark, ingest), the device result equals the host fallback bit for bit; with the op set to refuse, fail or return a wrong result the operation still ends correct or the wrong result is caught before any delete (N4).
14. Fencing: a mutating call with a stale `Epoch` is refused and changes nothing; after a crash the new session's epoch wins.

The CAS tests are also the **check of the MinIO conditional-write claim**: the claim (`If-Match`/`If-None-Match` on PutObject) comes from the MinIO AIStor docs and a blog that is partly out of date. AWS S3 documents both headers (`If-None-Match` since August 2024, `If-Match` since November 2024) and R2 and OVH document them `[MEDIUM]`, but the open-source MinIO build on the lab machine is `[LOW]` until test 5 passes on it. If it fails, `RefStore` on S3 falls back to an `if_absent` chain (`head/000001`, `head/000002`, newest wins) which is the A trick, and that is itself a score input.

### Bench driver and scoring

Workloads (the same code for every Candidate x backend): (W1) seed a tree (many small files plus a few large ones; Boost-like and a random-data mix), (W2) random reads of the seeded tree, cold and warm, (W3) commit-heavy small writes with `fsync` (the #170 pattern), (W4) GC with 50% dead objects (full and online), (W5) crash loop: kill at random points, reopen, run the conformance checks. Metrics, **counts first** (the arena spikes showed an 11-32% noise floor on wall time): syncs, requests by kind (PUT, GET, LIST, CAS, DELETE), bytes written and read, bytes of GC copy, peak RAM, then wall time as a secondary number with the A/A noise floor measured first (as in the arena spikes). A `Metered` decorator at each trait (like `RetryingIo`) gives backend-independent counts.

**Pre-register the scoring rule** before any prototype runs (project precedent: v2.3 Phase 25): the criteria (bench numbers, backend fit, crash semantics, code impact), the weights, and the thresholds that make a design lose outright (for example: any failed conformance property on local or mem; more than a set loss against the **baseline captured from the unmodified code** on W1-W4 on the local backend). Backend fit is scored from the S3 and mem results. **NVMe 2.0 fit** is a fifth criterion with sub-criteria N1-N5 (see "NVMe 2.0 fit"), computed from call counts and the two mocks, not from wall time. The baseline (the current `main`) must be captured first; "no bench loss" cannot be checked without it.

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

## NVMe 2.0 fit (device-resident store, KV and compute)

**Framing (owner, 2026-12-02).** NVMe is postponed as an implementation, but it shapes the contract now. The stock KV command set is **one possible lower layer, not a limit**: with computational storage we can run our own key, index, packing and GC logic on the device. The question for each design is: which parts of SliceFS can run device-side as a computational program over device memory and the NVM or ZNS namespace, and does the trait allow an implementation that lives on the device? A device-side store needs a **coarse-grained, batchable, message-like contract** and a clean split between host-side policy and device-side mechanism. This section turns that into contract rules, a per-design mapping, one revised sketch (the batch `ObjectEngine`), and a scoring criterion that a prototype can pass without a device.

### What the specifications give (facts that bound a device-side design)

Read from the NVM Express PDFs (KV Command Set rev 1.4, Computational Programs rev 1.3, Subsystem Local Memory rev 1.3, all ratified 2026-07-31), by decoding their text streams myself (lossy: some words are missing). Tier: the seam gives `webfetch` LOW; a fact that also appears in search snippets of other revisions is MEDIUM. **Re-read the PDFs before the ADR.**

| Topic | What the spec says | Consequence for the contract | Tier |
|---|---|---|---|
| Computational program | A downloadable program (types such as eBPF or vendor-specific, loaded with Load Program, activated with Program Activation Management) or a device-defined program (vendor or NVMe-standard, identified by a PUID). Rev 1.3 still has a placeholder for the registry of standard program IDs (TP4166), so **no standard program exists**: BLAKE3, zstd, FastCDC or "our store" can only be a vendor program or an eBPF-class downloaded program. | The contract cannot name a device program. It names an **operation** with a host fallback; a device maps it to whatever program it has. | LOW |
| What a program can touch | Programs read and write **Subsystem Local Memory (SLM)** through a Memory Range Set (NSID, offset, length ranges, created per compute namespace; limited by `MAXMEMR`, granularity `MRSG`). The Execute Program command passes a parameter buffer (size limit from Identify) and returns a status and a return value. Several Execute Program commands are **unordered**; the host coordinates dependencies. | A device call is a request buffer in, a response buffer out, bounded in size, with no ordering between calls. Calls must be idempotent and carry their own sequencing. | LOW |
| Data movement | Data from an LBA (NVM or ZNS) namespace reaches SLM with the SLM Memory Copy command or the NVM Copy command, and back the same way; the host issues these. The CP and SLM texts do **not mention the Key Value namespace at all** (no copy path between a KV namespace and SLM is specified). SLM is **volatile**; Flush has no effect on compute or memory namespaces; accesses by programs are byte-atomic. | A stock-spec pipeline is **Copy in, Execute, Copy out**: three commands per operation, so only MiB-scale batches pay. All state that must survive lives in the LBA/ZNS namespace; a program holds state only in SLM and must be restartable. Whether a vendor program may touch the namespace directly is unspecified. | LOW |
| KV keys | Maximum key 16 bytes (the field `KVKML` is at most 16; a longer key is aborted with Invalid Field in Command). | Our 33-byte `ObjectId` (tag + 32-byte digest) does not fit **if the stock KV command set is the lower layer**. A device-resident store has its own key space and is not bound by this. | MEDIUM |
| KV values | The maximum value size and the maximum number of keys are per KV format (`KVVML`, `MNKS`). Store takes a value size (0 = key exists with no value). | Pack parts must follow `info().max_batch_bytes`, not a constant. | LOW |
| KV store options | `SIKE` (store only if the key exists), `SINKE` (store only if no key exists), `NOCOMP`. Per-key atomic Store and Delete; a read returns all-old or all-new. There is no compare-and-swap on a version. | `SINKE` is create-if-absent: a head register can be a chain of create-only keys, or a single-writer overwrite. A contract must not require ETag-style CAS (S3 `If-None-Match: *` has the same shape as `SINKE`). | LOW (SIKE: MEDIUM) |
| KV retrieve | The host gives a buffer size; the device returns that prefix of the value and the full length. No offset field was found in the Retrieve dwords. | Ranged reads can only be "prefix of a value". Small values (a part per chunk-sized unit) or whole-value reads. | LOW |
| KV exist and list | Exist is one key per command. List returns keys **in no specified order**; the order is constant only while no Store, Delete, Format or Sanitize happens; the start key is the continuation. | A scan during writes can skip or repeat keys. A sweep must tolerate an incomplete scan (it may only delete what the live set says is dead). No design may rely on list order. | MEDIUM-LOW |
| Durability | The text read has no force-unit-access bit in Store; Flush is in the command table. A completed Store is atomic; durability is expected at Flush (not confirmed in the text read; `docs/research/nvme2.md` lists "is a completed Store durable before Flush?" as open). | The contract has an explicit **barrier**: calls are atomic and visible on return, durable at `barrier()`. Local fsync-per-file and S3 durable PUT are the two ends. | LOW |
| ZNS and Zone Append | Zones are written sequentially; Zone Append lets the device choose the offset and return it; a zone is freed whole by a reset. `docs/research/nvme2.md`. | A pack is already an append-only file freed whole: it maps to a zone. A contract of `append(data) -> offset` fits; positional `write_at(offset)` does not. | MEDIUM (project note) |

### What can run on the device: levels and the value of each pushdown

Three levels of residency, from the least to the most of SliceFS on the device. A design is scored by the highest level its contract allows **without** a redesign.

| Level | Device holds | Host keeps | Device-side work |
|---|---|---|---|
| F: bytes | named byte ranges (blobs, files, zones) | pack format, index, GC planning, everything | byte kernels only: range verify, range copy, decompress |
| O: objects | the chunk store: keys, index, packs, sweep, compaction | policy: chunking, hashing, mark (roots), commit, head, write log, FUSE | put/get/exists batches, index lookup, pack append, sweep, compaction, verify, optional mark |
| P: pipeline | everything of O | only FUSE, overlay, commit policy | O, plus chunk and hash of incoming data |

Per piece of SliceFS work: what it costs on the host today, what pushing it down saves, and the spec path.

| SliceFS work | Level | What the device saves | Fallback (host) | Value (my estimate) |
|---|---|---|---|---|
| Compaction copy of live records (GC) | F or O | Read and write PCIe traffic of every compacted pack; with NVM Copy or a program it is device-internal | read ranges, append, as today | **High**; no hash needed, the plan is a list of ranges |
| Scrub: BLAKE3 verify of every record | F or O | Whole-store read over PCIe and the hash CPU; the result is a short list of bad ids | read and hash on the host | **High** for large stores; a device that lies defeats end-to-end integrity, so a sampled host re-verify stays (owner decision D6) |
| Sweep: merge of sorted live ids against index runs | O | Index run reads and the per-entry live probe; the existing exact mark and `extsort` already produce **sorted** ids, and index runs are sorted by id: a merge join | host sweep | **High** at 1B objects (index runs are GBs) |
| Dedup exists, batch | O | Host RAM and I/O of the index (today 2.2-3.3 B per object, runs on disk). At today's scale the local index is cheap, so the gain is the global-scale goal, not Boost | local index | Medium, grows with scale |
| Mark: walk our prolly and manifest trees from roots | O | Reads of every node over PCIe; the device parses our own node formats | host mark (level-order batches of `get`) | Medium; the roots and their kinds stay host policy (`Registry::gc_roots`) |
| Index lookup for reads (id to location) | O | A round trip per read on a device index; useless if the host index stays | host index | Low to medium |
| Decompress (zstd per object) | F or O | Little: output is larger than input, so PCIe traffic grows | host decompress | Low |
| FastCDC chunk and hash of incoming data | P | Host CPU (530-910 MB/s per core, #17); the gain is `1 / (1 - p)` with `p`, the hashing share of write time, **not measured** (`nvme2.md`) | `FileWriter` as today | Unknown until `p` is measured; bit-exact boundaries are required (dedup), so a host spot check is mandatory |

### The host/device split

Host policy stays on the host and is **not** in the device contract: FUSE, overlay and dirty budget, commit and head publication, the write log and its fsync meaning, ref registry and roots (`Registry::gc_roots`), locks, scheduling and pacing of GC, the hash and chunk profile (passed as parameters), and every user-visible decision. Device mechanism is the store: key space, index, pack layout, append, free-space handling, sweep and compaction. Rule: **the contract carries policy as parameters and data, never as callbacks.** A callback (`LiveSet::is_live(&id)`, `FnMut` per object, a `&mut` sink called per record) is a round trip when the callee is on the other side of PCIe; a sorted batch is not.

### Contract rules (R1 to R10) for every design

| # | Rule | Why | Where it differs from the first sketches |
|---|---|---|---|
| R1 | Every data call takes a **batch** (slice of items, sizes bounded by `info()`), and the single-item form is a wrapper. | One command pipeline (Copy in, Execute, Copy out) per call, and one S3 request per range. | `read_at` and `put` were single-item. |
| R2 | A call is a self-contained request and response; no handle that the device must keep open between calls, no callback during a call. | SLM is volatile; programs are restartable; Execute calls are unordered. | `AppendFile` (`write_at`, `sync_handle`, `writer`, `sync_soon`, `write_wait`) is a host-FS shape. |
| R3 | **No host-only assumptions in the contract:** no mmap (`open_map`, `map_run`), no host lock (`Local::try_lock`), no `std::path`, no `&mut self` file handle, no `SyncWait`. They stay inside the **local** implementation. | A device cannot be mapped or flocked. | `open_map` and `Local` moved out of the contract. |
| R4 | Mutating calls carry an **`Epoch`** (fencing token of the host session). A stale epoch returns `CasConflict`. The host lock stays host-side policy that issues the epoch. | A device cannot see the host flock; fencing is also what #92 (several mounts) needs. | New. |
| R5 | Durability is the **`barrier`**: atomic and visible on return, durable after `barrier(ep)`. `info().durable_on_return` says which backends skip it (S3). | Matches NVMe Flush; batches many small writes. | The sketches had `sync` on files. |
| R6 | The active pack is `append(data) -> offset`: **the backend picks the offset.** Positional `write_at` stays inside the local implementation. | Zone Append, a staging counter and a file counter all fit; positional parallel writes only fit a file. | `ChunkStore::begin_write` reserves an offset first; the publish already happens after the write returns, so the change is local to `append_locked`. |
| R7 | The live set crosses the boundary as **ascending id batches** (`gc_feed`), not as random probes. | The sorted exact mark and the sorted index runs make the sweep a merge join; a probe per entry is chatty. | `LiveSet::is_live` in the C sketch. The local engine adapts the stream to its current probe set. |
| R8 | Keys are **binary and structured** (`BlobId {kind, num, part}`, `ObjectId`); no path strings; the backend decides its own key space. Nothing relies on `list` order, prefix listing or `list` completeness during writes. | A device has its own key space and an unordered scan. | `BlobName(String)` in B. |
| R9 | Every offloadable operation has a **host fallback by composition** (`verify` by get and hash; `compose` by read and write; `sweep` by host loop) and the caller must work when the device returns `Unsupported`. `info().ops` tells what exists. Offload results must be **checkable**: a verify that says "clean" can be sampled by the host. | There are no standard programs; a device may refuse; a device may be wrong. | New. |
| R10 | Limits come from **`info()`** (batch items, batch bytes, parameter bytes, durability, fencing, ops). No constant in the store depends on a backend (pack size, part size, batch size). | Identify data limits differ per device. | `Caps` had booleans only. |

### Map per design

How each design would host a device-side store, what breaks, and what its trait needs **now**.

| | A (file-ish) | B (blob + ref + log) | C (chunk engine, batch form) |
|---|---|---|---|
| Best level reachable | **F**, with effort. The contract is POSIX-shaped (`open_rw`, `set_len`, `write_at`, rename-like `put_durable`, `open_map`), so a device must emulate a file system. | **F**, and **O** only when the index is device-side behind it (then the host index disappears and B turns into C). | **O**, **P** with the optional `ingest`. This is the shape of a device-side store. |
| Stock KV as a lower layer | Blocks of a file as values; a file is a header value plus parts; `put_durable` is not atomic over several keys (needs a generation key flipped last); `punch` = delete whole block values (natural); `list(ns)` unordered. Hard. | Blob = parts (key `BlobId{kind,num,part}`, 13 bytes) + a manifest key written last with `SINKE` (atomic publish by per-key atomicity); head = single-writer overwrite of a fixed key with sequence and CRC (no CAS); log = values keyed (gen, seq). Fits well. | `ObjectId` 33 B needs a 16 B key: `trunc16(blake3(id))` with the full id in a value header and a header check on a hit (a Retrieve of a short prefix), plus a collision chain. Sweep is a List scan with a header Retrieve per key: O(objects) device commands. Or keep a host index and let the device store values under a counter key: that is B with a different name. |
| Computational pushdown | Per-file kernels only; no natural place for a plan. `compose` and `verify` bolt on. | `compose` (compaction), `verify_ranges` (scrub) as optional batch ops on `BlobStoreBatch`. Sweep and mark stay on the host (it owns the index). | All of the table above: sweep merge join, compaction, verify, mark, ingest, exists batch. |
| What breaks | `write_at` positional, `set_len` torn-tail cut, `open_map`/`map_run`, rename atomicity, size-in-header. | The host index (local runs, mmap) is derived data on the host; a device cannot help it. Epoch rule needs fencing. | The trait must not leak the host index and the 25 `ChunkStore` maintenance methods; `scrub`, `stats`, `rehash` need engine-level calls (`verify_batch`, `scan`, `stats`). |
| Trait must contain now | `read_ranges` batch; `append -> offset`; `barrier`; structured keys; **no** `open_map` or `sync_handle` in the contract (local-only extension trait). | `BlobStoreBatch` (`read_ranges`, `exists_many`, `delete_many`, `compose`, `open_append`, `barrier`); structured `BlobId`; `Caps`/`info()` limits; epoch on `RefStore` writes; `cas` optional with a single-writer fallback; `Offload` ops with fallbacks. | `ObjectEngine` below: batches, `gc_feed` stream, `gc_mark` optional, `verify_batch`, `ingest` optional, `Epoch`, `barrier`, `info()`. |
| Local backend with these rules | Mostly mechanical, but the contract is wider than the code needs. | Mechanical; `BlobStoreBatch` defaults are loops over the single calls. | `ChunkStore` plus a thin batch wrapper; the index stays local and mmap stays inside. |

The three compile-checked additions (scratch crate, `cargo check` passes, all used as `dyn`):

```rust
// B: structured key and the batch side (R1, R5, R6, R8)
pub struct BlobId { pub kind: u8, pub num: u64, pub part: u32 }          // 13 bytes; paths and S3 keys are formatted from it
pub trait BlobAppender: Send + Sync {
    fn append(&self, data: &[u8]) -> Result<u64>;                         // the backend picks the offset (Zone Append, counter)
    fn barrier(&self) -> Result<()>;
    fn seal(self: Box<Self>) -> Result<()>;
}
pub trait BlobStoreBatch: Send + Sync {
    fn read_ranges(&self, reqs: &[(BlobId, u64, u32)], sink: &mut dyn FnMut(usize, &[u8]) -> Result<()>) -> Result<()>;
    fn exists_many(&self, ids: &[BlobId], out: &mut Vec<bool>) -> Result<()>;
    fn delete_many(&self, ids: &[BlobId]) -> Result<()>;
    fn compose(&self, dst: BlobId, from: &[(BlobId, u64, u64)]) -> Result<()>;   // S3 UploadPartCopy, copy_file_range, device copy; Unsupported -> host copy
    fn open_append(&self, id: BlobId) -> Result<Option<Box<dyn BlobAppender>>>;
    fn barrier(&self) -> Result<()>;
}

// C: the device-resident object engine (all of R1-R10)
pub struct Epoch(pub u64);                                                  // fencing token (R4)
pub enum Level { Bytes, Objects, Pipeline }
pub struct EngineInfo { pub level: Level, pub max_batch_items: u32, pub max_batch_bytes: u64, pub max_param_bytes: u32,
                        pub durable_on_return: bool, pub fencing: bool, pub ops: u32, pub ordered_scan: bool }
pub trait ObjectEngine: Send + Sync {
    fn info(&self) -> EngineInfo;
    fn put_batch(&self, ep: Epoch, items: &[PutItem<'_>], out: &mut Vec<Put>) -> Result<()>;
    fn get_batch(&self, ids: &[ObjectId], want: Want, sink: &mut dyn FnMut(usize, Option<&[u8]>) -> Result<()>) -> Result<()>;
    fn contains_batch(&self, ids: &[ObjectId], out: &mut Vec<bool>) -> Result<()>;
    fn barrier(&self, ep: Epoch) -> Result<()>;
    fn verify_batch(&self, ids: &[ObjectId], out: &mut Vec<VerifyResult>) -> Result<()>;        // Unsupported -> host
    fn gc_begin(&self, ep: Epoch) -> Result<GcId>;
    fn gc_feed(&self, g: &GcId, sorted_live: &[ObjectId]) -> Result<()>;                         // ascending; many calls (R7)
    fn gc_mark(&self, g: &GcId, roots: &[(ObjectId, RootKind)]) -> Result<()>;                   // optional: device walks our trees
    fn gc_finish(&self, g: GcId, pace: GcPace) -> Result<GcStats>;                               // sweep + compact on the engine
    fn ingest(&self, ep: Epoch, p: &IngestParams, stream: &[u8], carry: &mut Vec<u8>, out: &mut Vec<ChunkRef>) -> Result<()>; // optional (Level::Pipeline)
}
// `Want { Stored, Raw, RawVerified }`: the device may decompress and verify (R9: the host can still do both).
```

Callbacks that remain are **sinks inside one call** (`get_batch` returns the batch to the caller); no call goes back to the host per object.

**Layering with a device in the stack.** `ObjectEngine` is the one trait SliceFS core calls (it replaces the single-object `ChunkBackend` of the first sketch). Two implementations:
- `HostEngine<B>`: today's `ChunkStore` (host index, packs, GC, mmap, flock inside) on a lower layer `B` (or `A`); the host fallback for every optional op is its own code. This is the local backend and the S3 backend.
- `DeviceEngine`: a vendor or downloaded program pipeline (Copy in, Execute, Copy out) over SLM and an LBA/ZNS namespace; it reports `info()` and sets bits in `ops` for the operations it has. A device that has only level F offers `BlobStoreBatch` and runs under `HostEngine`.

So "C over B" is the stack that can later host a device at every level. The finalist the scoring may pick is therefore a **pair** (the engine trait on top, the blob and ref and log traits below), and the milestone has to decide whether to integrate both layers or to integrate the top one over the existing `PackIo`. That is the question the NVMe criterion adds to the ADR.

### Scored criterion: "NVMe 2.0 fit (device-resident)"

Score each design 0-5 on five sub-criteria. The bench driver and the conformance suite compute them; no device is needed.

| Sub-criterion | How it is measured | Pass looks like |
|---|---|---|
| N1 Batch granularity | count of **calls per operation** for put 1,000 chunks, read 1,000 chunks, sweep 1M objects, compact 100 packs, verify a store | a call count that does not grow with the number of objects (items per call near `max_batch_items`) |
| N2 No host-only assumptions | a lint of the contract (no `Path`, `mmap`, `flock`, `&mut` handle, callback per object) plus the device mock rejecting any call that needs them | the mock backend implements the whole contract without a file system |
| N3 Host/device split | the share of `ChunkStore`-level code that must move for a device implementation (list the functions) and whether policy crosses as parameters and data | policy stays in the host crates; the device-side function list is a closed set |
| N4 Fallback and verification | with each offload op set to **refuse**, to **fail**, to **return a wrong result**: the host fallback finishes the operation, or the host spot check catches the wrong result | no data loss; wrong result detected before a delete |
| N5 Data moved | bytes that cross the host/device boundary versus bytes moved inside the device, for scrub, compaction and sweep on a fixed store | device-internal bytes dominate on the offload ops; the host-only run equals today's bytes |

### How a prototype proves it without a device

Two **mocks in `lab-world`** (user-space, in memory; they are conformance targets and counters, **not** a simulator phase and not timing models):

1. **`DeviceMock` (compute offload).** SLM as a bounded RAM buffer, an LBA/ZNS namespace as an in-memory zone array (append-only per zone, zone reset), `Memory Copy` in and out with counters, a program registry (our own Rust functions registered as device-defined programs, selected by operation), unordered execution (a seeded shuffle of queued commands), parameter and range limits taken from `info()`, **volatile SLM** lost at `crash()`, and fault knobs: refuse a program, fail a program, return a wrong result, return `Busy`. It reports host-bytes versus device-internal bytes and the command count per operation.
2. **`KvLowerMock` (stock KV as a lower layer).** A key-value map with the limits of the spec (key at most 16 bytes, a value limit per format, `SIKE` and `SINKE`, per-key atomicity, Retrieve returning a prefix, **List in an order that changes after every Store or Delete**, Flush as the durability point, `crash()` dropping unflushed Stores). It is a lower layer for `B` (blobs and head as above) and for a C adapter, and it makes any reliance on list order, ranged reads, CAS or multi-key atomicity fail a test.

Both attach to the same `FaultWorld` so one `crash()` covers them. Cost: about 600 lines for both, once, shared by the three prototypes. The matrix grows from 3 designs by 3 backends to 3 designs by 3 backends plus two mock lower layers, run **for conformance and counters only** (no wall-time bench).

### What this changes in the scoring and the hypothesis

- The earlier hypothesis "B wins" was made without this criterion. With it, **C in its batch form scores highest on N1 to N5** (it is the only design whose contract can live on a device at level O or P) and B scores well at level F and as the layer below a `HostEngine`. A scores lowest. The earlier objections to C stay (the trait is wide, `ChunkStore` has about 25 maintenance methods, the GC-versus-dedup-hit protocol is part of the contract): the batch `ObjectEngine` must solve them by `gc_begin`/`gc_feed`/`gc_finish` and the touched-set rule of today's `ChunkStore`.
- So the realistic ADR options are: **B alone** (smallest local change, byte-level offload only), **C over B** (the engine trait on top, `HostEngine` on B; most work, best device fit), or **C over today's `PackIo`** (the engine trait now, the lower traits later). The scores decide; the pre-registered rule should give N1 to N5 a weight the owner sets before any prototype runs. My weighting suggestion: 20% of the total, so that a design that fails N2 or N4 cannot win on speed alone.
- Not decided here: the weight of NVMe fit against crash semantics and code impact, and whether the integration in this milestone includes the engine layer. Both are for the owner (D6, D7).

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
2. **Lab skeleton, facade, fault world, conformance suite.** `lab-core`, `lab-world` (extends the `MemIo` model: dirty and durable bytes, one `crash()` over blob, ref, log, local), `lab-conformance`, `lab-s3` against MinIO (CAS check), `lab-bench` with counters and the baseline workload. Also `FilesOverBlobs`, the shared S3 path for A and C, and the two small mocks `DeviceMock` and `KvLowerMock` (about 600 lines, once; conformance and counters only, no simulator).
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
- **NVMe spec facts are from my own text extraction** of the ratified PDFs (KV 1.4, Computational Programs 1.3, SLM 1.3): lossy, tier LOW by the seam (key limit and `SIKE` are MEDIUM, confirmed in search snippets of other revisions). Re-read the PDFs before the ADR for: Store durability versus Flush, whether Retrieve has an offset, the Execute Program parameter limits, and whether a program may touch an LBA namespace directly (the text read says programs use SLM and the host copies data in and out).
- **No standard program exists** (the PUID registry is a placeholder in rev 1.3): "our store on the device" means a vendor or eBPF-class program; whether eBPF can host a store (bounded loops, no heap) is not established. The contract only requires an operation with a host fallback.
- **`p`, the hashing share of write time, is not measured** (open in `docs/research/nvme2.md`); it decides whether `ingest` is worth a level at all.
- **Value of pushdown at today's scale** is low for exists and index lookup (the host index is 2.2-3.3 B per object); the high-value pushdowns are compaction, scrub and sweep at the 1B-object goal.
- The compile check covered trait shape and object safety only; the sketches are not semantically checked.

## Sources

- Code read for this file: `crates/chunk-store/src/{pack_io,mem,retry,lib,index,run,locality,extsort}.rs`, `crates/metadata/src/{wal/mod,segment/mod,segment/switch,segment/writer,mount_lock,store_io}.rs`, `crates/slicefs-cli/src/{content,header,roots,ctl,online_gc,gc_pacing,mount}.rs`, `crates/slicefs-traits/src/*`. HIGH.
- `docs/design/chunk-store.md`, `store-format.md`, `write-log.md`; `docs/research/nvme2.md`, `arena-spikes.md`. HIGH (project documents, dated 2026-11).
- [Amazon S3 conditional writes (AWS docs)](https://docs.aws.amazon.com/AmazonS3/latest/userguide/conditional-writes.html), [AWS What's New, August 2024](https://aws.amazon.com/about-aws/whats-new/2024/08/amazon-s3-conditional-writes), [AWS What's New, November 2024](https://aws.amazon.com/about-aws/whats-new/2024/11/amazon-s3-functionality-conditional-writes), [Cloudflare R2 conditional operations](https://developers.cloudflare.com/r2/api/s3/conditional-operations/), [OVHcloud S3 conditional writes](https://docs.ovhcloud.com/en/guides/storage-and-backup/object-storage/s3-conditional-writes). MEDIUM (cross-checked).
- [MinIO S3 API compatibility](https://docs.min.io/aistor/developers/s3-api-compatibility/), [MinIO conditional write blog](https://www.min.io/blog/leading-the-way-minios-conditional-write-feature-for-modern-data-workloads). LOW (AIStor docs and a partly out-of-date blog; not verified on the build used in the lab).
- [NVMeVirt, FAST 2023](https://www.usenix.org/conference/fast23/presentation/kim-sang-hoon). LOW for KV-mode limits (not found); not needed any more (no simulator phase).
- [NVMe Key Value Command Set 1.4](https://nvmexpress.org/wp-content/uploads/NVM-Express-Key-Value-Command-Set-Specification-Revision-1.4-Ratified-2026.07.31.pdf), [Computational Programs Command Set 1.3](https://nvmexpress.org/wp-content/uploads/NVM-Express-Computational-Programs-Command-Set-Specification-Revision-1.3-Ratified-2026.07.31.pdf), [Subsystem Local Memory Command Set 1.3](https://nvmexpress.org/wp-content/uploads/NVM-Express-Subsystem-Local-Memory-Command-Set-Specification-Revision-1.3-Ratified-2026.07.31.pdf) (all 2026-07-31). Read through a text-stream decode (lossy). Key limit 16 bytes and `SIKE` also seen in search snippets of revisions 1.0a, 1.0b and 1.2: MEDIUM; the rest LOW.
- Compile check of the trait sketches: scratch crate with its own target dir (not part of the repository); `cargo check` passes, traits used as `dyn`.

---
*Architecture research for: SliceFS v2.5 Storage backends*
*Researched: 2026-12-02*
