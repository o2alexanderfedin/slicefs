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
- 🚧 **v2.7 Stable format, seed CLI and faster reads** - Phases 52-56 (all phases merged; audit done, owner decisions pending)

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

### 🚧 v2.7 Stable format, seed CLI and faster reads (Phases 52-56)

**Milestone goal:** Lock in store format 11 so that each later release can read it. Finish the `seed` and `store create` CLI change. Cut the daemon CPU of a cold read to about 1 ms per MiB.

**Order of work** (owner, 2026-12-15): #156 (format stability) is first. The CLI change (#623, #622) is required. The read work (#648) comes after #156, because the format-11 fixture guards the rewrite of the read path. It can run in parallel with the CLI work, because the code areas are separate. Virtual time (VT-02, VT-03) is independent.

**Boundaries between phases:**
- Phase 52 freezes format 11. It adds a fixture store made by `v2.6.0`, a CI check, and the written promise. It comes first.
- Phase 53 changes `seed`. It has no code link to Phase 52. Owner order puts it after Phase 52. It can run in parallel with Phases 54 and 55.
- Phase 54 is the read rewrite: one plan for each FUSE READ, the `Buffers` pool, the check in place and the iovec reply (`docs/research/io-performance.md`, 8.3 items 1 and 2, 8.5 step 2, 9.7 slice 2). Phase 55 adds the decoded-chunk slot (8.3 item 3). It then measures the cold-read rows again, so the numbers include every change of R1.
- Phase 56 moves the last real waits to virtual time. It is independent.

