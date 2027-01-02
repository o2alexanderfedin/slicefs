# DedupFS

## What This Is

A general-purpose deduplicating filesystem built in Rust that uses content-addressable storage (CAS) with block-level deduplication to dramatically reduce storage consumption. It presents a full POSIX-compliant filesystem interface via FUSE (FUSE-T on macOS, libfuse on Linux; Windows deferred) and is designed with pluggable abstractions at every layer to support future distributed and decentralized topologies. Since v2.5 it keeps its data through one storage engine with a local directory backend and an optional S3 backend. Since v2.6 it has published releases with binaries, a Homebrew formula, `.deb` and `.rpm` packages and a Docker image. Since v2.7 store format 11 is frozen: each later release reads it.

## Core Value

High-ratio data deduplication that works transparently as a real, daily-driver filesystem — not a backup tool or archive format, but a mountable POSIX filesystem you can use for actual work.

## Current State

**Done:** v2.10 Writes do not fail under load (completed 2027-01-02; in `develop`, no release and no tag yet). Earlier: v2.9 (2026-12-23, release `v2.8.0` published 2026-12-23 from `main`), v2.8 (2026-12-22, released as `v2.8.0` through v2.9), v2.7 (2026-12-17, release `v2.7.0`), v2.6 (2026-12-15, releases `v2.6.0` and `v2.6.1`), v2.5 (archived 2026-12-09, not tagged), v2.4 (archived 2026-12-02, not tagged), v2.3 (archived 2026-11-29, not tagged), v2.2 (2026-11-26, release `v2.3.0`), v2.1 (2026-11-20, release `v2.2.0`), v2.0 (2026-11-17, tag `milestone-v2.0`). Public releases: v2.0.0, v2.0.1, v2.1.0, v2.2.0, v2.3.0, v2.6.0, v2.6.1, v2.7.0, v2.8.0. Release tags come only from `release.yml` on `main`.

