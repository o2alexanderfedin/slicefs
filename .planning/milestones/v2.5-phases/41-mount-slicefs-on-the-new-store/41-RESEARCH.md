# Phase 41: Mount SliceFS on the new store - Research

**Researched:** 2026-12-04
**Domain:** moving a Rust FUSE file system (chunk store, prolly metadata, write log, ref registry, mount lock) onto a many-writer object engine (`storage-engine`) with local-disk and S3 backends
**Confidence:** MEDIUM (code facts are HIGH, read this session; the PR sequence, LOC and speed risks are MEDIUM; nothing was built or measured)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

#### Store format
- One engine format for the local disk and for S3. FORMAT gets a new number (10) and an `incompat` flag; the chunk-store pack, `.idx`, `.run`, MANIFEST and TRUST files and the `segments/` head log leave the store. — **Reversibility:** one-way — the on-disk layout and the crash tests change; old stores cannot be read by the new code.
- No migration tool. A store with an older FORMAT is refused at open with a clear message that names the format number. — **Reversibility:** one-way — no users exist (owner: no store backward compat); a copy tool can still be added later if needed, but old stores are not readable in place.

#### Where the code joins
- The `ChunkStore` public API stays and becomes a front over the engine `Writer` and `Reader`, so `metadata`, `prolly` and the FUSE code change little. — **Reversibility:** costly — many call sites in metadata and slicefs-cli depend on the shape of this API.
- SliceFS keeps its own trees: SFM1 file manifests, prolly nodes and `slicefs-commit-v1` objects are stored as engine objects (`put_node` with typed refs). A SliceFS `Refs` implementation tells the engine collector which links to follow; commit parents are weak links and are not followed. — **Reversibility:** costly — the object kinds and their ref lists are persisted in packs.
- Cleanup uses only the engine collector (`storage_engine::collect`), which is safe with many machines. The old metadata mark and the chunk-store sweep (`gc_begin`, `gc_finish*`, punch, compaction, `OnlineGc`) are deleted. — **Reversibility:** costly — the GC protocol records (gc/, tombstones) are persisted and shared between machines.

#### Refs and build
- A SliceFS branch is an engine branch; a SliceFS tag is an engine tag (create-once, delete leaves a tombstone, 24 h grace). Pins and temp refs are engine tags with the reserved prefixes `pin/` and `tmp/`; SliceFS keeps their `expires` and deletes them when they expire. The old registry checkpoint inside the segment `RootUpdate` goes away. — **Reversibility:** costly — ref names and records are persisted in the `name/` and `branch/` spaces and read by other machines.
- S3 support comes in through a cargo feature `s3` on `slicefs-cli`, off by default. `scripts/storage-s3/check-daemon.sh` keeps checking the default build (no aws, tokio, rustls or hyper); a second CI build checks that the `s3` build compiles and passes its tests. — **Reversibility:** costly — release builds and the daemon dependency rule depend on it.

#### Mount behavior
- A writable mount writes the branch named after the host name by default; `--branch NAME` overrides it. If another live writer holds the branch, the lease refuses the mount with a clear error (BranchBusy).
- A read-only mount of another machine's branch follows new commits: it checks the branch head every N seconds and shows new commits. The interval is a mount option with a default chosen in planning. An open file handle keeps reading the commit it was opened on (the reader holds that commit), so a reader never sees a file change under an open handle.

#### Decided autonomously
- [Locks] Q: "How do engine locks fit the lock ranks?" → Selected: "Engine locks rank below Rank::Store; no engine call runs while a Rank::Store lock is held; a debug check enforces it" — internal code, no persisted state.
- [Order of PRs] Q: "In which order does the work go?" → Selected: "1 chunk-store over the engine, 2 metadata objects, 3 head and segments become branch commits, 4 mount lock becomes the writer lease, 5 S3 in the mount, 6 two-machine Docker test; one component per PR" — only the order of work.
- [Faults] Q: "How do the MemIo fault tests move?" → Selected: "Each MemIo fault switch of the Phase 37 inventory moves to the in-memory backend of crates/storage, each with a test that fails when the fault is removed" — test code only.
- [Two-machine test] Q: "How is it built?" → Selected: "Docker Compose: two SliceFS containers plus VersityGW, then again with RustFS; runs on main and by hand" — a test script.
- [Open time and memory] Q: "Add a local index cache now?" → Selected: "No; measure open time and peak memory first, add a cache only if the Phase 41 limits fail" — can be added later with no format change.
- [Write log] Q: "Which write log?" → Selected: "storage_engine::BranchLog (a local FileJournal per branch, set aside when another writer superseded it)" — matches D1/D2 and exists already.

### Claude's Discretion
- The default poll interval of a read-only mount that follows new commits.

### Deferred Ideas (OUT OF SCOPE)
- A local index cache for faster open on large stores (only if the limits fail).
- A remote write log (store-durable fsync on S3).
- Runs against real AWS S3.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| INT-01 | The chosen traits are in the product code (in `chunk-store` unless the ADR says otherwise), with the local FS backend as an adapter over today's `FileIo` and no behavior change. | CONTEXT replaces this: the product traits already exist in `crates/storage` + `storage-engine`; "adapter over `FileIo`, no behavior change" is not what is built. See "Requirement text that CONTEXT overrides" (needs an amendment). Support: PR 0a (crate split), PR 1 (front). |
| INT-02 | Pack, Idx, Run, Manifest and Trust files move behind the traits one kind at a time, each step in its own PR with all tests green. | CONTEXT replaces this: these files leave the store (LSM index, locality cache, trust are deleted, not moved). Sequence in "PR sequence"; amendment needed. |
| INT-03 | The fault mock runs the new traits and keeps every `MemIo` fault switch from the BASE-02 inventory; each switch has a test that fails when the fault is removed. | "Fault-switch ledger" (22 rows: 9 direct, 11 re-targeted, 2 with no target because punch is deleted). New `MemShared` backend (PR 0f). Owner must accept the 2 retired rows and the changed model rules. |
| INT-04 | A fault mock for the log side exists before the log moves. | `MemStore` already implements `Journal` with fault ops (`Append`, `JournalSync`, `JournalRead`, `DropBefore`) and a `crash`; `BranchLog` hard-codes `FileJournal`, so PR 0d makes it take `Arc<dyn Journal>`. |
| INT-05 | The write log, segments, head switch, FORMAT header and mount lock go behind the traits (the log as a local journal), one component per PR; the mount lock becomes a writer fence with no exists-then-write race; the crash tests and the Docker kill tests pass. | PR 3 (head, WAL on `BranchLog`), PR 3b (FORMAT as a create-once tag), PR 4 (lease). #313 fix must land before PR 3 (PR 0d). "Crash tests" section. |
| INT-06 | No backend call runs under `Rank::Store` or a higher lock rank. | `apply_lock` is `Rank::Store` and is held across node reads and puts (flush, commit): it must be re-ranked or narrowed. Debug check in the front. "Lock ranks" section. |
| INT-07 | No trait method or default reads or writes a whole file in RAM; the bounded-memory test runs on every backend. | `SharedPacks::write(name, &[u8])` takes a whole pack (at most 32 MiB by `Tuning`, 64 MiB by backend): bounded by a constant, not by file size. Needs an owner reading of "file". New engine-level bounded-memory test (the existing one targets the old `Packs` trait). "Risks" section. |
</phase_requirements>

## Summary

The engine, the local backend (`SharedDir`) and the S3 backend (`S3Store`) exist and are used by `slicefs-store` only. The daemon (`chunk-store`, `metadata`, `slicefs-cli`) touches none of them. Phase 41 is therefore a port of three subsystems (object store, head/write log, refs and locks) plus a test-infrastructure port (about 2,300 tests, of which about 30 files use `MemIo`). Reading the code showed that the CONTEXT plan is feasible, but it hides **eight blockers** that need their own PRs or owner decisions before the "one component per PR" order of CONTEXT can start. They are listed in "Blockers the planner must schedule" below; the first two decide the whole sequence.

The biggest design finding is about **refs**. The engine collector only follows links that `Refs::refs(kind, bytes)` can read from the bytes of ONE object. Three SliceFS objects hold links inside bytes that today go through FastCDC chunking (`put_value`): the per-inode manifest list (a flat list of 33-byte keys, read in windows by `for_each_manifest_key`), the root record, and the commit object. A 33-byte key can straddle two chunks, so these cannot be described to the collector. They must become single engine objects (root record, commit: both small and bounded) or a paged tree (manifest list). Prolly tree nodes and SFM1 manifest nodes already are single objects with known child ids at write time, so `put_node` can get its refs there.

The second finding is about the **sequence**. After "PR 1: chunk-store over the engine" the objects are in engine packs while the head is still in `segments/`; the old GC cannot run (no `PackIo` files) and `collect` has no roots. The only safe bridge is: engine packs are durable after `flush`, the tag-less `Writer` reads every listed pack, and **GC is off between PR 1 and PR 3** (no deployments exist, so no one is harmed). FORMAT 10 flips in PR 1.

