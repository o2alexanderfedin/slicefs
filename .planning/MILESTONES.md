# Milestones

## v2.4 Commits and refs (Shipped: 2026-12-02)

**Phases completed:** 6 phases, 47 plans, 2 tasks

**Key accomplishments:**
- Every changing commit now writes an immutable content-addressed commit object (tree, weak parents, time, node, message) before a versioned RootUpdate v2 record that names it; scan_store reads the head back, and seed, load and rehash keep the parent chain; an unchanged tree keeps the head commit.
- A pure `registry.rs` (UUIDv7 ids, four ref kinds, total bounded codec) whose whole checkpoint rides in every RootUpdate; scan_store decodes it or refuses the store, mount attaches it, and rehash keeps refs on the head.
- RefPut (0x05) and RefDel (0x06) replay in file order after the last checkpoint, a reader that returns SegmentEntry::Bad instead of skipping a record it cannot decode, and the dormant segment compactor, GarbageCollector and background GC thread deleted.
- put_ref and del_ref are synced to disk before they return under all four `--wal` strategies, no-wal now keeps roots and ref records, and the owner ref moves to the new commit inside the same RootUpdate checkpoint as the head, so head and registry read back together at every commit fault point.
- Format 9 headers carry a random 16-byte node ID and the incompat `refs` flag, `seed` makes one default branch (`name=main`) at its first commit, every commit object carries the node of FORMAT, older stores are refused, and `seed` into an existing store is refused (M20).
- `slicefs snapshot ...`, `mount --snapshot` and `mount --auto-snapshot` are deleted with no alias; the CLI, mount, file system and stats code no longer make, mount or report a snapshot.
- CI, the Docker test modes, the by-hand scripts and the user and design docs no longer use or describe any snapshot command; the one remaining CI live-check step (`run.sh verify`) passes.
- One root function, `Registry::gc_roots`, now feeds the online GC, its partitioned fallback, offline gc (normal, full, partitioned), scrub and the GC step of rehash: every ref's commit is a file root, its tree a meta root, and parents are never read.
- Rehash now rewrites the tree and the commit of the head and of every ref target, remaps the refs and the head to the new commits, and runs its full GC with the roots of the new state; scrub is shown to verify tag-only trees and to read a gone parent as pruned.
- The metadata snapshot code, the snapshot record type 0x03 and the store snapshot maps are deleted; the segment loaders now return the Registry; tag tests replace the snapshot GC tests, and a 1000-commit chain shows that GC keeps only the commits that a ref names.
- `slicefs root commit <store> [<ref>] [-m MSG]` on an unmounted store: it replays a crash log onto its owner through `recover_pending_log`, commits it with the message (carried in `PreparedCommit`, with a `CommitOutcome` for the caller), and prints the 66-digit hash. With nothing to do, it opens nothing.
- `slicefs root commit <store> [<ref>] --snapshot [--name N]` on an unmounted store makes a tag at the commit that it prints, through the one offline driver (`run_locked`, so the expiry pass runs first). The expiry pass now returns its notes in `PassReport.notes` and prints nothing; each caller prints them on stderr with the same texts.
- A mount of a writable store now runs one request thread (`slicefs-ctl`) that serves a file spool in `<store>/ctl/`. Its exclusive flock on `ctl/server.lock` is the sign of a live server. `root list` and `pin list` ask the mount through it. Each changing root and pin command decides by the store lock, then the server lock. On a mounted store it stops with an interim text that names the command.
- On a mounted store, `root commit` goes to the mount. The mount commits its own ref with the commit of the commit timer and the unmount (`commit_timer::commit_now`), and replies only after the sync, also under `no-wal`. With no change it writes nothing. It takes the writes of open files. `--snapshot` makes its tag in the same request. The notes of the expiry pass come back in the reply.
- On a mounted store, `root set`, `root unset` and `root clone` go to the mount through one change driver. Each change is one synced record before the reply. `root set` and `root unset` apply their rules to the registry entry at the time of the write (`update_ref`), so a commit cannot make them fail with `OwnerRef`. A temp ref that `root set <temp> kind branch` made a branch while mounted now stays at the unmount, as `TempEnd::Promoted`.
- On a mounted store, `root create` goes to the mount and prints the same output as offline. Its commit of the empty tree uses a `StoreIo` of its own (F14). During a GC it works (Branch A): it reads the GC state before the first put and publishes the ref with `put_ref_fresh` only when the state did not change. If the state changed, it makes the commit again once.
- On a mounted store, `root delete`, `pin add` and `pin rm` now go to the mount and print the same output as offline. The mount refuses its own ref by its ID, also with `--force`. `root delete --gc` deletes in the mount, then asks the GC thread of the mount through `gc.request` and prints `GC: <outcome>`. The interim refusal is gone: every root and pin command runs on a mounted store.
- Every root and pin command returns with its exact outcome while a real GC of the mount is parked in the mark or in the sweep, and no object of a new ref is lost. A live `root commit` and `root create` work under the Linux kernel. The user guide names each wait that remains. The `ctl_spool_tests` flake had a real cause in production code: a lock that a close alone does not free while a child process holds a copy of the handle. Each lock holder now unlocks before the close.
- The ref actor runs every SC2 command, the oracle checks each acknowledged commit against the chain of main in a copy of the crashed store, a tag or pin of the actor mounts read-only after each crash, and the stop mode runs the actor. The first kill run found a product fault in `root log` (fixed in `c394c24`). With the fix, a 20-round kill run passed with 8 live kills that cover every command class, and a 5-round stop run passed.
- A new `docs/design/registry.md` describes commits, refs, the registry, GC roots, locks, temp refs and expiry, the `ctl/` spool, rehash and scrub over refs, the crash tests and the limits. `store-format.md` has the byte layout of the commit object, the registry entry, the checkpoint and the `RootUpdate` payload, plus `roots/<id>.lock` and `ctl/`. Each fact was checked against the code. The check found seven faults in the docs as they were and no code fault.

