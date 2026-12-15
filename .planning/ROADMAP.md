# Roadmap: SliceFS

## Milestones

- ✅ **v1.0 Foundation** - Phases 1-7 (shipped 2026-03-29)
- ✅ **v2.0 Streaming Writes & Hardening** - Phases 7.1-12 (shipped 2026-11-17, tag `milestone-v2.0`)
- ✅ **v2.1 Store Index & Measurements** - Phases 13-17 (shipped 2026-11-20, release `v2.2.0`)
- ✅ **v2.2 Concurrency & Store Evolution** - Phases 18-24 (shipped 2026-11-26, release `v2.3.0`)
- ✅ **v2.3 Prolly Metadata & Robustness** - Phases 25-30 (archived 2026-11-29; release `v2.4.0` not tagged yet)
- ✅ **v2.4 Commits and refs** - Phases 31-36 (archived 2026-12-02; not tagged yet)
- ✅ **v2.5 Storage backends** - Phases 37-43 (archived 2026-12-09; not tagged yet)
- 🚧 **v2.6 Correctness, test quality and release publishing** - Phases 44-51 (in progress)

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

### 🚧 v2.6 Correctness, test quality and release publishing (Phases 44-51)

**Milestone goal:** Fix every open correctness issue and every test-quality issue. Move the GC policy into the composition root. Add the remote object-store layout (#281). Publish a real release from `main` at the end.

**Order of work** (owner, 2026-12-09): correctness first. CORR-01 (#325, a data-loss race) is the first item of the milestone. Then virtual time and test quality. Then the GC policy, the index memory and the sharding note. Then the remote object-store layout. Then release publishing. The docs fix comes before the release. REL-07, the real tagged release from `main`, is the last item of the last phase. No tag is made before it.

**Boundaries between phases:**
- Phase 44 fixes the engine and the worker pool. CORR-01 is the first plan, and it merges before any other plan of the phase starts. CORR-02 is an owner decision (option 1 of #356: `ro_compat` then allows lease writes; this is a one-way format step). The plan step does not reopen it.
- Phase 45 puts each wait and each time read behind the `Clock`. It comes after Phase 44, so the lease and collector fixes are in before their time code moves.
- Phase 46 needs the manual clock of Phase 45. It builds the in-process crash suite and makes the timing tests stable. When the suite runs in CI, its gate rule (VT-05) is in force.
- Phase 47 changes the GC wiring. It comes after the in-process suite, which is its gate. ARCH-02 and ARCH-03 sit here because they need no other phase and both concern the index and the GC.
- Phases 48 and 49 split the remote object-store layout (#281) at the decision gate OBJ-08. Phase 48 builds the layout (packs, snapshot metadata object, location table). Phase 49 uses it (seed, fixed-commit mount, names, tar view).
- Phase 50 builds the release pipeline in `release.yml` and fixes the stale docs lines. No tag and no release object are needed: a dry run keeps each result as workflow artifacts (owner rule: no draft before Phase 51).
- Phase 51 adds the distribution channels and ends with the real release.

**Gates:** (owner decision 2026-12-10) a PR merges when `gh pr checks <N>` exits 0 and its head contains the current `develop`. Long tests such as `crash.yml` are optional before a merge: a PR may start one, but it does not gate the merge. The nightly `crash.yml` run on `develop` (both modes, 50 rounds) is the safety net, and a green `crash.yml` run is needed before each release. When the in-process crash suite of Phase 46 is in `ci.yml`, it is part of `gh pr checks` on each PR, so a lease, GC, journal, commit, shutdown, store-wiring or mount PR runs it with no extra step (VT-05).

**Owner decisions** (REQUIREMENTS.md and PROJECT.md, 2026-12-09): the order above; research only where an issue needs it, in the plan step of its phase; CORR-02 is option 1 of #356; the milestone ends with a real tagged release from `main` through `release.yml`; the release version is set by the owner at that time (the number is not fixed here).

**Research flags** (run `/gsd-plan-phase <N> --research-phase`): Phase 44 (the 5 race points of #325; the lease write of a read-only mount on an `ro_compat` store), Phase 47 (ARCH-02 changes the index design, and its two margins, the RAM margin and the lookup margin, are values that the owner sets), Phase 48 (OBJ-08, the pack retention rule, is an open question of #281; `If-None-Match: *` on the S3 emulators), Phase 49 (OBJ-05 takes no store lock, and CORR-02 gives a read-only mount a hold lease: the plan must show how the two fit; the canonical tar writer), Phase 50 (how the vendored `fuser` links in a static musl build; the macOS universal build; the dry-run mode of `release.yml`), Phase 51 (the tap repository). Skip for Phases 45 and 46: the issues give the method; the plan step may still decide to research.

- [x] **Phase 44: Engine correctness** - the fork and adopt data-loss race (#325), the lease of a read-only `ro_compat` mount (#356), the worker pool bounds (#174), the check and close of #313
- [x] **Phase 45: Virtual time in tests** - one injected `Clock` for each wait and time read in `slicefs` and `storage-engine`, a manual test clock, paused time in the `storage-s3` tests, the #390 tests on that clock
- [x] **Phase 46: In-process crash suite and stable timing tests** - two `App` hosts on one store with a shared virtual clock and seeded rounds, the gate rule of #388, the 6 timing tests of #332 made stable
- [x] **Phase 47: GC policy, index memory and sharding note** - a `Collector` service of `App` (#389), an index whose RAM does not grow with the object count (#227), a written decision on sharding (#230)
- [x] **Phase 48: Remote store layout: packs and snapshot metadata** - the pack retention rule, small-file packs of about 8 MiB, one metadata object with a location table for each seed, tag and explicit snapshot, no repeat pack of a known small file (#281)
- [x] **Phase 49: Remote store use: seed, fixed-commit mount, names and tar view** - `seed` as a new root in an existing store, a read-only mount of one commit with one GET, a name at create or at commit, a tar view with the same bytes each time (#281)
- [ ] **Phase 50: Release pipeline, gates and docs fix** - release binaries and archives, version, audit and smoke gates, safety reports, SBOM and provenance, draft-then-publish flow, the stale docs lines of #398
- [ ] **Phase 51: Distribution and the real release** - Homebrew tap, `.deb` and `.rpm` packages, Docker image, and the real tagged release from `main` (macOS signing #191 deferred to 2027-11-18)

### Phase 44: Engine correctness

**Goal**: The engine has no known data-loss race. A read-only mount is safe from a collector on another machine. The worker pool does not abort a daemon that still makes progress.
**Depends on**: Phase 43 (v2.5 archived)
**Requirements**: CORR-01, CORR-02, CORR-03, CORR-04, CORR-05, CORR-06
**Success Criteria** (what must be TRUE):
  1. A test stops the collector at each of the 5 race points of #325 during a fork or an adopt (`open_branch_from`, `publish_from`). The new branch or tag reads back all of its data. No read returns `Corrupt`.
  2. A read-only mount of an `ro_compat` store writes a hold lease and nothing else. A collector on a second host does not delete a pack that the mount needs. The mount shows no read error.
  3. A daemon on a slow disk that still makes progress does not abort. The bounds of `wait_step`, the busy-store retries, `flush_wal` and the commit gate read lock add up to less than the 200 s submit and drain limits.
  4. With `--workers 1`, a mount answers other requests while one write waits on a busy store.
  5. A crashed machine remounts its own branch with no 15-minute wait, shown by a test on `develop`. #313 and #174 are closed with their evidence, and the Linux job of `ci.yml` has a job-level `timeout-minutes`.

**Plans**: 5 plans

Plans:
**Wave 1**
- [ ] 44-01-PLAN.md — #325 fork/adopt collector race: red race tests at 5 points, live-names digest re-read after the second lease read (wave 1)

**Wave 2** *(blocked on Wave 1 completion)*
- [ ] 44-02-PLAN.md — #356 ro_compat read-only mount, scrub and stats take a hold lease (wave 2)
- [ ] 44-03-PLAN.md — #174 one deadline per request, bounded gate read, flush/fsync pause outside the gate, no-progress pool watchdog, --workers limit (wave 2)

**Wave 3** *(blocked on Wave 2 completion)*
- [ ] 44-04-PLAN.md — #174 busy-store retry parked off the request thread, destroy drain, IN-01/02/04 (wave 3)

**Wave 4** *(blocked on Wave 3 completion)*
- [ ] 44-05-PLAN.md — CI Linux job limit from the measured rule; close #313, #174, #325, #356 with evidence; map the #170 items (wave 4)

### Phase 45: Virtual time in tests

**Goal**: Tests that depend on time run on a virtual clock. They are fast, and they do not depend on the speed of the machine.
**Depends on**: Phase 44
**Requirements**: VT-01, VT-02, VT-03
**Success Criteria** (what must be TRUE):
  1. `slicefs` and `storage-engine` read time and wait only through the injected `Clock`. No `std::thread::sleep` and no `Instant::now` stay in their `src`, except a short listed set, each with a reason.
  2. A manual test clock wakes each sleeper when a test advances it.
  3. The `storage-s3` tests use `tokio::time::pause()` and `advance()`. No real sleep stays in them.
  4. The tests of the #390 table run on the manual clock in process through `App`. A test stays on real time only when real processes, signals or a FUSE mount are its point, and then it waits for an event, not for a fixed time.

**Plans**: 11 plans

Plans:
**Wave 1**
- [ ] 45-01-PLAN.md — clock core: `Clock::slice`/`track`, public `ManualClock` (settle, `drive`, `advance_until`, real-time caps), `StopSignal` on a clock, `App::clock()` public, `ChunkStore::clock()` (wave 1)
- [ ] 45-02-PLAN.md — `storage-s3`: spike (stop rule), async backoff on paused tokio time, stub tests on paused time, tokio `Clock` adapter (wave 1)

**Wave 2** *(blocked on Wave 1 completion; every 45 PR merges after #411)*
- [ ] 45-03-PLAN.md — lease renew, collector and follower threads on the store clock; `a_live_mount_keeps_its_lease` on the manual clock (wave 2)
- [ ] 45-04-PLAN.md — after #411 merges: request `Deadline` with its clock, busy retry and retry park, pool watchdog, commit timer and FUSE-T watcher on the mount clock (wave 2)
- [ ] 45-11-PLAN.md — engine upload slot wait and `keep_alive` on the store clock; `seal.rs` off fixed real waits (wave 2)

**Wave 3** *(blocked on Wave 2 completion)*
- [ ] 45-05-PLAN.md — flusher clock and wait, throttle, step wait (`SyncWait::wait_on`), time lines on the clock of the file system (wave 3)
- [ ] 45-06-PLAN.md — lease, collector, follower and ctl spool tests on one manual clock per test (wave 3)
- [ ] 45-09-PLAN.md — remaining `storage-engine` and `slicefs-cli` test waits: manual clock, event poll, or a fixed wait that names an issue or a listed exception (wave 3)

**Wave 4** *(blocked on Wave 3 completion)*
- [ ] 45-07-PLAN.md — store-busy, lock-free I/O, pool and ctime tests off real waits (wave 4)
- [ ] 45-08-PLAN.md — in-src tests and flusher tests on the manual clock; the flusher clock test hook removed (wave 4)

**Wave 5** *(blocked on Wave 4 completion)*
- [ ] 45-10-PLAN.md — `scripts/time-inventory.sh` gate in `ci.yml` (event poll vs fixed wait in tests); phase-close crash.yml run on `develop`; clock section of the composition-root ADR; #390 evidence (wave 5)

### Phase 46: In-process crash suite and stable timing tests

**Goal**: A crash of one host and the takeover by another host is tested in process, in seconds, with many seeds on each PR. No timing test fails because a runner is busy.
**Depends on**: Phase 45
**Requirements**: VT-04, VT-05, VT-06
**Success Criteria** (what must be TRUE):
  1. A test runs two `App` hosts on one store with one shared virtual clock. A fault hook stops host A at a random point. Host B takes over, recovers and runs GC. The data matches the `crash_load` model.
  2. Each round has a seed, and the same seed replays the same run. A round takes seconds. CI runs many seeds on each PR.
  3. The gate rule of #388 is written down and in force. The in-process suite runs in `ci.yml` on every PR, so a PR for lease, GC, journal, commit, shutdown, store-wiring or mount code runs it. `crash.yml` (both modes, 50 rounds) is optional before a merge (owner decision 2026-12-10), and a green run on `develop` is needed before each release.
  4. No test checks one wall-clock sample against a tight limit. The 6 tests of #332 use the virtual clock, counts or ratios over many runs, or a margin that a loaded runner meets (the strict form is `#[ignore]`d). 10 CI runs in a row on `develop` show none of them red.

**Plans**: 14 plans

Plans:
**Wave 1** *(each VT-06 plan starts after its Phase 45 owner plan is merged: a precondition check, not a Phase 46 dependency)*
- [ ] 46-01-PLAN.md — #388 tracer: test-side fault backend, host A halted after an op, host B takes over, recovers, runs GC; oracle of the `crash_load` model (wave 1, after 45-05)
- [ ] 46-05-PLAN.md — #332 gc_clock_tests and the rehash kill test on the manual clock; `Bucket::wait_for` of the `crash_load` load (wave 1)
- [ ] 46-06-PLAN.md — dead_leases, seal, front_faults and the store-lock test: virtual time or an event in place of a wall-clock bound (wave 1)
- [ ] 46-07-PLAN.md — #332/#426 lease kill, restart, gc-after-kill and busy tests: real children, pass on lease lines and a still clock (wave 1, after 45-06)
- [ ] 46-08-PLAN.md — #332 flusher throttle and shutdown tests, commit timer test on the manual clock (wave 1, after 45-08)
- [ ] 46-09-PLAN.md — in-src stop signal, mount stop, watcher, unmount wait and server-lock tests (wave 1, after 45-08)
- [ ] 46-10-PLAN.md — gc and `root keep` after a killed child on a manual-clock App (wave 1, after 45-09)
- [ ] 46-11-PLAN.md — storage-engine takeover and collector-stop tests (wave 1, after 45-09)
- [ ] 46-12-PLAN.md — pool submit and drain, store-busy limit tests on the manual clock (wave 1, after 45-07)

**Wave 2** *(blocked on Wave 1 completion)*
- [ ] 46-14-PLAN.md — #388 halts inside renew, commit and pack-write calls; 20 rounds leave no thread or file; visits per label for the seeds (wave 2)

**Wave 3** *(blocked on Wave 2 completion)*
- [ ] 46-02-PLAN.md — #388 seeds: the six stop classes, all ten load ops, replay by `SLICEFS_CRASH_SEED`, parallel rounds (wave 3)

**Wave 4** *(blocked on Wave 3 completion)*
- [ ] 46-03-PLAN.md — #388 control round (a live host A keeps the branch busy) and the mutation-red evidence (wave 4)

**Wave 5** *(blocked on Wave 4 completion)*
- [ ] 46-04-PLAN.md — #388 suite steps in `ci.yml` (linux, macos), the gate rule in `crash.yml` and `write-log.md` (wave 5, after 45-10)

**Wave 6** *(blocked on Wave 5 completion)*
- [ ] 46-13-PLAN.md — closing inventory of the VT-06 class, 10 green `ci.yml` runs on `develop`; close #332, #410, #426, #388 with evidence (wave 6)

### Phase 47: GC policy, index memory and sharding note

**Goal**: The GC policy is a service of `App`, and only the engine deletes. The chunk index RAM does not grow with the object count. Sharding has a written decision.
**Depends on**: Phase 46
**Requirements**: ARCH-01, ARCH-02, ARCH-03
**Success Criteria** (what must be TRUE):
  1. A `Collector` trait gets only the safe collect step of the engine. `AppBuilder::collector(...)` sets it. The default has today's behavior, and a `NoCollector` is also available. Contract tests cover each implementation.
  2. The collector thread of the mount and `slicefs gc` both use the collector of `App`. Nothing calls `crate::collector` directly. A mount test with `NoCollector` shows that the mount runs and that no pack is deleted.
  3. A memory test at two store sizes shows the same peak index RAM within a fixed margin. The lookups of `benchmarks/index-bench` are not slower than an agreed margin.
  4. A note in `docs/research/` gives the measurements and a yes, no or later decision for each of the 3 sharding items of #230 (index shards, parallel GC walk, shards across nodes).

**Plans**: 8 plans

Plans:
**Wave 1**
- [ ] 47-01-PLAN.md — `Collector` trait, `CollectStep`, `EngineCollector`, `NoCollector`, `collect_with`; `CollectorService` and `AppBuilder::collector`; contract tests; no call-site change (wave 1)
- [ ] 47-02-PLAN.md — `index-internals` feature, index accessors and the two margin constants, `benchmarks/index-bench`, baseline of today's index (wave 1)

**Wave 2** *(blocked on Wave 1 completion; 47-04 also waits for the Phase 46 in-process crash suite and its CI job on `develop`)*
- [ ] 47-03-PLAN.md — index step A: fence tree in the scratch file of each run, byte-bounded page cache per index, `Tuning::index_cache` (wave 2)
- [ ] 47-04-PLAN.md — GC wiring: `slicefs gc` and the mount collector thread use the collector of `App`; `MountServices` gets `CollectorService`; no direct round call in production (wave 2)

**Wave 3** *(blocked on Wave 2 completion; 47-05 needs only 47-03, 47-06 only 47-04)*
- [ ] 47-05-PLAN.md — index step B: filter parts in the scratch file; CI gate on reads per lookup (wave 3)
- [ ] 47-06-PLAN.md — `NoCollector` tests of the mount and `slicefs gc` with positive controls; composition-root page; #389 evidence (wave 3)

**Wave 4** *(blocked on 47-05)*
- [ ] 47-07-PLAN.md — memory test at two sizes in CI, bench before and after, limits page; owner decision on the two margins (defaults stay until the owner answers) (wave 4)

**Wave 5** *(blocked on 47-07)*
- [ ] 47-08-PLAN.md — sharding note in `docs/research/` with a decision for each item of #230 (wave 5)

### Phase 48: Remote store layout: packs and snapshot metadata

**Goal**: A remote store keeps small files in few packs, and each seed, tag and explicit snapshot in one metadata object. A large tree of small files costs few objects, and a known small file is not stored again.
**Depends on**: Phase 47
**Requirements**: OBJ-08, OBJ-01, OBJ-02, OBJ-03
**Success Criteria** (what must be TRUE):
  1. The pack retention rule (the open question of #281) is decided and written in the design doc before the pack writer merges.
  2. Files smaller than the minimum chunk size go into immutable packs of about 8 MiB, with one zstd frame per entry and the BLAKE3 of the pack as its key. A chunk of at least `large_object_min` (default 1 MiB) keeps one object (a one-entry pack); smaller chunks go into packs. Every object is written with `If-None-Match: *`. A test on the S3 emulators shows a small count of pack objects for many small files, and no overwrite of an existing key.
  3. A seed, a tag and an explicit snapshot (`slicefs root commit --snapshot`) each have one metadata object with all tree nodes of the commit and a location table `blake3 -> (pack, offset, length)`. A timed branch commit writes only its changed nodes, into packs by object kind. The tree stays content-addressed, so a diff between two snapshots still works.
  4. A small file that is in the location table of a recent snapshot is not packed again. A test with a removed table entry stores a duplicate and returns the right bytes.

**Plans**: 18 plans (48-01 to 48-18), complete 2026-12-12

### Phase 49: Remote store use: seed, fixed-commit mount, names and tar view

**Goal**: A user can add a tree to a remote store as a new root, mount one fixed commit read-only with one metadata read, give a name when a root is created or at commit, and get the same tar bytes each time.
**Depends on**: Phase 48
**Requirements**: OBJ-04, OBJ-05, OBJ-06, OBJ-07
**Success Criteria** (what must be TRUE):
  1. `seed` writes into an existing store as a new root and commits. The old roots stay readable. It chunks files in parallel.
  2. A read-only mount of one fixed commit from a remote store reads its metadata with one GET (the request count on the emulator shows it), takes no store lock, and uses kernel caching with no expiry.
  3. A name can be given when a root is created, or only at commit.
  4. A `.tar` view of a snapshot gives the same bytes on each read. An imported tar keeps its original headers, padding and end blocks. A tree from a directory uses a canonical tar writer, so two seeds of the same directory give the same tar.

**Plans**: 20 plans in 8 waves (49-01 to 49-20); #515 for all commits (D-10) in 49-06, 49-10, 49-13

### Phase 50: Release pipeline, gates and docs fix

**Goal**: A run of `release.yml` builds, checks and keeps a full set of release files as workflow artifacts in a dry run, with no tag and no release object (owner rule: no draft before Phase 51). The docs have no stale line.
**Depends on**: Phase 44 for the pipeline (REL-01..05). Owner decision 2026-12-10: the pipeline runs in parallel with Phases 45–49. The release notes text and DOCF-01 (the stale doc lines) are done last, after Phase 49, because they describe the final store format and features.
**Requirements**: REL-01, REL-02, REL-03, REL-04, REL-05, DOCF-01
**Success Criteria** (what must be TRUE):
  1. A dry run of `release.yml` builds a macOS universal binary, static musl binaries and glibc binaries for x86_64 and aarch64, and states the minimum glibc. Each archive has the binary, README, shell completions and a man page. `SHA256SUMS` covers all files and verifies.
  2. The run stops when the tag, `Cargo.toml` and `slicefs --version` differ, and when `cargo audit` finds a known advisory. A Linux mount smoke test of the release binary passes before upload.
  3. The run makes `safety-reports-vX.Y.Z.tar.gz`, `SAFETY-REPORT.md`, a CycloneDX SBOM and build provenance attestations that a user can verify.
  4. The workflow makes a draft release, uploads all files, and has a publish step that can run only after every upload. A dry run stops before the draft (no release object, owner rule). The draft has all files and the release notes (the changes, the store format, the runtime needs and the benchmark results). The publish step runs for the first time in Phase 51.
  5. Every stale line of #398 is fixed, and `python3 -I scripts/docs-check.py pages` passes.

**Plans**: 6 plans (pipeline part, REL-01..05; DOCF-01 and the release-notes text are planned after Phase 49)

Plans:
**Wave 1**
- [ ] 50-01-PLAN.md — fail-closed `release.yml`: `plan` mode job, version and tag checks, `cargo audit` gate with planted-lock test and lock bump, manifest, `check-workflow.py`, `dry-run.sh` with no-write snapshots, `ci.yml` job `release-scripts` (wave 1)

**Wave 2** *(blocked on Wave 1 completion; 50-02 and 50-04 share no file)*
- [ ] 50-02-PLAN.md — Linux legs: static musl and glibc for x86_64 and aarch64 with feature `s3`, man page and completions, archive layout, min glibc, Docker mount smoke of the shipped binary, musl allocator spike (wave 2)
- [ ] 50-04-PLAN.md — safety logs as artifacts, `SAFETY-REPORT.md` and safety tarball (coverage HTML and lcov), CycloneDX SBOM of the shipped binary (wave 2)

**Wave 3** *(blocked on 50-02)*
- [ ] 50-03-PLAN.md — macOS universal binary: native thin builds, `lipo`, `otool` checks, test on arm64 and x86_64 runners, FSKit mount smoke reported only (wave 3)
- [ ] 50-06-PLAN.md — musl allocator: mimalloc as the global allocator of musl builds only (`cfg(target_env = "musl")` in `alloc_tune.rs`), same-session spike against glibc before any push (each phase >= 0.80, VmHWM <= 1.5x; else stop with the numbers), `EXPECT_ALLOCATOR=mimalloc` in the musl smokes, gnu and macOS unchanged, crash gate (wave 3)

**Wave 4** *(blocked on Waves 2 and 3)*
- [ ] 50-05-PLAN.md — assemble with `SHA256SUMS`, release notes, provenance attestations (full runs), `draft`/`tag`/`publish` through `publish.sh` with stub-`gh` self-test, benchmark table, pipeline docs page, dispatch dry run with no release object and no tag (wave 4)

### Phase 51: Distribution and the real release

**Goal**: A user can install SliceFS from a Homebrew tap, `.deb` and `.rpm` packages or a Docker image. The milestone ends with a real release from `main`.
**Depends on**: Phase 50. GitHub tag ruleset 29175082 ("No v* release tags until the v2.6 close", added 2026-12-10) blocks the creation, update and deletion of `v*` tags. Owner decisions 2026-12-13: the ruleset stays on, with a bypass for the GitHub Actions app only, so that only `release.yml` on `main` makes a `v*` tag; the release version is v2.6.0; the Homebrew formula is in the slicefs repository (no separate tap repository). macOS signing and notarization (#191) are deferred by the owner until 2027-11-18, so the macOS binary ships unsigned. Release steps: the merge of `develop` into `main`, and the `crash.yml` run on `develop` that VT-05 names. The first `storage-s3.yml` run on `main` (S3-02 of v2.5) comes with this merge; add its run id to `42-VERIFICATION.md`.
**Requirements**: REL-06, REL-07
**Success Criteria** (what must be TRUE):
  1. The release notes give the `xattr -d com.apple.quarantine` command for the unsigned macOS binary.
  2. `brew install` from the tap (the slicefs repository, tapped with its full URL) installs the release binary, and it runs.
  3. The `.deb` and `.rpm` packages install in clean containers, and the Docker image prints the version with `slicefs --version`.
  4. A real release is tagged and published from `main` through `release.yml`, with the version v2.6.0 (owner, 2026-12-13). It goes through the draft step, and all files of Phase 50 and Phase 51 are on it.
  5. #178 is closed (with #179 to #195, except #191, which stays open until 2027-11-18), and Product-readiness #162 and #163 are closed as duplicates.

**Plans**: 11 plans in 8 waves (51-01 to 51-11). The owner answered every plan question on 2026-12-13 (51-CONTEXT.md); 51-01 only records the answers. Owner checkpoints: 51-09 (develop -> main merge, ruleset PUT and probe), 51-10 (release confirmation, GHCR visibility), 51-11 (second develop -> main merge, ruleset read-back after the release); the orchestrator closes the issues in 51-11

Plans:
**Wave 1**
- [ ] 51-01-PLAN.md — record the owner answers of 2026-12-13 as fixed lines (Q-2 a, Q-3 public, Q-4/Q-5 follow-up, Q-6 metadata, no email) and a read-only baseline of the ruleset and the write permissions (wave 1)
- [ ] 51-05-PLAN.md — #462: the musl leg refreshes only the Ubuntu package lists (wave 1)

**Wave 2** *(blocked on 51-01)*
- [ ] 51-02-PLAN.md — Homebrew formula generator, sha256 check, local-tap install check on three runners, `brew-install.yml` (wave 2)
- [ ] 51-03-PLAN.md — `.deb` and `.rpm` from the glibc archives with a pinned nfpm, clean-container tests (wave 2)
- [ ] 51-04-PLAN.md — Docker image from the glibc archive, version and mount test, guarded push of the tested images (wave 2)

**Wave 3** *(blocked on Waves 1 and 2)*
- [ ] 51-06-PLAN.md — wiring up to the draft: `release-dist.yml` (packages, packages-test, image, brew), job `dist`, 13 release files, Install section of the notes; PR runs (wave 3)

**Wave 4** *(blocked on 51-06)*
- [ ] 51-07-PLAN.md — write side of the wiring: release-only `image-push`, checker rules (push job, R11 as the CI rule of the Q-2 answer, R12), full dispatch dry run of the branch (wave 4)

**Wave 5** *(blocked on 51-07)*
- [ ] 51-08-PLAN.md — docs: `docs/user/install.md`, README links, pipeline design page (wave 5)

**Wave 6** *(blocked on 51-08)*
- [ ] 51-09-PLAN.md — release readiness: version and crash gates, D-12 full dry run on `develop`, Phase 50 verification, owner merge into `main`, storage-s3 run on `main`, ruleset PUT with probe (wave 6)

**Wave 7** *(blocked on 51-09)*
- [ ] 51-10-PLAN.md — the real release v2.6.0 after the owner confirms in the session; release, tag, attestation and image proof (wave 7)

**Wave 8** *(blocked on 51-10)*
- [ ] 51-11-PLAN.md — formula on `main` (second owner merge), tap check by full URL, issue closing package (the orchestrator closes), planning records with the storage-s3 run id (wave 8)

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
| v2.6 Correctness, test quality and release publishing | 44-51 | 0 | In progress | - |

**Execution order:** Phases run in numeric order: 44 → 45 → 46 → 47 → 48 → 49 → 50 → 51. CORR-01 is the first plan of Phase 44. REL-07, the real tagged release, is the last item of Phase 51.

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 44. Engine correctness | 5/5 | Complete | - |
| 45. Virtual time in tests | 11/11 | Complete | - |
| 46. In-process crash suite and stable timing tests | 14/14 | Complete | 2026-12-14 |
| 47. GC policy, index memory and sharding note | 8/8 | Complete | - |
| 48. Remote store layout: packs and snapshot metadata | 18/18 | Complete | - |
| 49. Remote store use: seed, fixed-commit mount, names and tar view | 20/20 | Complete | 2026-12-13 |
| 50. Release pipeline, gates and docs fix | 6/6 | Plans done; verified in 51-09 | - |
| 51. Distribution and the real release | 10/11 | In progress: v2.6.0 published; 51-11 waits for the second develop -> main merge | - |
