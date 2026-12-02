# Roadmap: SliceFS

## Milestones

- ✅ **v1.0 Foundation** - Phases 1-7 (shipped 2026-03-29)
- ✅ **v2.0 Streaming Writes & Hardening** - Phases 7.1-12 (shipped 2026-11-17, tag `milestone-v2.0`)
- ✅ **v2.1 Store Index & Measurements** - Phases 13-17 (shipped 2026-11-20, release `v2.2.0`)
- ✅ **v2.2 Concurrency & Store Evolution** - Phases 18-24 (shipped 2026-11-26, release `v2.3.0`)
- ✅ **v2.3 Prolly Metadata & Robustness** - Phases 25-30 (archived 2026-11-29; release `v2.4.0` not tagged yet)
- 🚧 **v2.4 Commits and refs** - Phases 31-36 (in progress)

## Phases

<details>
<summary>✅ v1.0 Foundation (Phases 1-7) - SHIPPED 2026-03-29</summary>

### Phase 1: CAS Foundation
**Goal**: The immutable block store, pluggable hash interface, pluggable chunking interface, and dedup index exist and can be exercised in unit tests — every subsequent component has a foundation to build on
**Depends on**: Nothing (first phase)
**Requirements**: CAS-01, CAS-02, CAS-03, CAS-05, CAS-07
**Success Criteria** (what must be TRUE):
  1. A block can be written to the local disk store keyed by its hash and retrieved by that hash
  2. An alternative hash function can be swapped in by implementing the ContentHasher trait without changing any other code
  3. An alternative chunking strategy can be swapped in by implementing the Chunker trait without changing any other code
  4. A duplicate block write is detected via the bloom filter + on-disk index before any disk write occurs
  5. A retrieved block fails verification if its stored bytes have been corrupted (integrity check on read)
**Plans:** 3/3 plans complete

Plans:
- [x] 01-01-PLAN.md — Cargo workspace setup and CAS trait definitions in slicefs-traits
- [x] 01-02-PLAN.md — Blake3Hasher, FixedChunker, and MemBlockStore stub implementations
- [x] 01-03-PLAN.md — LocalDiskStore and MemDedupIndex with bloom filter

### Phase 2: Metadata Engine
**Goal**: The inode table, directory tree, file manifests, and xattr store exist as an ACID-backed metadata layer completely separated from the block store — FUSE can be wired on top of it
**Depends on**: Phase 1
**Requirements**: META-03, POSIX-06, POSIX-07, POSIX-08, POSIX-10
**Success Criteria** (what must be TRUE):
  1. An inode can be created, read, updated, and deleted via the MetadataStore interface
  2. A directory entry can be created, listed, and removed; . and .. are always present
  3. A file manifest linking inode to ordered list of block hashes can be created and retrieved
  4. Extended attributes can be stored and retrieved on an inode
  5. Inode numbers are stable — the same inode number is assigned to the same file across process restarts
**Plans:** 3/3 plans complete

Plans:
- [x] 02-01-PLAN.md — data-id submodule, slicefs-traits redesign, InodeMeta serialization
- [x] 02-02-PLAN.md — DictMetadataStore with inode CRUD, directory ops, and manifest storage
- [x] 02-03-PLAN.md — Xattr storage and persistence round-trip with inode stability proof

### Phase 3: Read-Only FUSE
**Goal**: The filesystem can be mounted and browsed read-only by the OS; a human can ls, cat, and stat files through the mount point using pre-populated content — the kernel interface is validated before write complexity is introduced
**Depends on**: Phase 2
**Requirements**: POSIX-13, POSIX-15, PLAT-02, CLI-01, CLI-02, CLI-06, META-02
**Success Criteria** (what must be TRUE):
  1. Running the mount command produces a mountable filesystem at the specified path on Linux
  2. Files and directories pre-seeded into the backing store appear correctly under ls, stat, and cat through the mount point
  3. The filesystem unmounts cleanly via the unmount command with no kernel errors; SIGTERM triggers a graceful flush
  4. All POSIX operations return correct errno values for read-only violations (e.g., EROFS on write attempt)
  5. Mount options (noatime, cache size) are accepted and applied
**Plans:** 3/3 plans complete

Plans:
- [x] 03-01-PLAN.md — CLI crate scaffold, StoreIo, clap subcommands, and SliceFsFilesystem FUSE adapter
- [x] 03-02-PLAN.md — Seed command: import directory tree into CAS store via State CDC
- [x] 03-03-PLAN.md — Mount and unmount commands with FUSE lifecycle and end-to-end verification

