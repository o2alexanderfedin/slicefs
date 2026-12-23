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
- ✅ **v2.8 Branch open at scale, several mounts, user kit** - Phases 57-62 (completed 2026-12-22, not released yet; [archive](milestones/v2.8-ROADMAP.md))
- 🚧 **v2.9 Release v2.8 and two operator fixes** - Phases 63-66 (in progress)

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

Not released yet (tags only through `release.yml` on `main`, with an owner OK). Closeout: override_closeout (5 deferred items of Phase 60 acknowledged, 2 resolved). Audit: tech_debt, 24/24 requirements (BOPEN-05 partial, accepted), integration 4/4, flows 1/1. Full details: [`.planning/milestones/v2.8-ROADMAP.md`](milestones/v2.8-ROADMAP.md). Audit: [`.planning/milestones/v2.8-MILESTONE-AUDIT.md`](milestones/v2.8-MILESTONE-AUDIT.md).

</details>

### 🚧 v2.9 Release v2.8 and two operator fixes (In Progress)

**Milestone Goal:** Fix two operator faults that remain after v2.8, then publish the v2.8 work as release `v2.8.0`.

- [x] **Phase 63: GC exit code** - `slicefs gc` exits non-zero when its store-index step fails (1/1 plans) — completed 2026-12-22 (#755)
- [x] **Phase 64: Unmount time limit at the first signal** - one stuck unmount cannot block the other mounts or the exit (3/3 plans) — completed 2026-12-22
- [x] **Phase 65: Release v2.8.0** - version, notes, merge to `main`, `release.yml`, formula, tell slicecache (1/1 plans) — completed 2026-12-23, v2.8.0 released (#762-#783)
- [x] **Phase 66: LRU snapshot page cache (#573)** - often-used snapshot pages stay in the cache; fewer backend reads (added 2026-12-22, after the release) (1/1 plans) — completed 2026-12-23

### Phase 63: GC exit code

**Goal**: An operator or a script sees from the exit code of `slicefs gc` that its store-index step failed.
**Depends on**: Phase 62
**Requirements**: GCX-01, GCX-02, GCX-03
**Success Criteria** (what must be TRUE):
  1. A `slicefs gc` run whose index step fails (made to fail in a test with an injected fault) exits non-zero; the text and JSON output name the failed step and still show what was freed (GCX-01).
  2. The background collector of a mount does not stop on a failed index step and tries again in the next round; the mount keeps running (GCX-02).
  3. `docs/user` lists the exit codes of `slicefs gc` (GCX-03).
**Plans**: 1/1 plans executed

Plans:
- [x] 63-01-PLAN.md — IndexStepFailed + exit code 3 for `slicefs gc` (injected snap_write fault in process and a read-only snap folder for the binary), outcome tests, docs/user exit codes

### Phase 64: Unmount time limit at the first signal

**Goal**: At the first stop signal, a store process with several mounts ends in bounded time, also when one mount cannot unmount.
**Depends on**: Phase 63
**Requirements**: SIGU-01, SIGU-02, SIGU-03
**Success Criteria** (what must be TRUE):
  1. With two mounts and one that does not unmount (busy), the first signal ends the healthy mount with a final commit and stops the stuck session after the limit (SIGU-01).
  2. The process writes one line for each mount that did not unmount in time, with its mount point (SIGU-02).
  3. The limit is a config value from the composition root; the tests use virtual time; a second signal still ends the process at once (SIGU-03).
**Plans**: 3/3 plans executed

Plans:
- [x] 64-01-PLAN.md — the stop with a limit: one worker per mount on the injected clock, the session stop after the limit, the line of each late mount, `MountConfig.unmount_limit` (default 5 s), tests on virtual time
- [x] 64-02-PLAN.md — bounded unmount commands, lazy unmount (Linux) and forced unmount (macOS) after the limit, the key `mount.unmount_limit` (file and env, whole-store value), the Linux FUSE check of the busy mount and the second signal
- [x] 64-03-PLAN.md — the FSKit check of the busy mount, and the docs (help, commands, config, troubleshooting with F55, README, install)

### Phase 65: Release v2.8.0

**Goal**: Users and the programs that embed SliceFS can install `v2.8.0`.
**Depends on**: Phase 64
**Requirements**: REL-01, REL-02, REL-03, REL-04
**Success Criteria** (what must be TRUE):
  1. All crates are at 2.8.0, `check-version.sh` passes, and the release notes cover v2.8 and Phases 63-64 (REL-01).
  2. `release.yml` on `main` published `v2.8.0` with all its files (REL-02).
  3. The formula and the README name v2.8.0 on `main` (REL-03).
  4. The slicecache session has the message (REL-04).
**Plans**: 1/1 plans executed

Plans:
- [x] 65-01-PLAN.md — v2.8.0 released (#762-#783)

### Phase 66: LRU snapshot page cache (#573)

**Goal**: The page cache of `SnapFile` keeps the pages that lookups use often (for example the dictionary page), so a lean writer (`--dedup-from`) and other snapshot readers do fewer backend reads (on S3: fewer GETs).
**Depends on**: Phase 65 (owner added it to v2.9 on 2026-12-22; it does not block the v2.8.0 release)
**Requirements**: SNAPC-01, SNAPC-02
**Success Criteria** (what must be TRUE):
  1. The snapshot page cache drops the least recently used page, not the oldest page; a `get` that hits a page makes it recent (SNAPC-01).
  2. A test that counts backend reads shows fewer re-reads of the dictionary page than FIFO for the 4-page cache case of plan 49-16 (about 1,900 of 11,816 reads were re-reads); the memory of the cache stays bounded by its page count (SNAPC-02).
**Plans**: 1/1 plans executed

Plans:
- [x] 66-01-PLAN.md — LRU `PageCache` of `SnapFile` (slab use-order list) and its unit tests, the per-offset read count of the 49-16 base with a 4-page cache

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
| v2.8 Branch open at scale, several mounts, user kit | 57-62 | 46 | Complete (not released yet) | 2026-12-22 |
| v2.9 Release v2.8 and two operator fixes | 63-66 | 6 | In progress | - |