**Primary recommendation:** Do the 6 engine/test-infrastructure PRs of "PR 0" first (crate split, `Writer::get`, background seal, `dyn Journal` + #313 takeover, in-memory shared backend, fork/adopt). Then follow the CONTEXT order but split PR 1 in two (add the engine-backed front beside the old store, then switch and delete) and PR 3 in four (head and WAL, refs, collector, scrub). Resolve the 7 questions in "Open Questions" by the PR named in each (Q2 is needed by PR 1b, Q1 and Q3 by PR 3a/3b, Q6 by PR 1a).

## Blockers the planner must schedule

| # | Blocker | Evidence | Where it lands |
|---|---------|----------|----------------|
| B1 | **Cargo cycle.** `storage-engine` depends on `chunk-store` (`ObjectId`, `Blake3_256`, `ObjectHasher`, `ChunkProfile`, `CHUNK_MAX`, `ID_LEN`, and `extsort` in the collector). `ChunkStore` cannot front the engine until those leave `chunk-store`. | `crates/storage-engine/Cargo.toml`: `chunk-store = { path = "../chunk-store" }`; uses at `store.rs:6`, `build.rs:15`, `collect.rs:13-15` `[VERIFIED: read this session]` | PR 0a |
| B2 | **The engine `Writer` has no read method.** SliceFS reads back chunks it just wrote (write then read a file; the metadata flush reads nodes it wrote). A `Reader` sees only `commit.packs`; the open pack is in RAM. | Whole of `writer.rs` read: pub methods are `open`, `open_branch`, `id`, `head`, `refresh`, `stream`, `put`, `put_node`, `pin`, `flush`, `renew`, `hold`, `publish`, `commit`, `close`; no `get` `[VERIFIED: writer.rs:1-1101]` | PR 0b |
| B3 | **Links inside chunked values.** Manifest list, root record and commit hold keys in bytes that `put_value` cuts with FastCDC. `Refs::refs` sees one object. | `manifest.rs` ("stored in FastCDC chunks (`store_io::put_value`)"), `for_each_manifest_key` reads a `FileReader` in windows of `KEY_BYTES` entries `[VERIFIED: manifest.rs:9-11, store.rs:2673-2688]` | PR 2 |
| B4 | **`MemStore` is not a backend for the engine.** It implements `Packs`, `Roots`, `Journal` (one-writer traits). The engine needs `SharedPacks` + `Values`. Only `SharedDir`, `S3Store` and the sim `Host` implement those. The locked "Faults" decision ("in-memory backend of crates/storage") needs a new in-memory implementation. | `impl SharedPacks`/`impl Values` found only in `shared_dir.rs:187,307`, `storage-s3/src/shared.rs:77,140`, `conformance/sim.rs:449,501` `[VERIFIED: grep this session]` | PR 0f |
| B5 | **`BranchLog` hard-codes `FileJournal`** and uses `std::fs` for the aside rename; INT-04 needs an injectable journal. | `branch_log.rs:26-29` `pub struct BranchLog {` ... `journal: FileJournal,` `[VERIFIED: branch_log.rs:26-35]` | PR 0d |
| B6 | **#313: a remount of the own branch after a crash waits up to 15 min.** `crash.sh` kills and remounts every round, so every crash test stalls. | See "#313" section | PR 0d (before PR 3) |
| B7 | **Refs that the engine cannot express**: tag props (`root set/unset`, `default`), a tag or pin of an existing commit of another branch (no fork/adopt API; `Commit.packs` would lack the packs of that commit), `clone`, prefix lookup by ID. | `Tag` is create-once `store.rs:270-285`; `publish` builds `packs` from this writer's `base`+`hits`+`own` only `[VERIFIED: writer.rs:677-716, 729-777]`; grep for `adopt|fork` in `storage-engine/src` found nothing | owner decision (Open Q1) + PR 0e |
| B8 | **INT-06 is false today.** `apply_lock` is created with `lk(())` = `Rank::Store` and `flush_trees`/`begin_commit` hold it across node reads and puts. | `store.rs:261-262` `fn lk<T>(v: T) -> sync::Mutex<T> {` / `sync::Mutex::new(Rank::Store, v)`; module doc `store.rs:20-21` "it holds `apply_lock` (`try_lock`) across its node reads and puts" `[VERIFIED: read this session]` | PR 1b + PR 3 |

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Object bytes (chunks, SFM1, nodes), dedup, pack storage | `storage-engine` (Writer/Reader) over `SharedPacks` | `chunk-store` front keeps `put/read/contains` API | Locked: engine owns placement and index. |
| Object kinds and link lists (`Refs`) | New `SliceRefs` in `metadata` (kinds for chunk, SFM1, commit, root record, five prolly maps, manifest page) | `chunk-store::file` knows SFM1 refs | The collector needs refs from bytes alone; prolly and SFM1 parsers live in `prolly` / `chunk-store`. |
| Head, write log, cover | `BranchLog` (local `FileJournal`) + engine branch commit | `metadata::wal` strategies stay above it (queue, buffering) | D1/D2. |
| Refs (branch, tag, pin, temp) | Engine names (`branch/`, `name/` spaces) | `metadata::registry` becomes a thin mapper + `expires` sweeper | Locked. |
| Store identity (FORMAT) | Create-once engine tag `sys/format` (proposal, Open Q3) | `slicefs-cli::header` parses it | S3 needs it too; the engine has no generic value `Space`. |
| Writer fence | Engine branch lease (`open_branch`, `BranchBusy`) | local flock of `BranchLog` | Replaces `mount.lock`. |
| Cleanup | `storage_engine::collect` run by the mount (online) or `slicefs gc` (offline, no mount needed) | — | Collector is multi-machine safe. |
| FUSE, inode logic, `ctl/` spool, flock on `roots/`, statfs | `slicefs-cli` (host-local, D8) | — | Stays local by contract. |
| S3 client | `storage-s3`, only under cargo feature `s3` | — | `check-daemon.sh`. |
| Read-only follow of another machine's branch | `Reader::open_branch(hold=true)` + poll thread in `slicefs-cli` | `DictMetadataStore::load_from_root` per commit | Locked mount behavior. |

## Standard Stack

### Core (all already in the workspace)
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `storage` | 0.1.0 (path) | `SharedPacks`, `Values`, `Journal`, `SharedDir`, `MemStore` | Product crate, edition 2021, only dep `crc32c` `[VERIFIED: crates/storage/Cargo.toml]` |
| `storage-engine` | 0.1.0 (path) | `Store`, `Writer`, `Reader`, `BranchLog`, `collect`, `Refs` | Locked (ADR 0001) |
| `storage-s3` | 0.1.0 (path) | `S3Store` (private tokio runtime, blocking API) | Optional, under feature `s3` only |
| `libc` | workspace | host name (`gethostname`) for the default branch name | Already a dependency of `slicefs-cli` and `metadata` |

### Supporting
| Library | Version | Purpose | When to Use |
|---------|---------|---------|-------------|
| `blake3`, `zstd`, `crc32c` | workspace | already used by engine | no change |
| New crate `object-core` (name is the planner's) | new, path | `ObjectId`, `ObjectHasher`, `Blake3_256`, `ChunkProfile`, constants, `extsort` | PR 0a; breaks the cycle B1 |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| New `object-core` crate | Move `ObjectId` etc. into `storage` | `storage` has no `fastcdc`/`sha2`; `ChunkProfile` needs `fastcdc`. A new crate keeps `storage` tiny. |
| New `object-core` crate | Make the engine own `ObjectId`, `chunk-store` depend on the engine | Works, but `chunk-store` then re-exports from a big crate; `prolly` (which uses `chunk_store::ObjectId`) would pull the engine. |
| New in-memory `MemShared` (PR 0f) | Use the engine sim `Host` for all tests | `Host` is a scheduler for actors (`Sim::run`); plain unit tests of `prolly`/`metadata` (about 30 files use `MemIo`) need a plain in-RAM store. |

**Installation:** no package is installed. `slicefs-cli` gets path dependencies `storage`, `storage-engine` and, behind `s3`, `storage-s3`.

**Version verification:** not applicable (no external package added). `cargo tree` check of the default daemon build is `scripts/storage-s3/check-daemon.sh`.

## Package Legitimacy Audit

No external package is added by this phase. All new dependencies are workspace path crates. The host name comes from `libc::gethostname` (`libc` is already a workspace dependency of `slicefs-cli`).

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| (none) | — | — | — | — | — | — |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none
The `slicefs-cli` default build must still pass `check-daemon.sh`: its path to `storage-engine` brings `blake3`, `zstd`, `crc32c` only (`storage-engine/Cargo.toml`, read). `aws-*`, `tokio`, `rustls`, `hyper` appear only through `storage-s3`, behind `s3`.

## Architecture Patterns

### System Architecture Diagram

```
FUSE request (slicefs-cli handlers)
   |  write: Op record                          read: FileReader / prolly Ctx
   v                                              |
 WalStrategy queue (metadata, Rank::Store,        |
 memory only: append -> Lsn)                      |
   |  write_out (no store lock held)              |
   v                                              v
 BranchLog.append/sync  (local FileJournal)   ChunkStore front (chunk-store crate)
   ^                                           put / read / contains / sync
   | replay at mount (Lsn > cover)                |            |
   |                                              v            v
 commit timer / fsync-commit ------------>  engine Writer   engine Reader (per commit, shared)
   |  1 flush objects (seal pack, S3 PUT)      put/put_node     get_many
   |  2 BranchLog.commit(root=commit obj,       get (PR 0b)       |
   |    kind=K_COMMIT, cover=lsn)                 |               |
   |  3 branch record CAS (Values.swap)           v               v
   v                                         SharedPacks (SharedDir | S3Store)
 engine branch <host>  <--- lease renew thread (30 s)      Values: name/ branch/ lease/ gc/ moved/
   ^                                                              ^
   | read-only mount of another branch: poll head every N s ---   |
   |  Reader::open_branch(hold=true); swap DictMetadataStore      |
 collect(store, SliceRefs, opts)  <-- online thread in the mount, or `slicefs gc` (no mount needed)
```

### Recommended Project Structure
```
crates/
├── object-core/          # NEW (PR 0a): ObjectId, ObjectHasher, Blake3_256, ChunkProfile, extsort
├── storage/              # + MemShared (SharedPacks+Values with fault switches), fd cache in SharedDir
├── storage-engine/       # + Writer::get, background seal, BranchLog over dyn Journal, same-host takeover, fork/adopt
├── chunk-store/          # ChunkStore front (engine-backed) + file.rs (SFM1) + sync.rs (lock ranks); LSM/idx/run/trust/punch/retry/pack_io/mem deleted
├── metadata/             # SliceRefs (kinds), paged manifests, root record + commit as single objects, wal queue over BranchLog, ref mapper; segment/, gc/, rehash/, mount_lock deleted
└── slicefs-cli/          # store spec parser (dir | s3://), mount on branch, follow poller, gc/scrub on collect; rehash, online_gc spool, gc_pacing pieces deleted
scripts/docker-linux-test/two-machine.sh + compose file   # PR 6
```

### Pattern 1: Object kinds and refs written at put time
**What:** `Writer::put_node(data, refs)` pins each ref (must be stored by this writer or be a hit in a known pack) and then puts the bytes. The engine stores no kind with the object (`Loc.kind` is the compression flag, `pack.rs:26-36`); kind flows down from `Commit.kind` through `Refs::refs`. So the writer and `Refs` must agree on one function `refs_of(kind, bytes)`.
**When to use:** every SliceFS object that holds keys.
**Proposed kinds** `[ASSUMED]` (planner may renumber; they are persisted):
| Kind | Object | Links (child kind) |
|------|--------|--------------------|
| 0 | chunk (user data) | none |
| 1 | SFM1 manifest node | level 0: entries are kind 0; level > 0: entries are kind 1 |
| 2 | commit (`slicefs-commit-v1`, at most `MAX_COMMIT_BYTES`, about 73 KiB `[VERIFIED: commit.rs:40 `pub const MAX_MESSAGE: usize = 64 * 1024;`, commit.rs:47 `MAX_COMMIT_BYTES = FIXED + u8::MAX as usize * KEY_BYTES + MAX_MESSAGE`]`) | tree root record (kind 3); parents are NOT followed (weak) |
| 3 | root record (fixed `root_rec::SIZE`) | five map roots (kinds 4..8) |
| 4..8 | prolly node of manifest / refcounts / xattr / inode / dir map | internal: children same kind; leaf: manifest map -> manifest page root (kind 9); xattr map -> spilled value (kind 1) when `XattrValue::Spilled`; others none |
| 9 | manifest page (new) | level 0: content keys (kind 1); level > 0: pages (kind 9) |
| 10 | FORMAT text (Open Q3) | none |

**Rule against kind confusion:** the collector queues `(id, kind)` pairs, so one id reached under two kinds is parsed under both `[VERIFIED: collect.rs:869-890, `for (id, kind) in self.refs.refs(kind, &data)? {` at line 888, called once per queued (id, kind) pair; strict mode returns the error]`. Make the leaf shapes disjoint (manifest leaf: 8-byte key + 33-byte value; xattr: key at least 9 bytes; refcount/inode/dir leaves return no refs without parsing) and add a test that parses a node under every wrong kind.
**Example (skeleton, planner to complete):**
```rust
// Source: crates/storage-engine/src/store.rs (trait Refs), build.rs BuildRefs as the model
pub struct SliceRefs;
impl storage_engine::Refs for SliceRefs {
    fn refs(&self, kind: u8, data: &[u8]) -> storage_engine::Result<Vec<(ObjectId, u8)>> {
        match kind {
            K_CHUNK => Ok(Vec::new()),
            K_SFM => chunk_store::file::sfm_refs(data),        // level 0 -> K_CHUNK, else K_SFM
            K_COMMIT => commit_refs(data),                      // tree only, never parents
            K_ROOT => root_refs(data),                          // five map roots
            K_MAP_MANIFEST..=K_MAP_DIR => prolly_refs(kind, data),
            K_MANIFEST_PAGE => manifest_page_refs(data),
            _ => Err(storage_engine::Error::Corrupt(format!("unknown kind {kind}"))), // `Corrupt(String)` is at error.rs:26 [VERIFIED]; "not knowing is no reason to delete" is the comment of build.rs BuildRefs
        }
    }
}
```

**How the kind reaches a node write.** The front takes an `Arc<dyn Refs>` at open and gets one new method `put_kind(kind, bytes)`: it computes `refs = refs.refs(kind, bytes)` with the SAME `SliceRefs` object that `collect` uses, then calls `Writer::put_node(bytes, &refs)` (kind 0 calls plain `put`). Writers: `chunk-store/src/file.rs:191-194` (`put_node` of SFM1, kind 1) and the two prolly writes `prolly/src/tree.rs:152` and `tree.rs:316` (`store.put(&bytes)?`, `store.put(&encode_leaf(&[]))?`) `[VERIFIED: grep this session]`. `prolly::Ctx` (`cache.rs:152-155`: `pub struct Ctx<'s> { pub(crate) store: &'s ChunkStore, pub(crate) cache: Option<&'s NodeCache> }`) gets a third field `kind: u8` (the map kind, set by `pmap` for each of the five maps; default 0 for the unit tests of `prolly`), and those two sites call `store.put_kind(ctx.kind, &bytes)`. Prolly already knows a node's children at encode time (`encode_internal(level, children)`); the front re-derives them from the bytes, which costs one parse per node write and removes any chance of a writer and `Refs` disagreeing. Root record, commit and manifest page writes (PR 2) call `put_kind` with their own kinds.

### Pattern 2: ChunkStore front API map
Today `ChunkStore` has about 70 public methods; non-test callers outside `chunk-store` use about 68 call sites of these (grep this session). The front keeps:

| Today (`ChunkStore`) | New (engine) | Note |
|---|---|---|
| `put(&[u8]) -> ObjectId` | `Writer::put` (or `put_node` when refs are known) | `FileWriter::cut` and `put_node` in `file.rs` call `store.put`; SFM1 nodes know their entries, so pass refs there `[VERIFIED: file.rs:191-194]` |
| `read(&id)`, `get`, `try_contains`, `contains`, `stored_len` | `Writer::get` (PR 0b) on a writable mount; shared `Reader` views on a read-only mount | read-your-writes needs the open-pack buffer |
| `sync()` | `Writer::flush` (seal the open pack); durable when the pack write returns Ok | commit then calls `BranchLog::commit` |
| `close()` | `Writer::close` (lease released) | |
| `profile()`, `hasher()`, `zero_chunk()` | constants of `object-core` | engine fixes BLAKE3-256 and 4/8/32 KiB `[VERIFIED: pack.rs:45-47 `pub fn object_id(data: &[u8]) -> ObjectId { Blake3_256.id(data) }`]` |
| `FileWriter`/`FileReader`/`splice`/`file_objects` | unchanged logic over the front | only `put` of nodes gains refs |
| `gc_begin`, `gc_finish*`, `exact_mark`, `live_vector`, `gc_sorter`, `punches_holes`, `merge_index_*`, `request_index_rebuild`, `index_info`, `locality_stats`, `wait_index_*` | deleted | |
| `set_zstd_level`, `--compression` | no equivalent: engine uses level 1 `[VERIFIED: pack.rs:22 `const ZSTD_LEVEL: i32 = 1;`]` | feature loss unless `Tuning` gets a level (Open Q4) |
| `Options.pack_limit`, space checks (`space_check`) | `Tuning.pack_bytes` (32 MiB) | |

### Pattern 3: write log and commit on `BranchLog`
Today a mutation is `WalStrategy::append` (memory, returns `Lsn`), `write_out` (file), `flush_and_sync` (fsync); a commit does: flush trees, sync chunk store, `install_root(cut, [RootUpdate])` which writes the root into a new segment and deletes old ones. On the engine: keep the `WalStrategy` queue and buffering layer in `metadata` (they carry the LOCK-04 rule and the 4 MiB buffer policy) and replace only the file layer (`SegmentWriter`, reader, switch) by `BranchLog::append/sync`. A commit becomes: flush objects (`Writer::flush`), then `BranchLog::commit(w, root=commit_object_id, kind=K_COMMIT, note, last=Some(lsn_at_cut))`. `commit` covers records up to `last`; later records stay for replay `[VERIFIED: branch_log.rs:165-182 `let upto = last.map_or(self.covered, |l| Lsn(l.0 + 1)); let c = w.commit_at(root, kind, note, Some((self.id, upto.0)))?;`]`. This is the `cut` of #108.
- `RefPut`/`RefDel` records disappear (refs are engine names).
- Replay at mount: `BranchLog::replay` gives records after the covered LSN; `set_aside()` says another machine had the branch in between, and the records must not be replayed onto it (new user-visible message and a `slicefs` command or a doc line to read them with `read_aside`).
- `FileJournal` keeps its own `journal.lock` flock, and `BranchLog::open` also takes `{key}.lock` `[VERIFIED: branch_log.rs:74-77, journal.rs:125-126 `File::create(dir.join("journal.lock"))` and `lock.try_lock()`]`.
- A failed journal sync makes every later change fail until reopen (`journal.rs` header: "After a failed sync each call that changes the journal fails until the next open"); the mount must map that to the same "stop writes until remount" behavior that `a_failed_chunk_store_sync_stops_writes_until_a_remount` tests today.

### Pattern 4: refs on engine names (needs owner decision, Open Q1)
Recommended mapping `[ASSUMED]`: name = `<kind-prefix>/<uuid text>` for pins and temps (`pin/`, `tmp/` per CONTEXT); branches and tags use the user-visible name when one is given, else the UUID text. Properties (`expires`, `default`, props map, `parent`, `created_at`, `name`) go into `Commit.note` at creation. Consequences: tags are create-once, so `root set/unset` on a tag or pin cannot change props; a branch's note changes only at its writer's commit; `default` needs a convention (for example the mounted branch is the default; or `sys/default` tag, which is create-once and so cannot move). `--ttl`/`expires` work (written once). A ref delete frees the name only after a collector watched the tombstone for 24 h (`CollectOptions::tombstone_grace`) `[VERIFIED: collect.rs:47 `tombstone_grace: Duration::from_secs(24 * 60 * 60),`]`; the `RefId` UUIDs keep names unique, user names do not.
`root create` (new branch at an empty commit), `root clone`, `pin add <hash>` and `root commit --snapshot` need a commit that is not the writer's own head. Without a fork/adopt API (PR 0e) the new commit's `packs` list lacks the packs of that commit, and a `Reader` would report "object ... is in no pack" `[VERIFIED: reader.rs:233-235, writer.rs:677-716]`.

### Pattern 5: read-only mount that follows another machine's branch
`Reader::open_branch(store, name, hold=true)` gives a reader pinned to the head commit; `renew()` each `Tuning::renew`. A poll thread (default interval **10 s**, option `--follow-interval SECS`, 0 = off; `[ASSUMED]` default, discretion area) reads `Store::branch(name)` (one GET); on a new `Commit.mark` it opens a new `Reader`, loads `DictMetadataStore::load_from_root(new_root)`, swaps it in and sets FUSE entry/attr TTL no longer than the interval. Open file handles keep an `Arc` of the `Reader` view they were opened on, and the front's `read(id)` tries the newest view and falls back to older live views. **One `Reader` per commit, shared** (never one per handle): `Reader::at` loads the table of every pack in the commit `[VERIFIED: reader.rs:105-119 `r.load(&mut lock(&r.known), r.commit.packs.clone())?;`]`. Each poll costs one GET of the branch record, which contains the head's full pack list at about 5 bytes per pack (`record.rs:141-153`: `self.short(p.num - last);` `self.short(p.len);`, LEB128 delta and length), so 100,000 packs is about 500 KB.

### Anti-Patterns to Avoid
- **One Reader per FUSE handle:** each loads all pack tables.
- **Engine call under a `Rank::Store` lock:** `Writer::put` can seal and upload a whole pack; `Writer::seal` runs the backend write while holding the `open` mutex `[VERIFIED: writer.rs:493-503, 541]`.
- **Calling `S3Store` from a tokio worker:** it owns a private runtime (`storage-backends.md`: "Do not call the backend from a tokio worker").
- **A `Refs` that errors on foreign bytes:** strict collect aborts the whole round.
- **Using the `commit_lock` (Rank::Rename) region to hold a lease renew:** the renew thread must not wait for a commit that waits for the backend.

## Engine gaps (work in `storage`/`storage-engine`)

| Gap | Why it blocks | Rough LOC (+code / +tests) | PR |
|-----|--------------|------|----|
| `Writer::get`/`get_many` (open pack, own sealed packs, index, moved packs) | B2: read-your-writes | 250 / 250 | 0b |
| Seal outside the `open` mutex (swap buffer, bounded in-flight packs, error keeps data) | every put waits while 32 MiB is written and fsynced; QUAL-02 | 200 / 200 | 0c |
| fd cache in `SharedDir::read` (it does `File::open` per read `[VERIFIED: shared_dir.rs:202-206, `let mut file = File::open(&last);`]`) | random reads open and close a file per chunk; today's store keeps up to `MAX_OPEN_PACKS` = 64 handles `[VERIFIED: chunk-store/src/lib.rs:427 `pub const MAX_OPEN_PACKS: usize = 64;`]` | 100 / 60 | 0c |
| `BranchLog` over `Arc<dyn Journal>` (+ aside rename through a small trait) | B5, INT-04 | 150 / 150 | 0d |
| Same-host takeover, wait progress, `--force-takeover` | B6 (#313) | 120 / 150 | 0d |
| `MemShared`: `SharedPacks + Values` in RAM with the switches of the ledger | B4, INT-03 | 500 / 400 | 0f |
| Fork/adopt: `Writer::open_branch_from(name, &Commit)` and `publish_commit(tag, &Commit)` copying `commit.packs` | B7 | 200 / 200 | 0e |
| `Tuning`: zstd level, `pack_bytes` for local vs S3 | `--compression` | 40 / 30 | 1 |
| Engine bounded-memory test (1 GiB stream through the front, 256 MiB read) | INT-07; existing test is for `Packs` `[VERIFIED: crates/storage/tests/bounded_memory.rs:4 `use storage::conformance::bounded_memory;`]` | 0 / 200 | 1 |
| A way for the collector to report lease-loss / progress to the mount | online collector thread | 60 / 60 | 3c |

## Features of today's SliceFS: dead, replaced, or kept

| Feature | Fate | Replacement / handling |
|---------|------|------------------------|
| LSM index (`index.rs`, `run.rs`, MANIFEST, mmap `RunMap`), locality cache (`locality.rs`, `.idx`, TRUST), bloom, punch, compaction, `retry.rs`, `pack_io.rs`, `mem.rs` (`MemIo`), `phv.rs`, `mark.rs` | **dead** about 10,000 LOC of `chunk-store/src` plus 5,489 LOC of `chunk-store/tests` | engine `Index` (RAM + scratch runs), engine `collect` |
| SHA-256 stores (`--hash sha256`), `hash-sha256` flag, `rehash` (`metadata/rehash` 1,591 LOC + `slicefs-cli/rehash.rs` 587 + tests), `TestKeyedBlake3`/`test-hasher` | **dead**: engine is BLAKE3-256 only `[VERIFIED: storage-backends.md:126]` | `object-core` keeps only `Blake3_256`; `seed --hash` removed |
| Non-default `--chunk-profile` | **dead**: engine/`build.rs` use the default profile | refuse at seed; drop `chunks` line and `ro_compat chunk-profile` flag |
| Boundary salt (`--boundary-salt`) | **kept**: a setting of the prolly trees | stored in the FORMAT object (Open Q3) |
| `gc.rs`, `online_gc.rs` spool (`gc.request/running/result/active`), `gc_pacing` | **dead / replaced**: `collect` runs in a mount thread or offline, needs no spool | `slicefs gc [--for SECS]` calls `collect`; the `ctl/` spool stays for ref commands on the mounted branch |
| `scrub` | **rewrite**: walk with `SliceRefs` (`storage_engine::walk`) and verify hashes; today's scrub rides the old mark | PR 3d, 1,536 LOC today to be re-based, not deleted |
| `seed` | **kept**, rewritten: opens the branch, writes the tree through the front, commits, closes | 421 LOC |
| `stats`, `store_usage` (`read_dir` size walks), `statfs` free space of the store path | **adapt**: size from `SharedPacks::each`; for S3 report a fixed large size | |
| Registry (`registry.rs` 1,921 LOC) | **replaced** by engine names (Open Q1) | thin mapper |
| `mount.lock`, `acquire_mount_lock`, `DirtyMount`, flock `lock_write_mount` | **dead**: lease + `BranchLog` flock | PR 4 |
| `roots/<id>.lock` flock, `ctl/` spool, `ctl/server.lock` | **kept** (host-local, D8) | |
| Read-only mount by unknown `ro_compat` flag | **kept** for FORMAT policy, but the normal read-only mount is now `Reader` based | |
| Pins/temp with `expires` sweep | **kept** in SliceFS: a timer lists `pin/` and `tmp/` names, reads `note`, deletes expired | |
| `--cache-size`, `--compression` | accepted/no-op or `Tuning` (Open Q4) | |
| `mount --root REF`, `--commit HASH --temp` (temp branch mount), `mount_target.rs` (614 LOC), rebase (`rebase_step_tests`) | **kept in 3a** on the persistence swap (`switch_head`, `K_HEAD`); **re-done in 3b**: a temp branch is an engine branch `tmp/<uuid>` that the mount opens with `open_branch_from` (PR 0e), a tag/pin mount is a read-only `Reader` mount | needs PR 0e before 3b |
| Offline store flock (`header::lock_write_mount`, `try_lock_offline`, `Flock`) used by `seed`, offline `root` commands, `gc`, `scrub`, `rehash` | **dead for the store**: an offline writer takes the branch lease it needs (`BranchLog::open(branch)`; `BranchBusy` if a mount has it, in which case the command asks the mount through `ctl/` as today); offline `gc`/`scrub` need no lock (`collect` is safe beside writers); `roots/<id>.lock` and `ctl/server.lock` flocks stay (D8) | PR 4 |

## PR sequence (one component per PR, every PR green)

Each PR must pass: `cargo test --workspace`, `scripts/safety/clippy.sh`, coverage floor 95.00 (`scripts/safety/coverage-floor.txt`), and `check-daemon.sh`. Mounts only in Docker.

| PR | Content | Store on disk after the PR | `sync`/crash meaning | GC | FORMAT | +/- LOC (rough) |
|----|---------|----------------------------|---------------------|----|--------|-----------------|
| 0a | `object-core` crate: `ObjectId`, hasher registry, `ChunkProfile`, constants, `extsort`; `chunk-store` re-exports (no call-site churn); `storage-engine` depends on `object-core` | unchanged | unchanged | unchanged | 9 | +80 / -0 (about 1,300 moved) |
| 0b | `Writer::get/get_many`; share read helper with `Reader` | unchanged | engine only | — | 9 | +500 |
| 0c | background seal; fd cache in `SharedDir` | unchanged | engine only | — | 9 | +360 |
| 0d | `BranchLog` over `dyn Journal`; same-host takeover (#313); progress; a per-call `force` flag (`--force-takeover`; not a store-wide `expire`) | unchanged | engine only | — | 9 | +420 |
| 0f | `MemShared` with fault switches + conformance run of the engine suite on it | unchanged | engine only | — | 9 | +900 |
| 0e | fork/adopt API (schedule just before PR 3b) | unchanged | engine only | — | 9 | +400 |
| 1a | `chunk_store::EngineStore` (new front) beside the old `ChunkStore`; parity test suite (put/read/dedup/zero chunk/profile/`FileWriter`/`splice`/errors) run on both; INT-06 debug check `assert_no_store_lock()` in the front | unchanged (old store still used) | — | old GC | 9 | +2,000 |
| 1b | switch every call site to the front, rename it `ChunkStore`, delete the old store, its GC, `metadata/gc` mark, `rehash`, `online_gc` spool, `gc_pacing`, scrub's mark; port `MemIo` tests to `MemShared`; re-rank `apply_lock` (B8); FORMAT 10 + `incompat` flag, old FORMAT refused | FORMAT 10 + engine dirs (`pack/ lease/ name/ branch/ gc/ moved/`) + still `segments/`, `mount.lock`, `ctl/` | `sync` = `Writer::flush`: durable on Ok; head still the old segment log; the writer opens as a tag-less `Writer` and reads every listed pack | **off** (`slicefs gc` says so; objects only accumulate) | **10** | +1,200 / -22,000 (code and tests) |
| 2 | metadata objects: `SliceRefs`; `put_node` with refs for SFM1 and prolly nodes; root record, commit as single objects; paged manifest list; `Refs` tests incl. wrong-kind parse | same layout; object bytes differ (unreleased) | same | still off | 10 | +1,500 / -300 |
| 3a | **Persistence swap only, same semantics.** The head becomes an engine branch commit whose root is a new `K_HEAD` object (the fields of today's `RootState`: owner ref id, head commit key, tree root key, registry checkpoint bytes; refs: commit, tree root, and every commit key that a registry entry targets, so the collector keeps them). `RefPut`/`RefDel` become journal records replayed above the covered LSN, exactly as `scan_store` replays them above the last `RootUpdate`. So `registry.rs`, `roots.rs`, `mount_target.rs` (its `switch_head` writes a `RootUpdate`, `mount_target.rs:253`), `seed.rs:151` and `roots.rs:423` (offline owner-NIL `RootUpdate`) keep working and keep their tests; only the file layer under them changes. Delete `segment/`, the `wal/` file layer (`SegmentWriter`, `SegmentReader`, `switch.rs`). Mount opens `BranchLog::open(host)`, renew thread, `LeaseLost` handling. Interim cap: the checkpoint must fit one engine object (`Tuning::max_object` is 1 MiB `[VERIFIED: store.rs:48-51 `pub max_object: usize,` default `max_object: 1 << 20,`]`), so lower `MAX_CHECKPOINT_BYTES` (today 32 MiB, `registry.rs:219`, which is also above `MAX_ROOT` 16 MiB) to 1 MiB until 3b; at about 100 bytes per ref that is about 10,000 refs, the existing soft limit | `segments/` gone; local journal dir; `branch/<host>` record; `K_HEAD` object | commit = flush + CAS; fsync = journal sync; ref change durable = journal sync | off | 10 | +1,800 / -5,500 |
| 3b | refs on engine names (Open Q1); `K_HEAD` shrinks to the commit alone (`Commit.root` = commit object, kind `K_COMMIT`); `expires` sweep; FORMAT as create-once tag; fork/adopt used by `root create/clone`, `pin add <hash>`; `crash_load refs` actor updated; interim cap removed | `name/`, `branch/` hold refs | ref change durable at CAS | off | 10 | +2,000 / -3,000 |
| 3c | GC: `slicefs gc` and the online thread call `collect(SliceRefs)`; tombstone options (`--for`) | | | **on** | 10 | +600 / -300 |
| 3d | `scrub`, `stats`, `store_usage` on the engine | | | on | 10 | +700 / -900 |
| 4 | mount lock becomes the branch lease: delete `mount_lock.rs`, store flock for mounts, `mount.lock` checks in `gc/stats/scrub/rehash/online_gc` (they ask the lease: `Store::get_branch` has a lease) | no `mount.lock` | | on | 10 | +300 / -600 |
| 5 | S3 in the mount: cargo feature `s3`; `--store s3://BUCKET/PREFIX`, `--s3-endpoint/--s3-region/--s3-path-style/--s3-allow-http/--local-dir`; second CI build | same engine layout in S3 | | on | 10 | +500 |
| 6 | two-machine Docker Compose test on VersityGW and RustFS; kill-and-remount step; bounded-memory run on the emulator | | | on | 10 | +400 (scripts) |

**Why 1 is split:** the old store must be deleted in the same PR that switches the call sites (a type cannot exist twice under one name), and the deletion is 22,000 lines. Landing the engine-backed front first (1a) with a parity suite keeps the risky logic reviewable on its own; 1b is then mostly deletion plus mechanical edits. Coverage: 1a adds covered code; 1b removes code and its tests together (about 5,500 chunk-store test lines, 4,400 slicefs-cli test lines of GC/rehash/profile/header tests, 6,100 metadata test lines partly). Check the floor at the PR 1b merge on the Docker coverage run, not on macOS. If it dips, add tests for the front paths in the same PR.

**Why 3a keeps the registry:** criterion 5 gates every PR on tests and the 95.00 floor. Deleting the ref code in 3a and re-adding it in 3b would leave about 2,000 lines of `roots.rs` and its tests out and break the `crash_load refs` actor in between; a fold of 3a and 3b into one PR would be about +3,800 / -8,500 lines. Carrying the registry as one `K_HEAD` object keeps every ref test green in 3a. The cap is needed because an engine object is at most `max_object` and the old checkpoint cap (`MAX_CHECKPOINT_BYTES`, 32 MiB) is above even the 16 MiB value limit.

**Why GC is off in 1b-3b:** no deployment exists (owner: no store backward compat; no work before needed). The risk is a space leak in a test store only. `collect` cannot run before PR 3a because the engine has no roots (branches/tags) until the head moves.

**Between 1b and 3a durability:** engine packs are durable when `write` returns Ok, so a commit that syncs the front is as durable as before; the old `segments/` head still references objects by key, and the tag-less `Writer` re-lists all packs at open (`Writer::open` calls `refresh`, which reads every listed durable pack table `[VERIFIED: writer.rs:197-209, 374-426]`). A stale `lease/<id>` of a killed tag-less writer stays until a collector expires it (PR 3c).

## #313: remount of the own branch after a crash waits up to 15 min

**Verified cause.** `Writer::open_branch` makes a new random id (`writer.rs:236` `let id = WriterId(store.random()?);`). `take_branch` sees `old.lease` set and calls `dead()` before it may take the branch (`writer.rs:280-286`: `if let Some(l) = &old.lease { let v = ...; if !dead(store, Space::Branch, &key, v)? { return Err(Error::BranchBusy); } finish_tag(store, l)?; }`). `dead()` sleeps `store.t.poll` in a loop while `store.clock.now() - start < store.t.expire` and returns `false` as soon as the value changes (`writer.rs:962-972`). `Tuning::default().expire` is `Duration::from_secs(15 * 60),` (`store.rs:81`). A live writer renews every `renew` = 30 s and changes the value, so `dead()` returns `BranchBusy`; a crashed one never changes it, so the new writer waits the full 15 minutes.

**Fix for Phase 41 (recommended, all three parts):**
1. **Same-host takeover, no wait.** `BranchLog::open` already (a) holds the local flock `{key}.lock` for its whole life and fails with `BranchBusy` when another process on this host holds it (`branch_log.rs:74-77`: `match lock.try_lock() {` ... `Err(TryLockError::WouldBlock) => return Err(Error::BranchBusy),`), and (b) keeps in the journal note the ids of the last 16 writers that used this journal (`branch_log.rs:23` `const WRITERS: usize = 16;`, and `last => f.writers.contains(&last),` at line 92). So: lease id in this journal's `writers` + this process holds the flock => the lease owner is a dead process of this host and journal. Change: give `Writer::open_branch` a second callback `own: &dyn Fn(WriterId) -> bool`; in `take_branch`, skip `dead()` when `own(l.id)`; still call `finish_tag`. About 40 lines in the engine and 10 in `BranchLog::open`.
   Why this is safe `[ASSUMED, planner must have the engine author or protocol doc A-rules confirm]`: a flock is released by the kernel when the process dies, so nobody on this host can still be the writer. A request of the dead process that is still on the wire can land late, but its lease swap is a compare-and-swap on a version that the takeover changes (so it fails), and a late pack write has a name nobody reuses (`storage-many-writers.md` backend rule 5). A different journal directory on the same host does not match `writers`, so it falls back to the wait. **A case that defeats the proof:** a journal directory that was cloned or restored from a backup onto a second host (or a second container) while the original writer still lives on the first host, against the same S3 store: the writers list matches, the flock is free on the second host, and the live remote writer would be taken over. Its next renew or commit then fails (`CasConflict`, `LeaseLost`), so data stays consistent, but the live mount is evicted. Mitigation: store a host id (random, written once at `<local-dir>/HOST`) in the journal note and match it too; a copied directory carries the same id, so also refuse a takeover when the lease was renewed within the last `renew` seconds (one read of the branch value, 30 s).
2. **A shorter wait and a visible one when the same-host proof is missing** (host disk lost, container started without its volume): a progress callback in `dead()` (`Store` field `on_wait: Option<Arc<dyn Fn(Duration, Duration)>>`) so the mount prints "branch NAME is held by writer ID, waiting up to 15 min for it to renew; use --force-takeover if that process is dead"; and `--lease-expire SECS` (storage-cli already has `--expire`: `storage-cli/src/main.rs:161-163`: `t.expire = Duration::from_secs(at.expire);`, `t.renew = t.renew.min(t.expire / 10);`, `t.poll = t.poll.min(t.expire / 20);`).
3. **`--force-takeover`** must be a parameter of that one `take_branch` call, **not** `Tuning.expire = 0`. `expire` is a store-wide value: the collector also reads it (`collect.rs:157` `while store.clock.now() - start < store.t.expire {` and `collect.rs:475` `if now - w.since < self.store.t.expire {`), so a `Store` with `expire = 0` would let the mount's own online collector expire the live leases of other machines. Add `force: bool` to `open_branch` (skip `dead()` for this call only). The old writer's next renew or commit gets `CasConflict` -> `LeaseLost`, so no double commit is possible; only its unpublished data is lost `[ASSUMED]`. Owner decision on exposing it (Open Q5). The `--lease-expire` option has the same hazard when it lowers the store-wide value on a mount that runs the collector: apply it to `dead()` only (a separate `Tuning` field `take_wait`) or run the collector with its own `Store` clone.

**Tests (the planner includes these as tasks):**
- Engine unit test in the fault world (`conformance::sim::Host`): writer W1 opens branch B, puts, `KillAfter`/drop without `close`; reopen through `BranchLog::open` on the same local dir must return with a virtual clock advance below `Tuning.poll` (the `Clock` trait is injectable: `Store.clock`). A second test: same branch, a **different** local dir: must wait (assert it sleeps the full `expire` on the virtual clock). A third: a live writer's process holds the flock: `BranchBusy` at once.
- `MemStore` journal faults (INT-04): crash with a torn journal tail, then takeover, then `replay` gives the synced records only.
- Docker two-machine test (PR 6): `docker kill` the daemon container of machine 1 mid-write, restart it with the same volume and remount the same branch; assert the mount is up in under 30 s and the files committed before the kill read back.
- `crash.sh` as is: with the fix in place a remount per round is fast; without it every round would need `--force-takeover` or a 15 min wait.

## Lock ranks (INT-06)

`Rank` is `Head=0, Gate=1, Rename=2, Stripe=3, Cell=4, Short=5, Store=6` `[VERIFIED: sync.rs:204-227]`. Facts found:
- Chunk-store internals are `Rank::Store` and disappear with the old store. The new front owns no ranked lock around engine calls.
- `apply_lock` (metadata, `Rank::Store`) is held across node reads and puts in `flush_trees` and in `begin_commit` (`store.rs:1229,1248,1321,1508`). Every node read can miss the cache and call the backend; every put can seal a pack. **This breaks "no backend call under Rank::Store".** Fix in PR 1b: add `Rank::Apply` between `Short` and `Store` (renumber `Store` to 7; the doc names the number, the code orders by derive) and make `apply_lock` that rank, so the shard locks and tree root locks (still `Store`) may nest under it, and the debug check only forbids engine calls while a `Store` lock is held. `[ASSUMED]` The planner may instead narrow `apply_lock` to the in-memory install only; that is a larger refactor of `pmap`.
- The WAL queue locks (`per_op.rs:83-88`, `buffered.rs:80-83`) are `Rank::Store` and the `writer` lock is held across the segment write: after PR 3a the `BranchLog::append` call must happen with no `Store` lock held. Keep the LOCK-04 pattern: `append` is memory only under the queue lock; `write_out` runs after the request released its locks.
- `commit_lock` is `Rank::Rename`: it may be held across `Writer::flush` and `BranchLog::commit` (engine locks are plain `std::sync::Mutex`, unranked, and the engine never calls back into SliceFS).
- Implementation of the check: `chunk_store::sync::track::held()` already returns the stack in debug builds (`sync.rs` `track::held`); add `pub fn assert_none_at_least(rank)` and call it at every front entry (`put`, `read`, `get`, `sync`, `contains`, `commit`, `collect`) and in the journal calls. Run the whole suite in debug once with the check on to find every violator; expect `apply_lock` regions, the node cache fill path (`prolly::NodeCache` is documented as a leaf with no I/O under it), and pmap flush hooks.
- Engine side: `Writer` lock order is "`open`, then `held`, then `state`" (`writer.rs:90`), and `store_new` calls `seal` (a backend write) with `open` held. PR 0c fixes this so a slow upload does not stall `put` on other threads; this is needed for QUAL-02 as well as for the rule.
- A renew thread must run `Writer::renew` every `Tuning::renew` with no SliceFS lock held; on `LeaseLost` the mount fails writes with EIO and refuses commits (same shape as the failed-sync handling).

## Fault-switch ledger (INT-03)

The 22 switches of `crates/chunk-store/src/mem.rs` (Phase 37 INVENTORY.md, section "MemIo fault switches"). Target backend for all rows: new `MemShared` (`SharedPacks + Values`, PR 0f) for pack/value faults and `MemStore` as `dyn Journal` (INT-04) for log faults; the sim `Host` for crash-timing (`Fate::{Transient, Lost, Late, Kill, KillAfter, KillLate, Stall}` `[VERIFIED: sim.rs:23-39]`).

| # | Switch | Class | New home | Surviving test must assert |
|---|--------|-------|----------|-----------------------------|
| 1 | `set_space_left` | direct | `MemShared::set_space_left(bytes)`: pack write / swap fails with the storage-full kind | a put under a full disk errors, nothing partial, works after the limit is lifted (`a_full_disk_fails_the_put_and_the_store_works_again_after`) |
| 2 | `set_fail_reads` | direct | `MemShared::fail_reads(on)` on `SharedPacks::read` | read error is an error, never wrong data (`a_read_error_gives_no_data_not_wrong_data`, `a_node_read_error_keeps_its_kind`) |
| 3 | `fail_reads_after(n)` | direct | counter on pack reads | error after n reads, once cleared reads work |
| 4 | `clear_fail_reads_after` | direct | same | |
| 5 | `fail_read_once_after(skip)` | direct | one-shot after skip reads | `verify_closure_keeps_an_index_read_error_an_io_error` analog in the `Refs` walk |
| 6 | `take_fail_read_once_after` | direct | returns the remaining count | |
| 7 | `set_fail_syncs` | re-targeted | pack `write` fails (no pack appears) and journal `sync` fails (`MemStore` `Op::JournalSync`, `Sync::Lost`) | `after_a_failed_sync_no_later_sync_reports_success` for the journal; `a_failed_node_sync_fails_the_commit` for the pack write |
| 8 | `fail_next_syncs(n)` | re-targeted | counters on the two above | |
| 9 | `fail_sync_after(skip)` | re-targeted | | `a_failed_chunk_store_sync_stops_writes_until_a_remount` |
| 10 | `fail_next_write_durable(kind, n)` | re-targeted | `kind` collapses: `Pack` -> pack write; others (`Idx`, `Run`, `Manifest`, `Trust`) have no file; branch commit -> `Values::swap` failure (`Op::Swap`) | `a_failed_install...` tests die with GC; keep `a_failed_commit_swap_keeps_the_old_head` (new) |
| 11 | `fail_write_durable_after(kind, skip)` | re-targeted | same | |
| 12 | `hold_syncs` | re-targeted | `MemShared::hold_writes` (pack write waits) | puts/reads do not wait for a held seal (`put_and_read_pass_a_held_seal`) - meaningful only after PR 0c |
| 13 | `hold_creates` | re-targeted | merged into 12 | |
| 14 | `hold_durable` | re-targeted | `hold_swaps` (branch/lease swap waits) | reads and puts pass a held commit swap |
| 15 | `hold_opens` | re-targeted | `hold_reads` | |
| 16 | `hold_pack_reads` | re-targeted | `hold_reads` | `cold_dir_read_does_not_block_other_inodes`, `manifest_read_does_not_block_inode_changes` |
| 17 | `hold_pack_writes` | re-targeted | merged into 12 (a pack is one write) | |
| 18 | `set_fail_removes` | direct | `SharedPacks::remove` fails | collector round with a failed remove leaves the store whole |
| 19 | `set_fail_punch` | **no target** | punch is deleted | retire with the feature (owner sign-off) |
| 20 | `set_no_punch` | **no target** | punch is deleted | retire |
| 21 | `crash` | direct | `MemShared::crash()` (pack that is not "sure" may be absent or present; torn pack = absent) + `MemStore::crash(torn)` for the journal | `a_crash_keeps_every_synced_object_and_no_wrong_data`, `a_committed_root_loads_after_a_crash`, the 10+ tests of `commit_crash_tests.rs` |
| 22 | `flip(num, kind, offset)` | direct for packs | `MemShared::damage(pack, offset)` (sim has `damage`) | damaged object is `Corrupt`, never wrong data; other `Kind`s (idx/run/manifest/trust) retire |

**Tally:** 9 direct (rows 1-6, 18, 21, 22), 11 re-targeted (rows 7-17), 2 with no target (rows 19, 20: punch). **Mechanical check for "fails when the fault is removed":** `MemShared` counts each fault it actually fired (`fired(switch)`); every ledger test asserts `fired > 0` and the matching error. A script `scripts/storage-inventory.sh`-style check lists the 22 rows and the test names and fails when a name is missing (the Phase 37 script `bash scripts/baseline/check-phase37.sh inventory` already checks that test names exist).

**Conflicts to put in front of the owner (criterion 4 as written is not literally satisfiable):**
- Rows 19-20 and the `Kind`-specific halves of rows 10, 11, 22 and `hold_creates`/`hold_pack_writes` target features that CONTEXT deletes (punch, `.idx`, `.run`, MANIFEST, TRUST, record writes). "Every switch is kept" must read "every switch whose behavior still exists", with the retired rows listed with the reason.
- MemIo model rules 1-3 (INVENTORY.md "MemIo model rules"): rule 1 (a failed sync marks bytes clean) still holds for the journal (`MemStore` `Sync::Lost`). Rules 2 (a new file is durable in its directory only after `sync_dir`) and 3 (removals are durable at once) do not exist for packs: a pack is durable when `write` returns Ok and a pack whose write failed ambiguously may or may not exist. Amend the rules.

## Error mapping (engine to `chunk_store::Error` and the store-busy path)

`storage_engine::Error` has `Store(StoreError)`, `Io`, `LeaseLost`, `NameTaken`, `BranchBusy`, `CollectorBusy`, `NotFound`, `Corrupt(String)`, `Missing(ObjectId)`, `BadInput`, `Unfinished(StoreError)` `[VERIFIED: error.rs:9-39 read]`; `chunk_store::Error` has `Io`, `TooLarge`, `Missing`, `Corrupt`, `UnknownHash` `[VERIFIED: chunk-store/src/lib.rs:387-401]`. `metadata::node_err` keeps an `Io` as `MetaError::Io` and turns every other kind into `Corrupted`, so the mapping decides what the user sees:

| Engine | `chunk_store::Error` | Why |
|--------|----------------------|-----|
| `Store(e)` with kind `Transient`, `TimedOut`, `Ambiguous`, `Io`, `Unsupported` (any backend failure) | `Io(io::Error::other(e))` | a transient failure must never become `Corrupt` (the old rule: "a read I/O error stays an I/O error") |
| `Store(e)` with kind `Corrupt` | `Corrupt` | |
| `Io(e)` | `Io(e)` | |
| `Unfinished(e)` | `Io` (the commit path retries the same call) | |
| `Missing(id)` (a pin of an absent object) | `Missing(id)` | |
| `Corrupt(s)` | `Corrupt(s)` | missing pack is Corrupt, never "not found" (owner decision) |
| `LeaseLost` | `Io` with `ErrorKind::PermissionDenied`-like marker, plus a flag on the front that every later write returns EIO; the mount unmounts with a clear message | like `a_failed_chunk_store_sync_stops_writes_until_a_remount` |
| `BranchBusy` | mount error "branch NAME is held by a live writer" (not an I/O error) | |
| `Store(e)` kind `Io` with storage-full cause | `Io` with `StorageFull` (the `is_storage_full` check of GC and the ENOSPC test) | `set_space_left` row of the ledger |
| store-busy (`StoreWaitTimeout`, `is_store_busy`, used by `store_busy_tests.rs`) | the front's `open` mutex wait: after PR 0c a held seal does not hold `open`, so the busy path remains only for the bounded in-flight packs: map "all in-flight packs busy for the limit" to the same `StoreWaitTimeout` | keep `store_busy_tests` meaningful |

## Per-PR edits of the CI and Docker scripts (CI runs `run.sh all`, `verify` and `pjdfstest` on every PR)

| Script (grep this session) | Hits | Edit in |
|----------------------------|------|---------|
| `verify-phases.sh:51-54` (`gc` refused on a read-only store; `$R/sf/mount.lock` must not exist) | `gc`, `mount.lock` | 1b (gc off message) and 4 (lease instead of `mount.lock`) |
| `verify-phases.sh:109,128,194,211` (`scrub` after torn tails and periodic kills) and `:186` (`ls $R/s5d/segments/segment-*.seg`, a torn segment tail test) | `scrub`, `segments` | 3a (tear the journal file `journal` in the local dir instead of a segment), 3d (scrub on the engine) |
| `verify-phases.sh:215-228` (SIGTERM/INT/HUP end the mount cleanly, `[ ! -e .../mount.lock ]`) | `mount.lock` | 4 (assert the lease is released: branch record has no lease) |
| `roots-smoke.sh`, `mt-linux.sh` | not read in detail | the planner greps again at each PR (`gc|scrub|rehash|segments|mount.lock|--hash`) and fixes in that PR |
| `crash.sh`, `crash-host.sh`, `upgrade-copy.sh`, `docs/user/upgrade.md` | store layout | 3a; `upgrade-copy.sh` retired in 1b (a v2.3.0 store is refused) |
| `scripts/safety/{miri,tsan,model}.sh` | deleted modules | 1b and 3a |

## Crash tests and Docker kill tests

- `crates/slicefs-cli/examples/crash_load` (6,589 lines with `crash.sh`) drives mounts, kills, makes a **scratch copy of the crashed store**, remounts, and checks files, refs and `root log`. Changes needed: (1) the scratch copy must copy the local journal dir too (default `<store>/local` for a directory store keeps `cp -a` of the store enough; for S3 stores the harness is not used); (2) `ctl/` and `roots/` spool files stay as they are; (3) every place that reads `segments/` or `mount.lock` (`crash.sh`, `crash-host.sh`, `verify-phases.sh`) must read the branch record or lease; (4) the actor `crash_load refs` uses `root create`, `root clone`, `root delete`, `root commit`, `pin add/rm`: it needs the Open Q1 outcome; (5) the round check "a read-only mount of one tag or pin of the actor" moves to `Reader` mounts.
- The kill-and-remount rounds need the #313 fix (PR 0d) or they wait 15 minutes per round.
- `a dirty mount` semantics (`DirtyMount`, removing a stale `mount.lock`) vanish: the write log is replayed whenever `BranchLog::replay` has records above the covered LSN.
- Unit-level crash tests (`commit_crash_tests.rs`, `node_crash_tests.rs`, `wal_*_tests.rs`, `segment_*_tests.rs`) are rewritten on `MemShared` + `MemStore` (journal): the `cut_then_crash` / `random_cuts_replay_to_consistent_trees` matrix keeps its value and must be kept.
- Safety scripts reference deleted modules and must be edited in the PRs that delete them (release gate only): `scripts/safety/miri.sh:28-29` (`pack_io::tests::`, `run::tests::`, `index::tests::`, `wal::`), `scripts/safety/tsan.sh:43-45` (`race_tests::`, `lock_tail_tests::`, `wal::per_op::`), `scripts/safety/model.sh:12,28` (`chunk-store` loom models of the store lock).

## Two-machine Docker Compose test (criterion 3)

- Reuse: image `slicefs-fusetest` (`scripts/docker-linux-test/Dockerfile`, rust 1.100.0-bookworm with `libfuse-dev fuse`), options from `run.sh` (`--device /dev/fuse --cap-add SYS_ADMIN --security-opt apparmor=unconfined`, `unshare -m --propagation private`, wait until the container is 45 s old), the pinned emulator digests in `scripts/storage-s3/emulator.sh` (`versitygw_image`, `rustfs_image`), keys `storage-access-key` / `storage-secret-key`.
- Differences from `emulator.sh`: that script runs `cargo test` on the host against `127.0.0.1:<port>`. Here the containers reach the emulator by service name (`http://s3:7070` VersityGW, `http://s3:9000` RustFS), so the mount needs `--s3-endpoint`, `--s3-allow-http`, `--s3-path-style` (the `At` struct of `storage-cli` has `endpoint`, `region`, `path_style`, `allow_http`, `ca_file`, `expire`, `scratch` `[VERIFIED: storage-cli/src/main.rs open() builds `S3Config { endpoint: at.endpoint.clone(), region: at.region.clone(), ... path_style: at.path_style, allow_http: at.allow_http, ca_file: at.ca_file.clone(), ...}`]`). Credentials come from `AWS_ACCESS_KEY_ID`/`AWS_SECRET_ACCESS_KEY` (login chain).
- The bucket must exist: `S3Store::create_bucket` is used by tests; add a `slicefs-store bucket create` subcommand (about 20 lines) or a one-line `cargo test` helper.
- Compose file `scripts/docker-linux-test/two-machine.yml` (Docker Compose v5.5.0 is installed here `[VERIFIED: docker compose version]`): services `s3`, `m1`, `m2` (both with `/dev/fuse`, SYS_ADMIN, a volume each for the **local journal dir**; the binary is built once into the shared `slicefs-target` volume). Driver `two-machine.sh versitygw|rustfs`:
  1. `m1`: mount branch `m1`, copy the Boost tree (reuse `scripts/macos-mount-test/fetch-boost.sh` and the `boost-docker.sh fetch` data volume, read-only), record a tree hash (`find | sort | xargs sha256sum` as `boost.sh` does), unmount (commit).
  2. `m2`: `mount --read-only --branch m1`, hash the tree, compare, check a write fails (EROFS), unmount.
  3. Kill step: `m1` remounts, starts a write, `docker kill m1`, restart with the same volume, remount: must be up in under 30 s (#313), earlier commits intact.
  4. Follow step: `m1` commits again while `m2` is mounted with `--follow-interval 2`; `m2` sees the new file within a few polls and an open handle on an old file does not change.
  5. Repeat with RustFS; both in `.github/workflows/storage-s3.yml` on `main` and by hand (same triggers as today).
- Time: the Boost tree is large; a smaller tree is acceptable for CI if the owner agrees (the owner's rule: short waits, Boost run only by hand/main/ci**). `[ASSUMED]` use the Boost tree on `main` and by hand, a 50 MiB subset for PR checks.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Writer fence | a new lock file protocol | `Writer::open_branch` lease + `BranchLog` flock | exists-then-write race is what the lease fixes |
| Garbage collection | a SliceFS mark/sweep | `storage_engine::collect` with `SliceRefs` | multi-machine safe; deletes happen after a grace |
| Local journal | a new segment format | `BranchLog` / `FileJournal` | CRC records, torn-tail cut, set-aside |
| S3 client | HTTP in the daemon | `storage-s3` under feature `s3` | `check-daemon.sh` |
| Tombstones and name reuse | own bookkeeping | engine tombstones, `CollectOptions::tombstone_grace` | |
| Hash of objects | a second hasher | `object-core::Blake3_256` | engine fixes it |
| Sorting live ids | new external sort | `extsort` (moves to `object-core`) | |

**Key insight:** the engine already carries the hard protocol (leases, condemn/doom, tombstones, lost-answer handling). Phase 41 must adapt SliceFS to it and add only the missing read, kind, journal-injection and fork pieces, not re-implement any protocol part.

## Common Pitfalls

### Pitfall 1: the `Refs` cannot see keys inside chunked values
**What goes wrong:** GC deletes manifest-listed content because `refs()` found no link.
**Why:** `put_value` chunks by content; a key can straddle two chunks.
**Avoid:** single-object root record and commit; paged manifest lists with kind 9; a test that walks a store with a long manifest and asserts the collector keeps every content key.
**Warning signs:** `collect` reports `missing` > 0 or a read says "object ... is in no pack".

### Pitfall 2: a commit made from another branch's commit
**What goes wrong:** `root create`/`clone`/`pin add <hash>` produce a `Commit.packs` without the packs of the target; readers fail.
**Avoid:** PR 0e (fork/adopt) before PR 3b; a test that clones a commit written by another writer and reads every file through a fresh `Reader`.

### Pitfall 3: engine call under a ranked lock
**Avoid:** the debug check, run over the whole suite; `apply_lock` re-ranking.

### Pitfall 4: many small packs
**What goes wrong:** every commit seals the open pack (`prepare` calls `flush`), so a 30 s commit interval writes one pack per interval at least; `Commit.packs` and `Reader::at` grow with the pack count; each pack is an S3 object and a table read on open.
**Avoid:** let the online collector merge (`CollectOptions::small_packs = 8`, `pick` merges small packs `[VERIFIED: collect.rs:919-922, `let merge = packs.iter().filter(good).filter(|p| small(p)).count() >= self.o.small_packs;`; default `small_packs: 8,` at line 45]`) and run it at the mount's GC interval; measure packs per hour in the two-machine test.

### Pitfall 5: lease loss under a stalled renew
**Avoid:** a dedicated renew thread, `LeaseLost` => EIO + unmount message; a test with `Fate::Stall` in the sim `Host` longer than `expire` that checks that the mount stops writing.

### Pitfall 6: reading a committed head through a stale `Reader`
**Avoid:** a read-only mount reopens the `Reader` on a new `Commit.mark`; keep old views alive while a handle holds them; `Reader::get_many` on a dropped hold returns `LeaseLost` not `Corrupt` (`reader.rs:161-168`).

### Pitfall 7: FORMAT identity and the boundary salt
`seed` today writes FORMAT first "so a crash cannot leave data with no header". On the engine the create-once tag `sys/format` must be created before the first commit; the salt must be read before any tree is written.

## Code Examples

### Open the branch of this host (skeleton)
```rust
// Source: crates/storage-engine/src/branch_log.rs (open) and store.rs (Store::new)
let store = Store::new(packs, values, scratch_dir);            // SharedDir or S3Store
let (writer, mut log) = BranchLog::open(&store, &branch_name, &local_dir)?; // BranchBusy if a live writer holds it
if let Some(aside) = log.set_aside() { warn!("records of an older mount were set aside at {aside:?}"); }
log.replay(&mut |lsn, rec| apply_logged_request(lsn, rec))?;   // records above the covered LSN
// renew thread: writer.renew() each store.t.renew
// commit: writer.flush()?; log.commit(&writer, commit_object_id, K_COMMIT, note, Some(last_lsn))?;
```

### Takeover predicate (#313, proposed)
```rust
// in take_branch, before dead(): [ASSUMED API]
if let Some(l) = &old.lease {
    let ours = own(l.id);                 // BranchLog: f.writers.contains(&l.id.0) and the flock is held
    if !ours && !dead(store, Space::Branch, &key, v)? { return Err(Error::BranchBusy); }
    finish_tag(store, l)?;
}
```

## Open time, memory and speed risks

| Risk | Evidence | Mitigation / measure |
|------|----------|----------------------|
| **Open time is O(store)** | `Writer::open_branch` ends with `w.refresh()`, which lists all packs and reads every table; a read-only `Reader::at` reads the tables of all packs of the commit `[VERIFIED: writer.rs:263, 374-426; reader.rs:117]`. CONTEXT: about 1 min at 1 TB. | Measure open at 10 GB, 100 GB with the local backend; deferred cache stays deferred unless the Phase 41 limit fails. The limit has no number yet: owner must give one (Open Q6). |
| **Memory** | Writer keeps `open.data` up to 32 MiB (`Tuning::pack_bytes`), the index (32,768 entries in RAM then scratch runs `Tuning::index_in_ram`), `fresh` ids, `hits`. Design C peak 415 MB RSS in the S3 w1 bench (39-S3-SPEED.md:32) and `bounded_memory` at small scale failed on macOS: 70.3 MB vs limit 67.1 MB (39-FIX2-RESULTS.md:37-39). 1 GiB rule never run. | New engine-level bounded-memory test; background seal needs a cap of in-flight packs (2 x 32 MiB). The Linux number is the one to hold; macOS allocator keeps freed blocks (comment in `storage-s3/tests/emulator_memory.rs`). |
| **INT-07 wording** | `SharedPacks::write(&self, name, data: &[u8])` takes a whole pack in RAM | Pack = constant 32 MiB, not file size. Owner confirms this reading, or the trait needs part writes (the old `Packs` trait had them; S3 would then need multipart, which Phase 42 owns). |
| **QUAL-02: put path** | every `Writer::put` takes `state` (std Mutex) for `hit()`; `store_new` takes `open` then `state`; the index `find` can read scratch runs | A/B micro-bench of `put` of 8 KiB objects on 1-8 threads before and after PR 1b (`benchmarks/chunk-bench`). |
| **QUAL-02: read path** | `SharedDir::read` opens the file per call | fd cache (PR 0c). |
| **QUAL-02: commit** | each commit seals a pack and does a swap with `fsync` + rename + directory fsync (`shared_dir.rs:156-180`: `fn swap_value`, `self.synced(&file)`, `fs::rename(&temp, ...)`) | acceptable at 30 s; measure `crash_load` and `commit_bench`. |
| **No baseline** | BASE-01 is not done (STATE.md: 37-08..10 pending; ADR 0001 says the baseline is still needed) | Take a cheap relative A/B on the same host per risky PR (`git worktree` of `main` vs the branch, `chunk-bench`, `index-bench` replaced by an engine put/get bench, `small_file_bench`, `commit_bench`): median within 2%, p99 within 5% as the A/A-less rule of QUAL-02 says, **flagged as indicative until 37-08/10 run**. |
| **Branch record size** | `Commit.packs` is stored in the branch record and re-written at every renew (30 s) and commit; `MAX_ROOT` is 16 MiB `[VERIFIED: storage/src/lib.rs:42 `pub const MAX_ROOT: usize = 16 << 20;`]`; at about 5 bytes per pack [ASSUMED from the encoding above; not measured] the cap is about 3.2 million packs per record (hard ceiling; 32 MiB packs would be 100 TB, 1 MiB packs 3 TB) | the collector's merge of small packs; a metric of packs per branch |
| **Coverage floor** | Floor is `95.00` (`scripts/safety/coverage-floor.txt`); the gate is the Linux tests-only workspace number; `IGNORE='/(tests|benches|benchmarks|vendor|examples)/'` | `storage-s3` code compiled only with `s3` is not in the default coverage run (good); keep new engine code covered by its own tests; check on Docker (`scripts/docker-linux-test/run.sh coverage`) at PRs 1b, 3a, 3b. |
| **Size of the work** | about +13,000 / -33,000 lines over about 16 PRs plus about 2,300 existing tests of which about 30 files use `MemIo` | Plan in waves; PR 1b is the single large risky PR (mostly deletion). |

## State of the Art

| Old approach | New approach | When | Impact |
|--------------|--------------|------|--------|
| One packs dir + LSM index + locality cache per mount | engine packs + per-writer index rebuilt at open | ADR 0001, 2026-12-03 | open is O(store), no on-disk index to repair |
| `mount.lock` file + flock + `DirtyMount` | branch lease with CAS, expiry, same-host takeover | this phase | no exists-then-write race |
| Registry checkpoint in every `RootUpdate` | refs are engine names | this phase | no whole-registry CAS, soft limit of 10,000 refs gone |
| Whole-store GC with a mount-wide mark | multi-writer collector | this phase | GC beside other machines |

**Deprecated/outdated:** `BlockStore`/`DedupIndex` traits and `cas-local` (QUAL-04, Phase 43); `docs/design/storage-backends.md` line 123 "The mount does not use the engine" (update at the end of the phase, Phase 43 owns the full docs).

## Requirement text that CONTEXT overrides (needs a ROADMAP/REQUIREMENTS amendment, or the verifier will fail the phase)

| Text | Conflict | Proposed amendment |
|------|----------|--------------------|
| INT-01 "local FS backend as an adapter over today's `FileIo` and no behavior change" | the local backend is `SharedDir`; behavior changes (FORMAT 10, no punch, no SHA-256, no profiles) | "the traits are `storage`/`storage-engine`; the local backend is `SharedDir`" |
| INT-02 "Pack, Idx, Run, Manifest and Trust files move behind the traits one kind at a time" | Idx, Run, Manifest, Trust are deleted | "Pack data moves to engine packs; the index files leave the store" |
| Criterion 1 "`cargo test --workspace` gives the same results as before" | tests of deleted features are deleted | "all remaining tests pass; the deleted ones are listed" |
| Criterion 4 "every `MemIo` fault switch is kept" | 2 switches have no target and 11 are re-targeted (the `Kind` and `hold_*` ones collapse) | owner accepts the ledger above |
| INT-05/criterion 2 "FORMAT ... move to the engine" | FORMAT becomes a create-once tag | state it |
| STATE/ROADMAP "mount lock becomes the writer fence" | done by the lease | none |

## Runtime State Inventory (store-format migration)

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data | Old stores: `packs/*.pack`, `.idx`, `index/*.run`, `MANIFEST`, `TRUST`, `segments/*.seg`, `FORMAT` 9. No deployments exist (owner) | none; open refuses FORMAT below 10 with a message naming the number; test that it refuses a FORMAT 9 directory |
| Live service config | none (no service) | none |
| OS-registered state | none | none |
| Secrets/env vars | S3 login by the AWS chain; test keys `storage-access-key` in `emulator.sh`. No SliceFS secret names change | none |
| Build artifacts | `target/` volumes `slicefs-target`, `slicefs-cargo`; the Docker image has no store | cargo clean not needed; rebuild only |
| Repo scripts and docs | scripts reading `segments/`, `mount.lock`, `packs/`: `crash.sh`, `crash-host.sh`, `verify-phases.sh`, `roots-smoke.sh`, `upgrade-copy.sh` (a v2.3.0 store copy; becomes invalid), `docs/user/upgrade.md` | edit or retire per PR |

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | Proposed object kinds 0-10 and the paged manifest (kind 9) | Pattern 1 | persisted layout; wrong set loses data at GC. Planner/owner confirm before PR 2. |
| A2 | Refs map to `kind/uuid` names with props in `Commit.note`; `root set/unset` and `default` are limited | Pattern 4 | changes visible CLI behavior (owner decision Q1) |
| A3 | Same-host takeover is safe when the lease id is in this journal's writers and the flock is held | #313 | double writer if the protocol has a case not seen here; confirm with `storage-many-writers.md` rules or the engine author |
| A4 | A per-call `force` that skips `dead()` cannot cause a double commit (CAS) | #313 | data of the old writer lost; confirm |
| A5 | Default follow interval 10 s | Pattern 5 | discretion area, low risk |
| A6 | `Rank::Apply` between `Short` and `Store` is enough for INT-06 | Lock ranks | a second lock may also hold across I/O; the debug check finds it |
| A7 | FORMAT as a create-once tag `sys/format`; hash and profile lines dropped | Pattern 4, FORMAT | simpler: add `Space::Meta` to the engine (touches `SharedDir`, `S3Store`, sim) |
| A8 | LOC numbers per PR | PR sequence | schedule only |
| A9 | Default local journal dir `<store>/local` for directory stores; a required option for `s3://` | Crash tests | scratch copies in `crash.sh` rely on it |
| A10 | Engine `Tuning` has no zstd level; `--compression` becomes a no-op | Pattern 2 | feature loss |
| A11 | PR checks may use a 50 MiB subset of Boost for the two-machine test | Two-machine test | owner rule says Boost only by hand/main |
| A12 | The existing ADR numbers (415 MB, 70.3 vs 67.1 MB) are macOS; Linux numbers unknown | Risks | the memory criterion may be easier on Linux |

## Open Questions

1. **Refs: how much of today's ref CLI must survive on the engine (owner)?** *Needed by PR 3b.*
   - Known: engine tags are create-once with no props; branches change only through their writer; no adopt/fork API.
   - Unclear: `root set/unset`, `default`, `clone`, ID-prefix lookup, `pin add <hash>` of a commit of another branch.
   - Recommendation: keep create/list/delete/log/commit/pin add/rm/clone (with PR 0e); props written once in `note`; `set/unset` and `default` change are refused on engine stores until someone asks (no work before needed). Ask the owner before PR 3b.
2. **Accept the fault ledger (2 retired rows, changed model rules 2-3)?** *Needed by PR 1b.*
3. **Where does FORMAT live?** *Needed by PR 3b (FORMAT 10 text itself is written from PR 1b as a file; it moves in 3b).* Recommendation: create-once tag `sys/format` with the text as a kind-10 object (no engine change), or add `Space::Meta` (engine change, one place).
4. **`--compression` and `--cache-size`:** *Needed by PR 1b.* no-ops, or add a zstd level to `Tuning`?
5. **Expose `--force-takeover`?** A per-call flag of `open_branch`; low code, a user-visible risk statement. *Needed by PR 0d.*
6. **What are the Phase 41 numbers for open time and peak RSS** *(needed by PR 1a)* (the "limits" of the autonomous decision)? None is written in CONTEXT. Recommendation: peak RSS below 512 MiB with the Linux cap of `verify-phases.sh` (`CRASH_CAP_MIB` 512) and open of a 10 GB store below 10 s.
7. **INT-07 reading:** *(needed by PR 1a)* is a bounded 32 MiB pack buffer a "whole file in RAM"? Recommendation: no (the rule is about O(file size)); state it in the verification plan.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Docker | mounts, emulators | yes | 29.8.2 | none (mounts only in Docker) |
| Docker Compose | two-machine test | yes | v5.5.0 | `docker run` pair with a user network |
| Rust toolchain (pinned) | build | image rust:1.100.0-bookworm | `RUST_STABLE: "1.100.0"` in `safety.yml` | |
| VersityGW / RustFS images | emulator lane | by digest in `emulator.sh` (1.11.0 / 1.0.7) | pulled on use | |
| `/dev/fuse` in containers | mounts | in OrbStack and CI runners | | |
| `cargo llvm-cov` | coverage gate | in the image (0.9.2) | | |
| AWS account | none | not needed | | |

**Missing dependencies with no fallback:** none found. **Not probed:** that OrbStack's FUSE works inside a Compose-managed container (the existing `run.sh` pattern works with `docker run`; try one compose service early in PR 6).

## Validation Architecture

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust `cargo test` (std harness), `proptest`, `criterion` benches; shell drivers in `scripts/docker-linux-test/` |
| Config file | workspace `Cargo.toml`; coverage floor `scripts/safety/coverage-floor.txt` (95.00); `.github/workflows/{ci,safety,storage-s3,crash}.yml` |
| Quick run command | `cargo test -p storage-engine -p storage -p chunk-store` (per crate while editing) |
| Full suite command | `cargo test --workspace` (macOS) and `scripts/docker-linux-test/run.sh all` (Linux, FUSE) |

### Phase Requirements -> Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| INT-01 | the front passes the parity suite on the engine | unit/integration | `cargo test -p chunk-store --test front_parity` | Wave 0 (new) |
| INT-02 | no old file kind in a store; FORMAT 9 refused | integration | `cargo test -p slicefs-cli --test store_header_tests` and new `engine_layout_tests` | partly (header tests exist) |
| INT-03 | each ledger row has a test with `fired > 0` | unit | `cargo test -p chunk-store -p metadata -p storage -- fault_ledger` and `bash scripts/baseline/check-phase37.sh inventory` style name check | Wave 0 |
| INT-04 | journal faults before the log moves | unit | `cargo test -p storage-engine branch_log_faults` | Wave 0 |
| INT-05 | replay, cover, takeover, lease, crash rounds | unit + Docker | `cargo test -p metadata --test commit_crash_tests`; `cargo test -p storage-engine takeover`; `scripts/docker-linux-test/run.sh crash kill` (CRASH_ROUNDS small by hand) ; `run.sh verify` | partly |
| INT-06 | no engine call under a `Store` lock | debug-build check over the full suite | `cargo test --workspace` (debug) with the check on; plus a unit test that violates it and expects the panic | Wave 0 |
| INT-07 | bounded memory on local and emulator | integration | `cargo test -p chunk-store --test bounded_memory --release` (local); `scripts/storage-s3/emulator.sh test versitygw` (emulator, new test `front_bounded_memory`) | Wave 0 |
| criterion 3 | two machines on VersityGW and RustFS | Docker | `scripts/docker-linux-test/two-machine.sh versitygw` and `... rustfs` | Wave 0 |
| criterion 5 | per PR gates | CI | `scripts/safety/clippy.sh`; `scripts/docker-linux-test/run.sh coverage` with `COVERAGE_FLOOR=95.00`; `scripts/storage-s3/check-daemon.sh`; `cargo build -p slicefs-cli --features s3` | exist |

### Sampling Rate
- **Per task commit:** the crate's tests (`cargo test -p <crate>`), `cargo clippy -p <crate> --all-targets -- -D warnings`.
- **Per wave merge:** `cargo test --workspace`; `check-daemon.sh`.
- **Phase gate:** Linux `run.sh all`, `run.sh coverage`, `run.sh crash kill` (reduced rounds), both two-machine runs, `gh pr checks <N>` exits 0 before merge.

### Wave 0 Gaps
- [ ] `crates/object-core` crate and re-exports (PR 0a)
- [ ] `crates/storage/src/mem_shared.rs` + conformance run (PR 0f)
- [ ] `crates/chunk-store/tests/front_parity.rs`, `bounded_memory.rs` (PR 1a)
- [ ] fault-ledger tests and the name-check script
- [ ] `scripts/docker-linux-test/two-machine.sh` + compose file; `slicefs-store bucket create`
- [ ] `Refs` wrong-kind and long-manifest GC tests (PR 2)
- [ ] **Per-crate coverage numbers before PR 1b**: the output line `COVERAGE tests workspace=<x> <crate>=<y> ...` of `scripts/docker-linux-test/run.sh coverage`; none was found in the repo this session, so the effect of deleting about 22,000 lines on the 95.00 floor is unmeasured. Code that is covered above the workspace average lowers the number when deleted.

## Security Domain

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | yes (S3 login) | AWS standard chain only; no key in error text (`storage-backends.md`: "No error text has a key") |
| V3 Session Management | no | | 
| V4 Access Control | yes | branch lease (one writer), read-only mount cannot write (EROFS), `ctl/` mode 0700 stays |
| V5 Input Validation | yes | engine checks ids by BLAKE3 on read; ref names through `key_of` (1-240 bytes, `encode`); decoders total (`Refs` must not panic on any bytes) |
| V6 Cryptography | no | no new crypto; BLAKE3 only; TLS is rustls inside `storage-s3` (feature) |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A peer store with malicious objects | Tampering | hash check on every read (`pack::check`); `Refs` and SFM1 decoders bounds-checked |
| Two writers on one branch after a lease dispute | Tampering | CAS on the branch record; takeover only with proof (flock) or the expiry |
| Plain HTTP to S3 | Information disclosure | `allow_http` only for emulators; default off |
| Credentials in logs | Information disclosure | no key in errors; do not print the endpoint URL with userinfo |
| Local journal copied to another host | Tampering | `BranchLog` set-aside when the last writer of the branch is not in this journal |

## Project Constraints (from CLAUDE.md and the owner's memory)

`./CLAUDE.md` does not exist in the repo. The user's global instructions and memory give these constraints, treated as locked:
- Mounts run only in Docker (OrbStack); never on the macOS host. Never `pkill -f`, `pgrep -f` or `killall`. No foreground build over 600 s.
- No store backward compatibility; no work before it is needed (no migration tool, defer user protection).
- Per-file daemon memory is bounded, never O(file size).
- Parallel agents use their own git worktree. Commit trailer per the attribution reminder of the session; merge only when `gh pr checks N` exits 0; no license talk in public text.
- Short test waits; Boost mount runs only by hand, on `main` or in CI paths; safety gates (miri, tsan, kani, loom) are release gates, not per-PR.
- Designs must model NVMe 2.0 KV + compute details even though NVMe code is postponed (no effect on this phase except: do not add a host-only assumption to a new trait).

## Sources

### Primary (HIGH confidence) - code read this session
- `crates/storage-engine/src/{lib,store,writer,reader,branch_log,pack,record,error}.rs`, `collect.rs` (lines 1-130, 850-935, 1125-1210), `build.rs` (1-80), `conformance/{mod,sim}.rs`
- `crates/storage/src/{lib,shared,shared_dir,mem,journal,conformance}.rs`; `storage-cli/src/main.rs`; `storage-s3/Cargo.toml`
- `crates/chunk-store/src/{lib,file,sync,hash,extsort}.rs`, `Cargo.toml`
- `crates/metadata/src/{store_io,store,manifest,registry,gc/mod,segment/mod,wal/mod,commit}.rs`
- `crates/slicefs-cli/src/{cli,mount,header}.rs`, `examples/crash_load/` (sizes), `scripts/docker-linux-test/*.sh`, `scripts/storage-s3/{emulator,check-daemon}.sh`, `.github/workflows/{ci,storage-s3}.yml`, `scripts/safety/*`
- `.planning/phases/37-baseline-and-pre-registration/INVENTORY.md`, `.planning/phases/39-three-prototypes/{39-FIX2-RESULTS,39-S3-SPEED}.md`, `docs/design/{storage-backends,storage-many-writers,store-format}.md`, `docs/design/adr/0001-storage-design-c.md`

### Secondary (MEDIUM)
- `docker compose version` and `docker --version` on this host

### Tertiary (LOW)
- LOC and per-PR estimates, default intervals, the object-kind table (all `[ASSUMED]`)

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH - no new package; all crates read.
- Architecture (kinds, front, WAL map): MEDIUM - derived from code, not prototyped.
- Refs mapping: LOW-MEDIUM - depends on owner decision Q1.
- Pitfalls and risks: MEDIUM - memory and speed numbers are from earlier macOS runs.
- #313 fix: MEDIUM - cause verified, safety argument assumed.

**Research date:** 2026-12-04
**Valid until:** 2026-12-18 (the engine changes fast: several fixes landed in the last week)