### Phase 4: Full POSIX Write Path
**Goal**: Files can be created, written, modified, renamed, deleted, and linked through the mount point with inline deduplication active; real tools (editors, package managers, build systems) work correctly; pjdfstest passes >95% on Linux
**Depends on**: Phase 3
**Requirements**: POSIX-01, POSIX-02, POSIX-03, POSIX-04, POSIX-05, POSIX-09, POSIX-12, POSIX-14, CAS-04, CAS-06
**Success Criteria** (what must be TRUE):
  1. A file written through the mount point is stored as deduplicated blocks; writing the same file twice results in one physical copy
  2. Atomic rename works correctly — editors (vim, emacs) can save files without corruption
  3. Hard links share inode reference counts; unlinking one hard link does not remove the file until all links are removed
  4. statfs reports both logical and physical byte counts, showing the dedup ratio
  5. pjdfstest passes >95% of applicable tests on Linux
**Plans:** 4/4 plans complete

Plans:
- [x] 04-01-PLAN.md — Refcount infrastructure, write state types, RW mount, destroy persistence
- [x] 04-02-PLAN.md — Core file write path: create, write, release with CAS flush, setattr/truncate
- [x] 04-03-PLAN.md — Directory ops, rename, symlinks, hard links, unlink with nlinks lifecycle
- [x] 04-04-PLAN.md — Dedup-aware statfs, POSIX locking stubs, custom POSIX compliance test suite

### Phase 5: Crash Safety and GC
**Goal**: The filesystem survives crashes and power loss without data loss or block leaks; garbage collection reclaims orphaned blocks safely without racing against active writes or snapshots
**Depends on**: Phase 4
**Requirements**: META-01, GC-01, GC-02, GC-03, POSIX-11
**Success Criteria** (what must be TRUE):
  1. A kill -9 during an active write followed by remount produces a consistent filesystem — no dangling block references and no data corruption
  2. fsync and fdatasync guarantee durability — data written before the call is on disk before the call returns, verified after crash
  3. Orphaned blocks from an interrupted write are reclaimed by GC and do not grow the store unboundedly
  4. A block referenced by any snapshot is never deleted by GC, even when its refcount reaches zero in the live tree
  5. WAL replay on dirty mount restores the last committed state without manual intervention
**Plans:** 4/4 plans complete

Plans:
- [x] 05-01-PLAN.md — Segment file I/O layer and WAL strategy trait with per-op and no-op implementations
- [x] 05-02-PLAN.md — DictMetadataStore segment integration, dirty mount detection, fsync callback, --wal-strategy CLI
- [x] 05-03-PLAN.md — Mark-and-sweep GC engine with segment compaction and background thread
- [x] 05-04-PLAN.md — Offline GC CLI command, mount with background GC, crash recovery integration tests

### Phase 6: Compression and Snapshots
**Goal**: Stored blocks are compressed to reduce physical footprint; point-in-time snapshots can be created and the filesystem state can be switched between historical versions — both capabilities are natural expressions of the CAS architecture already in place
**Depends on**: Phase 5
**Requirements**: COMP-01, COMP-02, SNAP-01, SNAP-02, SNAP-03
**Success Criteria** (what must be TRUE):
  1. Blocks written to the store are compressed before storage; the physical size on disk is smaller than the logical size for compressible data
  2. An alternative compressor (e.g., LZ4 vs. Zstd) can be swapped in via a pluggable compressor trait without changing the store interface
  3. A snapshot command creates a read-only point-in-time view; files in the snapshot are readable and match their state at snapshot time
  4. Switching to a historical version makes the live filesystem reflect that version's file contents
  5. Two snapshots sharing blocks do not double-count physical storage; shared blocks appear once in physical usage
**Plans:** 4/4 plans complete

Plans:
- [x] 06-01-PLAN.md — Compressor trait in slicefs-traits + Zstd/LZ4/None implementations in slicefs-compression crate
- [x] 06-02-PLAN.md — Compression wired into FUSE write/read path + CLI flags (--compressor, --compressor-level)
- [x] 06-03-PLAN.md — SnapshotRecord segment entry + DictMetadataStore snapshot methods (create/list/find/roots)
- [x] 06-04-PLAN.md — Snapshot CLI commands (create/list/switch) + snapshot mount flags + snapshot-aware GC

### Phase 7: Cross-Platform and Production Hardening
**Goal**: The filesystem runs on macOS via FUSE-T with full POSIX compliance; the CLI is complete with stats, scrub, and structured JSON output; benchmark baselines confirm daily-driver performance; Windows support is deferred to v2
**Depends on**: Phase 6
**Requirements**: PLAT-01, PLAT-03, PLAT-04, CLI-03, CLI-04, CLI-05
**Success Criteria** (what must be TRUE):
  1. The filesystem mounts and passes the macOS-specific POSIX test suite (mmap writes, flock, large directory) via FUSE-T
  2. The filesystem mounts and passes basic POSIX conformance on Windows via WinFSP
  3. The stats command outputs dedup ratio, logical bytes, physical bytes, and block count in both human-readable and JSON formats
  4. The scrub command walks all stored blocks, re-verifies their hashes, and reports any corrupted blocks without modifying the store
  5. Sequential write throughput on NVMe meets or exceeds 200 MB/s as measured by fio with 4K writes; dedup index memory stays below the configured cap under 100 GB unique data load