---

## v2.3 Prolly Metadata & Robustness (Archived: 2026-11-29)

**Phases completed:** 5 of 6 (Phase 27, store migration, deferred by the owner); 34 plans.

**Key accomplishments:**
- Store format 8: the five metadata maps are prolly trees; a one-change commit at 1M inodes does its pre-sync work in at most 1/5 of the flat time (#215).
- Crash tests of a live mount in Docker: 50 rounds of `kill -9` and 50 rounds of container stop pass on GitHub; a 2-hour soak passes with VmHWM 68-88 MiB (cap 512 MiB) (#157).
- `slicefs scrub` names the files and snapshots of each bad object, with `--json`, exit codes 0/1/2 and bounded memory (#159, #210).
- `docs/user/limits.md`: status, crash guarantees, limits, platforms and known issues, each fact checked (#158).
- Audit debt fixed (PRs #222-#224): `slicefs snapshot delete`, `.idx` reads in windows, no per-pack entry list in a writer or a full GC (#207), escaped `--json` errors, `--wal-strategy` check, copy steps for a v2.3.0 store.

**Audit:** `.planning/milestones/v2.3-MILESTONE-AUDIT.md` (status tech_debt).
**Known verification overrides:** 1 newly acknowledged (Phase 28: the CRSH-02 nightly run needs `crash.yml` on `main`), 22 carried forward from a prior close (see STATE.md Deferred Items).
**Release:** `v2.4.0`, not tagged yet (owner decides; tags only through `release.yml` on `main`).

---

## v2.2 Concurrency & Store Evolution (Shipped: 2026-11-26)

**Phases completed:** 9 phases (18, 19, 20, 21, 21.1, 21.2, 22, 23, 24), 69 plans, 79 tasks
**Requirements:** 37/37 satisfied
**Audit:** `.planning/milestones/v2.2-MILESTONE-AUDIT.md` (status tech_debt; the debt is accepted and carried forward). The audit was written before the #19 post and before the flag word `v2.3`, so it says 36/37 and 8/9 phases; Phase 24 and PROLLY-03 were completed after it.
**Release:** `v2.3.0` (the GSD milestone id stays v2.2; `v2.2.0` was already used by the v2.1 release). The store flags `chunk-profile` and `hash-sha256` carry the release word `v2.3`.
**Git range:** 111c960 (first Phase 18 commit) to the close commit; 558 commits; 181 files changed in `crates/` and `vendor/fuser` (+41,449 / -4,685 lines).
**Closeout type:** override_closeout. Known verification overrides: 22 newly acknowledged, 0 carried forward from a prior close (see STATE.md Deferred Items). The first audit listed 26 items; 4 of them were the rows of one table in the Phase 21.2 deferred list, so the real count is 22.
**Verification note:** all 9 phase reports say `passed`. The GSD tool reads Phases 18-23 as `stale`, because later phases changed source files that the earlier reports cover. The reports were not run again.

**What shipped (state at close):**
- Spikes S1-S7 and an in-process stress harness with a data model (#127).
- Fine-grained locks (#21): parking_lot shim with a debug rank checker, one `FileCell` per open inode, 256 namespace stripes, I/O steps with no lock held, log records appended under the locks of their apply. Six lock sites hold at most 1776 us (macOS) and 1967 us (Linux).
- Dirty budget with a background flusher; writers wait for budget before they take a lock; options `--dirty-budget`, `--dirty-limit`, `--dirty-idle`, `--dirty-expire`.
- Worker pool (#22): `--workers N`, drain before `destroy()`, abort on a worker panic. pjdfstest passes with 4 workers. Reads 2.69x at 4 workers; writes do not scale past 2 workers.
- Store header format 7 with compat, ro_compat and incompat flags (#154); an unknown ro_compat flag mounts read-only; `docs/design/store-format.md`.
- Safety gates in the release gate: clippy, Miri, TSan, loom, Kani, deadlock stress, coverage (floor 90.27 %). The two Phase 19 races are fixed.
- Per-store FastCDC profile set at `seed` (#67); the benchmark recommends 8/32/128 KiB for a later default; the default stays 4/8/32 KiB.
- SHA-256 as a second production hash, and `slicefs rehash --to <hash>`: offline, crash-safe, bounded memory, `--dry-run` (#62).
- Prolly-tree prototype (`crates/prolly`) and benchmark on Boost; decision "later", posted on #19.

**Known tech debt:** audit warnings G1 (no end-to-end test with a real mount and N workers around a rehash), G2 (the rehash refcount sorter has no free-space check), G3 (extsort, hash, rehash and the gc-tmp mark have no Miri, loom or TSan target of their own). Open follow-ups: #207 (whole `.idx` decode, Bloom filters), #210 (scrub keeps all content keys in RAM), #165 (refcount removal), #178 (release publishing).

---

## v2.1 Store Index & Measurements (Shipped: 2026-11-20)

**Phases completed:** 5 phases (13-17), 27 plans
**Requirements:** 19/19 satisfied
**Audit:** `.planning/milestones/v2.1-MILESTONE-AUDIT.md` (status passed; all 5 phase verifications passed on a7b29a2)
**Release:** `v2.2.0` (git-flow; `v2.1.0` was already used by the FUSE-T 1.2 release)

**What shipped (state at close):**
- Write log close-out (#20): each acceptance item maps to a passing test or a follow-up issue; crash tests for every window of the generation switch, in all three WAL modes (PerOp, FlushOnFsync, Periodic).
- Bounded-memory random writes (#98, #93): no whole-file buffer; per-file memory has a fixed limit and a shared dirty budget; a commit logs only the changed bytes. Docker bigwrite: VmHWM 106 MiB (1 GiB file), 165 MiB (4 GiB file), max write 124 / 709 ms. macOS FSKit 1 GiB copy: peak RSS 65 MiB.
- Pack-file measurements (#8): seed throughput and store size before and after packs, in `docs/design/chunk-store.md`.
- Chunk index benchmark (#66): `benchmarks/index-bench`, baseline at 1M/10M/100M objects.
- On-disk chunk index (#85): sorted runs with a MANIFEST, Bloom filters, mapped page lookups, background size-tiered merge, GC by durable tombstones. 2.2-3.3 B of RAM per object (was 106-196 B); a 100M store opens in 0.49 s (was 141 s).

**Known tech debt:** see the audit file (commit sync under the gate, timing `eprintln` lines, Phase 16 baseline warm-cache only). Open follow-ups: #22/#127 (multithreaded requests, rebase off the FUSE thread), #141 (idle merge).

---

## v2.0 Streaming Writes & Hardening (Shipped: 2026-11-17)

**Phases completed:** 6 phases (07.1, 8-12), 13 plans, 21 tasks
**Requirements:** 21/21 accounted (9 complete, 12 superseded by later design changes)
**Audit:** `.planning/milestones/v2.0-MILESTONE-AUDIT.md` (status tech_debt, no open gaps)
**Tag:** `milestone-v2.0` (not `v2.0`: release tags `v2.0.0`, `v2.0.1` and `v2.1.0` already exist)

**What shipped (state at close):**
- Streaming writes: sequential writes go straight into content-defined chunks (`content::Stream`); reads during a write are served from the stream. Out-of-order writes fall back to a Buffered mode per handle.
- Correctness: real statfs counts, O(1) snapshot lookup (FIX-02..04). Refcounts were replaced later by reachability GC with online GC at mount.
- Compression: the whole-file compression layer was removed (phase 9); zstd per chunk-store object came back later (PR #53, `--compression`).
- macOS: FUSE-T 1.2+ with FSKit as the only backend (SMB and NFS removed in PR #42). SIGTERM, SIGINT and SIGHUP do a soft unmount, so `destroy()` makes the final commit (PR #59).
- Write log (#20): each request is logged and replayed after a crash, with a clean cut at each commit; fixes in PRs #79, #81, #83 and #94 (shared write handles, replayed mtime, sync of re-logged bytes, utimens at close).

**Known tech debt:** issue #93 (full re-log of large Buffered files at each commit); write_alias not safe with several FUSE threads (not reachable: 1 thread); see the audit file.

---
