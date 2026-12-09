# Roadmap: SliceFS

## Milestones

- ✅ **v1.0 Foundation** - Phases 1-7 (shipped 2026-03-29)
- ✅ **v2.0 Streaming Writes & Hardening** - Phases 7.1-12 (shipped 2026-11-17, tag `milestone-v2.0`)
- ✅ **v2.1 Store Index & Measurements** - Phases 13-17 (shipped 2026-11-20, release `v2.2.0`)
- ✅ **v2.2 Concurrency & Store Evolution** - Phases 18-24 (shipped 2026-11-26, release `v2.3.0`)
- ✅ **v2.3 Prolly Metadata & Robustness** - Phases 25-30 (archived 2026-11-29; release `v2.4.0` not tagged yet)
- ✅ **v2.4 Commits and refs** - Phases 31-36 (archived 2026-12-02; not tagged yet)
- 🚧 **v2.5 Storage backends** - Phases 37-43 (in progress)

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

### 🚧 v2.5 Storage backends (Phases 37-43)

**Milestone goal:** Choose, by a measured comparison of 3 prototypes, one set of traits and data types that lets SliceFS run on more than one kind of storage. Then move SliceFS onto it with the local FS backend, and add a reference S3 backend (`aws-sdk-s3`, an optional crate) that is tested against an S3 emulator. The backends are local FS, S3 and an in-memory fault mock. The NVMe 2.0 backend code is postponed, but NVMe 2.0 shapes the designs and is scored: with computational storage SliceFS can run its own store logic on the device, so the stock KV command limits are information, not constraints.

**Order of work** (research build order, `research/SUMMARY.md`): baseline and the frozen scoring rule first, because nothing measured earlier can be trusted. Then the lab, the mocks and the conformance suite, before any prototype. Then the three prototypes. Then the bench, the scores and the ADR. Only after the ADR does product code change: the chunk store, the log side and the mount move together in Phase 41 (owner decision, 2026-12-04: Phase 42 "Log, head, FORMAT and mount lock" was folded into Phase 41). The S3 backend comes after the engine exists in the product. Cleanup and docs come last.

**Boundaries between phases:**
- Phase 37 records the baseline of the unmodified code and freezes the rule (criteria, weights, gates, workloads, run counts, noise rule, tie-break) before the first prototype measurement; the baseline may run first, and the noise rule is a procedure over its A/A floor. Its two inventories (`std::fs` call sites, `MemIo` fault switches) are the checklists of Phase 41.
- Phase 38 builds the lab, the mocks and the conformance suite before any prototype, so the suite does not copy the accidents of the first prototype. The lab is an excluded workspace; its code does not count toward the coverage floor.
- Phase 39 builds the three prototypes in parallel, one worktree each, with equal time boxes, the same suite, the same harness and the same three backends.
- Phase 40 applies the frozen rule with no edits. The ADR is the owner gate. Owner decision 2026-12-03: design C now, without the scored comparison (`docs/design/adr/0001-storage-design-c.md`); the product crates `storage`, `storage-s3`, `storage-engine` and `storage-cli` were written after that decision.
- Phase 41 moves SliceFS onto `storage-engine`: the chunk store first, one file kind per PR, then the `MemIo` port, then the log side (a log-side fault mock first, INT-04, because the log has no in-process fault injection today), head, FORMAT and the mount lock (now the branch writer lease). It has the most risk (the lease and epoch rule, the crash window of log and head). INT-06 and INT-07 hold here and in Phase 42.
- Phase 42 needs the engine in the product (Phase 41). The conformance suite is born in the lab; S3-02 needs it against the product code. Most of its code (`crates/storage-s3`, `storage-engine`) was built before Phase 41, outside GSD plans.
- Phase 43 is last: dead-code deletion, the `std::fs` grep and the docs need every move done, and the docs describe the S3 backend. QUAL-01 and QUAL-03 hold at each merge; they are mapped here and checked on every PR of Phases 37-43.

**Owner decisions** (fixed at definition, see REQUIREMENTS.md): D1/D2 the write log stays a local journal on each host (on S3, fsync is durable on the host disk; if the host disk is lost, the store rolls back to the last commit); D4 the S3 backend is a reference implementation on `aws-sdk-s3` in an optional crate, not in the default daemon build; D7 draft weights (bench numbers 35%, crash semantics 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%) and hard gates, frozen in Phase 37; D12 the lab lives in `labs/storage-lab/`. Left for Phase 37 (BASE-03): D3, D5, D6, D8-D11.

**Research flags** (run `/gsd-plan-phase <N> --research-phase`): Phase 38 (the lab uses `aws-sdk-s3`, the same client as the D4 reference backend, so the comparison and the product share one client; conditional-write behavior of the emulators under a threaded race; the C compiler for `aws-lc-rs` in the Docker image; what a faithful device mock needs), Phase 39 (the epoch rule of B, the GC protocol and the `Maintenance` surface of C, part size against the 10,000-part cap), Phase 41 (the crash window of log and head, the CAS cost of a large registry checkpoint (D3)), Phase 42 (conditional writes in the `aws-sdk-s3` version and in both emulators, the sweep of abandoned multipart uploads, the grace bound of the GC, a default build with no tokio or TLS). Skip for Phases 37, 40 and 43: standard patterns.

