# Roadmap: SliceFS

## Milestones

- ✅ **v1.0 Foundation** - Phases 1-7 (shipped 2026-03-29)
- ✅ **v2.0 Streaming Writes & Hardening** - Phases 7.1-12 (shipped 2026-11-17, tag `milestone-v2.0`)
- ✅ **v2.1 Store Index & Measurements** - Phases 13-17 (shipped 2026-11-20, release `v2.2.0`)
- ✅ **v2.2 Concurrency & Store Evolution** - Phases 18-24 (shipped 2026-11-26, release `v2.3.0`)
- ✅ **v2.3 Prolly Metadata & Robustness** - Phases 25-30 (archived 2026-11-29; release `v2.4.0` not tagged yet)
- ✅ **v2.4 Commits and refs** - Phases 31-36 (archived 2026-12-02; not tagged yet)
- ✅ **v2.5 Storage backends** - Phases 37-43 (archived 2026-12-09; not tagged yet)
- ✅ **v2.6 Correctness, test quality and release publishing** - Phases 44-51 (shipped 2026-12-15, releases `v2.6.0` and `v2.6.1`)
- ✅ **v2.7 Stable format, seed CLI and faster reads** - Phases 52-56 (shipped 2026-12-17, release `v2.7.0`; [archive](milestones/v2.7-ROADMAP.md))
- ✅ **v2.8 Branch open at scale, several mounts, user kit** - Phases 57-62 (completed 2026-12-22, release `v2.8.0` on 2026-12-23 through v2.9; [archive](milestones/v2.8-ROADMAP.md))
- ✅ **v2.9 Release v2.8 and two operator fixes** - Phases 63-66 (completed 2026-12-23, release `v2.8.0`; [archive](milestones/v2.9-ROADMAP.md))
- 🚧 **v2.10 Writes do not fail under load** - Phases 67-73 (in progress)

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

<details>
<summary>✅ v2.4 Commits and refs (Phases 31-36) - ARCHIVED 2026-12-02</summary>

