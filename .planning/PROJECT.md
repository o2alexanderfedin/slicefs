# DedupFS

## What This Is

A general-purpose deduplicating filesystem built in Rust that uses content-addressable storage (CAS) with block-level deduplication to dramatically reduce storage consumption. It presents a full POSIX-compliant filesystem interface via FUSE (FUSE-T on macOS, libfuse on Linux; Windows deferred) and is designed with pluggable abstractions at every layer to support future distributed and decentralized topologies. Since v2.5 it keeps its data through one storage engine with a local directory backend and an optional S3 backend.

## Core Value

High-ratio data deduplication that works transparently as a real, daily-driver filesystem — not a backup tool or archive format, but a mountable POSIX filesystem you can use for actual work.

## Current State

**Done:** v2.5 Storage backends (archived 2026-12-09, not tagged). Earlier: v2.4 (archived 2026-12-02, not tagged), v2.3 (archived 2026-11-29; release `v2.4.0` planned, not tagged), v2.2 (2026-11-26, release `v2.3.0`), v2.1 (2026-11-20, release `v2.2.0`), v2.0 (2026-11-17, tag `milestone-v2.0`). Public releases: v2.0.0, v2.0.1, v2.1.0, v2.2.0, v2.3.0. `main` was last updated from `develop` on 2026-12-04 (PR #311); the later v2.5 work is on `develop` only.

- Storage engine of design C (ADR 0001): the crates `storage` (traits and the local backend `SharedDir`), `storage-engine` (packs, index, branch heads, writer leases and the collector), `storage-s3` and `storage-cli`. Store format 10: the header is the create-once tag `sys/format`; one hash per store (BLAKE3-256 or SHA-256), kept in the format record.
- The mount lock is the branch writer lease. One machine writes a branch; other machines mount it read-only. The write log stays a local journal on each host. A crashed machine remounts its own branch with no 15-minute lease wait (#313).
- Reference S3 backend on `aws-sdk-s3` behind the feature `s3` (not in the default daemon build), tested with the conformance suite on VersityGW and RustFS in Docker.
- Composition root (ADR 0002): one `Config` from flags, env and a TOML file (`--config`), one `App`, one store-open factory. A public library crate `slicefs`; the CLI is a thin user of it.
- Kept from v2.4: commits and refs (branch, tag, pin, temporary branch), `slicefs root` and `slicefs pin` offline and live through the `ctl/` spool, GC from every ref. Kept from earlier: prolly-tree metadata maps, FastCDC v2020 with chunk profiles up to 16 MiB, zstd per object, `slicefs rehash`.
- Multithreaded requests with fine-grained locks, a dirty budget and a worker pool. macOS: FUSE-T 1.2+ with FSKit only. Linux: libfuse.
- Workspace line coverage 95.34% (CI floor 95.00%).
- Design docs: `docs/design/storage-backends.md` (with the NVMe 2.0 path), `store-format.md`, `write-log.md`, `chunk-store.md`, `registry.md`, ADR 0001 and ADR 0002. User docs: `docs/user/roots.md`, `limits.md`, `scrub.md`, `upgrade.md`.

## Current Milestone: v2.6 Correctness, test quality and release publishing

**Goal:** Fix every open correctness issue and the test-quality issues, move the GC policy into the composition root, add the remote object-store layout (#281), and publish a real release from `main` at the end.

**Target work (in this order):**
- Engine correctness: #325 (fork or adopt can lose packs in a collector race; data loss, first), #356 (a read-only mount of an `ro_compat` store writes no lease), #174 (the worker pool can block its only worker), #313 (verify the Phase 41 fix and close).
- Test and CI quality: #390 (virtual time in tests), #388 (in-process crash suite with a virtual clock; `crash.yml` moves to develop), #332 (timing tests fail on busy CI runners).
- Architecture: #389 (GC policy as an `App` service; only the engine deletes), #227 (chunk index keeps run filters and fences in RAM), #281 (remote object-store backend: pack small files, one metadata object per snapshot, name at commit), #230 (sharding: an investigation with a written decision, no code required).
- Release publishing: #178 with #179-#195 (binaries, checksums, SBOM, provenance, `cargo audit`, draft-then-publish flow, packages, Homebrew tap, Docker image). Product-readiness #162 and #163 are duplicates of #179-#181 and #192.
- Docs: #398 (stale lines outside the four pages that v2.5 checked).

**Key context:**
- Research only where an issue needs it, in the plan step of its phase (owner, 2026-12-09).
- The milestone ends with a real tagged release from `main` through `release.yml` (owner, 2026-12-09). No tag before that.
- Gates do not change: merge on green `gh pr checks`; crash gate for lease, GC, journal, commit, shutdown, store-wiring and mount changes.
- Other open items from v2.5 (Phase 41 warnings, the `PREREG.md` amendment, S3-02 run on `main`) stay in MILESTONES.md; the S3-02 run comes with the release merge.

<details>
<summary>Earlier milestone goals (archived)</summary>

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

### Active

- [ ] v2.6: no known data-loss race; leases correct on read-only mounts; tests on virtual time; GC policy in `App`; remote object-store layout; a published release (see Current Milestone)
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
- About 122,000 lines of Rust in `crates/` after v2.5 (v2.5 changed 308 files in `crates/`: about 54,900 lines added, 49,700 removed; the excluded lab `labs/storage-lab/` has about 59,000 lines more). About 117,000 lines after v2.4 (v2.3 and v2.4 together changed 116 files in `crates/`: about 27,000 lines added, 3,800 removed). About 82,000 lines after v2.2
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
| macOS worker default may be more than 1 (v2.2, Phase 18) | Spike S1 on FSKit CI: 2 requests in flight, 5 reply-order inversions, no errors | ⚠️ Revisit: the default stays 1; the macOS bench showed no gain (Phase 21) |
| Keep `std::sync::RwLock` for the commit gate; release the gate before any wait (v2.2, Phase 18) | Spike S5: a new reader waits as long as the longest hold while a commit waits | ✓ Good; loom models of the gate pass (Phase 21.2) |
| Stress harness with model check is the "done" test for the lock phases (v2.2, Phase 18) | Today's code fails it with free threads on one shared file | ✓ Good |
| Fine-grained locks: parking_lot 0.12 shim with a debug rank checker; one `FileCell` per open inode; rebase and stream steps run unlocked under a per-file step token; log record appended under the apply locks (v2.2, Phase 19) | The harness passes with free threads on one file; six lock sites hold at most 262 us (macOS) and 1967 us (Linux); a step wait now has 10-15 s limits that give EIO | ✓ Good |
| Dirty budget and flusher: writers wait for budget before any lock; one background flusher steps idle, expired or quiet files, one step per shared gate hold; `--dirty-budget` 64M, `--dirty-limit` min(32M, budget), `--dirty-idle` 5 s, `--dirty-expire` 30 s (v2.2, Phase 20) | No take-out of another file's state; all writers throttled with a commit waiting ends; Docker S7 with the flusher peaks at 287 MiB VmHWM under the 320 MiB cap | ✓ Good |
| Worker pool: one FUSE reader, N workers by `--workers`; default 1 on macOS, `clamp(cpus/2, 1, 8)` on Linux; a worker panic aborts the daemon (v2.2, Phase 21) | 4 workers pass pjdfstest; reads 2.69x at 4 workers; writes flat past 2 workers (single pack appender) | ✓ Good; write scaling is open |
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

*Last updated: 2026-12-09 at the start of milestone v2.6*