- Store format 11 (v2.6.0) is frozen: each later release reads store format 11 and later, or converts it (#156). A fixture store made by `v2.6.0` is read in CI on each PR; a build that cannot read it fails CI.
- `seed` always makes a tag with a required `--name`; a repeat with the same name and tree changes nothing; `seed` into a path with no store is refused (`slicefs store create` makes a store).
- Reads: one batched plan for each FUSE READ (at most 2 preads per pack), a `Buffers` pool injected through `App` (the `pools` key), the hash check in place, an iovec reply and a decoded-chunk slot for big chunks. A cold read costs about 73 syscalls and 2.3-3.8 ms of daemon CPU per MiB on Linux (target about 1 ms, not met; #657).
- Storage engine of design C (ADR 0001) with the local backend `SharedDir` and the optional S3 backend. On a remote store, small files go into packs of about 8 MiB, and each seed, tag and explicit snapshot has one metadata object with a location table (#281). A fixed-commit read-only mount reads its metadata with one GET. A `.tar` view of a snapshot gives the same bytes each time.
- The mount lock is the branch writer lease. A read-only mount of an `ro_compat` store writes a hold lease. A fork or an adopt never loses a pack to the collector (#325).
- The GC policy is a `Collector` service of `App` (default and `NoCollector`). The chunk index RAM does not grow with the object count.
- `slicefs` and `storage-engine` read time and wait only through the injected `Clock`. An in-process crash suite (two `App` hosts, seeded rounds) runs in `ci.yml` on each PR. No test waits a fixed real time; the CI gate `scripts/time-inventory.sh --gate` fails on each fixed wait in a test of the crates that it reads (chunk-store is out of its scope).
- `release.yml`: macOS universal binary, musl and glibc Linux binaries (glibc is the recommended Linux build), version, `cargo audit` and smoke gates, safety reports, SBOM, provenance attestations, draft-then-publish. Distribution: Homebrew formula in this repository, `.deb`, `.rpm`, Docker image. The macOS binary is unsigned (#191 deferred to 2027-11-18).
- Composition root (ADR 0002): one `Config`, one `App`, one store factory; a public library crate `slicefs`.
- macOS: FUSE-T 1.2+ with FSKit only. Linux: libfuse. Coverage floor 95.00% in CI.
- Branch open (v2.8): an optional store index (`sindex/`, built by GC) makes `mount --branch` a fixed number of requests at any pack count; `root create` is bounded. Stores without the index use the full read; v2.6.0 and v2.7.0 read an indexed store.
- Several mounts (v2.8): one store process per store hosts every mount of that store on one machine (`Op::Mount` join through `ctl/`, schema 1), with a gate, a write log and a lock for each root. GC runs while several roots are mounted (one collector per store process). Each root replays its own log after a crash. `unmount <mountpoint>` stops one mount; a signal unmounts all. `root list` has a `MOUNT` column (JSON schema 2). For `s3://` stores `ctl/` is in the run folder (`run_dir`, `SLICEFS_RUN_DIR`).
- User kit (v2.8): `slicefs report` (no paths) and GitHub issue forms; a user guide under `docs/user` checked against `--help` in CI.
- Operator fixes (v2.9, in `v2.8.0`): `slicefs gc` exits with code 3 when its store-index step fails. At the first stop signal each unmount has a time limit (`mount.unmount_limit`, default 5 s); a late mount gets one line, the other mounts end with a final commit (#608 fixed). Since v2.10 (Phase 73.1), the limit also bounds the slot wait of the final commit: it ends when no upload finishes for `mount.unmount_limit`. The limit does not bound the join of the upload threads at the close or the 120 s S3 call limit; an `s3://` store can need a longer stop timeout (#760).
- Snapshot page cache (v2.9, in `develop`, not in `v2.8.0`): `SnapFile` pages are dropped least recently used first (#573).
- Writes under load (v2.10, in `develop`, not released): a write, a release, a write-log replay and a commit wait while the store makes progress. A wait ends with an error only after `mount.stall_limit` (default 60 s) with no store progress, or at a stop. A write step falls back to a locked step after dropped tries (`write.step_fallback`). A busy give-up of `mount`, `root commit` and `gc` exits 75 (`EX_TEMPFAIL`). After the first stop signal, background slot waits end at once, and the final commit ends when no upload finishes for `mount.unmount_limit`. Issues #170, #422, #655 and #734 are closed.
- Programs built on SliceFS: slicecache (a peer-to-peer build cache) and an undisclosed build delivery system.

## Next Milestone Goals

Not defined yet (`/gsd-new-milestone`). Open follow-ups after v2.10 and v2.9:

- v2.10 follow-ups: #919 (no end-to-end test from a busy replay at mount start to exit 75), #900 (tracked limit of the locked step), test quality #914, #915, load flakes #842, #843, #864, #897, #899, #901, #902, #903.
- v2.10 owner notes (Phase 73.1 design limits): a program that calls `mount::start` directly gets no unmount-limit bound (a fix needs a new public name); with `no-wal` the worst case is about (N + 2) x the bound; the 5 s default needs about 6.4 MiB/s of uploads; the collector can delay the process exit; `mount.unmount_limit` does not bound the join of the upload threads at the close or the 120 s S3 call limit; a write that meets full slots at or after the stop gets EIO at once (D-06).
- v2.10 records: 6 of 8 phases have no validated Nyquist report; three SUMMARY files (67-01, 73-04, 73-05) have frontmatter that is not valid YAML.
- v2.9 follow-ups: #779 part 2 (parallel crash-test rounds; part 1 merged in #780), #760 (measure the final commit at a stop on an S3 store, document a stop timeout), #768 (GC on an S3 store sends one request at a time), #771 (check source files for home-folder paths before the release run), #778 and #776 (cut the work and set a time budget of the coverage job; the 15-minute limit is an owner exception), flake #764.
- v2.9 tech debt (audit): on macOS the unmount worker still checks the mount table by `getfsstat` only (use the fsid rule there too); the slab LRU of `snap_file.rs` is a near copy of `index::Pages`; the docs edits of Phase 66 did not go through af:plain.
- Owner decisions still open: #685 (spike: weak index with a strong CLOCK tail), #110 (chunk index layout, examine again).
- Performance backlog: #657 (readahead for cold reads, the rest of READ-01), #654 (write path W0, owner approved 2026-12-15), #688 (one code path for the pools), #713 (S3 read ahead in pack windows), #717 (merge neighbor chunk reads into one range GET).
- Release and CI speed: #697, #698, #699, #700.
- v2.8 follow-ups: #751 (how-to page for several mounts), #745 (`s3://` journal folder lacks the endpoint), flakes #744, #748, #749 (build cache in Docker), #738; review IN-02 (two collectors for a short time).
- Open flakes #683, #659, #665 (owner rule: a flake gets a fix or an issue the same day).
- Carried: #634 and #635 (compression), #624, #625, #626 (operator CLI), bug #607.
- The LRU snapshot page cache (#573) ships in the next release.
- Tag ruleset 29175082 is disabled by owner decision. It stays off until the owner enables it.

<details>
<summary>Earlier milestone goals (archived)</summary>

**v2.10:** Under heavy load or a busy store, a write, a release, a write-log replay and a commit wait while the store makes progress, or succeed (#170, #422, #655, #734). Phases 67 to 73 and the inserted 73.1. Completed 2027-01-02; 23/23 requirements, audit tech_debt accepted at the close.

**v2.9:** Fix two operator faults (`slicefs gc` exit code, a time limit for each unmount at the first signal), then publish the v2.8 work as release `v2.8.0`; LRU snapshot page cache (#573) added after the release. Completed 2026-12-23; 12/12 requirements (REL-04 with a caveat), audit tech_debt accepted by the owner.

**v2.8:** Branch open that does not grow with the pack count (#709), several mounts of one store (#92), `slicefs report` and issue forms (#160), the user guide (#164), chunk-index layout measurement (#110). Completed 2026-12-22; 24/24 requirements, BOPEN-05 partly met (accepted). Released as `v2.8.0` on 2026-12-23.

**v2.7:** Lock in store format 11 so later releases can always read it, finish the `seed` / `store create` CLI change, cut the daemon CPU of a cold read to about 1 ms per MiB, and move the last real waits to virtual time. Shipped as `v2.7.0`; the 1 ms/MiB target and the syscall target of READ-01 are not met (accepted; #657).

**v2.6:** Fix every open correctness issue and the test-quality issues, move the GC policy into the composition root, add the remote object-store layout (#281), and publish a real release from `main` at the end. Shipped as `v2.6.0` and `v2.6.1`; VT-02 and VT-03 deferred.

**After v2.5 (2026-12-09):** future requirements from v2.5 that are not in v2.6: the NVMe 2.0 backend with a check of the NVMe facts (DEC-02), a remote write log, an S3 read cache, several mounts of one store (#92), GC by more than one process on S3, runs against real S3 services in CI. Carried forward: the control channel (#87), refcount removal (#165), the store migration script (#155), the v2.2 audit warnings G1-G3, the Phase 19-21.2 deferred items, the #170 check on a slow Linux disk, #141, #110, #121, #152.

**v2.2:** Handle FUSE requests on more than one thread with fine-grained locks, add `slicefs rehash`, and measure two store-format options (prolly trees, larger FastCDC profiles) before any default changes.

**v2.1:** Record the missing measurements, close the finished issues, and replace the in-memory chunk index with an on-disk index that does not need much RAM per object.

**v2.0:** Remove the file size limitation by streaming writes through data-id's incremental push API, remove write-path compression (dedup on raw content), and fix known v1.0 bugs.


**v2.4:** Several writable roots per store with git-like commits and refs (#86, #88-#91): registry, four ref kinds, root and pin commands offline and live, `mount --root`, GC from every ref. Not in it: #87, #92.

**v2.5:** Choose one storage abstraction from 3 prototypes (local FS, S3, in-memory fault mock), move SliceFS onto it, add a reference S3 backend and a composition root. The owner chose design C with no scored comparison (ADR 0001).

**v2.3:** Move the metadata maps to prolly trees (store format 8), add random crash tests and a soak, a scrub that names the damaged files, and a user limits page. The migration path (#155) was deferred by the owner.

</details>

## Requirements

### Validated (v1.0)

- ✓ Block-level CAS-based deduplication with pluggable hash functions — v1.0
- ✓ Pluggable chunking/block-splitting strategy — v1.0
- ✓ Pluggable storage backend for CAS blocks — v1.0
- ✓ Full POSIX filesystem semantics — v1.0
- ✓ FUSE frontend via fuser (FUSE-T on macOS, libfuse on Linux) — v1.0
- ✓ macOS + Linux support — v1.0
- ✓ Crash safety (WAL, GC, refcounts) — v1.0
- ✓ Block compression (Zstd/LZ4/None, pluggable) — v1.0
- ✓ Point-in-time snapshots (create/list/switch) — v1.0
- ✓ CLI completeness (mount/unmount/seed/gc/snapshot/stats/scrub/--json) — v1.0
- ✓ CI pipeline (Linux: cargo test + pjdfstest; no macOS job) — v1.0

### Validated (v2.0)

- ✓ Streaming writes, no file size = RAM limit for sequential writes — v2.0
- ✓ Dedup on raw content (compression is per stored object, after dedup) — v2.0
- ✓ Realistic statfs reporting — v2.0
- ✓ O(1) snapshot lookup by version and by name — v2.0
- ✓ Clean shutdown on SIGTERM/SIGINT/SIGHUP (final commit) — v2.0
- ✓ Refcount overflow — superseded: GC is reachability (mark-and-sweep) since v2.0; the in-memory reference-count table is still kept (read only by `stats` and `scrub`), its removal is #165

### Validated (v2.1)

- ✓ Write log close-out: every #20 acceptance item maps to a test or a follow-up issue — v2.1
- ✓ Bounded memory for random writes; a commit re-logs only changed bytes (#98, #93) — v2.1
- ✓ Pack-file measurements (#8) — v2.1
- ✓ Chunk index benchmark (#66) — v2.1
- ✓ On-disk chunk index (#85) — v2.1 (106-196 B -> 2.2-3.3 B of RAM per object)

### Validated (v2.2)

- ✓ Spikes S1-S7 and an in-process stress harness (#127) — v2.2
- ✓ Fine-grained locks, no global lock on the hot path, read while write (#21) — v2.2
- ✓ Dirty budget with a background flusher, safe with N writers — v2.2
- ✓ Worker pool with more than one worker thread, drain before `destroy()`, abort on panic (#22) — v2.2
- ✓ Store header with format number and feature flags, format policy doc (#154) — v2.2
- ✓ Thread-safety gates (clippy, Miri, TSan, loom, Kani, deadlock stress, coverage) and the two Phase 19 races fixed — v2.2
- ✓ Per-store FastCDC profile and a profile benchmark (#67) — v2.2 (default stays 4/8/32 KiB)
- ✓ SHA-256 write hash and offline, crash-safe `slicefs rehash` (#62) — v2.2
- ✓ Prolly-tree evaluation with a written decision (#19) — v2.2 (decision: later)
- ✓ Prolly-tree metadata maps, store format 8 (#215) — v2.3
- ✓ Random crash tests and a 2-hour soak of a live mount (#157) — v2.3 (nightly run needs `crash.yml` on `main`)
- ✓ Scrub names the damaged files and snapshots, bounded memory (#159, #210) — v2.3
- ✓ User page for status, crash guarantees and limits (#158) — v2.3
- ✓ Snapshot delete; `.idx` reads and GC with no per-pack lists (#90 part, #207) — v2.3

### Validated (v2.4)

- ✓ Immutable content-addressed commit objects with weak parents; store format 9 with a node ID (#86) — v2.4
- ✓ Ref registry outside the tree: UUIDv7 IDs, names and properties, four kinds; snapshots replaced by tags (#86) — v2.4
- ✓ `root create`, `list`, `set`, `unset`, `clone`, `delete`, `log` and `pin add`, `list`, `rm`, with expiry (#88, #89, #90) — v2.4
- ✓ `root commit` with `--snapshot` (#91) — v2.4
- ✓ `mount --root`, `mount --commit --temp`, a write-log owner and a lock per root — v2.4
- ✓ GC from every ref kind, correct while refs change; registry measured at 10,000 refs — v2.4
- ✓ Live root and pin commands on a mounted store through the `ctl/` spool — v2.4
- ✓ Rehash and scrub over refs; crash tests with a ref actor; registry design doc — v2.4

### Validated (v2.5)

- ✓ Storage abstraction chosen: design C, the batch object engine (ADR 0001) — v2.5 (owner decision after 3 prototypes; the scored comparison was not computed)
- ✓ SliceFS runs on the engine with the local backend `SharedDir`; store format 10; the mount lock is the branch writer lease; all tests green, coverage at or above 95% — v2.5 (the bench check against a baseline was dropped by the owner)
- ✓ Reference S3 backend in an optional crate, conformance suite on two S3 emulators — v2.5
- ✓ Composition root: `Config`, `App`, one store factory, public `slicefs` library crate — v2.5
- ✓ Dead v1 storage code deleted; no `std::fs` storage call outside the local backend; design docs match the code — v2.5

### Validated (v2.6)

- ✓ No known data-loss race in fork and adopt; hold lease on a read-only `ro_compat` mount; worker pool bounds (#325, #356, #174) — v2.6 (CORR-03 by owner override)
- ✓ Injected `Clock` in `slicefs` and `storage-engine` with a manual test clock (VT-01) — v2.6
- ✓ In-process crash suite in `ci.yml` on each PR; stable timing tests (#388, #332) — v2.6 (VT-06 by owner override)
- ✓ GC policy as an `App` service; index RAM that does not grow with the object count; sharding note (#389, #227, #230) — v2.6 (ARCH-02 by owner override)
- ✓ Remote object-store layout: packs, snapshot metadata objects, seed into a store that exists, fixed-commit mount, names, tar view (#281) — v2.6 (OBJ-01, OBJ-05 by owner override)
- ✓ Release pipeline and distribution: binaries, gates, reports, SBOM, provenance, Homebrew, `.deb`, `.rpm`, Docker; real releases `v2.6.0` and `v2.6.1` from `main` (#178) — v2.6
- ✓ Stale docs lines fixed (#398) — v2.6

### Validated (v2.7)

- ✓ Store format 11 frozen: a fixture store of `v2.6.0` is read in CI on each PR; a Stability section and the README promise (#156) — v2.7
- ✓ `seed` always makes a tag with a required `--name`, a repeat is idempotent, `seed` without a store is refused (#623, #622) — v2.7
- ✓ One batched plan for each FUSE READ, a `Buffers` pool through `App`, the check in place, an iovec reply, a decoded-chunk slot, cold-read rows measured again (#648) — v2.7 (READ-01 partly met: the syscall target is missed, accepted by the owner; rest in #657)
- ✓ `storage-s3` tests on paused tokio time; the #390 tests on the manual clock or on events; a CI gate for fixed waits in tests (#632, #451, #466) — v2.7

### Validated (v2.8)

- ✓ Branch open does not grow with the pack count: optional store index, lazy pack tables, upload slots for large chunks (#709) — v2.8 (BOPEN-05 partly met, accepted by the owner)
- ✓ `slicefs report` with no paths and GitHub issue forms (#160) — v2.8
- ✓ User guide under `docs/user`, commands checked against `--help` (#164) — v2.8
- ✓ Several mounts of one store at the same time: one store process, GC over all roots, replay per root, per-mount unmount, `root list` MOUNT column (#92) — v2.8
- ✓ Chunk-index layout options measured; the #110 decision stays with the owner — v2.8

### Validated (v2.9)

- ✓ `slicefs gc` exits with code 3 when its store-index step fails; the background collector tries again in the next round (#755) — v2.9
- ✓ A time limit for each unmount at the first stop signal, `mount.unmount_limit` from the config, one line for each late mount, the second signal ends the process at once (#759, #608) — v2.9
- ✓ Release `v2.8.0` from `main` through `release.yml`, Homebrew formula and README after it, slicecache told (REL-04 with a caveat: no reply) — v2.9
- ✓ LRU page cache for snapshot files: the dictionary page stays in the cache (#784, #573) — v2.9 (in `develop`, next release)

### Validated (v2.10)

- ✓ Each source of EIO or `Busy` on the write path counts itself; `slicefs stats` shows the counts (EVID-01..04) — v2.10
- ✓ One stall rule: a wait ends with an error only after `mount.stall_limit` with no store progress, or at a stop; after a stop, slot waits end at once or at `mount.unmount_limit` (STALL-01..04) — v2.10
- ✓ Step wait, request deadline, commit gate and parked-queue space wait while the store makes progress (WAIT-01..03, #655, #422) — v2.10
- ✓ The engine slot wait follows the stall rule; a put of a pack of many objects does not fail after 10 s (ENG-01..03, #734) — v2.10
- ✓ Release, write-log replay and commit wait and try again on a busy store, with no data loss; a busy give-up exits 75 (REL-01..03, #422) — v2.10
- ✓ A write step falls back to a locked step after dropped tries (`write.step_fallback`) (STEP-01..03, #655) — v2.10
- ✓ S7 and a slow disk give no EIO; `docs/user/limits.md` tells what a wait is and how to leave a stuck store (DOC-01..03, #170) — v2.10

### Active

- [ ] Cold reads: about 24-32 syscalls and about 1 ms of daemon CPU per MiB (#657) — rest of READ-01
- [ ] Write path W0: fewer copies per byte written (#654)
- [ ] Migration path between store formats (#155) — deferred until users need it

### Out of Scope

- Distributed/decentralized topology — deferred to future milestone
- Specific chunking algorithm selection — owner will provide existing technology
- Network protocol design — depends on distributed topology decisions
- GUI or management UI — CLI-first
- Windows support — winfsp-rs GPL-3 license issue, deferred
- NVMe 2.0 KV / computational-storage backend code and its simulator — postponed by the owner (2026-12-02); the simulators (NVMeVirt, FEMU) need a kernel module or a VM, which OrbStack Docker cannot host. The v2.5 design still models its semantics.
- Segment-level compression (Option C) — not needed: zstd per stored object covers it

## Context

- The owner has an existing technology repository with chunking/block-splitting work that will be integrated later
- FUSE-T is the macOS FUSE implementation (kext-free, uses NFS under the hood)
- The `fuser` Rust crate provides cross-platform FUSE bindings
- Rust workspace with a vendored, patched fuser; CI runs Linux tests in Docker (with pjdfstest, 4 workers) and macOS tests with FSKit mounts
- About 238,000 lines of Rust in `crates/` after v2.10 (v2.10 changed 153 files in `crates/`: about 41,800 lines added, 1,900 removed). About 198,000 lines after v2.9 (v2.9 changed 32 files in `crates/`: about 2,200 lines added, 230 removed). About 171,000 lines after v2.7 (v2.7 changed 165 files in `crates/`: about 15,300 lines added, 2,600 removed). About 159,000 lines after v2.6 (v2.6 changed 258 files in `crates/`: about 42,800 lines added, 6,100 removed). About 122,000 lines after v2.5 (v2.5 changed 308 files in `crates/`: about 54,900 lines added, 49,700 removed; the excluded lab `labs/storage-lab/` has about 59,000 lines more). About 117,000 lines after v2.4 (v2.3 and v2.4 together changed 116 files in `crates/`: about 27,000 lines added, 3,800 removed). About 82,000 lines after v2.2
- The architecture should anticipate distributed use but not build for it yet — clean interfaces at storage and metadata boundaries are the preparation

## Constraints

- **Language**: Rust — for memory safety, performance, and fuser crate compatibility
- **FUSE frontend**: FUSE-T + fuser — non-negotiable starting point
- **Abstraction**: All core components (hash, chunking, block storage, metadata storage) must be pluggable via traits
- **Quality**: Must be reliable enough for daily use with real data — not a prototype

## Key Decisions

| Decision | Rationale | Outcome |
|----------|-----------|---------|
| Rust as implementation language | Memory safety, perf, fuser crate ecosystem | ✓ Good |
| FUSE-T + fuser for filesystem frontend | Cross-platform FUSE support, kext-free on macOS | ✓ Good, with a vendored patched fuser; FSKit is the only macOS backend |
| Pluggable hash functions | Future flexibility, no premature lock-in | ✓ Good; SHA-256 is a second production hash and `rehash` converts a store (v2.2) |
| Pluggable storage backend | Enables future distributed backends without core changes | ✓ Good; v2.5: one engine over a local directory or S3 (ADR 0001) |
| Block-level CAS deduplication | Proven approach, works across file types and workloads | ✓ Good; content-defined chunks (FastCDC) with full BLAKE3-256 IDs |
| Defer distributed/decentralized to future milestone | Focus on solid local foundation first | — Pending |
| Custom sorted-run chunk index, not fjall (v2.1) | 1.37 vs 2.12 B/object, 9 ms vs 0.65 s open at 10M; fjall refuses a second-process open | ✓ Good |
| Never hold a whole file in RAM (v2.1) | 1 GiB files must not cost 1 GiB of daemon memory | ✓ Good (VmHWM 165 MiB for a 4 GiB file) |
| FastCDC stays 4/8/32 KiB (v2.1) | Size-class ideas parked until measured | ✓ Kept in v2.2; the profile is now per store; the benchmark recommends 8/32/128 KiB for a later default |
| macOS worker default may be more than 1 (v2.2, Phase 18) | Spike S1 on FSKit CI: 2 requests in flight, 5 reply-order inversions, no errors | ✓ Changed in v2.7 (#647): the macOS default is half the CPUs, at most 4, after a bench on a 32-CPU Mac |
| Keep `std::sync::RwLock` for the commit gate; release the gate before any wait (v2.2, Phase 18) | Spike S5: a new reader waits as long as the longest hold while a commit waits | ✓ Good; loom models of the gate pass (Phase 21.2) |
| Stress harness with model check is the "done" test for the lock phases (v2.2, Phase 18) | Today's code fails it with free threads on one shared file | ✓ Good |
| Fine-grained locks: parking_lot 0.12 shim with a debug rank checker; one `FileCell` per open inode; rebase and stream steps run unlocked under a per-file step token; log record appended under the apply locks (v2.2, Phase 19) | The harness passes with free threads on one file; six lock sites hold at most 262 us (macOS) and 1967 us (Linux); a step wait now has 10-15 s limits that give EIO | ✓ Good |
| Dirty budget and flusher: writers wait for budget before any lock; one background flusher steps idle, expired or quiet files, one step per shared gate hold; `--dirty-budget` 64M, `--dirty-limit` min(32M, budget), `--dirty-idle` 5 s, `--dirty-expire` 30 s (v2.2, Phase 20) | No take-out of another file's state; all writers throttled with a commit waiting ends; Docker S7 with the flusher peaks at 287 MiB VmHWM under the 320 MiB cap | ✓ Good |
| Worker pool: one FUSE reader, N workers by `--workers`; default 1 on macOS (half the CPUs, at most 4, since v2.7, #647), `clamp(cpus/2, 1, 8)` on Linux; a worker panic aborts the daemon (v2.2, Phase 21) | 4 workers pass pjdfstest; reads 2.69x at 4 workers; writes flat past 2 workers (single pack appender) | ✓ Good; write scaling is open |
| Store header format 7 with compat, ro_compat and incompat flags; a new setting line always comes with a flag (v2.2, Phase 21.1) | Old releases must refuse or mount read-only what they do not understand | ✓ Good; the format freeze is an owner decision |
| Safety gates run in the release gate, not on each PR (v2.2, Phase 21.2) | Owner decision (2026-11-26); the release must not ship with a failed gate | ✓ Good |
| Chunk profile fixed per store at `seed`; default stays 4/8/32 KiB (v2.2, Phase 22) | A profile change is a store-format change; the owner decides the default | — Pending (the benchmark recommends 8/32/128 KiB) |
| SHA-256 as a second production hash; rehash is offline only (v2.2, Phase 23) | Owner decision; rehash refuses while the store is mounted | ✓ Good |
| Prolly trees: decision "later" (v2.2, Phase 24) | At the Boost scale the gain per commit is small (about 4-8 ms); it grows with the map (1.6M entries pass 100 ms flat); file manifests are already content-cut trees | ⚠️ Overridden: the owner filed #215 (priority high) on 2026-11-26; prolly maps are adopted in v2.3 |
| GSD milestone v2.2 ships as release `v2.3.0` | `v2.2.0` was already used by the v2.1 release | ✓ Done |
| Prolly layout a: one tree per metadata map, refcounts included (v2.3, Phase 25) | Pre-registered bench rules at Boost, 1M and 10M inodes: the combined layouts touch about 30% fewer nodes per small commit but have 2.4-3.4% more nodes at 1B inodes | ✓ Decided by rule; owner may revisit the 1B tolerance |
| Prolly constants L=8192, NODE_MAX=16384, integer rule with version byte (v2.3, Phase 25) | Halves the nodes at 1B inodes (23.5M vs 47.3M); costs 1.68x bytes and 1.64x CPU per small commit, inside the limits | ✓ Decided by rule |
| Store format 8 for prolly stores; v2.3.0 and format 7 refuse each other (v2.3, Phase 25) | Owner decision D-12; format policy text amended | ✓ Done |
| Refs in a registry outside the tree, UUIDv7 IDs, optional names; the whole registry rides in every `RootUpdate` (v2.4, Phase 31) | Owner design (#86); head and registry must read back together after a crash | ✓ Good; 32 MiB checkpoint cap, 16,384 refs |
| Weak parent links: GC never walks to parents; a missing parent reads as pruned (v2.4, Phase 31) | History must not keep data alive; only refs do | ✓ Good; `root log` stops at the first pruned parent |
| Snapshots removed with no alias; tags replace them (v2.4, Phase 31) | No users yet; no store backward compatibility | ✓ Done |
| Live commands through a file spool in `<store>/ctl/`, not a control channel (v2.4, Phase 35) | #87 can replace it later; the spool reuses the offline `decide`/`act` code | ✓ Good |
| Crash oracle proves each acknowledged commit by the parent links in the mount log (v2.4, Phase 36 review) | The earlier "older hash" rule could pass with no proof | ✓ Good |
| Design C, a batch object engine, with no scored comparison (v2.5, ADR 0001, 2026-12-03) | Owner decision; it replaced the scored comparison (DEC-01) | ✓ Good; the product passes the conformance suite on local, fault and two S3 emulators. ⚠️ The pre-registered rule and the baseline have no user now |
| The write log stays a local journal on each host (v2.5, D1/D2) | Owner decision; on S3, a sync is durable on the host disk; if the host disk is lost, the store rolls back to the last commit | ✓ Good |
| S3 backend as an optional crate on `aws-sdk-s3`; no S3, tokio or TLS in the default daemon (v2.5, D4) | Owner decision: a reference implementation; the default daemon build stays without async and TLS crates | ✓ Good; `check-daemon.sh` in CI |
| The mount lock becomes the branch writer lease; one writer per branch, other machines read-only (v2.5, Phase 41) | No exists-then-write race; works on S3 | ✓ Good; the crash runs pass; #325 and #356 are open edge cases |
| Abandoned multipart uploads are left to a bucket lifecycle rule (v2.5, owner 2026-12-03) | Owner decision; before, the backend removed them at open | ✓ Good |
| Composition root in `main`: `Config` from flags, env and TOML, one `App`, one store factory, no globals (v2.5, Phase 42.1, ADR 0002) | Owner request; testable wiring and a library API | ✓ Good |
| Baseline (BASE-01) and the bench check (QUAL-02) dropped (v2.5, owner 2026-12-08) | No quiet machine for the baseline; its users were gone | — Pending; speed checks can come back in a later milestone |
| Order of v2.6 work: correctness first, release last (owner, 2026-12-09) | A data-loss race (#325) comes before new features | ✓ Good; #325 fixed first |
| A read-only mount of an `ro_compat` store writes a hold lease (v2.6, option 1 of #356) | Collectors on other machines must see the reader; a one-way format step | ✓ Good |
| Long tests (`crash.yml`) do not gate a merge; the in-process crash suite runs on each PR (owner, 2026-12-10) | Fast PR gates; the nightly run on `develop` and a green run before each release are the net | ✓ Good |
| Pack retention rule O1 Freeze (v2.6, OBJ-08, 2026-12-11) | A pack stays whole while a kept snapshot names it; the collector never rewrites it | ✓ Good |
| Homebrew formula in the slicefs repository; macOS binary unsigned until 2027-11-18 (owner, 2026-12-13) | No separate tap repository; no Apple Developer ID yet (#191) | ✓ Done |
| Store format 11 of v2.6.0 is the base for all later releases (owner, 2026-12-14) | First release with users; later releases read it or convert it (#156) | ✓ Done (Phase 52) |
| Store format 11 frozen: fixture store-v11 made once by the v2.6.0 release binary; each later release reads it or converts it; CI checks it on each PR (Phase 52, 2026-12-15) | The promise of #156 in README and store-format.md; FMT-01..03 | ✓ Good |
| Tag ruleset 29175082 disabled (owner, 2026-12-14) | GitHub refused the Actions app as a bypass actor on a personal-account repository | — Pending; off until the owner enables it |
| No override for VT-02 and VT-03 at the v2.6 close (owner, 2026-12-15) | Tests must not wait real time | ✓ Done in v2.7 (Phase 56, PRs #693, #695) |
| `seed` makes only tags, `--name` required, a repeat is idempotent; only `root create` makes a branch (v2.7, Phase 53) | A safe, repeatable seed for a program that embeds SliceFS (#623) | ✓ Good |
| Read path R1: one plan for each FUSE READ, `Buffers` pool through `App`, check in place, iovec reply, decoded-chunk slot (v2.7, Phases 54, 55) | Fewer syscalls and copies for each MiB read; the hash check on read stays | ⚠️ Revisit: 73 syscalls per MiB against 24-32, 2.3-3.8 ms/MiB against about 1 ms (#657) |
| `pools = off` keeps the decoded-chunk slot (v2.7, 55-07, reversible) | Without the slot, each 128 KiB READ decoded a whole 16 MiB chunk | ✓ Good; #688 makes it one code path |
| Cold-read rows without a quiet machine: SliceFS and a direct read of the same file at the same time (owner, 2026-12-16) | No quiet machine is available | ✓ Good |
| READ-01 accepted as partly met at the v2.7 close (owner, 2026-12-17) | One plan for each READ is in place; the syscall target needs readahead | — Pending; #657 |
| VT-03 leftovers fixed before the release: `lock_wait_rows.rs` on virtual time, no `recv_timeout` fixed wait, the gate reads timed waits; stress harness A/B (owner, 2026-12-17) | Tests must not wait real time; a slower harness needs a cause | ✓ Done (PRs #693, #695; median pair ratio 0.976) |
| `slicefs gc` exit code 3 for a failed store-index step (owner, 2026-12-22) | A code of its own, so scripts can tell it from code 1 (data damage); the collector of a mount does not change | ✓ Done (Phase 63, #755) |
| A time limit for each unmount at the first stop signal, default 5 s, from the config (owner, 2026-12-22) | One stuck unmount must not block the other mounts or the exit | ✓ Done (Phase 64, #759); since v2.10 (Phase 73.1) it also bounds the slot wait of the final commit; the upload-thread join and the S3 call limit stay open (#760) |
| Coverage job limit raised from 10 to 15 min (owner exception, 2026-12-22) | The release run went over the limit while the coverage floor passed | — Pending; #776 and #778 cut the work and set a reliable budget |
| The fixes come before the release, so `v2.8.0` has them; the LRU cache (#573) was added to v2.9 after the release (owner, 2026-12-22) | Operators get the fixes in the first release with several mounts | ✓ Done; #573 ships in the next release |
| One stall rule for each wait of the write path: an error only after `mount.stall_limit` with no store progress, or at a stop (v2.10) | No timeout is raised and no retry hides a cause; a stuck store still ends each call | ✓ Good |
| A busy give-up of `mount`, `root commit` and `gc` exits 75 (`EX_TEMPFAIL`); a `no-wal` final commit give-up exits 1; gc exit 3 wins over 75 (owner, 2027-01-01) | Scripts can tell a busy store from data damage | ✓ Good |
| No typed busy field in `StopReport` now (owner, 2027-01-01) | It can be added later with no break | — Pending |
| After the first stop signal, background slot waits end at once; the final commit and unmount upload waits end at `mount.unmount_limit` (owner, 2027-01-01; replaces Phase 70 D-04) | A stop must not wait up to the stall limit for a slot | ✓ Done (Phase 73.1); design limits are owner notes |
| `Tuning::slot_stall` replaces `Tuning::slot_wait`, with no alias (owner, 2026-12-25) | One name for the stall rule of the slot wait | ✓ Done |

## Evolution

This document evolves at phase transitions and milestone boundaries.

**After each phase transition** (via `/gsd-transition`):
1. Requirements invalidated? → Move to Out of Scope with reason
2. Requirements validated? → Move to Validated with phase reference
3. New requirements emerged? → Add to Active
4. Decisions to log? → Add to Key Decisions
5. "What This Is" still accurate? → Update if drifted

**After each milestone** (via `/gsd-complete-milestone`):
1. Full review of all sections
2. Core Value check — still the right priority?
3. Audit Out of Scope — reasons still valid?
4. Update Context with current state

---

*Last updated: 2027-01-02 after v2.10 milestone*
