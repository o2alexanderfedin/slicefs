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
- 🚧 **v2.8 Branch open at scale, several mounts, user kit** - Phases 57-62 (not started)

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

### 🚧 v2.8 Branch open at scale, several mounts, user kit (Phases 57-62)

**Milestone goal:** The time to open a branch does not grow with the number of packs. One store can have several mounts at the same time. A first user has a bug report command and a user guide.

**Order of work** (owner, 2026-12-18): #709 (branch open) has the highest priority and goes first. The user kit comes next: #160 (bug report command), then #164 (user guide). #92 (several mounts) is the largest item and has two phases. #110 (chunk-index layout) has low priority, is measurement only and goes last.

**Constraints for each phase** (owner): store format 11 is frozen. Each layout change needs a read path for old stores, and the format-11 fixture check of Phase 52 must pass. Tests use virtual time (the injected `Clock`), not fixed real waits. The memory of the daemon for one file stays bounded. Each optimization is injectable through `App`. Linux FUSE tests run only through `scripts/docker-linux-test/run.sh`. Speed numbers come from interleaved A/B runs, not from a quiet machine. Each docs page goes through `af:plain`.

**Boundaries between phases:**
- Phase 57 fixes the branch open of #709 and the large-chunk upload slots. It comes first. Its change of the `--chunk-profile` help text is read by the check of Phase 59.
- Phase 58 adds `slicefs report` and the issue templates (#160). It has no code link to Phase 57. Owner order puts it after Phase 57.
- Phase 59 writes the user guide (#164). It needs Phase 58: GUIDE-04 documents `slicefs report` (RPT-01), and `commands.md` lists it. From Phase 59 on, a CI check keeps `commands.md` equal to `--help`.
- Phase 60 is the first half of #92: one process serves several FUSE sessions, with a commit gate, a write log and a lock for each root. Today `ctl/mounted.lock` refuses a second mount of one store on one machine, and a live `root commit` goes through the request spool in `crates/slicefs/src/ctl.rs`. Phase 60 ends with a guard: no GC runs while more than one root is mounted. This keeps the data safe until Phase 61.
- Phase 61 is the second half of #92: the GC cut over all mounted roots (it replaces the guard), crash replay for each root, unmount and signal handling, and `root list`. It needs Phase 60.
- Phases 60 and 61 change `--help`, the mount options and the data that `slicefs report` reads. Each change updates `commands.md` and `troubleshooting.md` in the same PR (the Phase 59 check fails if not). `slicefs report` must show each mount when several run (RPT-01 names one running mount).
- Phase 62 measures the chunk-index options of #110. It touches only a benchmark and a design doc. Owner decision 2026-12-18: Phase 62 runs first, because its numbers pick the shard and filter layout of the store index of Phase 57.

**Not in this milestone:** several processes that write one store (#92 option b), a decision to build a #110 option for the local chunk index, a prolly tree for the chunk index, telemetry, readahead for cold reads (#657), write path W0 (#654), one pool code path (#688), the migration script (#155), the NVMe backend and dogfood runs (#161).

**Execution order:** Phase 62 runs first (owner decision 2026-12-18), then 57, then 58, then 59. Phase 60 follows 59 (and needs 57), and Phase 61 follows 60.

**Research flags** (owner, 2026-12-18: research is done for each phase when the phase needs it; run `/gsd-plan-phase <N> --research-phase` only when the plan step needs it):
- Likely needed: Phase 57 (how a branch open reads a pack table only when a lookup needs it, or reads one index object; how dedup finds a chunk in an old pack; the read path for a store with no new object; the upload slots). Phase 60 (several FUSE sessions in one process on the vendored `fuser`, on libfuse and on FSKit; how a later `mount` joins the running process, for example through the `ctl/` spool; the commit gate for each root). Phase 61 (the GC cut over all mounted roots; crash replay and the signal path for several mounts).
- Not needed: Phase 58, Phase 59 and Phase 62 (Phase 62 adds IDX-03, a model of runs kept as store objects). The issues (#160, #164, #110) give the method.

- [x] **Phase 57: Branch open at scale** - `root create` and `mount --branch` make a number of GETs that does not grow with the pack count, format 11 stays readable, dedup still finds old chunks, `--chunk-profile` docs state the large-chunk rule, and large-chunk packs do not fill the upload slots (#709)
- [x] **Phase 58: Bug report command and issue templates** - `slicefs report <store>` prints versions, OS, FUSE library, store format, stats and mount options with no file names, data or user paths; GitHub bug report and feature request templates (#160)
- [x] **Phase 59: User guide** - quick start, commands checked against `--help` by CI, troubleshooting, reporting bugs, and a README link with a guide index (#164)
- [x] **Phase 60: Several mounts: one process, per-root gate, log and lock** - roots A and B of one store are mounted at the same time and served by one process, a commit of one root does not stop the other, a second writable mount of one root is refused, and no GC runs while more than one root is mounted (#92)
- [x] **Phase 61: Several mounts: GC cut, crash replay, unmount and root list** - GC over all mounted roots frees nothing in use, each root replays its own log after a crash, one unmount or a signal behaves correctly, and `root list` shows the mounts (#92) (completed 2026-12-21)
- [x] **Phase 62: Chunk-index layout measurement** - a script measures the current layout, filters and fences from mapped runs, and shards by ID range at 10M and 100M objects, and the results go in `docs/design/chunk-store.md` (#110)

### Phase 57: Branch open at scale

**Goal**: The time to open a branch does not grow with the number of packs in the store. A first commit with a large-chunk profile is no longer about 2x slower than a first commit with ordinary packs.
**Depends on**: Phase 62 (its numbers pick the shard and filter layout of the store index)
**Requirements**: BOPEN-01, BOPEN-02, BOPEN-03, BOPEN-04, BOPEN-05
**Success Criteria** (what must be TRUE):
  1. `root create` and `mount --branch` make a number of GETs that does not grow with the pack count. A test counts the GETs on a store with about 100 packs and on a store with about 5,000 packs, and compares them (BOPEN-01).
  2. A store made by `v2.6.0` or `v2.7.0` (format 11) opens a branch and writes correctly. The fixture-store check of Phase 52 still passes in CI. A new object, if any, is optional, and a store without it uses a read path (BOPEN-02).
  3. A write of data that is already in an old pack adds no new chunk. This holds also when the branch open did not read the table of that pack (BOPEN-03).
  4. The help text and the docs of `--chunk-profile` say that a profile with chunks of 1 MiB or more gives one object for each chunk (BOPEN-04).
  5. A one-entry pack of a large chunk does not take one of the 2 upload slots (`seals_in_flight`), or large chunks get more slots. In an interleaved A/B run, a first commit with the profile 256/1024/4096 is no longer about 2x slower than a first commit with ordinary packs (BOPEN-05).
**Research**: Likely needed (see the research flags above). Owner decision 2026-12-18: at global size only a sharded, incremental store index keeps the open flat and keeps whole-store dedup, so the phase adds an optional index object (delta runs written by commits, merged by GC, lookups read pages on demand with bounded RAM). A store without the object uses the full read of today. The owner gives an OK on the final object layout before code (one-way door).
**Plans:** 11/11 plans executed

Plans:
- [x] 57-01-PLAN.md — proposal page docs/design/store-index.md (layouts A/B/C, Phase 62 rows, D1-D14), old-binary probe in Linux Docker, owner checkpoint:decision on the layout (BOPEN-01, BOPEN-02, BOPEN-03)
- [x] 57-02-PLAN.md — first-commit A/B generator with a delaying backend and the putting-thread count, `Tuning::large_seals_in_flight` with gate and memory tests, measured default (BOPEN-05)
- [x] 57-03-PLAN.md — `--chunk-profile` help at the three clap sites with a help test, the large-chunk rule in docs/user/README.md and limits.md (BOPEN-04)
- [x] 57-04-PLAN.md — shared `CountingStore`, open counts at about 100 and about 5,000 packs on today's code (engine and App), v2.6.0 fixture copy takes a branch write (BOPEN-01, BOPEN-02)
- [x] 57-05-PLAN.md — after the OK: thin path (GC writes base and manifest, branch open reads no table, dedup through the index, full-refresh fallback for place, pin and relocate), engine BOPEN-01/03 tests (BOPEN-01, BOPEN-02, BOPEN-03)
- [x] 57-06-PLAN.md — shards with filter objects, delta objects and keys, hostile-input checks, the index folder on the directory and S3 backends (BOPEN-01, BOPEN-02)
- [x] 57-07-PLAN.md — BOPEN-05 part 2 by the D14 answer and the facts (background upload of sealed large packs, or report), final interleaved A/B, doc section in chunk-store.md (BOPEN-05)
- [x] 57-08-PLAN.md — GC: index keys listed first, rebuild by the D7 rule, manifest last, keep without pins, out of the names digest, orphan objects, `store index:` line, model and each-step runs, build on by default (BOPEN-02, BOPEN-03)
- [x] 57-09-PLAN.md — writer: delta at commit, Tuning switch and limits, first-commit pin cost and adopt_older counts, refresh and contains docs (BOPEN-01, BOPEN-03)
- [x] 57-10-PLAN.md — slicefs-level tests: flat root create and branch open after gc, v2.6.0 fixture with the first gc and an old writer, rehash and dry run with each index state (BOPEN-01, BOPEN-02, BOPEN-03)
- [x] 57-11-PLAN.md — old binaries on a real indexed store, design page as built with pointers and the gc line in user docs, workspace, Linux and coverage 95.00 gates (BOPEN-01, BOPEN-02, BOPEN-03)

### Phase 58: Bug report command and issue templates

**Goal**: A first user who finds a bug can run one command and paste its output into an issue, with no private data in it.
**Depends on**: Phase 57 (owner order only; no code link)
**Requirements**: RPT-01, RPT-02, RPT-03
**Success Criteria** (what must be TRUE):
  1. `slicefs report <store>` prints the SliceFS version and git commit, the OS and kernel, the FUSE library and its version (libfuse or FUSE-T), the store format and flags, the `stats` numbers, and the mount options of a running mount. On a store with no running mount, it still prints the other parts (RPT-01).
  2. The output has no file names, no file data and no user paths. A test makes a store with distinctive file names, file data and paths, and shows that none of them is in the output (RPT-02).
  3. `.github/ISSUE_TEMPLATE/` has a bug report template and a feature request template. The bug report template asks for the `slicefs report` output, the steps, and the expected and actual result (RPT-03).
**Research**: Not needed. The plan step finds how to read the libfuse and FUSE-T versions on each platform. The part that reads mount options must be able to list more than one mount (Phases 60 and 61).
**Plans:** 4/4 plans executed

Plans:
- [x] 58-01-PLAN.md — `slicefs report <store>` end to end with the RPT-02 privacy test, the git commit from the build script, and the OS, kernel, FUSE and variable facts (RPT-01, RPT-02)
- [x] 58-02-PLAN.md — GitHub issue forms: bug report (report output, steps, expected and actual result) and feature request (RPT-03)
- [x] 58-03-PLAN.md — full store and stats sections, `--json`, the fixed key table, the final help text and the failure paths (RPT-01, RPT-02)
- [x] 58-04-PLAN.md — a record of each running mount in `ctl/`, the mounts list in the report, the Linux FUSE and FSKit checks, and the phase gates (RPT-01, RPT-02)

### Phase 59: User guide

**Goal**: A first user finds one place to start, and each page of the guide matches the program.
**Depends on**: Phase 58 (GUIDE-04 documents `slicefs report`, and `commands.md` lists it)
**Requirements**: GUIDE-01, GUIDE-02, GUIDE-03, GUIDE-04, GUIDE-05
**Success Criteria** (what must be TRUE):
  1. `docs/user/quick-start.md` takes a new user from no store to a store, a mount, copied files, the dedup ratio and an unmount. Each command in it was run, and the output shown is real (GUIDE-01).
  2. `docs/user/commands.md` lists every command and option. A CI check compares it with `--help` and fails when they differ (GUIDE-02).
  3. `docs/user/troubleshooting.md` covers a mount that does not start, a busy unmount, FUSE-T version problems and a refused store format (GUIDE-03).
  4. `docs/user/reporting-bugs.md` says how to run `slicefs report`, how to get daemon logs and what not to paste (GUIDE-04).
  5. The README links to the guide. `docs/user/README.md` lists all pages of the guide, and each listed page exists (GUIDE-05).
**Research**: Not needed. The existing `scripts/docs-check.py` is the first place to look for the CI check. Each page goes through `af:plain`.
**Plans:** 4/4 plans executed

Plans:
- [x] 59-01-PLAN.md — `docs-check.py commands`: commands.md as an af:plain intro plus a block generated from `--help` of all 27 command paths (scrubbed env, 100-column wrap), check and selftest in the macos CI job (GUIDE-02)
- [x] 59-02-PLAN.md — `scripts/docs-quick-start.py` runs the console blocks of quick-start.md on Linux FUSE (run.sh mode quick-start, and in the all and smoke chains), the quick-start page (GUIDE-01)
- [x] 59-03-PLAN.md — troubleshooting.md with messages proved by a fact table, reporting-bugs.md (report, mount messages, FUSE trace, what not to paste), the config.md trace bullet (GUIDE-03, GUIDE-04)
- [x] 59-04-PLAN.md — `docs-check.py index` in CI, the four new rows of the guide index, README guide and "Report a bug" links, the bug form link, the phase af:plain table (GUIDE-05)

### Phase 60: Several mounts: one process, per-root gate, log and lock

**Goal**: Roots A and B of one store can be mounted at the same time and are served by one process, each with its own commit gate, write log and lock.
**Depends on**: Phase 57 (each mount opens a branch by the path that Phase 57 changes) and Phase 59 (owner order; the check of `commands.md` applies from here)
**Requirements**: MULTI-01, MULTI-02, MULTI-05
**Success Criteria** (what must be TRUE):
  1. Roots A and B of one store are mounted at two mount points and served by one process: the first `mount` starts the store process, and a later `mount` of the same store joins it instead of failing on `ctl/mounted.lock`. Writes in both mounts are correct, and each root reads back its own content. A test passes on Linux through `scripts/docker-linux-test/run.sh` and on macOS FSKit (MULTI-01).
  2. A file written in both roots is stored once: after both writes, the store holds one copy of its chunks (MULTI-01).
  3. A commit of root A does not stop writes to root B. A test holds the commit of A on the manual clock and shows that writes to B go on (MULTI-02).
  4. A second writable mount of the same root fails with a clear message that says the root is already mounted. A read-only mount of a tag or snapshot runs next to the writable mounts (MULTI-05).
  5. Interim guard (it has no requirement of its own; it protects MULTI-03 until Phase 61): while more than one root is mounted, no GC runs, by timer or by request. This guard stays until Phase 61 replaces it with the GC cut. A test shows it.
**Gate**: A mount of one root alone works as before. The format-11 fixture check and the Linux pjdfstest run pass.
**Research**: Likely needed (see the research flags above). The question is how several FUSE sessions run in one process on libfuse and on FSKit, and how a later `mount` asks the running process to add a session.
**Plans:** 8/8 plans executed

Plans:
- [x] 60-01-PLAN.md — protocol: `Op::Mount`, the deferred reply (Responder), `ctl/mount-<id>.lock` and `.end`, `ctl::join`, `prepare` keeps live mount locks; facts rows of ctl.rs (MULTI-01)
- [x] 60-02-PLAN.md — tracer: the store process (StoreHost), role choice, split of `start()`, two roots in one process on Linux FUSE (`run.sh multi-mount`), single-root gate (MULTI-01)
- [x] 60-03-PLAN.md — the join contract: lines and `.end` of a joined mount, D3 check of given values only, `--read-only` joins, races, older release, host checks, `unmount --store` of one mount (MULTI-01)
- [x] 60-04-PLAN.md — one writable mount per root with the mount point in the message, read-only roots beside it, `root commit` with no ref refused, old fenced test rewritten (MULTI-05)
- [x] 60-05-PLAN.md — a commit of A does not stop B on the manual clock; the interim guard with one count (`ctl::roots_here`), also for read-only mounts alone in any start order (MULTI-02)
- [x] 60-06-PLAN.md — "stored once": engine sibling lookup of durable packs, App knob, Linux byte check (MULTI-01)
- [x] 60-07-PLAN.md — macOS FSKit: watcher ends only its own FUSE-T server, canonical mount points, FSKit host script (must PASS on this host) and CI step (MULTI-01)
- [x] 60-08-PLAN.md — two-root FUSE test and ONE_MOUNT note, help texts (D3 rule, report list) and commands.md, docs pages and fact tables via af:plain, phase gates (MULTI-01, MULTI-02, MULTI-05)

### Phase 61: Several mounts: GC cut, crash replay, unmount and root list

**Goal**: With several roots mounted, GC, crash recovery, unmount and signals work for each root, and `slicefs root list` shows the mounts.
**Depends on**: Phase 60
**Requirements**: MULTI-03, MULTI-04, MULTI-06, MULTI-07, MULTI-08
**Success Criteria** (what must be TRUE):
  1. A GC while roots A and B are mounted and written frees nothing that either root uses. The GC takes one consistent cut of all mounted roots. After it, each file of A and B reads back with the right hash, and `scrub` finds no damage. The guard of Phase 60 is gone (MULTI-03).
  2. After a crash with both roots mounted, the next mount of each root replays its own write log and has its own state. The log of A is never replayed into B. The in-process crash suite and a Linux run cover this (MULTI-04).
  3. The unmount of one mount point does not affect the others: they keep reading and writing, and the process ends after the last unmount (MULTI-06).
  4. A signal to the process (SIGTERM, SIGINT or SIGHUP) unmounts all mounts cleanly, with a final commit for each root (MULTI-06).
  5. `slicefs root list` shows which roots are mounted, and at which mount point (MULTI-07).
  6. `slicefs report` lists each mount of the store process (role, root and run facts) and its options, without paths (RPT-02) (MULTI-08).
**Research**: Likely needed (see the research flags above). The GC cut over all roots, per-root crash replay and the signal path are the open points.
**Plans:** 13/13 plans complete

Plans:
- [x] 61-01-PLAN.md — tracer: `slicefs gc` beside two written roots on Linux, the Phase 60 guard removed everywhere (E1), the first FSKit CI dispatch (MULTI-03)
- [x] 61-02-PLAN.md — engine proof of E1: the model with a shared writer set, each-step runs, collector cases beside sibling hits (MULTI-03)
- [x] 61-03-PLAN.md — one collector per store process (R3), GC beside writing roots on the manual clock (MULTI-03)
- [x] 61-04-PLAN.md — crash replay per root: renewal from the branch open (R4), two-root crash_inproc tests, Linux kill -9 with GC before the remount (MULTI-04)
- [x] 61-05-PLAN.md — `unmount <mountpoint>` with no `--store` waits for that one mount (E3) (MULTI-06)
- [x] 61-06-PLAN.md — a signal to the store process ends every mount with a final commit and names busy mount points (E3) (MULTI-06)
- [x] 61-07-PLAN.md — first commit of a new branch at the mount start (E4, #740), the `ctl/mount-<id>.ref` link (R1) (MULTI-07)
- [x] 61-08-PLAN.md — `root list` MOUNT column and JSON `mounts`, schema 2 (E2) (MULTI-07)
- [x] 61-09-PLAN.md — `report`: each mount with role and run facts, no paths (R2) (MULTI-08)
- [x] 61-10-PLAN.md — macOS: FUSE-T server by exact argument (R5), FSKit rounds for unmount and signals, the second FSKit CI dispatch (MULTI-06)
- [x] 61-11-PLAN.md — one store process per `s3://` store: `ctl/` in the state folder of the user (R8) (MULTI-03, MULTI-07)
- [x] 61-12-PLAN.md — the named E1 proof: GC in another process with another `--local-dir`, folder store and S3 emulator (R7) (MULTI-03)
- [x] 61-13-PLAN.md — sweep, phase af:plain table, all gates, the final FSKit CI dispatch on the pushed HEAD (all requirements)

### Phase 62: Chunk-index layout measurement

**Goal**: The owner has measured numbers to decide whether to build one of the chunk-index options of #110. Nothing is built in this phase.
**Depends on**: Nothing (runs first, owner decision 2026-12-18)
**Requirements**: IDX-01, IDX-02, IDX-03
**Success Criteria** (what must be TRUE):
  1. One script measures the current layout and option 2 (filters and fences read from the mapped run files) at 10M and 100M objects: heap RAM and mapped RAM per object, and hit and miss lookup times, with free RAM and under memory pressure (IDX-01).
  2. The same script measures option 1 (shards by ID range, for example 64): the merge size of one shard and the number of runs that a lookup checks (IDX-02).
  3. The results are in one section of `docs/design/chunk-store.md`, as measured, with the method (interleaved A/B runs). The product code does not change, and the section does not decide to build an option (IDX-01, IDX-02).
  4. The same script models the runs and shards as objects of a store (an S3 emulator, with a fixed added latency per request): GETs and time for one lookup batch, and bytes and requests for one merge, at 10M and 100M objects. These numbers are the input of the store index of Phase 57 (IDX-03).
**Research**: Not needed. The method is in #110 and in `benchmarks/index-bench`. The index at 100M objects is about 6 GB on disk, and the memory-pressure runs need a container with a memory cap.
**Plans:** 6/6 plans executed

Plans:
- [x] 62-01-PLAN.md — index-bench `layouts` mode: current layout and option 2 (mapped) on the same run files, Linux pressure counters, generator smoke and table writer, 100M host feasibility run (IDX-01)
- [x] 62-02-PLAN.md — option 1, shards by id range: runs per shard, runs checked per lookup, bytes written, full merge of one shard (IDX-02)
- [x] 62-03-PLAN.md — run.sh mode `index-bench`: free and capped (cgroup memory limit) cases in Docker with recorded outcomes (IDX-01)
- [x] 62-04-PLAN.md — runs and shards as store objects: publish, cold lookup batches by counted GETs, one merge, latency model, S3 emulator confirmation (IDX-03)
- [x] 62-05-PLAN.md — `layouts.sh all`: interleaved free, capped and shards cases at 10M and 100M, raw files and tables committed (IDX-01, IDX-02, IDX-03)
- [x] 62-06-PLAN.md — section "Chunk index layouts: measured (#110)" in docs/design/chunk-store.md: current layout, method, tables, no recommendation (IDX-01, IDX-02, IDX-03)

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
| v2.8 Branch open at scale, several mounts, user kit | 57-62 | TBD | Not started | - |

**Execution order:** Phase 57 runs first, then 58, then 59. Phase 60 follows 59 (and needs 57), and Phase 61 follows 60. Phase 62 is independent and can run at any time.

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 57. Branch open at scale | 11/11 | In Progress | - |
| 58. Bug report command and issue templates | 4/4 | In Progress | - |
| 59. User guide | 4/4 | In Progress | - |
| 60. Several mounts: one process, per-root gate, log and lock | 8/8 | In Progress | - |
| 61. Several mounts: GC cut, crash replay, unmount and root list | 13/13 | Complete    | 2026-12-21 |
| 62. Chunk-index layout measurement | 6/6 | In Progress | - |