**Not in this milestone:** `FOPEN_KEEP_CACHE` and the digest-to-root cache (R2), pool slices 3-6, the write path W0-W4, a change to the hash check on read (owner decision), a new store format or log record, and the migration script (#155).

**Execution order:** Phase 52 runs first. After it, Phase 53, the chain 54 then 55, and Phase 56 can run in parallel. Phase 55 needs Phase 54.

**Research flags** (run `/gsd-plan-phase <N> --research-phase` only when the plan step needs it): Phase 52 (how to make a small fixture with the `v2.6.0` binary and keep it stable in git), Phase 54 (the leaf cursor, the extent join, the iovec patch of the vendored `fuser`, the buffer rules of 9.2). Skip for Phases 53, 55 and 56: the issues and the IO doc give the method.

- [x] **Phase 52: Format-11 fixture and stability promise** - a fixture store made by `v2.6.0` is read in CI on each PR, a build that cannot read it fails CI, and the "Stability" section and the README state the promise (#156) (4/4 plans) — completed 2026-12-15 (PR #651)
- [x] **Phase 53: Seed CLI: tag only, required name, idempotent** - `seed` always makes a tag with a required `--name`, a repeat gives the same result, and `seed` into a path with no store is refused (#623, #622) (13/13 plans) — completed 2026-12-16 (PR #667)
- [x] **Phase 54: Read plan and pooled buffers** - one batched plan for each FUSE READ, reply and extent buffers from a `Buffers` pool of `App`, the hash check in place, an iovec reply (#648) (7/7 plans) — completed 2026-12-15 (PRs #652, #660); READ-01 partly met: 73 syscalls per MiB, target 24-32
- [x] **Phase 55: Decoded-chunk slot and cold-read measurement** - a chunk larger than the request is decoded and checked once, and the cold-read rows of the IO doc are measured again (#648) (7/7 plans) — completed 2026-12-16 (PR #689)
- [x] **Phase 56: Virtual time leftovers** - `storage-s3` tests on paused tokio time, the #390 tests on the manual clock, no fixed real wait left (#632, #451, #466) (8/8 plans) — completed 2026-12-15 (PR #653); VT-03 has open owner items

### Phase 52: Format-11 fixture and stability promise
**Goal**: Store format 11 of `v2.6.0` stays readable by each later release, and CI proves it on each PR.
**Depends on**: Nothing (first phase)
**Requirements**: FMT-01, FMT-02, FMT-03
**Success Criteria** (what must be TRUE):
  1. A format-11 fixture store made by the `v2.6.0` release (files, a tag, a branch and a pack) is in the repository. CI mounts it read-only on each PR, and the bytes and hashes of its files match a stored manifest.
  2. A build that cannot read the fixture fails CI. A test shows this with a deliberately broken read path. The rule for later changes is written next to the check: each format change after 11 needs a read path or a conversion, and a test against the fixture.
  3. `docs/design/store-format.md` has a "Stability" section with the frozen format number 11, the release `v2.6.0` and the promise. The README states the promise in place of the "preview" note.
**Plans**: 4/4 plans executed

Plans:
- [x] 52-01-PLAN.md — tracer: the fixture made once by `v2.6.0` (MANIFEST, SHA256SUMS, MAKE.md) and the in-process read of tag `v1` (wave 1)
- [x] 52-02-PLAN.md — the full in-process check of every ref and a broken read path that fails it (wave 2)
- [x] 52-03-PLAN.md — `fixture-v11.sh`: a read-only Linux FUSE mount of each ref in `run.sh` smoke and all (wave 2)
- [x] 52-04-PLAN.md — the fixture README, the Stability section, the README promise and the user pages (wave 2)

### Phase 53: Seed CLI: tag only, required name, idempotent
**Goal**: `seed` is safe to repeat: it always makes a tag with a name that you give, and it refuses a path with no store.
**Depends on**: Phase 52 (owner order only; no code link)
**Requirements**: CLI-01, CLI-02, CLI-03, CLI-04
**Success Criteria** (what must be TRUE):
  1. `slicefs seed STORE SRC --name N` makes tag N. Without `--name`, `seed` fails with a clear message. Only `root create` makes a branch.
  2. A repeated `seed` follows the table of #623. Same name and same tree: exit 0, nothing made. Same name and another tree: exit 1. Another name and the same tree: a new tag and a note on stderr.
  3. After `seed STORE SRC --name N` made tag N, the same command run 3 times changes nothing in the store (no new objects, refs or packs), exits 0 and prints the same text. A test compares runs 2 and 3 byte for byte, with the store file list.
  4. `seed` into a path with no store fails with `no store; run slicefs store create`. The transition warnings of `v2.6.1` are gone.
  5. The docs and the operator guide show the new commands.
**Plans:** 13/13 plans executed

Plans:
- [x] 53-01-PLAN.md — (wave 1) hash-only chunk-store front and `RefMap::look_tag`, each with its own tests
- [x] 53-02-PLAN.md — (wave 1) `run.sh cli-test <file>`: one slicefs-cli test file in the Linux FUSE container
- [x] 53-03-PLAN.md — (wave 2) tracer: hash-only pre-pass; a repeat of `seed --name N` writes nothing; the #623 table for seed; `--name` required
- [x] 53-04-PLAN.md — (wave 3) `import` gets the same rules; hidden `store create --format-line`; the v2.6.1 warnings removed
- [x] 53-05-PLAN.md — (wave 4) no store is refused; no branch path; required library name; public wrappers replaced by test-only `test_flow::create_seed_clone*` (feature `test-support`)
- [x] 53-06-PLAN.md — (wave 5) tests A: seed semantics, tar view, CLI errors, layout (15 files)
- [x] 53-07-PLAN.md — (wave 5) tests B: store settings, gc, collector, S3 (15 files)
- [x] 53-08-PLAN.md — (wave 5) tests C: mounts, root commands, crash hosts (13 files)
- [x] 53-09-PLAN.md — (wave 5) Docker scripts and the `seed-flow.sh` helper; run.sh smoke, verify, pjdfstest
- [x] 53-10-PLAN.md — (wave 6) bench, macOS, power-loss, release image and measuring scripts (sources `seed-flow.sh`)
- [x] 53-11-PLAN.md — (wave 5) docs and operator guide through af:plain and docs-check
- [x] 53-12-PLAN.md — (wave 5) slicefs crate unit tests and the `embed` example on the new API
- [x] 53-13-PLAN.md — (wave 7) phase gate: workspace build, clippy, inventories, full tests, coverage

### Phase 54: Read plan and pooled buffers
**Goal**: Each FUSE READ is served from one batched plan, with pooled buffers, an in-place hash check and an iovec reply. The bytes and the hash check stay the same.
**Depends on**: Phase 52 (the format-11 fixture guards the rewrite of the read path)
**Requirements**: READ-01, READ-02, READ-03
**Success Criteria** (what must be TRUE):
  1. A FUSE READ joins the chunks of the request into 1-2 extents for each pack, limited to the request plus one chunk. A trace of a cold read shows about 24-32 syscalls and 3-4 copies per MiB (about 160 and 5 before).
  2. Reply and extent buffers come from a `Buffers` pool that `App` injects, with a cap on idle bytes. A test shows that a reused buffer never returns bytes of another read.
  3. The hash check runs on every read in place (no `to_vec`). Decompression writes into the reply buffer, and the reply goes out as an iovec. A stored chunk with one changed byte still fails the read.
  4. Reads return the same bytes as before. The format-11 fixture check of Phase 52 passes on the new read path.
**Plans**: 7/7 plans executed in 7 waves, one after the other (54-02 follows 54-01 only because both build `storage-engine` in one working tree). PR slices of 54-CONTEXT.md: slice 1 = 54-01, slice 2 = 54-02, slice 3 = 54-03 to 54-05, slice 4 = 54-06 and 54-07. Slices 3 and 4 land only after the Phase 52 fixture check is merged in `develop`.

Plans:
- [x] 54-01-PLAN.md — `Buffers` pool: byte pool with size classes and an idle cap, `Buffers` in `App` and on every store, the `pools` switch and stats, Poison stale-bytes test (READ-02)
- [x] 54-02-PLAN.md — `pack::check_into` and `Codecs::decompress_into`, `check` as a wrapper, one-changed-byte test (READ-03)
- [x] 54-03-PLAN.md — engine: one batched fetch per READ (`Fetched`, `Reader/Writer::get_many_into`, `ChunkStore::read_many_into`), pooled extents clamped by the caller, counting tests (READ-01, READ-02, READ-03)
- [x] 54-04-PLAN.md — chunk-store: leaf cursor, `FileReader::read_into` and `ReadOut`, at most 2 preads per pack per READ, copy counters, `fork` (READ-01, READ-02, READ-03)
- [x] 54-05-PLAN.md — slicefs: a second READ in flight forks a warm reader, Poison test under the file system, fixture check in process and on a FUSE mount (READ-01, READ-02)
- [x] 54-06-PLAN.md — vendored fuser patch 6 `ReplyData::data_iov` and the iovec reply of the read callback, FUSE-T check (READ-03, READ-02)
- [x] 54-07-PLAN.md — privileged bench mode `run.sh cold-read` (also used by 55-04), strace trace of a 256 MiB cold read and the measured syscall and copy rows in io-performance.md 8.2 (READ-01, READ-03)

### Phase 55: Decoded-chunk slot and cold-read measurement
**Goal**: A chunk larger than the request is decoded and checked once, and the cold-read numbers show the full gain of R1.
**Depends on**: Phase 54
**Requirements**: READ-04, READ-05
**Success Criteria** (what must be TRUE):
  1. On a store with large chunks (up to 16 MiB), READs that fall in one chunk decode and check it once, not once for each READ. A test or a counter shows this.
  2. The cold-read rows of `docs/research/io-performance.md` are measured again: 3 rounds, 256 MiB, random and text data, with `pools` on and off.
  3. Each row records the daemon CPU in ms/MiB and the peak RSS. The page compares them with the earlier rows and with the target of about 1 ms/MiB, and says whether the target is met. The numbers are recorded as measured.
**Plans**: 7/7 plans executed (55-07 added for the review and measurement fixes). 55-01 to 55-03 are the slot; 55-04 to 55-06 are the measurement. The owner waived the quiet-machine gate on 2026-12-16: each row compares SliceFS with a direct read of the same file at the same time.
**Quiet-machine gate**: Phases 53 and 56 must not run (no build, test, mount or benchmark in their worktrees) while 55-04 or 55-05 runs.

Plans:
- [x] 55-01-PLAN.md — storage-engine: `Slots` service inside `Buffers` (one owner per reader, global byte cap `DEFAULT_SLOT_BYTES` with LRU eviction, `SharedChunk`, stats, off with `pools = false`), `Fetched::into_parts` (READ-04)
- [x] 55-02-PLAN.md — chunk-store: `FileReader` uses the slot for a chunk larger than the request (no fetch, hash or copy on a hit; a fork shares it), `ReadCounts::decodes`, decode-once, trust-policy, cap and Poison tests (READ-04)
- [x] 55-03-PLAN.md — slicefs: one slot per inode shared by all its readers, two READs in flight decode once, drop on release and eviction, slot part of the `pools:` line, text of the `pools` key, Linux FUSE smoke (READ-04)
- [x] 55-04-PLAN.md — Linux cold-read benchmark `cold-read.sh` in Docker (writer mount and fresh read-only mount, 4/8/32 KiB and 16 MiB chunks, after R1 and before the read plan) and its raw file (READ-05)
- [x] 55-05-PLAN.md — first macOS FSKit cold-read baseline `cold-read-macos.sh` on the host (method stated) and its raw file (READ-05)
- [x] 55-06-PLAN.md — `io-performance.md` 8.2b: the measured rows, the comparison with the earlier rows and the 1 ms/MiB target, the macOS baseline with its method (READ-05)
- [x] 55-07 (SUMMARY only, no PLAN file) — fixes of the 55-04/55-05 findings and of the code review: the slot stays on with `pools = off`, 8 chunks per slot owner, one fetch per chunk with waiters, `MapBig` on macOS (READ-04, READ-05)

### Phase 56: Virtual time leftovers
**Goal**: No test waits a fixed real time. A test that stays on real time is one where real processes, signals or a FUSE mount are the point, and it waits for an event.
**Depends on**: Nothing (independent)
**Requirements**: VT-02, VT-03
**Success Criteria** (what must be TRUE):
  1. The `storage-s3` tests use `tokio::time::pause()` and `advance()`. They have no real sleep, and the retry back-off wait of about 420 ms in `tests/tls.rs` is gone (#632).
  2. Each test in the #390 table runs on the manual clock in process through `App`. The fixed real waits of #451 (300 ms) and #466 (100 ms) are gone.
  3. A test that stays on real time waits for an event, not for a fixed time. The Phase 45 gate allowance for fixed waits no longer applies.
**Plans**: 8/8 plans executed

Plans:
- [x] 56-01-PLAN.md — `tls.rs` on paused tokio time (#632, VT-02); the #466 drain test on a manual-clock pool event (wave 1)
- [x] 56-02-PLAN.md — `SliceFsFilesystem::ctl_state` (`CtlState`); the #451 test waits for `Stopping` (wave 1)
- [x] 56-03-PLAN.md — events in place of fixed waits: `unmount.rs` lock test, `lock_wait_rows.rs` (window rows; stays on real time as an owner exception), the container-age poll of `fuse_mount_tests.rs` (wave 1)
- [x] 56-04-PLAN.md — gate: event polls by enclosing loop with an exit, the explicit SPIKES table, the watchdog comment form (wave 1)
- [x] 56-05-PLAN.md — the stress harness on the manual clock (clock-wait table); no fixed wait left in it; deadlock-detect `long_run` check (wave 2; after 56-04)
- [x] 56-06-PLAN.md — re-tag the real-process and FUSE polls as event polls; slicefs-cli watchdog comments (wave 2; after 56-03, 56-04)
- [x] 56-08-PLAN.md — `OP_TIME` calibrated from measured runs; virtual-time doc of the timed tests; 20 runs in a row (wave 3; after 56-05)
- [x] 56-07-PLAN.md — the gate fails on every fixed wait; last comments; `clocks.md` and ADR 0002; the owner exception row (wave 4; after 56-01 to 56-06 and 56-08)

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
| v2.7 Stable format, seed CLI and faster reads | 52-56 | 39/39 | Audit done, owner decisions pending | - |

**Execution order:** Phase 52 runs first. Then Phase 53, the chain 54 then 55, and Phase 56 can run in parallel. Phase 55 needs Phase 54.

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 52. Format-11 fixture and stability promise | 4/4 | Complete | 2026-12-15 |
| 53. Seed CLI: tag only, required name, idempotent | 13/13 | Complete | 2026-12-16 |
| 54. Read plan and pooled buffers | 7/7 | Complete (READ-01 partly met) | 2026-12-15 |
| 55. Decoded-chunk slot and cold-read measurement | 7/7 | Complete | 2026-12-16 |
| 56. Virtual time leftovers | 8/8 | Complete (VT-03 open owner items) | 2026-12-15 |