**Plans:** 3/3 plans complete

Plans:
- [x] 07-01-PLAN.md — FUSE-T write path fix + macOS build ergonomics (direct_io, .cargo/config.toml, build.rs)
- [x] 07-02-PLAN.md — Global --json flag + stats and scrub CLI commands with human and JSON output
- [x] 07-03-PLAN.md — GitHub Actions CI (Linux + macOS), benchmark infrastructure, Windows deferral documentation

</details>

<details>
<summary>✅ v2.0 Streaming Writes & Hardening (Phases 7.1-12) - SHIPPED 2026-11-17</summary>

- [x] Phase 7.1: FileStorage Migration (INSERTED) (3/3 plans)
- [x] Phase 8: Correctness Fixes (1/1 plan) - completed 2026-03-30
- [x] Phase 9: Compression Removal (2/2 plans)
- [x] Phase 10: Streaming Writes Core (3/3 plans) - completed 2026-03-30
- [x] Phase 11: Non-Sequential Write Handling (2/2 plans) - completed 2026-03-30
- [x] Phase 12: FUSE-T Backend Selection (2/2 plans) - completed 2026-04-01

Full details: `.planning/milestones/v2.0-ROADMAP.md`. Audit: `.planning/milestones/v2.0-MILESTONE-AUDIT.md`.

</details>

<details>
<summary>✅ v2.1 Store Index & Measurements (Phases 13-17) - SHIPPED 2026-11-20</summary>