- [x] Phase 31: Registry, commits and format 9 (#86) (10/10 plans) — completed 2026-11-30
- [x] Phase 32: GC hardening and registry scale (#86) (5/5 plans) — completed 2026-11-30
- [x] Phase 33: Offline root and pin commands (#88, #89, #90) (11/11 plans) — completed 2026-11-30
- [x] Phase 34: Mount, write-log owner and temporary branches (#86) (8/8 plans) — completed 2026-12-01
- [x] Phase 35: Root commit and live operations (#91) (8/8 plans) — completed 2026-12-01
- [x] Phase 36: Rehash, crash tests and docs (#86) (5/5 plans) — completed 2026-12-02

Not tagged yet (owner decides). Audit: 32/32 requirements, 12/12 flows, 16 tech-debt items. Full details: `.planning/milestones/v2.4-ROADMAP.md`. Audit: `.planning/milestones/v2.4-MILESTONE-AUDIT.md`.

</details>

<details>
<summary>✅ v2.5 Storage backends (Phases 37-43) - ARCHIVED 2026-12-09</summary>

- [x] Phase 37: Baseline and pre-registration (8/10 plans) — closed 2026-12-09 by the v2.5 audit: done in part (BASE-02 done; BASE-03 done in part, the rest superseded by ADR 0001; BASE-01 dropped)
- [x] Phase 38: Lab, mocks and conformance suite (5/5 plans) — closed 2026-12-09 by the v2.5 audit: done (LAB-06 on CI run 47226519602, accepted by the owner)
- [x] Phase 39: Three prototypes (outside GSD plans; records in `39-*.md`) — closed 2026-12-09 by the v2.5 audit: superseded by ADR 0001
- [x] Phase 40: Bench, score and ADR (no folder) — closed 2026-12-09 by the v2.5 audit: ADR 0001 is the output (DEC-01 superseded; DEC-02 moved to the NVMe backend milestone; DEC-03 accepted with deviations)
- [x] Phase 41: Mount SliceFS on the new store (35/35 plans; 41-05 superseded) — completed 2026-12-07
- [x] Phase 42: Reference S3 backend (2/2 plans) — completed 2026-12-07
- [x] Phase 42.1: Composition root: DI/IoC wiring in main (INSERTED) (10/10 plans) — completed 2026-12-08
- [x] Phase 43: Cleanup, docs and close-out (9/9 plans) — completed 2026-12-09

Not tagged (owner decides). Closeout: override_closeout (Phases 37 to 40 have no VERIFICATION.md by owner decision). Audit: 33/40 requirements met, the other 7 closed by dated owner decisions; 13/13 integration links, 7/7 flows. Full details: `.planning/milestones/v2.5-ROADMAP.md`. Audit: `.planning/milestones/v2.5-MILESTONE-AUDIT.md`.

</details>

<details>
<summary>✅ v2.6 Correctness, test quality and release publishing (Phases 44-51) - SHIPPED 2026-12-15</summary>

- [x] Phase 44: Engine correctness (5/5 plans) — completed 2026-12-10
- [x] Phase 45: Virtual time in tests (11/11 plans) — completed 2026-12-11; VT-02 and VT-03 deferred to the next milestone (#632, #451, #466)
- [x] Phase 46: In-process crash suite and stable timing tests (14/14 plans) — completed 2026-12-14
- [x] Phase 47: GC policy, index memory and sharding note (8/8 plans) — completed 2026-12-11
- [x] Phase 48: Remote store layout: packs and snapshot metadata (18/18 plans) — completed 2026-12-12
- [x] Phase 49: Remote store use: seed, fixed-commit mount, names and tar view (20/20 plans) — completed 2026-12-13
- [x] Phase 50: Release pipeline, gates and docs fix (6/6 plans) — completed 2026-12-14
- [x] Phase 51: Distribution and the real release (11/11 plans) — completed 2026-12-14

Releases `v2.6.0` (run 49427295233) and `v2.6.1` (run 49493598917), both 2026-12-15, tagged by `release.yml` on `main`. Closeout: override_closeout. Audit: 29/31 requirements met (5 by owner override), VT-02 and VT-03 deferred to the next milestone; integration 18/19, flows 5/5. Full details: `.planning/milestones/v2.6-ROADMAP.md`. Audit: `.planning/milestones/v2.6-MILESTONE-AUDIT.md`.

</details>

<details>
<summary>✅ v2.7 Stable format, seed CLI and faster reads (Phases 52-56) - SHIPPED 2026-12-17</summary>

- [x] Phase 52: Format-11 fixture and stability promise (4/4 plans) — completed 2026-12-15
- [x] Phase 53: Seed CLI: tag only, required name, idempotent (13/13 plans) — completed 2026-12-16
- [x] Phase 54: Read plan and pooled buffers (7/7 plans) — completed 2026-12-15; READ-01 partly met and accepted by the owner, the rest in #657
- [x] Phase 55: Decoded-chunk slot and cold-read measurement (7/7 plans) — completed 2026-12-16
- [x] Phase 56: Virtual time leftovers (8/8 plans) — completed 2026-12-15; the VT-03 leftovers were fixed before the release (PRs #693, #695)

Release `v2.7.0` (2026-12-17), tagged by `release.yml` on `main`. Closeout: override_closeout. Audit: 12/14 requirements met at `997afe7b` (gaps_found); owner decisions of 2026-12-17 accepted READ-01 as partly met and had the VT-03 leftovers fixed before the release; integration 9/9, flows 4/4. Full details: [`.planning/milestones/v2.7-ROADMAP.md`](milestones/v2.7-ROADMAP.md). Audit: [`.planning/milestones/v2.7-MILESTONE-AUDIT.md`](milestones/v2.7-MILESTONE-AUDIT.md).

</details>

<details>
<summary>✅ v2.8 Branch open at scale, several mounts, user kit (Phases 57-62) - COMPLETED 2026-12-22</summary>

- [x] Phase 62: Chunk-index layout measurement (6/6 plans) — completed 2026-12-18 (#711)
- [x] Phase 57: Branch open at scale (11/11 plans) — completed 2026-12-19 (#735); BOPEN-05 partly met and accepted by the owner
- [x] Phase 58: Bug report command and issue templates (4/4 plans) — completed 2026-12-19 (#736)
- [x] Phase 59: User guide (4/4 plans) — completed 2026-12-19 (#737)
- [x] Phase 60: Several mounts: one process, per-root gate, log and lock (8/8 plans) — completed 2026-12-21 (#742)
- [x] Phase 61: Several mounts: GC cut, crash replay, unmount and root list (13/13 plans) — completed 2026-12-22 (#750)

Released as `v2.8.0` on 2026-12-23 through milestone v2.9 (tagged by `release.yml` on `main`). Closeout: override_closeout (5 deferred items of Phase 60 acknowledged, 2 resolved). Audit: tech_debt, 24/24 requirements (BOPEN-05 partial, accepted), integration 4/4, flows 1/1. Full details: [`.planning/milestones/v2.8-ROADMAP.md`](milestones/v2.8-ROADMAP.md). Audit: [`.planning/milestones/v2.8-MILESTONE-AUDIT.md`](milestones/v2.8-MILESTONE-AUDIT.md).

</details>

<details>
<summary>✅ v2.9 Release v2.8 and two operator fixes (Phases 63-66) - COMPLETED 2026-12-23</summary>

- [x] Phase 63: GC exit code (1/1 plans) — completed 2026-12-22 (#755)
- [x] Phase 64: Unmount time limit at the first signal (3/3 plans) — completed 2026-12-22 (#759)
- [x] Phase 65: Release v2.8.0 (1/1 plans) — completed 2026-12-23 (#762-#783)
- [x] Phase 66: LRU snapshot page cache (#573) (1/1 plans) — completed 2026-12-23 (#784)

Release `v2.8.0` (2026-12-23), tagged by `release.yml` on `main`; it has Phases 63 and 64. Phase 66 is in `develop` and ships in the next release. Audit: tech_debt, 12/12 requirements (REL-04 with a caveat), integration 5/5, flows 2/2; the owner accepted the tech debt. Full details: [`.planning/milestones/v2.9-ROADMAP.md`](milestones/v2.9-ROADMAP.md). Audit: [`.planning/milestones/v2.9-MILESTONE-AUDIT.md`](milestones/v2.9-MILESTONE-AUDIT.md).

</details>

### 🚧 v2.10 Writes do not fail under load (In Progress)

**Milestone Goal:** Under heavy load or a busy store, a write, a release, a write-log replay and a commit wait while the store makes progress, or succeed. They do not return EIO or `Busy` only because of contention or a slow store. A wait ends with an error only when the store makes no progress for the stall limit (default 60 s), so no call hangs forever. Each fix has a test on virtual time that fails before the fix. No timeout is raised and no retry is added to hide a cause.

- [x] **Phase 67: Evidence, counters and red tests** - every source of EIO or `Busy` on the write path counts itself; one S7 run on current code names each cause (#170) (completed 2026-12-24)
- [x] **Phase 68: Stall primitive and progress sources** - one no-progress detector, one store-wide progress count, `stall_limit` in `Config`, a stop flag (completed 2026-12-24)
- [x] **Phase 69: Patient waiters in the mount** - step wait, request deadline, commit gate and parked-queue space wait while the store makes progress (#655, #422 wait cases) (completed 2026-12-25)
- [x] **Phase 70: Engine slot wait (#734)** - a put of a pack of many objects waits for slots while uploads finish; `Busy` only after the stall limit (completed 2026-12-26)
- [x] **Phase 71: Release, replay and commit on a busy store (#422)** - release, replay and commit wait and try again, with no data loss (completed 2026-12-29)
- [x] **Phase 72: Pessimistic step fallback (#655)** - after K dropped steps the write runs its step with the cell locked and finishes
- [x] **Phase 73: Close #170 and docs** - S7 and a slow disk give no EIO; `docs/user/limits.md` says what a wait is and how to leave a stuck store (completed 2027-01-01)
- [x] **Phase 73.1: A stop bounds every slot wait (INSERTED)** - after the first stop signal, background slot waits end at once; the final commit and unmount upload waits end when no upload finishes for `mount.unmount_limit` (owner decision 2027-01-01, supersedes Phase 70 D-04; STALL-04) (verified 2027-01-02, not merged)

### Phase 67: Evidence, counters and red tests

**Goal**: The owner and each later phase know, from one run on current code, which wait or error produced each EIO and each flusher error of S7 and where the 45.6 s commit went, and each source of EIO or `Busy` on the write path counts itself. No behavior changes in this phase.
**Depends on**: Nothing (first phase of v2.10; v2.9 ended at Phase 66)
**Requirements**: EVID-01, EVID-02, EVID-03, EVID-04
**Success Criteria** (what must be TRUE):
  1. `slicefs stats` shows an always-on counter for each of the seven sources of EIO or `Busy` on the write, flusher, release, replay and commit paths: slot wait, step wait, step tries, request deadline, gate deadline, parked-queue space and the 60 s busy limit (`busy_limit`). A test on virtual time forces each source once and sees its counter go up by one (EVID-01).
  2. One S7 run on current code (seed `1795492903707110156`, 4 writers x 2 GiB, flusher on, Docker Linux) is recorded in `.planning/debug/170-eio-under-load.md` with its stderr and counters. It names the source of each EIO and each flusher error (or says that none was seen), and it splits the time of the slowest commit into gate, cut and finish (`cs.sync`, journal sync, `commit_branch`) (EVID-02).
  3. A test makes the final release of a write-log replay meet a busy store and shows whether data is lost after the next mount. The result is recorded; if data is lost, a separate bug issue is open (EVID-03).
  4. A test makes a manifest-page put meet a busy store and shows whether a ZERO digest is installed. The result is recorded; if it is installed, a separate bug issue is open (EVID-04).
**Plans**: 5/5 plans complete

Plans:
**Wave 1**
- [x] 67-01-PLAN.md — tracer: `BusyCounters` through `App`, ctl `stats` op, `slicefs stats` live section and `--json` `live` (wave 1)
- [x] 67-02-PLAN.md — EVID-03 confirmed; EVID-04 ZERO-digest red test, owner gate if red (wave 1)

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 67-03-PLAN.md — count sites: slot wait, step wait, step tries, request deadline in the step wait (wave 2)
- [x] 67-04-PLAN.md — count sites: parked-queue space, busy-retry deadline, `busy_limit`; mount park wiring (wave 2)

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 67-05-PLAN.md — EVID-02: S7 prints, commit finish split, the run and the record (wave 3)

### Phase 68: Stall primitive and progress sources

**Goal**: One no-progress detector and one store-wide progress count exist on the injected clock, so each later wait can end by "no progress for the stall limit" and not by a fixed time. This phase only adds them; the waits move onto them in Phases 69-72.
**Depends on**: Phase 67
**Requirements**: STALL-01, STALL-02, STALL-03, STALL-04
**Success Criteria** (what must be TRUE):
  1. On a manual clock, `Stall` reports "no progress" at exactly `stall_limit` after the last progress and not before, and each progress step starts the count again; the test uses no real time (STALL-01).
  2. The store-wide progress count goes up by one at each finished pack upload, and a thread that did not start the upload can read it (STALL-01).
  3. `stall_limit` can be set by flag, environment variable and TOML, with the default 60 s. A start check refuses a value that breaks `SUBMIT_WAIT > 3 x stall_limit`, with a message that names the bound (STALL-02).
  4. The busy mark is set where the store wait ends: for an error of any type at that point, a caller on the same thread (the commit) can still tell "busy" from a real error (STALL-03).
  5. A stop flag is set at the first stop signal and at the entry of `destroy`; a wait that uses `Stall` and sees the flag ends at once, with no advance of the clock (STALL-04).
**Plans**: 4/4 plans complete

Plans:
**Wave 1**
- [x] 68-01-PLAN.md — tracer: `Stall`, `StopFlag`, progress count on `Store` (+1 per upload end), `ChunkStore::progress`, `App::stop_flag` (wave 1)
- [x] 68-02-PLAN.md — `mount.stall_limit` (flag, env, TOML), 1..=66 check against `SUBMIT_WAIT`, store-wide row, docs (wave 1)
- [x] 68-03-PLAN.md — busy mark moves into chunk-store, set at `timed_out`; commit keeps the mark (wave 1)

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 68-04-PLAN.md — stop flag set at the first signal (`signal_stop`) and at `destroy` entry (wave 2)

### Phase 69: Patient waiters in the mount

**Goal**: A writer that waits for another writer, a request with its deadline, a commit that waits for the gate and a parked item that waits for queue space wait while the store makes progress, and end with an error only after the stall limit with no progress. This phase comes before the engine change, so a longer engine wait cannot give a false EIO to a waiter of a live holder.
**Depends on**: Phase 68
**Requirements**: WAIT-01, WAIT-02, WAIT-03
**Success Criteria** (what must be TRUE):
  1. On a manual clock, a writer that waits for another writer's step while the holder's pack upload takes 40 s (more than 15 s) gets no EIO and finishes after the upload; with no progress it gets EIO at the stall limit. `STEP_WAIT_MAX` no longer exists. The test fails before the change (WAIT-01).
  2. The request deadline, the commit-gate wait and the parked-queue space wait: with a finished upload every 59 s for several rounds, none of them ends in EIO; with no progress, each ends at the stall limit. The tests fail before the change (WAIT-02).
  3. Replay, commit and the test harness use one blocking busy-retry on `Stall`: it waits while uploads finish, gives the typed busy error at the stall limit, and each progress step ticks the pool watchdog, so the daemon is not stopped while a progressing store is waited on (WAIT-03). The new release and commit cases of Phase 71 use the same retry.
  4. The stop flag of Phase 68 ends each of these waits at once, tested on a manual clock with no advance of the clock.
**Plans**: 6/6 plans complete

Plans:
- [x] 69-01-PLAN.md — Wave 0: the criterion tests, red on the phase base (logs saved, committed ignored), and the SlowBackend end-to-end spike
- [x] 69-02-PLAN.md — Patience, wait_on_until, pause_watch, stall_limit through the App to every fs, wait_step on Patience, Started::stop sets the own flag (WAIT-01)
- [x] 69-03-PLAN.md — sliding request deadline of stall_limit (no fixed 120 s), the commit-gate wait on Patience (WAIT-02)
- [x] 69-04-PLAN.md — retry_busy with Retried/GiveUp; the two loops, handle_flush and the S7 harness write and commit on it (WAIT-03)
- [x] 69-05-PLAN.md — the park on Patience (item, space wait, retry thread, first attempt); the fixed busy window removed (WAIT-02)
- [x] 69-06-PLAN.md — user and design text (af:plain), phase gate and the tally of 31 mutations

### Phase 70: Engine slot wait (#734)

**Goal**: A put of a pack of many objects waits for an upload slot while uploads finish and fails with `Busy` only when no upload ends for the stall limit, also on a slow disk or link.
**Depends on**: Phase 69 (the waiters above the engine are patient first)
**Requirements**: ENG-01, ENG-02, ENG-03
**Success Criteria** (what must be TRUE):
  1. On a fake backend and a manual clock, with an upload that ends every 59 s for 10 rounds, a put of a pack of many objects does not fail with `Busy`; with no upload ending, it fails with `Busy` at exactly the stall limit. This holds for all three cases of `store_in`. The tests fail before the change (the 10 s `slot_wait`) (ENG-01).
  2. A waiting put wakes when an upload ends, when an upload fails, when the lease is lost and at `close()`. Each wake-up is tested by its event, with no advance of the clock (ENG-02).
  3. While a put waits, the lease is renewed, `close()` returns, and another thread can take the global `WINDOW` lock (ENG-02).
  4. With the mount's 10 s `slot_yield`, a waiting request goes to the retry queue, its thread is free, and the call does not fail: it finishes when a slot is free. A put on the engine alone, with the engine default, has no hand-back (ENG-03).
**Plans**: 7/7 plans complete

Plans:
- [x] 70-01-PLAN.md — Wave 0: the criterion tests of SC1-SC4, red on the phase base (logs saved, committed ignored), and the guards
- [x] 70-02-PLAN.md — the hand-back thread scope; the mount park gives 10 s (`SLOT_YIELD`) to each attempt; the rigs move from a short slot wait to a short hand-back (ENG-03 wiring)
- [x] 70-03-PLAN.md — one wait turn for the three cases of `store_in` on the stall rule; `Tuning::slot_stall` (owner O1: variant A) set from `mount.stall_limit`; the injected wake cap; the engine tests of the old rule rewritten (ENG-01)
- [x] 70-04-PLAN.md — the front, mount and CLI tests green (a big-chunk write parks and reads back); the last old-rule tests moved; `Tuning::slot_wait` removed (ENG-01, ENG-03)
- [x] 70-05-PLAN.md — the event counter; the wakes at a lost lease and at `close()`, also on a mount; renewal not blocked (ENG-02)
- [x] 70-06-PLAN.md — the `WINDOW` retry loop (`try_put`, the wait outside the lock); the Linux memory bound (ENG-02)
- [x] 70-07-PLAN.md — user and design text (af:plain), the release note of the rename, both request bounds, the final gate (Linux suite, docs check), the tally of 44 mutations, the coverage gate of the Safety workflow

### Phase 71: Release, replay and commit on a busy store (#422)

**Goal**: A release, the write-log replay at mount and each commit (`root commit`, the commit after replay, the final commit at unmount) wait on a busy store and try again, as write, flush and fsync do, and no data is lost on the way.
**Depends on**: Phase 70 (and Phase 69 for the stop rule and the shared retry)
**Requirements**: REL-01, REL-02, REL-03
**Conditional**: if the EVID-04 test shows that a busy manifest-page put installs a ZERO digest, its fix goes into this phase before the retry work. It has no requirement ID and is tracked by the bug issue that EVID-04 opens.
**Success Criteria** (what must be TRUE):
  1. A `release` on a busy store frees its handle once, keeps its dirty data, returns with no request deadline and finishes later through the retry queue. A store that is busy for several tries and then free gives the full file content, and releases of one inode finish in order. The test fails before the change (REL-01).
  2. Replay at mount waits on a busy store and does not stop. A record whose inode could not be finished is not marked as replayed; after the store is free, or after a crash and a new mount, the content is complete. If the EVID-03 test showed a loss, it now passes (REL-02).
  3. `root commit`, the commit after replay and the final commit at unmount try again on a busy store, outside the exclusive gate: readers and writers of the mount are not blocked while the retry waits. A store that is busy for several stall-limit periods but makes progress gives success; with no progress the caller gets the typed busy error and not `Corrupted` (REL-03).
  4. A test in the in-process crash suite (`crash_inproc/fault.rs`) shows that a whole-commit retry after a made cut loses no acknowledged data and leaves no damaged commit (REL-03).
  5. The gate wait of `release` and `releasedir` has the stall limit and ends at the stop flag, like the other gate waits of Phase 69 (carried from the Phase 69 review).
  6. A busy-retry pause on the manual clock cannot wait for a clock that nobody moves: the final commit of the stress harness on a busy store ends or moves the clock, and a test shows it (carried from the Phase 69 stress-harness debug session).
  7. The `g839` gate-wait test does not fail under load: the cause of its `Err(Timeout)` and "no event" failures with 6 module processes in parallel is found and fixed, and a loop of at least 120 module runs at 6 in parallel is green (#842).
**Plans**: 17/17 plans complete

Plans:
**Wave 1**
- [x] 71-01-PLAN.md — Wave 1: precondition (the D-28 fix of `fix/destroy-busy-finalize` is in HEAD), the phase base, and the replay red tests (D-10 truncate and setattr arms, REL-02, WR-05)
- [x] 71-02-PLAN.md — Wave 1: SC7 debug session of `g839` under load (#842): base loop, falsification arms, the cure, a guard test, 120 runs at 6 in parallel

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 71-03-PLAN.md — the engine bound of every upload wait (`Writer::flush`, `sync`, `close`) by `Tuning::slot_stall` (owner answer Q3)

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 71-04-PLAN.md — `MetaError::Busy` and `#[non_exhaustive]`, one mapping function at the metadata boundary, errno `EIO` (owner answer Q1)

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 71-05-PLAN.md — the release split (`release_detach`, `finalize_released`) and the release and releasedir gate wait on the stall rule (SC5)

**Wave 5** *(blocked on Wave 4 completion)*
- [x] 71-06-PLAN.md — a busy release replies at once and finishes in the retry park; a release hands back (REL-01, SC1)
- [x] 71-07-PLAN.md — write-log replay on the shared retry; the strict truncate arm; a give-up keeps the log (REL-02, SC2)

**Wave 6** *(blocked on Wave 5 completion)*
- [x] 71-08-PLAN.md — `commit_retrying` for `root commit` and the commit after replay, outside the gate; the D-15 hand-back decided by the sustained-writes test (REL-03, SC3)

**Wave 7** *(blocked on Wave 6 completion)*
- [x] 71-09-PLAN.md — the final commit at unmount as one retried unit on top of the D-28 fix (D-17); the stress-harness final commit moves the clock (SC6)
- [x] 71-10-PLAN.md — the crash-suite proof of a whole-commit retry after a made cut (SC4)

**Wave 8** *(blocked on Wave 7 completion)*
- [x] 71-11-PLAN.md — exit code 75: `exit_code`, the typed busy reply on the control socket, typed replay and `recover_pending` errors (owner answer Q2)

**Wave 9** *(blocked on Wave 8 completion)*
- [x] 71-12-PLAN.md — exit code 75 for the mount start and end, joined mounts and every other command; the help text and `commands.md`

**Wave 10** *(blocked on Wave 9 completion)*
- [x] 71-13-PLAN.md — the docs and the release note through af:plain (D-25)

**Wave 11** *(blocked on Wave 10 completion)*
- [x] 71-14-PLAN.md — the final gate, the Linux suite, the SC7 loop on the final head, push, and the Safety coverage gate

**Wave 12** *(review fixes)*
- [x] 71-15-PLAN.md — the review fixes (CR-01, CR-02, WR-01 to WR-03), the busy replay at the mount start, the final gate

**Wave 13** *(owner decision on D-15)*
- [x] 71-16-PLAN.md — a slot reservation for the cut of `root commit` in place of the growing hand-back; `store create` has no exit 75; the final gate on one head

**Wave 14** *(owner decision: cure the multi-wait give-up in the engine)*
- [x] 71-18-PLAN.md — after a give-up with no store progress, a later wait on the same store ends at once; the final commit at the unmount keeps its own stall; a returned pack write is progress (the gap of #851); loom models of the slot reservation

### Phase 72: Pessimistic step fallback (#655)

**Goal**: Contention on one file never fails a write: after K dropped steps the write runs its step with the cell locked and finishes, unless the store has a real error.
**Depends on**: Phase 67 (the counters) and Phase 69 (the wait case). It does not depend on Phases 70 and 71 and can run in parallel with Phase 71.
**Requirements**: STEP-01, STEP-02, STEP-03
**Success Criteria** (what must be TRUE):
  1. With `test_drop_steps` set to drop 15, 16, 17 and 1000 steps, the write returns success at all four sites that use `STEP_TRIES` (`write_in_cell`, `drain_lined_up`, the post-apply loop and `setattr_size_open`); a real store error still gives its honest errno. The tests fail before the change (STEP-01).
  2. After K dropped steps (default 3, key `write.step_fallback` in `Config` with `off` or a number, injected through `App`) the step runs with the cell locked; `off` keeps the old behavior (STEP-01).
  3. `slicefs stats` shows the dropped steps and the fallbacks, and a test sees both counters go up (STEP-02).
  4. A reader of another file is not blocked while file A falls back; a writer plus an fsync loop on one file gives no EIO; the rank checker and the stress harness (`drop_every`) show no deadlock (STEP-03).
**Plans**: 10/10 plans executed

Plans:
**Wave 1**
- [x] 72-01-PLAN.md — tracer: `StepPolicy` (`Off`, `After`), `Tries`, the two counters, the locked in-order stream step of `write_in_cell` (red first); D-02 spike part (b)

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 72-02-PLAN.md — `write.step_fallback` in `Config` -> `App` (`AppBuilder::step_policy`) -> the mount and recovery file systems; D-02 spike part (a) on a slow mount

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 72-03-PLAN.md — flag `--step-fallback`, variable, TOML row, parse, whole-store option, binary checks, `config.md` and `commands.md`

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 72-04-PLAN.md — site A complete: locked `to_overlay`, locked cap step with its accounting, gap fill, append size read, content check; the interim exit goes

**Wave 5** *(blocked on Wave 4 completion)*
- [x] 72-05-PLAN.md — sites B (`drain_lined_up`), C (post-apply loop, probe first) and D (`setattr_size_open`); stress cases `drop_every` 1 and 3

**Wave 6** *(blocked on Wave 5 completion)*
- [x] 72-06-PLAN.md — `slicefs stats` live keys and rows, `steps:` line, store-host end-to-end test, README and release note

**Wave 7** *(blocked on Wave 6 completion)*
- [x] 72-07-PLAN.md — real fsync inside a step (test seams), errno through the locked twins, `AlwaysLocked` broad regression, long stress and deadlock runs

**Wave 8** *(blocked on Wave 7 completion)*
- [x] 72-08-PLAN.md — final gate: every target under `timeout 590`, clippy, loom, inventories, docs, Linux `run.sh all`, coverage 95.00, mutation tally (45 red records)

**Wave 9**
- [x] 72-09-PLAN.md — gap closure of the review and the verification: CR-01 (a read error is an errno), WR-01 (no stripe held while a cell is awaited), WR-02, WR-04, IN-03, IN-06, the concurrent SC4 case, docs

**Wave 10**
- [x] 72-10-PLAN.md — after the rebase onto develop (Phase 71 merged): `#[non_exhaustive]` on `StepFallback` and `StepDecision`, a stop ends the slot wait of a locked step, the unmount note in whats-new, gates on the final head

### Phase 73: Close #170 and docs

**Goal**: S7 and a slow disk give no EIO, and a user can read what a wait is, what can still fail, and how to leave a stuck store.
**Depends on**: Phase 71 and Phase 72 (and with them Phases 69 and 70)
**Requirements**: DOC-01, DOC-02, DOC-03
**Conditional**: COND-01 (`CreditGate`, a byte reservation against the dirty budget) is built only if the EVID-02 run or the DOC-01 run shows that the per-file hard cap does not bound memory well enough. It may fail with EIO only at a true stall (owner decision 2026-12-23). If it is not needed, the evidence and the decision "not needed" are recorded in the phase.
**Success Criteria** (what must be TRUE):
  1. An S7 run after the fixes (same seed and settings as the EVID-02 run) and a by-hand check on a slow disk (throttled device or Docker volume, not in CI) give no EIO and no flusher error. Both results are recorded in #170 (DOC-01).
  2. `docs/user/limits.md`, written through af:plain, says: a wait lasts while the store makes progress; what can still fail and with which errno; that no errno means "busy"; the floor for a slow link (one whole pack within the stall limit); and the ways out of a stuck store (the stop signal, `umount -f`, the FUSE connection abort, and the pool watchdog that ends the daemon with `ENOTCONN`). The docs checks pass (DOC-02).
  3. No comment cites the removed `STORE_WAIT`, and a test fails if the write path maps the busy mark to EIO (DOC-03).
  4. No wait on the write path ends in EIO or `Busy` by a fixed time while the store makes progress: a list of each wait of the write path shows that it goes through `Stall`. This is the closing check of "the only time rule" of STALL-01, which Phase 68 builds and Phases 69-72 apply.
**Plans**: 6/6 plans executed
- [x] 73-01-PLAN.md — dead S7 store wait variable removed, `RIG_HAND_BACK`, opt-in throttle knobs of `run.sh harness`
- [x] 73-02-PLAN.md — the waits list `73-WAITS.md` and the section Waits under load in `limits.md`
- [x] 73-03-PLAN.md — mutation proof of the busy-mark consumers
- [x] 73-04-PLAN.md — gates on the final code head H
- [x] 73-05-PLAN.md — S7 runs (fast and 40 MiB/s disk) on H, COND-01 not needed
- [x] 73-06-PLAN.md — the #170 comment, phase summary and records

### Phase 73.1: A stop bounds every slot wait (INSERTED)

**Goal**: After the first stop signal (SIGTERM, SIGINT, SIGHUP, or `destroy`/unmount), no wait for a free upload slot lasts up to the stall limit (`slot_stall`, 60 s). Background slot waits end at once and leave their data dirty for the final commit. The final commit's slot wait and the unmount's upload waits end when no upload finishes for `mount.unmount_limit` (default 5 s). Owner decision 2027-01-01 ("Use mount.unmount_limit"); it supersedes Phase 70 decision D-04.
**Depends on**: Phase 73
**Requirements**: STALL-04
**Success Criteria** (what must be TRUE):
  1. After the first stop signal, the flusher, the timer commit and every other background slot wait end at once; their data stays dirty and the final commit stores it.
  2. The final commit's slot wait and the unmount's upload waits (store `sync`/`flush`/`close`, the store of open files at unmount) end when no upload finishes for `mount.unmount_limit`, not for the stall limit. The existing give-up paths then apply: write log kept and exit 75 (per-op, flush-on-fsync, periodic), exit 1 with no-wal.
  3. A write, flush or fsync that is in a slot wait at the stop does not wait longer than that bound.
  4. No new config key, env variable, flag or public Rust name.
  5. Tests at every level in virtual time (unit, integration, regression, end to end: a mount stopped with all upload slots full ends its unmount within about `mount.unmount_limit`, keeps the write log and exits 75; with progress, the data is stored), each behavior change red first, and a mutation check.
  6. `docs/user/config.md`, `docs/user/limits.md`, the design docs that describe D-04, and `docs/releases/whats-new.md` give the new rule (through af:plain).
**Plans**: 8/8 plans executed, plus the follow-ups 73.1-09 and 73.1-10 (one per wave; the waves are a chain: one worktree, and the slicefs tests build the engine)
- [x] 73.1-01-PLAN.md — engine: `flush_turn` reads the stop rule (D-03) and, after a stop, the hand-back (D-01); engine docs
- [x] 73.1-02-PLAN.md — tracer of D-01: the final commit after a stop ends at `mount.unmount_limit` with no progress; Route A wiring; D-04 controls; D-05 lines; progress case
- [x] 73.1-03-PLAN.md — request jobs and parked attempts end their slot wait at the stop (D-06); triage sweep; Pitfall 1 guard
- [x] 73.1-04-PLAN.md — flusher (`FlushStep::Stopped`), timer commit and `root commit` end their slot wait at the stop; the stop error; `wr01`
- [x] 73.1-05-PLAN.md — e2e matrix (flush-on-fsync, periodic, no-wal), store close bound, two mounts (D-08)
- [x] 73.1-06-PLAN.md — docs through af:plain, whats-new, `73.1-WAITS-DELTA.md`, comment sweep
- [x] 73.1-07-PLAN.md — mutation check M72-M98 (27 red; M99-M102 of the gaps in 73.1-08: 29 first-order red)
- [x] 73.1-08-PLAN.md — gates on the final head, Linux `run.sh all` and coverage 95.00, STALL-04 complete
- [x] 73.1-09 (follow-up, no PLAN file: the orchestrator prompt) — text and docs fixes of owner notes (g), (h): no-wal give-up text, stopped joined replay text, mount --help bound, no collector slot wait in the docs; M103-M114 (M114 cured by one site, 73137a44)
- [x] 73.1-10 (follow-up, no PLAN file) — all gates again on the code head 73137a44: 51 local gates, Linux `run.sh all` exit 0 (4052 tests), coverage 95.63 (3912 tests)

## Progress

| Milestone | Phases | Plans | Status | Shipped |
|-----------|--------|-------|--------|---------|
| v1.0 Foundation | 1-7 | 24 | Complete | 2026-03-29 |
| v2.0 Streaming Writes & Hardening | 7.1-12 | 13 | Complete | 2026-11-17 |
| v2.1 Store Index & Measurements | 13-17 | 27 | Complete | 2026-11-20 |
| v2.2 Concurrency & Store Evolution | 18-24 | 69 | Complete | 2026-11-26 |
| v2.3 Prolly Metadata & Robustness | 25-30 | 34 | Complete (archived, not tagged) | 2026-11-29 |
| v2.4 Commits and refs | 31-36 | 47 | Complete (archived, not tagged) | 2026-12-02 |
| v2.5 Storage backends | 37-43 | 69 | Complete (archived, not tagged) | 2026-12-09 |
| v2.6 Correctness, test quality and release publishing | 44-51 | 93 | Complete (releases v2.6.0, v2.6.1) | 2026-12-15 |
| v2.7 Stable format, seed CLI and faster reads | 52-56 | 39 | Complete (release v2.7.0) | 2026-12-17 |
| v2.8 Branch open at scale, several mounts, user kit | 57-62 | 46 | Complete (release v2.8.0, through v2.9) | 2026-12-22 |
| v2.9 Release v2.8 and two operator fixes | 63-66 | 6 | Complete (release v2.8.0; Phase 66 in the next release) | 2026-12-23 |
| v2.10 Writes do not fail under load | 67-73.1 | 65 | In progress (Phase 73 executed, not merged; Phase 73.1 verified, not merged) | - |