- [x] **Phase 37: Baseline and pre-registration** - baseline of the unmodified code with an A/A noise floor, the `std::fs` and `MemIo` inventories, the frozen scoring rule and the open owner decisions (closed 2026-12-09 by the v2.5 audit: done in part. BASE-02 done; BASE-03 done in part, the rest superseded by ADR 0001; BASE-01 dropped, owner 2026-12-08)
- [x] **Phase 38: Lab, mocks and conformance suite** - `labs/storage-lab/`, the fault world, the NVMe 2.0 device mock, 14+ conformance properties, the S3 emulator lane with its create race, the bench driver (closed 2026-12-09 by the v2.5 audit: done. LAB-06 on CI run 47226519602, accepted by the owner 2026-12-08; the long runs are not run, superseded by ADR 0001)
- [x] **Phase 39: Three prototypes** - A (file-ish), B (blobs, refs with CAS, log), C (batch object engine), each on local FS, the S3 emulator and the fault world, with equal time boxes (closed 2026-12-09 by the v2.5 audit: superseded by ADR 0001, with records. PROTO-04 done; PROTO-03 and PROTO-05 done in another form; PROTO-01 and PROTO-02 superseded in part)
- [x] **Phase 40: Bench, score and ADR** - 3 designs x 3 backends scored with the frozen rule, NVMe facts re-checked, one ADR, a review of each prototype, the losers archived as tags (closed 2026-12-09 by the v2.5 audit: done in another form. ADR 0001 is the output; DEC-01 superseded; DEC-02 moved to the NVMe backend milestone; DEC-03 accepted with deviations, owner 2026-12-08)
- [x] **Phase 41: Mount SliceFS on the new store** - chunk store, head, segments, FORMAT and mount lock on `storage-engine`, local disk and S3 emulators, one branch per machine, other machines read-only (completed 2026-12-07)
- [x] **Phase 42: Reference S3 backend** - an optional `aws-sdk-s3` crate that passes the conformance suite against the emulator, with streamed parts and the engine collector as GC (completed 2026-12-07)
- [x] **Phase 42.1: Composition root: DI/IoC wiring in main** - library API configured in code (builder), one `Config` (code, flags, env, TOML file), one `App`, one store-open factory, no global select state; the CLI is a thin user of the library (completed 2026-12-08)
- [x] **Phase 43: Cleanup, docs and close-out** - dead traits and `cas-local` deleted, no `std::fs` storage call outside the local backend, `docs/design/storage-backends.md` and the matching design docs (completed 2026-12-09)

### Phase 37: Baseline and pre-registration

**Goal**: The owner has a measured baseline of the unmodified code, a map of every storage call that bypasses `PackIo`, and a frozen scoring rule, so the comparison and the later "no bench loss" check cannot be tuned after the data exists
**Depends on**: Phase 36 (v2.4 archived)
**Requirements**: BASE-01, BASE-02, BASE-03
**Success Criteria** (what must be TRUE):
  1. A committed baseline document gives numbers for `chunk-bench`, `index-bench`, the Boost mount run, `crash_load`, test wall times and workspace coverage, each with a cold and a warm cache, with an A/A noise floor (the same code run against itself) and the host state (idle host, sync mode, disk)
  2. A committed inventory lists every storage call site outside `PackIo` (each `std::fs` use, by file) and every `MemIo` fault switch with the tests that use it; a reader can find the tests of any one switch from it
  3. A pre-registration document is committed and dated before the first prototype measurement (the git history shows the order). It holds the criteria, the weights, the hard gates, the workloads, the run counts, the noise rule, the "no bench loss" tolerance rule, the tie-break, and a decision for each of D3, D5, D6 and D8-D11
  4. After the freeze, a change to the pre-registration is a dated amendment that names its reason; no earlier text is rewritten

**Plans**: 8/10 (7 plans executed; 37-09 done outside the plan; 37-08 and 37-10 not run, closed by the v2.5 audit, see below)