- [x] Phase 13: Write log close-out (#20) (3/3 plans)
- [x] Phase 14: Bounded-memory random writes (#98, #93) (9/9 plans)
- [x] Phase 15: Pack-file measurements (#8) (3/3 plans)
- [x] Phase 16: Chunk index benchmark (#66) (3/3 plans)
- [x] Phase 17: On-disk chunk index (#85) (9/9 plans)

Full details: `.planning/milestones/v2.1-ROADMAP.md`. Audit: `.planning/milestones/v2.1-MILESTONE-AUDIT.md`.

</details>

<details>
<summary>✅ v2.2 Concurrency & Store Evolution (Phases 18-24) - SHIPPED 2026-11-26</summary>

- [x] Phase 18: Spikes, baseline and stress harness (#127) (7/7 plans) — completed 2026-11-21
- [x] Phase 19: Fine-grained locks (#21) (16/16 plans) — completed 2026-11-22
- [x] Phase 20: Dirty budget and rebase flusher (#21) (8/8 plans) — completed 2026-11-23
- [x] Phase 21: Worker pool (#22) (9/9 plans) — completed 2026-11-24
- [x] Phase 21.1: Store header and format policy (#154) (4/4 plans) — completed 2026-11-24
- [x] Phase 21.2: Thread-safety verification and CI gates (11/11 plans) — completed 2026-11-25
- [x] Phase 22: Chunk profiles (#67) (4/4 plans) — completed 2026-11-26
- [x] Phase 23: Hashes and rehash (#62) (5/5 plans) — completed 2026-11-26
- [x] Phase 24: Prolly evaluation (#19) (5/5 plans) — completed 2026-11-26

Release `v2.3.0` (`v2.2.0` was already used). Full details: `.planning/milestones/v2.2-ROADMAP.md`. Audit: `.planning/milestones/v2.2-MILESTONE-AUDIT.md`.

</details>

<details>
<summary>✅ v2.3 Prolly Metadata & Robustness (Phases 25-30) - ARCHIVED 2026-11-29</summary>

- [x] Phase 25: Prolly format and layout (#215) (8/8 plans) — completed 2026-11-27
- [x] Phase 26: Prolly maps in commit, read and GC (#215) (16/16 plans) — completed 2026-11-28
- [-] Phase 27: Store migration (#155) — DEFERRED (owner, 2026-11-28); copy steps for a v2.3.0 store are in `docs/user/upgrade.md` (PR #222)
- [x] Phase 28: Crash and soak tests (#157) (6/6 plans; 28-06 done in CI) — completed 2026-11-29
- [x] Phase 29: Scrub damage report (#159) (3/3 plans) — completed 2026-11-29
- [x] Phase 30: Limits page (#158) (1/1 plan) — completed 2026-11-29
- Audit debt and #207 fixes: PRs #222, #223, #224 (snapshot delete, windowed `.idx` reads, no per-pack entry lists)

Release `v2.4.0` is not tagged yet (owner decides). Open: CRSH-02 nightly needs `crash.yml` on `main`. Full details: `.planning/milestones/v2.3-ROADMAP.md`. Audit: `.planning/milestones/v2.3-MILESTONE-AUDIT.md`.

</details>

### 🚧 v2.4 Commits and refs (Phases 31-36)

**Milestone goal:** Several writable roots in one store, with git-like commits and refs that share one chunk store (#86). A commit is an immutable, content-addressed object with weak parent links. A ref lives in a store-level registry outside the metadata tree, has a UUIDv7 ID and optional properties, and is a GC root. There are four kinds: branch (writable), tag (immutable, replaces snapshots), pin (any commit, optional TTL) and temporary branch (TTL, or deleted at unmount). The commands are #88-#91 (`root create`, `list`, `set`, `unset`, `clone`, `delete`, `commit`) and `pin add|list|rm`, plus `mount --root` and `mount --commit <hash> --temp`.

**Order of work** (research build order, `research/SUMMARY.md`): registry, commit objects and the single GC root function first; then GC hardening; then the offline root and pin commands; then mount, the write-log owner and temporary branches; then `root commit` with the live `ctl/` spool; then rehash, crash tests and docs. The phases are one serial track. Each phase depends on the one before it. No ref may exist that GC cannot see, so GC reads the registry before any command can make a second ref.

**Boundaries between phases:**
- Phase 31 builds the registry, the commit objects, store format 9 and the one GC root function (`Registry::gc_roots`). It removes `snapshot`. No user command makes a second ref before Phase 33, and no tag can be mounted before Phase 34, so the criteria of Phases 31 and 32 are seen through `seed`, mount, `gc`, scrub, the removed `snapshot` command and registry-API tests. Until Phase 34 there is no way to mount a past state; no store is in use (owner: no backward compatibility).
- Phase 32 makes the mark correct for every interleaving (the GC race protocol, chosen by a spike) and measures the cost at many refs (registry checkpoint, mark walk). It comes before any command creates refs freely.
- Phase 33 owns the per-root flock (MNT-02) and expiry (PIN-02). The commands of this phase need them: the `mounted` column and the refusal to delete a mounted ref (ROOT-02, ROOT-05), the TTL of `pin add` (PIN-01), and "a mounted ref never expires" (PIN-02). Phase 34 uses the lock; it does not define it.
- Phase 34 comes before Phase 35 because an offline `root commit` on a ref with a leftover write log is the replay path that Phase 34 builds (`recover_pending_log`).
- Phase 35 holds `root commit` (ROOT-06) and the live `ctl/` spool (LIVE-01, LIVE-02). The research listed `root commit` as its own phase; it has one requirement, so it is folded into the spool phase (the live commit of a mounted ref is only visible through the spool). The #88-#91 commands work on a mounted store through the spool; their requirements stay in Phases 33 and 35.
- Phase 36 is last: rehash needs only Phases 31-32, but the crash tests exercise every command and the docs cite all results.

**Owner decisions** (fixed at definition, not reopened; see REQUIREMENTS.md "Decisions made at definition"): one registry checkpoint inside each `RootUpdate`; store format 9 with no compatibility work; pins on commits only; per-root flock now; commit time in Unix seconds, node ID random per store in `FORMAT`; temporary branches have a TTL of 24 h, counted from the last unmount or head move; expiry is an explicit record with one `now` and a clock high-water guard; `mount --commit <hash> --temp`; ID prefixes of at least 6 hex digits; `--auto-snapshot` removed; `ctl/` spool with `.req` / `.running` / `.res` and a 200 ms poll; an unmappable parent in rehash stays as "pruned"; UUIDv7 hand-written, no new crate. Not in the milestone: the control channel (#87) and several mounts of one store (#92). Only the GC-02 race protocol is still open (a spike in Phase 32).

**Research flags** (run `/gsd-plan-phase <N> --research-phase`): Phase 31 (record layout and lock rule; whether the `wal/buffered.rs` strategies sync non-`Op` records), Phase 32 (spike on the GC race protocol and the mark-cost fix), Phase 34 (reuse `start()` for `recover_pending_log` without FUSE; cross-root crash matrix), Phase 35 (spool names, time limits, `--wal no-wal`). Skip for Phases 33 and 36: standard patterns (use an injected clock for the expiry tests in Phase 33).

- [x] **Phase 31: Registry, commits and format 9** (#86) - commit objects with weak parents, the ref registry in each `RootUpdate`, store format 9 with node ID and default branch, tags replace snapshots, one GC root function over the registry (completed 2026-11-30)
- [x] **Phase 32: GC hardening and registry scale** (#86) - one frozen registry capture per GC, publish-then-verify (or equal) for refs made from a raw hash, registry and mark cost measured at 1, 100 and 10,000 refs (completed 2026-11-30)
- [x] **Phase 33: Offline root and pin commands** (#88, #89, #90) - `root create|list|set|unset|clone|delete|log`, `pin add|list|rm`, strict ref selectors, explicit synced expiry, the per-root flock (completed 2026-11-30)
- [x] **Phase 34: Mount, write-log owner and temporary branches** (#86) - `mount --root`, tags mount read-only, the write log names its ref and is replayed onto it first, `mount --commit <hash> --temp`, 24 h TTL, reaping, promote (completed 2026-12-01)
- [x] **Phase 35: Root commit and live operations** (#91) - `root commit [--snapshot]` on an unmounted or a mounted ref, the `ctl/` request spool for every root and pin command, online or offline by the store flock (completed 2026-12-01)
- [x] **Phase 36: Rehash, crash tests and docs** (#86) - rehash over refs and commits, scrub checks every ref, kill -9 rounds with the new commands, `docs/design/registry.md` and the format, write-log and limits docs (completed 2026-12-02)

### Phase 31: Registry, commits and format 9

**Goal**: A store has a ref registry outside the metadata tree, every commit writes an immutable content-addressed commit object, snapshots are replaced by tags, and GC gets its roots from the registry alone (#86)
**Depends on**: Phase 30 (store format 8 and the prolly maps from v2.3)
**Requirements**: CMT-01, CMT-02, CMT-03, REG-01, REG-02, REG-03, REG-05, GC-01
**Success Criteria** (what must be TRUE):
  1. `slicefs seed` makes a format 9 store with a random per-store node ID in `FORMAT` and one default branch; a store of format 8 or older is refused with a clear message, and an older release refuses a format 9 store (incompat flag)
  2. After a mount, a write and an unmount (and after a timer commit), the store holds a commit object that decodes to the metadata tree hash, the parent hash, the time in Unix seconds, the node ID and the message; a commit whose tree hash equals its parent's writes nothing and returns the current commit hash
  3. After `kill -9` at any point of a commit or a WAL rotation, the head and the registry read back together from one `RootUpdate` checkpoint; a registry change between commits (`RefPut` / `RefDel`) is synced before the call returns, also under `--wal no-wal`; a registry that does not decode refuses the mount instead of being skipped
  4. The `snapshot` commands, `SnapshotRecord`, `snapshot_roots` and `--auto-snapshot` are gone; every GC path (online at mount, offline `gc`, `gc --full`, rehash, scrub) takes its roots from one registry function, and a registry fixture with one ref of each kind keeps the objects of all of them through every path; GC refuses to run when the registry did not load whole
  5. A commit whose parent object is gone mounts, scrubs and lists without a damage report (the parent reads as "pruned"), and GC marks a commit object but never walks to its parents
**Plans**: 10/10 plans complete (serial, one per wave)

Plans:
- [x] 31-01-PLAN.md — tracer: commit object on every commit, RootUpdate v2, scan_store, seed and load; unchanged tree writes nothing (CMT-01, CMT-02)
- [x] 31-02-PLAN.md — registry model (UUIDv7, kinds, props) and its checkpoint in every RootUpdate (REG-01, REG-02)
- [x] 31-03-PLAN.md — RefPut / RefDel records, strict replay (Bad = hard error); dormant compactor and background GC deleted (REG-02, GC-01)
- [x] 31-04-PLAN.md — log_durable under every --wal (no-wal keeps roots and refs), put_ref / del_ref, owner ref follows head, fault-point crash cases (REG-02)
- [x] 31-05-PLAN.md — format 9: node line, refs incompat flag, default branch at seed, older formats refused, seed refuses an existing store (REG-03)
- [x] 31-06-PLAN.md — snapshot commands, --snapshot, --auto-snapshot and CLI snapshot makers removed from the code (REG-05)
- [x] 31-07-PLAN.md — scripts, CI and docs without snapshot commands (REG-05)
- [x] 31-08-PLAN.md — GcRoots and Registry::gc_roots used by every GC path, epoch in the skip, mount head check, tag fixture (GC-01, CMT-03)
- [x] 31-09-PLAN.md — rehash over every ref (OQ3); scrub keeps gc_roots, a pruned parent is not damage (GC-01, CMT-03)
- [x] 31-10-PLAN.md — snapshot code deleted last; tag GC tests; 1000-commit chain (REG-05, CMT-03)

### Phase 32: GC hardening and registry scale

**Goal**: GC stays correct while refs change and when refs are many, and the cost of a large registry is measured before any command creates refs freely (#86)
**Depends on**: Phase 31
**Requirements**: GC-02, GC-03, REG-06
**Success Criteria** (what must be TRUE):
  1. A GC captures the registry once, under the same gate hold as its start, and uses that one list for all partitions; a test that creates, moves and deletes refs while a GC runs finds no object of the captured list missing afterwards (decision A1: the "one list" is the first capture of the run, used as a floor plus the current registry and head in every part)
  2. A ref made from a raw commit hash while a GC runs never loses objects; the protocol (publish-then-verify or an equal one) is chosen by a written spike and proved with forced interleavings, and a ref whose target does not resolve is refused with an error that names the ref
  3. The mark cost at 1, 100 and 10,000 refs that share a 1M-inode state is measured and recorded; the result is a fix (for example a visited set) with its numbers, or a documented limit
  4. A registry with 10,000 refs is measured (commit time and checkpoint size), and the soft limit is written in `docs/user/limits.md`
**Plans**: 5/5 plans complete (serial, one per wave)

Plans:
- [x] 32-01-PLAN.md — tracer: ChunkStore::gc_state, put_ref free path (head or named target), raw hash refused with GcRunning during a GC (GC-02)
- [x] 32-02-PLAN.md — protocol C: closure verify (TargetUnresolved), recheck under commit_lock with one retry, verify-to-publish hook tests (GC-02)
- [x] 32-03-PLAN.md — registry capture in the gate hold after commit_cut; first capture is the floor of every part; ref changes during exact and 2/3-part GCs (GC-02)
- [x] 32-04-PLAN.md — prolly visit_skipping, capped 16 MiB visited set of internal and leaf nodes (leaves at most a quarter) in the strict marks, temp-space estimate, flipped tag_roots test (GC-03)
- [x] 32-05-PLAN.md — #[ignore] ref_scale_bench run once by hand at 1/100/10,000 refs on 1M files; docs/research/ref-scale.md and both limits pages (GC-03, REG-06)

### Phase 33: Offline root and pin commands

**Goal**: A user can create, list, rename, clone and delete roots, read their history and pin commits on a store that no mount holds, and expiry removes ended refs safely (#88, #89, #90)
**Depends on**: Phase 32
**Requirements**: ROOT-01, ROOT-02, ROOT-03, ROOT-04, ROOT-05, ROOT-07, REG-04, PIN-01, PIN-02, MNT-02
**Success Criteria** (what must be TRUE):
  1. `slicefs root create` makes a new branch at an empty commit and prints its UUIDv7 ID; `root list` (with `--kind` and `--json`) shows the shortest unique ID prefix, kind, name, target commit, parent, creation time, expiry and whether the ref is mounted, and `--json` gives full IDs and a schema version; `root set` and `unset` change properties (rename is `set ... name`) and no commit hash changes
  2. A ref can be named by its full ID, by a unique prefix of at least 6 hex digits, or by a unique name; a name or prefix that matches more than one ref fails with "ambiguous" and lists the candidates; empty names, names that start with `-`, control characters, more than 255 bytes, and names that parse as a UUID are refused
  3. `root clone` makes a branch or tag at the source commit in O(1) (no object is copied); clone and source change independently, and after `root delete` of the source and a GC the clone still reads all its data; `root delete` prints the last commit hash, refuses the default or the last branch without `--force`, and leaves the objects to the next GC; `root log` lists a ref's commit chain back to the first pruned parent
  4. `pin add`, `pin list` and `pin rm` keep a commit (its tree and file content) alive through GC until the pin is removed or its `--ttl` ends; an ended pin or temporary-branch TTL is removed by an explicit, synced record with one `now` per pass, never while the clock is behind the highest time the registry has seen (tested with an injected clock)
  5. "Mounted" is decided by the per-root flock `roots/<id>.lock`, never by `mount.lock`: a mount holds the lock of its ref; `root delete` and expiry take the lock before they act and refuse or skip a held ref; a `mount.lock` left by a crash does not make a ref look mounted
**Plans**: 11/11 plans complete (serial, one per wave)

Plans:
- [x] 33-01-PLAN.md — tracer (read path): `root list` through the binary; RootLock (mounted from the flock only), read retry, registry helpers (names, short prefixes, ID text) (ROOT-02, MNT-02, REG-04)
- [x] 33-02-PLAN.md — tracer (write path): the changing-command driver (store lock, commit only with an empty log), `root create`, the offline-commit spike (ROOT-01, REG-04)
- [x] 33-03-PLAN.md — registry checkpoint v2: `default` and `expires` as reserved properties, high-water time; commits raise it; store accessors (ROOT-03, PIN-02)
- [x] 33-04-PLAN.md — pure parsers, test first: selectors (full ID, name, prefix >= 6, ambiguous), TTL text, `ObjectKey::from_hex` (REG-04, PIN-01)
- [x] 33-05-PLAN.md — `root set|unset` (rename, default move, reserved keys) and `root clone` (O(1), parent, no copied property) (ROOT-03, ROOT-04, REG-04)
- [x] 33-06-PLAN.md — `root delete [--force] [--gc]` with crash-safe default/owner paths and the root lock; mount refusal with no default; crash states stay repairable (ROOT-05, ROOT-04, MNT-02)
- [x] 33-07-PLAN.md — `root log`: first-parent chain, contains before read, `(pruned)` stop, full hashes in JSON (ROOT-07)
- [x] 33-08-PLAN.md — `pin add|list|rm` by hash or ref, `--ttl` as an absolute expiry (PIN-01, MNT-02)
- [x] 33-09-PLAN.md — expiry pass with an injected `now` and the high-water guard; run at the start of every changing command (PIN-02)
- [x] 33-10-PLAN.md — a mount holds its ref's root lock (read-only limit pinned by a test); expiry at mount start and in offline gc (MNT-02, PIN-02)
- [x] 33-11-PLAN.md — IN-04 raw-hash verify bench run once in release (background); `docs/user/roots.md` and stale doc sentences (all, IN-04)

### Phase 34: Mount, write-log owner and temporary branches

**Goal**: A user can mount any branch or tag, no write is lost or applied to the wrong ref after a crash, and a commit can be mounted writable through a temporary branch that cleans itself up (#86)
**Depends on**: Phase 33
**Requirements**: MNT-01, MNT-03, TMP-01, TMP-02, TMP-03
**Success Criteria** (what must be TRUE):
  1. `slicefs mount --root <ref>` mounts that branch writable; a tag mounts read-only (a write gives a read-only error); without `--root` the default branch is mounted
  2. After a `kill -9` on ref B with fsynced writes in its write log, `mount --root A` first replays B's log onto B and commits it; A mounts unchanged and B has every write, so nothing is lost or applied to the wrong ref
  3. `slicefs mount <mountpoint> --store S --commit <hash> --temp` mounts that commit through a new temporary branch; writes work and do not change the original commit or any branch; at unmount the temporary branch is deleted and its final commit hash is printed
  4. A temporary branch has a default TTL of 24 h; one left by a crashed mount is replayed onto itself at the next mount and committed, then gets a TTL of 24 h from that mount, and is reaped when the TTL ends (never while it is mounted); `slicefs root set <store> <temp> kind branch` turns it into a persistent branch and clears the TTL
**Plans**: 8/8 plans complete (serial, one per wave)

Plans:
- [x] 34-01-PLAN.md — tracer: A5 test first; `mount --root <branch>`, default branch, switch RootUpdate before create_wal, pending-log guard right after the resolve (MNT-01, MNT-03)
- [x] 34-02-PLAN.md — WR-02 rescue (detached head kept as a temp ref, 24 h); promote `root set <temp> kind branch`; `unset kind` refused; `--root <temp>` refused (TMP-03, MNT-03)
- [x] 34-03-PLAN.md — recover_pending_log: replay onto the log owner and commit before any switch; crash matrix and crash points (MNT-03)
- [x] 34-04-PLAN.md — EROFS guard in every mutating handler (MNT-01)
- [x] 34-05-PLAN.md — tag and pin mounts read-only, recovery first (OQ1), `--root` on ro_compat stores (MNT-01)
- [x] 34-06-PLAN.md — tracer (temp path): `mount --commit <hash> --temp` through put_ref and the switch; refusals; a store with no refs or no default branch is refused (TMP-01)
- [x] 34-07-PLAN.md — clean temp unmount: one switch record to the default branch, final hash on stdout / JSON; crash stop keeps the ref (TMP-01)
- [x] 34-08-PLAN.md — sweep: 24 h TTL for crashed and orphan temp refs; Docker smoke (`run.sh roots-smoke`); phase-wide docs check (TMP-02)

### Phase 35: Root commit and live operations

**Goal**: A user can commit a ref's current state now, on an unmounted or a mounted store, and run every root and pin command against a live mount (#91)
**Depends on**: Phase 34
**Requirements**: ROOT-06, LIVE-01, LIVE-02
**Success Criteria** (what must be TRUE):
  1. `slicefs root commit <store> [<ref>] [-m MSG]` commits the current state and prints the new commit hash; it returns only after the objects and the record are synced (a `kill -9` right after the return keeps the commit), and with no change it prints the existing hash and writes nothing; `--snapshot [--name N]` also makes a tag at that commit
  2. On an unmounted ref whose write log a crash left behind, `root commit` replays the log and then commits, so the printed commit holds the replayed writes
  3. With the store mounted, `root create|list|set|unset|clone|delete|commit` and `pin add|list|rm` run against the live mount through the `ctl/` spool (one file per request, atomic rename, UUIDv7 names, a result file); they return while a GC runs, because a thread other than the GC thread serves them, and stale requests are removed at the next mount start
  4. A command decides online versus offline by the store flock (it tries the offline lock first); a read-only mount refuses registry changes with a clear message; a mount under `--wal no-wal` still syncs registry records before a request returns
**Plans**: 8/8 plans complete (serial, one per wave)

Plans:
- [x] 35-01-PLAN.md — tracer: commit core (message and own outcome), offline root commit with replay; nothing to do writes nothing (ROOT-06)
- [x] 35-02-PLAN.md — offline root commit --snapshot [--name N]; expiry notes returned to the caller (ROOT-06)
- [x] 35-03-PLAN.md — tracer: ctl/ spool, request thread (after the root lock, stopped in shutdown), server.lock, root/pin list online, online/offline choice (LIVE-01, LIVE-02)
- [x] 35-04-PLAN.md — online root commit: durable at the reply (no-wal too), open files, --snapshot in the same request, tag mounts (ROOT-06, LIVE-01, LIVE-02)
- [x] 35-05-PLAN.md — shared driver; online set, unset, clone; update_ref; a promoted temp ref stays at the unmount (LIVE-01, LIVE-02)
- [x] 35-06-PLAN.md — online root create on its own StoreIo; fresh-target check proved with a parked GC, or the documented refusal (LIVE-01)
- [x] 35-07-PLAN.md — online root delete (--gc through the mount), pin add, pin rm; interim refusal removed (LIVE-01, LIVE-02)
- [x] 35-08-PLAN.md — every command against a GC parked in the mark and the sweep; waits named; live roots-smoke; docs sweep (LIVE-01, ROOT-06)

### Phase 36: Rehash, crash tests and docs

**Goal**: Rehash and scrub understand commits and refs, the crash tests prove that no ref or object is lost, and the docs describe the design and the limits (#86)
**Depends on**: Phase 35
**Requirements**: OPS-01, OPS-02, OPS-03
**Success Criteria** (what must be TRUE):
  1. `slicefs rehash` on a store with refs of every kind rewrites every ref target and every live commit (parents first), a pruned parent keeps its old hash and is tolerated, and every ref reads back and mounts after the rehash; `scrub` checks every ref and does not count a pruned parent as damage
  2. The kill -9 rounds include `root create`, `clone`, `delete`, `commit`, `pin add`, `pin rm` and a kill during a live request; after each crash every ref reads back and scrub finds no missing object
  3. `docs/design/registry.md` (new), `docs/design/store-format.md`, `docs/design/write-log.md` and `docs/user/limits.md` describe commits, refs, the registry, GC roots and the limits, and each fact is checked against the code
**Plans**: 5/5 plans complete (wave 1: 36-01, 36-02, 36-03 in parallel, disjoint files; wave 2: 36-04; wave 3: 36-05)

Plans:
- [x] 36-01-PLAN.md — tracer: rehash maps live parents, parents first; a parent that is not live stays pruned; every ref opens after the rehash (OPS-01)
- [x] 36-02-PLAN.md — scrub checks the tree of every ref: root check and path pass per distinct tree, additive `ref` field in the JSON (OPS-01)
- [x] 36-03-PLAN.md — tracer: ref actor (`crash_load refs`) with create and delete in the kill rounds, kill on sight of a live request, the ref oracle, tag `t0` (OPS-02)
- [x] 36-04-PLAN.md — every SC2 command in the actor, commit and read-only mount rules, the stop mode, the live-kill run rule, the crash docs with new results (OPS-02)
- [x] 36-05-PLAN.md — `docs/design/registry.md` (new), the layouts in `store-format.md`, `write-log.md` and the limits docs, each claim checked against the code (OPS-03)

## Progress

| Milestone | Phases | Plans | Status | Shipped |
|-----------|--------|-------|--------|---------|
| v1.0 Foundation | 1-7 | 24 | Complete | 2026-03-29 |
| v2.0 Streaming Writes & Hardening | 7.1-12 | 13 | Complete | 2026-11-17 |
| v2.1 Store Index & Measurements | 13-17 | 27 | Complete | 2026-11-20 |
| v2.2 Concurrency & Store Evolution | 18-24 | 69 | Complete | 2026-11-26 |
| v2.3 Prolly Metadata & Robustness | 25-30 | 34 | Complete (archived, not tagged) | 2026-11-29 |
| v2.4 Commits and refs | 31-36 | 0 | In progress | - |

**Execution order:** Phases run in numeric order: 31 → 32 → 33 → 34 → 35 → 36. They are one serial track.

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 31. Registry, commits and format 9 | 10/10 | Complete    | 2026-11-30 |
| 32. GC hardening and registry scale | 5/5 | Complete    | 2026-11-30 |
| 33. Offline root and pin commands | 11/11 | Complete    | 2026-11-30 |
| 34. Mount, write-log owner and temporary branches | 8/8 | Complete    | 2026-12-01 |
| 35. Root commit and live operations | 8/8 | Complete    | 2026-12-01 |
| 36. Rehash, crash tests and docs | 5/5 | Complete    | 2026-12-02 |
