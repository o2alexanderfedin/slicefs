# DedupFS

## What This Is

A general-purpose deduplicating filesystem built in Rust that uses content-addressable storage (CAS) with block-level deduplication to dramatically reduce storage consumption. It presents a full POSIX-compliant filesystem interface via FUSE (FUSE-T on macOS, libfuse on Linux; Windows deferred) and is designed with pluggable abstractions at every layer to support future distributed and decentralized topologies.

## Core Value

High-ratio data deduplication that works transparently as a real, daily-driver filesystem — not a backup tool or archive format, but a mountable POSIX filesystem you can use for actual work.

## Current State

**Done:** v2.4 Commits and refs (archived 2026-12-02). Not tagged yet (owner decides). Earlier: v2.3 (archived 2026-11-29; release `v2.4.0` planned, not tagged), v2.2 (2026-11-26, release `v2.3.0`), v2.1 (2026-11-20, release `v2.2.0`), v2.0 (2026-11-17, tag `milestone-v2.0`). Public releases: v2.0.0, v2.0.1, v2.1.0, v2.2.0, v2.3.0. `develop` holds v2.3 and v2.4; neither is on `main` yet.

- Store format 9: a ref registry (branch, tag, pin, temporary branch; UUIDv7 IDs, optional names and properties) outside the metadata tree, kept in every `RootUpdate` checkpoint, with `RefPut`/`RefDel` records synced before return. Every commit writes an immutable, content-addressed commit object with weak parent links. Snapshots are gone; tags replace them.
- `slicefs root` (create, list, set, unset, clone, delete, commit, log) and `slicefs pin` (add, list, rm) work offline and on a mounted store, through the `ctl/` request spool of the mount. `mount --root <ref>` mounts a branch writable or a tag or pin read-only; `mount --commit <hash> --temp` mounts a commit through a temporary branch.
- GC takes its roots from one registry function for every ref kind and the head, also while refs change during an online GC. Rehash and scrub cover every ref.
- Crash tests in Docker include a ref actor and a kill during a live ref command; after each crash every acknowledged ref and commit is checked and scrub is clean.
- Store format 8 parts stay: prolly-tree metadata maps, FastCDC v2020 and BLAKE3-256, append-only packs, zstd per object, on-disk chunk index. Write-behind of the write log with a bounded unsynced amount (#170).
- Multithreaded requests with fine-grained locks, a dirty budget and a worker pool. macOS: FUSE-T 1.2+ with FSKit only. Linux: libfuse.
- Workspace line coverage 95.45% (CI floor 95.00%).
- User docs: `docs/user/roots.md`, `limits.md`, `scrub.md`, `upgrade.md`; design: `docs/design/registry.md`, `store-format.md`, `write-log.md`.

## Current Milestone: v2.5 Storage backends

**Goal:** Choose, by a measured comparison of 3 prototypes, one set of traits and data types that lets SliceFS run on more than one kind of storage, then move SliceFS onto it with the local file-system backend.

**Target features:**
- Research of storage abstractions in other systems and of the target backends: local FS, S3 / object store, and an in-memory fault mock. The NVMe 2.0 backend code is postponed to a later milestone (owner, 2026-12-02), but NVMe 2.0 must shape the designs now and is scored: with computational storage SliceFS can run its own store logic (keys, index, packing, GC, verify) on the device, so the stock KV command set limits are information, not constraints; the trait must be implementable device-side.
- Three different prototype designs of the abstraction. Each covers chunk and pack data, the root log / write log, and temp and control files, and each runs on all three backends.
- A scored comparison by bench numbers, backend fit, crash semantics, code impact and NVMe 2.0 fit (could the store run device-side as a computational program; shown with a mock), and a written decision (ADR).
- SliceFS moved onto the chosen abstraction with the local FS backend: same tests green, no bench loss, coverage at or above 95%.

**Key context:** The live seam today is `PackIo` (chunk-store); the write log, segments, gc-tmp, extsort, mount lock and `ctl/` spool use `std::fs` directly; `BlockStore`/`cas-local` is dead v1 code. Rules that stay: online GC, no whole file in RAM, FastCDC 4/8/32 KiB, BLAKE3-256, the 1 TiB EFBIG cap, no store backward compatibility.

## Next Milestone Goals

- After v2.5. Open from v2.4: the control channel (#87) and several mounts of one store (#92); the tech-debt items in `.planning/milestones/v2.4-MILESTONE-AUDIT.md` (fixed after the audit in PR #288: the index read error in the raw-hash verify, the shared leaf quota of the temp-space estimate, the raw-hash verify bench; in PR #289: `root log` during an online GC, the `root list` peak; the Phase 32 WR-03 remainder is still open); the #170 check on a slow Linux disk. Decided in PR #289: a failed final commit makes the mount exit 1; only the mount daemon prints the `[pack] sync` lines.
- Carried forward: release publishing (#178, #179-#195), refcount removal (#165), the store migration script (#155, deferred until users need it), the v2.2 audit warnings G1-G3, the Phase 19-21.2 deferred items (see STATE.md), idle-merge control (#141), index layout (#110), GC tuning (#121), adaptive control (#152).

<details>
<summary>Earlier milestone goals (archived)</summary>

**v2.2:** Handle FUSE requests on more than one thread with fine-grained locks, add `slicefs rehash`, and measure two store-format options (prolly trees, larger FastCDC profiles) before any default changes.

**v2.1:** Record the missing measurements, close the finished issues, and replace the in-memory chunk index with an on-disk index that does not need much RAM per object.

**v2.0:** Remove the file size limitation by streaming writes through data-id's incremental push API, remove write-path compression (dedup on raw content), and fix known v1.0 bugs.


**v2.4:** Several writable roots per store with git-like commits and refs (#86, #88-#91): registry, four ref kinds, root and pin commands offline and live, `mount --root`, GC from every ref. Not in it: #87, #92.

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

### Active

- [ ] Storage abstraction chosen from 3 measured prototypes (local FS, S3, memory mock) — v2.5
- [ ] SliceFS runs on the chosen abstraction with the local FS backend, no test or bench loss — v2.5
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
- About 117,000 lines of Rust in `crates/` after v2.4 (v2.3 and v2.4 together changed 116 files in `crates/`: about 27,000 lines added, 3,800 removed). About 82,000 lines after v2.2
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
| Pluggable storage backend | Enables future distributed backends without core changes | — Pending; v2.5 chooses the abstraction from 3 prototypes |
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

*Last updated: 2026-12-02 at the start of milestone v2.5*