**Disposition (v2.5 audit, 2026-12-09)**: closed, done in part. BASE-02 is done. BASE-03 is done in part: `PREREG.md` was frozen on 2026-12-07 at `d2eef508`, after the quick prototype speed runs of 2026-12-03; the scored use is superseded by ADR 0001 (owner, 2026-12-03) and the QUAL-02 use by the drop of QUAL-02 (owner, 2026-12-08). BASE-01 is dropped (owner, 2026-12-08; REQUIREMENTS.md, QUAL-02 row: the baseline is not run again); 8 of 11 cells stay as a record in `runs/` (PR #381). `scripts/baseline/check-phase37.sh` and `scripts/baseline/run-all.sh` are deleted (they call the deleted `index-bench`); git keeps them at `d2eef508`. Source: `.planning/v2.5-MILESTONE-AUDIT.md`, evidence in `.planning/v2.5-reconcile-37-40.md`.

Plans:
**Wave 1**
- [x] 37-01-PLAN.md — the tolerance rule as code (tolerance.py, self-test) and the phase check script with negative fixtures; C0 record
- [x] 37-02-PLAN.md — scripts/storage-inventory.sh and the committed generated listing (std::fs sites, MemIo switches, D8 cross-check)

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 37-03-PLAN.md — the serial, resumable baseline driver with host-state probe, getrusage wrapper, cache drop and sync counter; tracer runs
- [x] 37-04-PLAN.md — INVENTORY.md, the reviewed inventory with every switch resolved to its tests

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 37-05-PLAN.md — the Linux Boost mount run in Docker (boost.sh, boost-docker.sh), timed pilot, baseline workload

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 37-06-PLAN.md — pilot of all 11 cells, queue estimate, assumption checks, owner quiet-window checkpoint
- [x] 37-07-PLAN.md — PREREG.md draft with score formulas, gates, workloads, run counts, noise and tolerance rules

**Wave 5** *(blocked on Wave 4 completion)*
- [ ] 37-08-PLAN.md — the full baseline runs (10 warm, 5 cold per cell) and the census — NOT RUN as a plan: 8 of 11 cells complete on a loaded host (PR #381); the rest dropped with BASE-01 (owner, 2026-12-08)
- [x] 37-09-PLAN.md — owner review of PREREG.md, freeze commit and PREREG.freeze record — done outside the plan: frozen 2026-12-07 at `d2eef508` (`PREREG.freeze`)

**Wave 6** *(blocked on Wave 5 completion)*
- [ ] 37-10-PLAN.md — BASELINE.md with the generated A/A floor, host state and sync mode; full phase check — NOT RUN: dropped with BASE-01 (owner, 2026-12-08)

### Phase 38: Lab, mocks and conformance suite

**Goal**: A separate lab has everything needed to judge a prototype fairly before one exists: a fault world, the NVMe 2.0 device mock, a conformance suite, a real S3 emulator lane and a bench driver
**Depends on**: Phase 37
**Requirements**: LAB-01, LAB-02, LAB-03, LAB-04, LAB-05, LAB-06
**Success Criteria** (what must be TRUE):
  1. `labs/storage-lab/` builds with its own target directory; none of its dependencies is in the product `Cargo.lock`, and the product coverage run does not count its code
  2. One fault world holds blob, ref, log and local state with one `crash()`. A test shows the two crash models differ (data not yet synced is gone under the dirty/durable window and kept under ack = durable), and each S3 fault (412, 409/404, a lost response after a successful PUT, an abandoned multipart upload, a list page boundary) can be switched on from a test. A device mock accepts the offload operations (hash verify, decompress, GC scan/filter, batch exists, compaction copy, chunking), its refuse, fail and wrong-result knobs change the outcome, and its host-versus-device byte counters show what moved; a second mock enforces the stock KV command limits as one possible lower layer
  3. A conformance suite of at least 14 properties (root after objects, torn writes, head CAS race, epoch and replay, GC pin protocol, bounded memory with a 1 GiB streamed write and a 256 MiB read, batch equivalence, removed-object reads, offload equivalence and refusal, fencing) is merged before any prototype code exists. Each property has a name, a written rule and a test, and a stub candidate (a plain pass-through to the fault world) runs the whole suite, so the suite itself is exercised before any prototype is judged by it
  4. VersityGW (main) and RustFS (second) run in Docker, and a threaded create-if-absent race test shows exactly one winner on each; the race result gates the choice of emulator
  5. A bench driver defines the same workloads (seed of a tree, random reads, GC, commit) once and reports counts first (syncs, requests by kind, bytes, GC copy bytes, peak RAM), then wall time; its S3 runs use a fixed injected latency. A run against the stub candidate shows the report

**Plans:** 5 plans

Plans:
**Wave 1**
- [x] 38-01-PLAN.md — tracer: the workspace, the whole facade, a first fault world, the stub candidate and the property root_after_objects; isolation check (LAB-01)

**Wave 2** *(after 38-01 Task 2; no shared files)*
- [x] 38-02-PLAN.md — crates `world` and `devices`: the whole fault world, the NVMe 2.0 device mock, the stock KV mock (LAB-02, LAB-03)
- [x] 38-04-PLAN.md — crate `bench`: workloads W1 to W5, counts first, injected latency, CSV for tolerance.py (LAB-05)

**Wave 3**
- [x] 38-03-PLAN.md — crates `conformance` and `stub`: 19 properties, each with a broken stub that fails it (LAB-04); Task 1 can start in wave 2
- [x] 38-05-PLAN.md — crate `s3-world`, CI lanes, the list of long tests and the LAB-06 record (the crate `s3-lane` is built outside the plans)

Written but NOT RUN in these plans: the race on the two S3 servers, the 1 GiB memory tests (part of criterion 3), the full-size bench runs.

**Disposition (v2.5 audit, 2026-12-09)**: closed, done. Criterion 4 is met by CI run `47226519602` of `storage-lab.yml` (2026-12-03, `252b4ade`): `create_race ... ok` on VersityGW and on RustFS. The owner accepted this run as the LAB-06 result on 2026-12-08; `labs/storage-lab/LONG-TESTS.md` records it. The lab 1 GiB run is not run; the product test `big_objects_memory_1gib` covers the memory aim (2026-12-04). The full-size bench runs are not run; ADR 0001 removed the score that needed them. Source: `.planning/v2.5-MILESTONE-AUDIT.md`, evidence in `.planning/v2.5-reconcile-37-40.md`.

### Phase 39: Three prototypes

**Goal**: Three different designs of the storage abstraction exist, each judged on the same suite, the same harness and the same three backends, with equal effort
**Depends on**: Phase 38
**Requirements**: PROTO-01, PROTO-02, PROTO-03, PROTO-04, PROTO-05
**Success Criteria** (what must be TRUE):
  1. Prototype A (file-ish, `PackIo` widened), prototype B (immutable blobs, a ref store with compare-and-swap, a log store) and prototype C (a batch object engine that owns placement, index and GC, over B or `PackIo`) each pass the whole conformance suite on local FS, the S3 emulator and the fault world: 9 green runs
  2. Each prototype covers chunk and pack data, the root log / write log role (as a local journal) and temp and control files, with the local-only split stated in writing for the files that stay local
  3. For each prototype, a table points to a test or to code for each of the contract rules R1-R10 (batch calls, no host-only assumptions, fencing epoch, durability barrier, append returns offset, live set in sorted batches, binary keys, host fallback, limits from `info()`)
  4. The three prototypes had equal time boxes; their lines of code and days spent are recorded in one table

**Plans**: none (built outside GSD plans; the brief is `39-BRIEF.md`, the records are the `39-*.md` files)

**Disposition (v2.5 audit, 2026-12-09)**: closed, superseded by ADR 0001 (owner, 2026-12-03, "design C now"), with records. PROTO-04 is done (`RULES.md` of each prototype). PROTO-03 is done in another form: design C was written again in the product and passes the product conformance suite (Phases 41 and 42). PROTO-05 is done in another form (times and lines in more than one file). PROTO-01 and PROTO-02 are superseded in part: A and B pass the fault world and a real directory, and 4 of 18 S3 properties (`39-FIX2-RESULTS.md`). Source: `.planning/v2.5-MILESTONE-AUDIT.md`, evidence in `.planning/v2.5-reconcile-37-40.md`.

### Phase 40: Bench, score and ADR

**Goal**: The owner can read one written decision that picks the design to build, backed by numbers computed with the frozen rule and by a re-check of the NVMe 2.0 facts
**Depends on**: Phase 39
**Requirements**: DEC-01, DEC-02, DEC-03
**Success Criteria** (what must be TRUE):
  1. The bench numbers and the NVMe N1-N5 scores exist for 3 designs x 3 backends. They come from the frozen rule: the pre-registration shows no amendment that changes a weight, gate or formula, and a design that fails a hard gate (local bench tolerance, NVMe N2, NVMe N4) is out whatever its score
  2. Each NVMe 2.0 spec fact that a score uses (KV, Computational Programs, Subsystem Local Memory) is listed with its place in the ratified text and a "confirmed" or "changed" mark, before the ADR is written; for a changed fact the ADR names its effect on N1-N5
  3. The ADR names the chosen design and each rejected design with its reasons, lists the owner decisions, and lists the crash checks that were not done per backend
  4. A reviewer other than the prototype author read each prototype against the criteria and the findings are in the ADR; the losing prototypes are archived as git tags

**Plans**: none

**Disposition (v2.5 audit, 2026-12-09)**: closed, done in another form. ADR 0001 (`docs/design/adr/0001-storage-design-c.md`) is the output. DEC-01 is superseded by ADR 0001 (no score was computed). DEC-02 moves to the milestone of the NVMe backend (owner, 2026-12-08; dated note in ADR 0001). DEC-03 is accepted with deviations (owner, 2026-12-08): A and B stay in `labs/storage-lab/` on `develop` with no tags; the ADR does not hold the review findings, the list of owner decisions or the crash checks per backend. Source: `.planning/v2.5-MILESTONE-AUDIT.md`, evidence in `.planning/v2.5-reconcile-37-40.md`.

### Phase 41: Mount SliceFS on the new store

**Goal**: SliceFS keeps its data and metadata in `storage-engine` (design C), so a SliceFS folder mounts on the local disk or on S3. Each machine writes its own branch; other machines read that branch by tag or commit, read-only. All S3 work and tests use the S3 emulators (VersityGW, RustFS) through the AWS SDK; no AWS account is needed (owner decision, 2026-12-04)
**Depends on**: Phase 40
**Requirements**: INT-01, INT-02, INT-03, INT-04, INT-05, INT-06, INT-07
**Success Criteria** (what must be TRUE):
  1. `chunk-store` keeps its data in `storage-engine` with the local backend (`SharedDir`); the index, run, manifest and trust files leave the store; `cargo test --workspace` passes, and the tests of deleted features are listed
  2. Head, segments and FORMAT (as the create-once tag `sys/format`) move to the engine; the write log stays a local journal (D1/D2); the mount lock becomes the branch writer lease, with no exists-then-write race
  3. In Docker on the VersityGW emulator: machine 1 mounts its branch, copies the Boost tree and unmounts; machine 2 mounts and reads the same files from that branch, read-only. The same run passes on RustFS
  4. Every `MemIo` fault switch of the Phase 37 inventory is kept or re-targeted to the engine fault backend (the 2 punch switches are retired), and each has a test that fails when the fault is removed; peak RSS stays below 512 MiB and the open of a 10 GB store takes below 10 s; a crashed machine remounts its own branch without the 15 min wait (#313); the crash tests and the Docker kill tests pass; no backend call runs under `Rank::Store` or a higher lock rank; no trait method reads or writes a whole file in RAM, and the bounded-memory test passes on the local backend and on the emulator
  5. Each PR passed the full tests, clippy and the 95.00% coverage floor

**Plans**: 36 plans, 35 complete (41-05 superseded and reverted; owner order 2026-12-04 added 41-30 to 41-34; owner decision 2026-12-05 added 41-35 for #313 and 41-36 for the ref docs)

Plans:
**Wave 1**
- [x] 41-01-PLAN.md — object-core crate: ObjectId, hashers, chunk profile, extsort leave chunk-store (breaks the cargo cycle)
- [x] 41-02-PLAN.md — MemShared fault backend of the shared traits, engine run on it, fault-switch ledger and its check
- [x] 41-03-PLAN.md — Wave 0 harness: two-machine Compose probe, slicefs-store make-bucket, coverage baseline and predictions

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 41-04-PLAN.md — engine Writer::get/get_many/contains and Reader::open_all
- [ ] ~~41-05-PLAN.md — remove SHA-256 stores, the test hasher, rehash and non-default chunk profiles~~ SUPERSEDED: PR #319 reverted by the owner order of 2026-12-04 (hashes, rehash and profiles stay; SUMMARY kept)

**Wave 3** *(blocked on Wave 2 completion)*
- [x] 41-06-PLAN.md — pack upload outside the writer lock, SharedDir file cache, zstd level in Tuning
- [x] 41-07-PLAN.md — old GC off on the SliceFS side (online GC, pacing, spool, metadata mark)

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 41-08-PLAN.md — BranchLog over any journal (INT-04) and same-host takeover, progress, per-call force (#313)
- [x] 41-09-PLAN.md — EngineStore front beside the old store, parity suite, error mapping (draft PR #324: merges as it is after a rebase on the revert; 41-32 removes its BLAKE3-only and 4/8/32 KiB-only assumptions)

**Wave 5** *(blocked on Wave 4 completion)*
- [x] 41-11-PLAN.md — engine fork (branch from a held commit) and adopt (tag of a held commit)

**Wave 6** *(blocked on Wave 5 completion)*
- [x] 41-30-PLAN.md — engine: one hash per store (SHA-256 or BLAKE3); ids and checks use the store's hasher
- [x] 41-33-PLAN.md — slicefs rehash writes a copy of the store with another hash or chunk profile (crash and fault cover)

**Wave 7** *(blocked on Wave 6 completion)*
- [x] 41-31-PLAN.md — engine: objects up to 16 MiB, pack size per chunk profile (64 MiB), memory test with 16 MiB objects

**Wave 8** *(blocked on Wave 7 completion)*
- [x] 41-32-PLAN.md — the engine front follows the store's hash and profile (chunks up to 16 MiB); parity on both hashes (follow-up of PR #324)

**Wave 9** *(blocked on Wave 8 completion)*
- [x] 41-10-PLAN.md — INT-06 debug check at the front, bounded memory (also 16 MiB chunks, 8 writers, below 512 MiB), early limits

**Wave 10** *(blocked on Wave 9 completion)*
- [x] 41-12-PLAN.md — switch part 1: production code on the engine front, FORMAT 10 with hash and chunks lines, Rank::Apply (PR branch shared with 41-28)

**Wave 11** *(blocked on Wave 10 completion)*
- [x] 41-28-PLAN.md — switch part 2: MemIo, rehash and profile tests on MemShared, INT-06 over the suite, ledger tests, gates (one PR for 41-12 and 41-28)

**Wave 12** *(blocked on Wave 11 completion)*
- [x] 41-13-PLAN.md — delete the old chunk store and its tests (hashers and rehash stay); safety scripts and unsafe table

**Wave 13** *(blocked on Wave 12 completion)*
- [x] 41-14-PLAN.md — object kinds, SliceRefs, put_kind; typed SFM1 and prolly nodes

**Wave 14** *(blocked on Wave 13 completion)*
- [x] 41-15-PLAN.md — root record and commit as single objects; paged manifest lists

**Wave 15** *(blocked on Wave 14 completion)*
- [x] 41-16-PLAN.md — FORMAT in the create-once tag sys/format with hash and chunk profile; the store hasher from its id; sys/rehash-done

**Wave 16** *(blocked on Wave 15 completion)*
- [x] 41-17-PLAN.md — head part 1: K_HEAD head on the branch of this host, write log on the BranchLog journal (PR branch shared with 41-29)

**Wave 17** *(blocked on Wave 16 completion)*
- [x] 41-29-PLAN.md — head part 2: segments deleted, crash matrix on the journal, offline writers incl. rehash, scripts (one PR for 41-17 and 41-29)

**Wave 18** *(blocked on Wave 17 completion)*
- [x] 41-18-PLAN.md — mount lease lifecycle: renew, lost lease, busy and wait messages, --force-takeover

**Wave 19** *(blocked on Wave 18 completion)*
- [x] 41-19-PLAN.md — refs on engine names: core ref CLI, refusals, expiry sweep (PR branch shared with 41-34 and 41-20)

**Wave 20** *(blocked on Wave 19 completion)*
- [x] 41-34-PLAN.md — rehash copies branches, tags and pins as engine names; sys/rehash-done last (same PR branch)

**Wave 21** *(blocked on Wave 20 completion)*
- [x] 41-20-PLAN.md — mounts of tags, pins and temp branches; crash actor and smoke on the new refs (one PR for 41-19, 41-34 and 41-20)

**Wave 22** *(blocked on Wave 21 completion)*
- [x] 41-35-PLAN.md — lease liveness proof (#313): a dead writer of the same kernel and journal lock, or of a restarted machine, is taken over at once; keyed digests only, no raw ids in the store

**Wave 23** *(blocked on Wave 22 completion)*
- [x] 41-21-PLAN.md — GC on the engine collector (also SHA-256 and 16 MiB chunks): slicefs gc and the mount thread; strict ledger

**Wave 24** *(blocked on Wave 23 completion)*
- [x] 41-22-PLAN.md — scrub, stats and statfs on the engine; old metadata mark deleted

**Wave 25** *(blocked on Wave 24 completion)*
- [x] 41-23-PLAN.md — the branch lease is the only writer fence: mount.lock and the writer flock deleted

**Wave 26** *(blocked on Wave 25 completion)*
- [x] 41-24-PLAN.md — read-only mounts follow another branch; open handles keep their commit

**Wave 27** *(blocked on Wave 26 completion)*
- [x] 41-25-PLAN.md — S3 stores behind the s3 feature; emulator tests and bounded memory on S3

**Wave 28** *(blocked on Wave 27 completion)*
- [x] 41-26-PLAN.md — two-machine Docker test on VersityGW and RustFS (Boost, kill-and-remount, follow)

**Wave 29** *(blocked on Wave 28 completion)*
- [x] 41-27-PLAN.md — owner limits on the real mount (peak RSS also with 16 MiB chunks, open of a 10 GB store); a failed limit requires a local index cache plan

**Wave 30** *(blocked on Wave 29 completion)*
- [x] 41-36-PLAN.md — user and design docs for refs on the engine store (roots.md, refs design page, refs overview), each page through the af:plain skill; every fact checked against code

### Phase 42: Reference S3 backend

**Goal**: SliceFS has a reference S3 backend on the AWS SDK for Rust that passes the same conformance suite as the local backend, loses no object in GC, and stays out of the default daemon build
**Depends on**: Phase 41
**Requirements**: S3-01, S3-02, S3-03, S3-04
**Success Criteria** (what must be TRUE):
  1. The backend implements the chosen traits on `aws-sdk-s3` in an optional crate behind a cargo feature; the dependency tree of the default daemon build has no tokio, TLS or S3 crate
  2. The conformance suite passes against the S3 emulator in Docker, on `main` in CI and by hand
  3. An upload larger than the memory bound is sent in parts with bounded memory (the Phase 41 bounded-memory test also passes on S3); create-if-absent and compare-and-swap use conditional writes and give exactly one winner in a race; uploads that were never completed are left to a lifecycle rule of the bucket (S3-03, owner decision 2026-12-03)
  4. GC on S3 uses the engine collector protocol: it condemns packs, waits for each writer lease, waits `grace`, then deletes; a test parks a writer between a dedup hit and the root publish, runs the GC, and finds no object lost (owner decision, 2026-12-07)

**Plans**: 2/2 plans complete (verify first: `42-GAPS.md`)

Plans:
**Wave 1**
- [x] 42-01-PLAN.md — a parked writer loses no object to the engine collector on both S3 servers (S3-04)

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 42-02-PLAN.md — S3 runs of the current code (CI and by hand), 42-VERIFICATION.md, owner question on S3-04, the run on main

### Phase 42.1: Composition root: DI/IoC wiring in main (INSERTED)

**Goal:** SliceFS can be configured and run from code, as a library or framework, and from the CLI. The CLI is one thin user of the library API. `main` (or a library user) is the only place that builds the services of SliceFS. Each command gets its services as arguments, not from global state. A test can give a command a virtual clock, `MemIo` or an emulator, and short `Tuning`, without env variables or side doors.
**Requirements**: DI-01, DI-02, DI-03, DI-04, DI-05, DI-06, DI-07
**Depends on:** Phase 42
**Owner decisions (2026-12-07):** SliceFS must be usable as a library/framework, configured in code; follow the SOLID principles; plain constructor injection, no DI framework crate; a TOML config file (`--config <file>`) in addition to flags and env, and a flag overrides the file, and env overrides only the file; ADR 0002 before code; sliced PRs, each with PR CI and the crash gate (leases and GC are in the wiring).
**Success criteria:**
1. ADR `docs/design/adr/0002-composition-root.md` names the `Config`, `App` and factory types, the TOML keys and the precedence (flag > env > file > default).
2. One `Config` struct (data only, no IO) is built once in `main` from clap, env and the TOML file. `slicefs --config f.toml mount ...` works, and a flag overrides the same key of the file. A bad key or bad value in the file is an error that names the key.
3. One `App` owns the shared services: `HostIds`, `LeaseHome`, the S3 client cache, the clock, the hasher registry and `Tuning`. Exactly one function builds an engine `Store`; the open variants of `content.rs` call it or are deleted. A grep finds `lease_home =` only in that function.
4. `host::select`, `store_spec::select`, the global `HANDLES` (`store_spec.rs`) and `KNOWN` (`header.rs`) are deleted; `mount::run_mount` takes a typed options struct, not about 28 arguments.
5. Library API: a public crate (not `slicefs-cli`) exports `Config` with a typed builder (`Config::builder()...build()`) and `App::new(config)` / `App::builder()` that take a user-supplied service in place of a default one (at least the clock, the store backend and `Tuning`; the services are traits or enums, not concrete globals). A doc example and an integration test (in `examples/` or `tests/`) mount or open a store and do one commit with only library calls: no clap, no env, no TOML. The CLI builds its `Config` from flags, env and TOML and then calls the same API.
6. SOLID, checked in the ADR and in review of each PR:
   - S: each type has one reason to change: `Config` holds data and does no IO; parsing (clap, env, TOML) is in the CLI adapter; `App` wires and owns services; the factory builds stores.
   - O: a new backend, clock or hasher is added by a new implementation of a trait, with no edit of `App` or of the commands.
   - L: each implementation of a service trait passes the same contract tests (the conformance suite for store backends; a shared test set for clocks and IO).
   - I: commands and library users depend on small traits (for example a clock, a lease home, a store opener), not on all of `App`.
   - D: commands, the mount and the collector depend on those traits; only the composition root (`main` or the library user) names concrete types.
7. Tests: unit tests for TOML parsing and precedence; at least one lease or GC test moves from `lease::Times::apply`/env to an `App` with a virtual clock. `cargo test --workspace`, clippy `-D warnings`, PR CI and a crash run (both modes, 50 rounds) pass on each PR that changes the wiring. No file format changes.
**Plans:** 10/10 plans complete (design: `docs/design/adr/0002-composition-root.md`; verified: `42.1-VERIFICATION.md` passed after gap-closure plan 42.1-10)

Plans:
**Wave 1**
- [x] 42.1-01-PLAN.md — tracer: crate `slicefs` (Config + builder, App + builder, Location, Backend, OpenMode, the one store factory), `stats` on `&App`, library commit test

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 42.1-02-PLAN.md — every open of `content.rs` through the factory (`open.rs`); `lease_home =` in one place
- [x] 42.1-03-PLAN.md — CLI adapter: `--config FILE`, `SLICEFS_*` variables, precedence flag > env > file > default; dispatch to `src/cmd/`

**Wave 3** *(blocked on Wave 2 completion; 42.1-04 also on the merge of PR #363)*
- [x] 42.1-04-PLAN.md — `gc`, `seed`, `rehash`, `scrub` and the collector on `&App`; a GC test with a virtual clock
- [x] 42.1-05-PLAN.md — `root` and `pin` on `&App`, typed library functions (no clap types in the library)
- [x] 42.1-06-PLAN.md — `run_mount(app, &MountOptions)`; the mount path on `&App`; no `SLICEFS_TEST_PANIC_CREATE`

**Wave 4** *(blocked on Wave 3 completion)*
- [x] 42.1-07-PLAN.md — delete `host::select`, `store_spec::select`, `selected_*`, `HANDLES`, `KNOWN`; header on the opener

**Wave 5** *(blocked on Wave 4 completion)*
- [x] 42.1-08-PLAN.md — delete the bridge `compose::current()` and the `LeaseSetup` side doors; tests build an `App`

**Wave 6** *(blocked on Wave 5 completion; no open PR may change `crates/slicefs-cli/src`)*
- [x] 42.1-09-PLAN.md — move the library modules into `slicefs`; thin CLI; framework example; design page

**Wave 7** *(gap closure of DI-06 from `42.1-VERIFICATION.md`)*
- [x] 42.1-10-PLAN.md — the mount takes `MountServices` (the three traits), not `&App`; a test runs a mount on a double

### Phase 43: Cleanup, docs and close-out

**Goal**: The old seam is gone, no `std::fs` storage call is left outside the local backend, local scratch and tests, and the docs describe the traits, the backends and the NVMe 2.0 path as built
**Depends on**: Phase 41, Phase 42
**Requirements**: QUAL-01, QUAL-03, QUAL-04, QUAL-05
**Dropped**: QUAL-02 (owner decision, 2026-12-08). The Phase 37 baseline could not be measured on a quiet machine, so the no-slowdown bench check is removed. The baseline is not run again. Speed checks can come back in a later milestone.
**Success Criteria** (what must be TRUE):
  1. On every PR of Phases 37-43, `cargo test --workspace` passes, clippy is clean and workspace line coverage is at or above 95.00% (QUAL-01 and QUAL-03 are checked per PR, not only here); the CI of the closing PR is green on all three
  2. The dead `BlockStore` and `DedupIndex` traits and the `cas-local` crate are deleted and the workspace builds without them; a grep finds no `std::fs` storage call outside the local backend, local scratch and tests
  3. `docs/design/storage-backends.md` describes the traits, the backends and the NVMe 2.0 path; `store-format.md`, `write-log.md` and `chunk-store.md` match the code, each fact checked against it

**Plans**: 9/9 plans complete (43-VERIFICATION.md passed)

Plans:
**Wave 1**
- [x] 43-01-PLAN.md — follow-ups: coverage variables in test children (#376), toolchain 1.85 in the test image (#380), docs-check usage, af:plain tables of 42.1-09/10

**Wave 2** *(blocked on Wave 1 completion)*
- [x] 43-02-PLAN.md — delete `cas-local` and the dead traits of `slicefs-traits`; coverage measured before the merge

**Wave 3** *(blocked on 43-02)*
- [x] 43-03-PLAN.md — `scripts/storage-inventory.sh` for the current tree: classes per hit, default mode, `--gate`, `--self-test`, CI step
- [x] 43-04-PLAN.md — delete the probes of the pre-v2 format; the free space of a directory store in `backend/dir.rs` (crash gate)

**Wave 4** *(blocked on 43-03 and 43-04)*
- [x] 43-05-PLAN.md — the store-directory steps of header, content, seed and rehash in `backend/dir.rs`; `has_data` on the engine; the inventory gate in CI (crash gate)

**Wave 5** *(blocked on 43-05)*
- [x] 43-06-PLAN.md — `write-log.md` matches the code
- [x] 43-07-PLAN.md — `chunk-store.md` matches the code

**Wave 6** *(blocked on 43-06)*
- [x] 43-08-PLAN.md — `store-format.md` matches the code; heading names in `limits.md` and `metadata-maps.md`

**Wave 7** *(blocked on 43-07 and 43-08)*
- [x] 43-09-PLAN.md — `storage-backends.md` with the NVMe 2.0 path; ADR 0001 status; close-out gates on the closing PR

## Progress

| Milestone | Phases | Plans | Status | Shipped |
|-----------|--------|-------|--------|---------|
| v1.0 Foundation | 1-7 | 24 | Complete | 2026-03-29 |
| v2.0 Streaming Writes & Hardening | 7.1-12 | 13 | Complete | 2026-11-17 |
| v2.1 Store Index & Measurements | 13-17 | 27 | Complete | 2026-11-20 |
| v2.2 Concurrency & Store Evolution | 18-24 | 69 | Complete | 2026-11-26 |
| v2.3 Prolly Metadata & Robustness | 25-30 | 34 | Complete (archived, not tagged) | 2026-11-29 |
| v2.4 Commits and refs | 31-36 | 47 | Complete (archived, not tagged) | 2026-12-02 |
| v2.5 Storage backends | 37-43 | 0 | In progress | - |

**Execution order:** Phases run in numeric order: 37 → 38 → 39 → 40 → 41 → 42 → 43. Phase 39 builds its three prototypes in parallel.

| Phase | Plans Complete | Status | Completed |
|-------|----------------|--------|-----------|
| 37. Baseline and pre-registration | 8/10 | Closed, done in part (v2.5 audit) | 2026-12-09 |
| 38. Lab, mocks and conformance suite | 5/5 | Complete (v2.5 audit) | 2026-12-09 |
| 39. Three prototypes | - | Closed, superseded by ADR 0001 (v2.5 audit) | 2026-12-09 |
| 40. Bench, score and ADR | - | Closed, ADR 0001 (v2.5 audit) | 2026-12-09 |
| 41. Mount SliceFS on the new store | 35/35 | Complete    | 2026-12-07 |
| 42. Reference S3 backend | 2/2 | Complete    | 2026-12-07 |
| 42.1. Composition root: DI/IoC wiring in main | 10/10 | Complete    | 2026-12-08 |
| 43. Cleanup, docs and close-out | 9/9 | Complete    | 2026-12-09 |
