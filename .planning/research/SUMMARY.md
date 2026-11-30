# Project Research Summary

**Project:** SliceFS, milestone v2.4 "Commits and refs" (#86, #88-#91)
**Domain:** Git-like commits and refs on a content-addressed, deduplicating Rust FUSE file system with online GC
**Researched:** 2026-11-29
**Confidence:** MEDIUM-HIGH (facts about today's code are HIGH; the new design is a proposal, nothing is built or spiked)

## Executive Summary

v2.4 adds two things to the store and makes everything else a consumer of them: a **commit object** (immutable, content-addressed, in the chunk store, with weak parent links that GC never follows) and a **ref registry** (a store-level set of mutable pointers, outside the metadata tree). Refs come in four kinds: branch (writable head), tag (immutable commit, replaces snapshots), pin (any object, optional TTL) and temporary branch (removed at unmount or at TTL). Every ref is a GC root. Retention is therefore "refs only": history lives exactly as long as some ref reaches it. This matches restic's weak `parent`, Dolt's O(1) prolly branch, and the Nix temp-root idea. It avoids the ZFS clone/origin dependency trap. The headline feature is a writable O(1) clone of a whole file system that shares every chunk.

All four researchers agree on the shape and on the stack: **add no new crate**. Hand-write the canonical commit encoding, UUIDv7 IDs (about 35 lines), the TTL parser and the registry records, in the repo's existing CRC-framed style. Use `serde_json` (already in the CLI) for the live-operation protocol. Use `File::try_lock` for locks. The registry lives in the existing segments. Live operations on a mounted store use a new per-request spool (`ctl/`) with its own thread. `gc.request` stays for GC only, and #87 replaces the transport later.

The main risk is **data loss through GC**: a ref kind or ref source that one of the five root collectors does not see, or a ref created or deleted while a mark runs. The second risk is **losing registry records** at WAL rotation, because every commit seed deletes older segments and the reader silently skips unknown record types. The third is the **write log, which has no root identity**: after a crash on root B, mounting root A can replay or delete B's fsynced data. The mitigation is order and scope. Put the registry, the single root collector and the format flag in the first phase, before any command can make a second ref. Then prove the interleavings with tests (GC while refs change, kill -9 rounds with registry commands, a cross-root crash matrix).

## Key Findings

Detail: `STACK.md`, `FEATURES.md`, `ARCHITECTURE.md`, `PITFALLS.md` in this directory.

### Recommended Stack

No `Cargo.toml` change. `bincode`, `redb` and `tokio` are in `[workspace.dependencies]` but unused; do not start using them for objects, registry or transport.

**Core technologies (all already in the tree):**
- `chunk-store` `put/get` and the existing write-hash ID: a commit is an ordinary content-addressed object, so there is no second hash function.
- Hand-written canonical binary commit (`"SLCM"`, version, tree key, parents, time, node ID, message), like `SnapshotRecord` and the prolly nodes: byte-exact, re-hashable by another node, no serde-format dependency.
- New `RecordType` values in `segment/mod.rs` with the existing type/len/seq/payload/crc32c frame: one crash-safety story, no second database.
- `serde` + `serde_json` (CLI only) for `ctl/` request and result files: names and messages are free text.
- `std::fs::File::try_lock` (already used by `StoreLock`) for per-root locks; `/dev/urandom` helper (already read for the boundary salt) for UUIDv7 and node ID. `getrandom` is the one cheap, already-linked optional dependency; `uuid` is acceptable but not needed.
- Time: absolute `expires_at` as Unix seconds, one `now` captured per GC; a 15-line `value_parser` for `--ttl` (`30m`, `7d`).

### Expected Features

**Must have (table stakes):**
- Commit object with weak parents; "nothing changed" returns the current hash and writes nothing (#91).
- Ref registry (create / head move / delete / property set) synced before a command returns; compare-and-swap head moves.
- UUIDv7 IDs, strict selector resolution (full ID, unique prefix, unique name; ambiguous = error listing candidates; never silent on destructive commands); `root list` with shortest-unique-prefix display and `--json`.
- `root create / list / set / unset / clone / delete / commit [--snapshot]`; O(1) clone with no clone/origin dependency; delete prints the final state hash.
- `mount --root`, default root set at `seed`, per-root write lock.
- GC marks from every live ref (all kinds, expiry honored) and from the mounted state; GC is race-safe against registry changes.
- `pin add|list|rm` with lazy TTL; temporary branch, `mount <hash> --temp`, and reaping of temp branches left by a crash.
- Live operations on a mounted store; scrub, stats and rehash speak refs; `snapshot` CLI removed; tests per issue acceptance criteria.

**Should have (differentiators):**
- Per-ref TTL (git, IPFS and ZFS have none); promote temp branch to branch; strict ambiguity; idempotent commit and delete; registry properties as last-writer-wins events (keeps the decentralized goal open); `root log` / `show`; `--dry-run` on delete.

**Defer (v2.4.x or later):**
- Directory-subtree pins (a directory has no object hash in format 8); reading a pinned file back out; `pin update`; retention policies as external pin creators; reflog, merge, per-ref space accounting (do not build); sync and remote-tracking refs (DIST-01..03); #87, #92.

### Architecture Approach

A pure `registry.rs` and `commit.rs` in the `metadata` crate (no FUSE knowledge, testable without a mount). The CLI owns commands and the `ctl` spool. The registry checkpoint travels inside the `RootUpdate` seed so a commit's head and registry move atomically. Small live changes are `RefPut` / `RefDel` records. Every live registry change takes `commit_lock`, appends and syncs (returning errors, unlike `log_wal_entry`), then changes memory. GC roots come from one function, `Registry::gc_roots`, which reads commits and never follows parents. The mark functions keep their signatures. Replay returns one `StoreState` type from one function.

**Major components:**
1. `commit.rs`: encode/decode, `write_commit`, `read_commit`.
2. `registry.rs`: `RefId`, `RefKind`, `TargetKind`, `RefEntry`, `Registry` (resolve, apply, checkpoint, `gc_roots`, expire).
3. `segment/*`: new records, `StoreState`, `append_registry_segment` (offline writer that appends one record in a new segment and never rotates, so a pending write log survives).
4. `store.rs`: registry field, owner and last commit, commit and seed built in `finish_inner` under `commit_lock`, `switch_base`.
5. CLI: `root.rs`, `pin.rs`, `ctl.rs` (client + daemon thread), `mount.rs` (`--root`, temp, recovery, base switch), `seed.rs`, `header.rs`; `snapshot.rs` deleted.

### Critical Pitfalls

1. **A root collector that misses a ref (P1).** Five places collect roots today (online `gc_start_with`, background GC, offline `gc.rs`, `rehash` `RootSet`, `scrub`). Replace all with `Registry::gc_roots`, delete `snapshot_roots` so the compiler finds callers, and make GC refuse to run if the registry did not load whole. Test one ref of each kind through every GC path.
2. **Registry changes while a GC marks, and refs to raw hashes that are already garbage (P2, P3).** Capture the registry once, in the same hold as `gc_begin_full`, and use that frozen list for the whole GC including partitions. For a ref made from a raw hash, run a closure check (walk the target; reads are touched). Publish-then-verify and read-under-`commit_lock` are the two candidate protocols (see D12).
3. **Registry records lost at rotation or skipped silently (P6).** Every commit seed deletes older segments, and `SegmentReader` skips unknown types. The registry must be in every seed, as one record, and old builds must refuse the store through a `FORMAT` flag. Registry decode errors are hard errors.
4. **The write log has no root identity (P8).** Name the owner ref in the cut record. Replay a pending tail onto its own ref first whatever `--root` says. Nothing may rotate the log before that. Test: crash on B, mount A, nothing lost or misapplied.
5. **Stale or racing live requests (P9) and "mounted?" decided by `mount.lock` (P10).** Use per-request spool files (atomic rename, UUIDv7 names, idempotent results, stale files cleared at daemon start) on a separate thread. Decide mounted state from the flock (`store_lock_held`, try `lock_offline` first), never from the existence of `mount.lock`.

Also high value: weak parents must not be followed by the mark but the commit object itself must be marked (P13); "changed" is decided by the tree hash, not the commit hash, so the GC "unchanged" skip still works, and the skip test needs a registry epoch (P12); temp refs always need an owner and a TTL (P16); one full mark walk per ref is accepted today and will not scale to many clones (P17, measure first).

## Open decisions for the owner

Already decided and not reopened: four ref kinds; request file with a `ctl/` spool (not `gc.request`); `name` as a property in a store-level registry outside the tree; no backward compatibility; #87 and #92 out of scope.

Each item states what the researchers recommend and where they disagree. One-way doors are marked.

### D1. Where the registry lives (ONE-WAY once released)
- **ARCH:** inside the segments. The full checkpoint is part of the `RootUpdate` record (one CRC frame, so head and registry are all-or-nothing). Live changes are `RefPut` / `RefDel`. A seed of several records can be torn because the root segment is written at its final name.
- **STACK:** inside the segments, but as one `RefState` record per live ref (last-record-wins), with the seed as a plain loop. This is the multi-record seed that ARCH calls torn-unsafe.
- **PITFALLS:** prefers a separate registry log (own file, CRC, sequence, checkpoint replaced by temp + fsync + rename) because the WAL cuts and deletes at each commit, and a seed costs O(refs) per commit. It accepts the in-segment form only if a 100k-ref commit benchmark passes plus a rotation/kill test.
- **Where they conflict:** ARCH and STACK differ on one record versus many. PITFALLS differs on file placement. The owner's "outside the tree" decision allows both.
- **Recommendation:** ARCH's single-record checkpoint in `RootUpdate`. It is the only form that is crash-atomic with the head. Accept the O(refs) per-commit cost for now, and gate it with the many-ref benchmark so the breakpoint is known.

### D2. Registry scale
- **STACK:** in-RAM `BTreeMap`, document the limit in `docs/user/limits.md`, move to a prolly map only if bulk pins appear.
- **ARCH:** segment checkpoint now. At 10k refs the checkpoint is about 1-1.5 MB synced per commit, and this is the first thing to break. Fix later with a sixth prolly map whose root key is in `RootUpdate`.
- **PITFALLS:** the "no whole map in RAM" rule applies; open must not read all refs; benchmark at 10k and 100k.
- **Recommendation:** all agree not to build the prolly registry now ("no work before needed"). Document a soft limit of about 10k refs and add the benchmark as a gate. Revisit when retention policies create refs in bulk.

### D3. Pin target kinds
- **FEATURES:** commits and file manifests in v2.4; directory-subtree pins are out until a spike (a directory has no single hash in format 8).
- **ARCH:** commit, root record, file value. `pin add` detects the kind by reading the object and stores a `target_kind`.
- **PITFALLS:** declare the kind explicitly (`commit | manifest | chunk`); never sniff bytes (type-confusion risk, P19). Cut directory pins unless the owner wants format work.
- **STACK:** a `target_kind` field in the ref record is simplest.
- **Disagreement:** whether `pin add` may auto-detect the kind (ARCH) or the kind must be declared (PITFALLS); whether a raw root record is a pin target (ARCH yes, FEATURES no).
- **Recommendation:** store an explicit `target_kind` and mark by that kind only. In v2.4 allow commit and file manifest. A root record is reachable through its commit. Directory subtrees are out, and `pin add --help` says so. A manifest pin needs a path-to-hash helper (`slicefs hash <root>:<path>`), which FEATURES rates P3 and suggests deferring.

### D4. Temporary branch cleanup and default TTL
- **ARCH:** `ephemeral` flag plus a default TTL of 24 h. At mount start, after recovery, delete every ephemeral ref that is not the mount target. Replay a crashed temp mount's log before deleting it.
- **STACK:** an owner-mount flag; delete temp branches of a dead mount when the next mount takes the store lock.
- **FEATURES:** reap when the lock is free or the TTL passed; print the final hash at unmount; promote clears the TTL.
- **PITFALLS:** always an owner plus a default TTL (24 h); TTL counts from the last unmount or head move, not creation. Removal is an explicit registry record written before the GC root list is captured. A mounted ref never expires.
- **Open points:** the default TTL value; creation versus last-use for the TTL clock; whether a crashed temp mount's tail is replayed (ARCH yes, PITFALLS "decide").
- **Recommendation:** 24 h default, counted from the last unmount or head move. Replay the log first, then delete. Always write an explicit removal record. Print the state hash. Add promote.

### D5. TTL expiry model and clock safety
- **FEATURES / ARCH:** lazy. `gc_roots` skips an expired ref. The daemon writes the `RefDel` before each online GC, and offline `gc_report` before its mark. Document clock skew.
- **PITFALLS:** never lazy in readers. Expiry is an explicit synced record with one `now`, plus a clock high-water mark (do not expire if `now` is behind it). Write a tombstone first and keep the data one more GC cycle and at least an hour, so a clock jump can be undone. Test with an injected clock.
- **Recommendation:** adopt PITFALLS' explicit record with one `now`, plus the high-water guard. The full tombstone/undelete flow can start smaller, but a forward clock jump of years is irreversible data loss, so write the guard. Absolute `expires_at` (all agree).

### D6. Node ID scope
- **STACK:** per store, 16 random bytes in a new `FORMAT` header line made at `seed`. Weakness: a copied store directory shares the ID. Per-machine (a file in the user's config dir) is the alternative.
- **ARCH:** a `node <uuid>` line in `FORMAT` with a `compat` flag, made by `seed`. A copied store keeps it.
- **PITFALLS:** random per store, stored with the registry; never a hostname or MAC.
- **Disagreement:** the flag class (STACK: one `incompat` flag for the feature; ARCH: `compat node-id`), and the copy problem.
- **Recommendation:** per store, random, in `FORMAT`, covered by the single feature `incompat` flag (D9). Per-machine scope matters only once sync exists (DIST-01..03); the commit field is the same either way. Reversible before release.

### D7. Time in the commit hash
- **STACK:** Unix seconds (u64). The same tree, parent, second, node and message give the same commit ID.
- **ARCH:** `time_ms` (u64).
- **PITFALLS:** a timestamp in the hash makes every tick a new commit hash even for an identical tree, so "changed" must be decided by the tree hash.
- **Recommendation:** seconds (matches `format_unix_timestamp` and `created_at`). A commit is made only when the tree changed or the user asks.

### D8. Does every commit write a commit object?
- **ARCH:** yes: timer, unmount, `root commit`, replay recovery. One small `put_node` each. The head must be a commit for `mount` to find the tree.
- **FEATURES:** yes, but no change writes nothing and returns the current hash.
- **PITFALLS:** yes, with the tree-hash trap above.
- **Recommendation:** yes. Reversible. Document that timer commits are garbage at once (weak parents).

### D9. Format number, incompat flag, removing `snapshot` (ONE-WAY once released)
- **ARCH:** `FORMAT_NUMBER` 8 to 9, incompat. `SegmentReader` skips unknown types, so an old build would mount a v2.4 store and run GC without the refs.
- **STACK:** one `incompat` flag (for example `refs`) plus the node ID line; whether the number becomes 9 is the owner's call.
- **PITFALLS:** the flag is non-negotiable; registry decode errors are hard errors.
- **Snapshot removal:** all four agree to remove `SnapshotRecord`, `snapshots_by_*` and the `snapshot` CLI in the same phase that adds tags. FEATURES and PITFALLS tolerate a thin alias that calls the registry.
- **Recommendation:** bump to 9 with one `refs` incompat flag. Remove `snapshot` outright, with no alias. `root commit --snapshot`, `root list --kind tag`, `root delete`, `root clone` and `mount --root <tag>` replace it. Rewrite tests that name snapshots instead of patching them.

### D10. `mount <hash> --temp` CLI shape
- **ARCH:** `mount` takes `<mountpoint>` as its positional argument, so the literal shape cannot work. Candidates: `mount <mountpoint> --store S --temp <commit>` or `--commit <hash> --temp`.
- **FEATURES / STACK:** assume the issue shape and do not check the CLI.
- **Recommendation:** `--commit <hash> --temp`. Object hashes are always full length; short forms apply to ref IDs only. Reversible.

### D11. Per-root lock: now or with #92
- **ARCH:** a `flock` on `roots/<ref-id>.lock` now, so #92 changes only the store-lock part. The alternative is `store_lock_held` plus the last `RootUpdate.owner`.
- **STACK:** put the mounted ref ID in `mount.lock` content now; add the per-root `try_lock` file only with #92.
- **FEATURES:** store the mounted root ID in the `mount.lock` payload.
- **PITFALLS:** flock per UUID now. `delete`, expiry and `--temp` cleanup take it exclusive until their record is synced, because an `is_mounted()` check followed by an action is a race.
- **Conflict:** ARCH warns that `mount.lock` survives a crash and must not answer "is it mounted".
- **Recommendation:** flock per root now (ARCH + PITFALLS). It is a few lines, and it is the only safe basis for the delete/mount race and for temp-ref liveness. Deferring it under "no work before needed" means those two need another mechanism.

### D12. GC protocol for registry changes
- **ARCH:** create from a hash reads the target under `commit_lock` after `gc_begin_full`; copy the registry after `commit_cut`; run a closure check only for refs made from raw hashes.
- **PITFALLS:** capture the registry under the same exclusive gate hold as `gc_begin_full`, never lazily per partition. For raw-hash targets, publish the ref first, then verify by walking; if the walk fails, delete the ref. Verify-then-publish is rejected as a race. Also add a grace for objects of a just-deleted ref.
- **Disagreement:** which step runs first, verify or publish.
- **Recommendation:** needs a short spike in the GC phase. Default to PITFALLS' publish-then-verify with the frozen registry list from ARCH's lock rule.

### D13. Mark cost per ref
- **PITFALLS:** the mark walks every root in full, so 1,000 clones cost 1,000 walks. The test `snapshot_roots_cost_one_walk_each` records this as an accepted cost. Options: an exact visited set for fully walked subtrees, a prolly diff, or a documented limit.
- **ARCH:** accepts the cost.
- **FEATURES:** one visit per node via a visited set.
- **Recommendation:** measure first at 1, 100 and 10,000 refs sharing a 1M-inode state, then choose a fix or a documented limit. The owner decides whether the first release can ship with a limit.

### D14. Rehash over refs
- All agree: rehash rewrites every ref target, every commit's `tree`, and the commit IDs (parents first). A weak parent that is not live cannot be mapped.
- **Open:** what to write for an unmappable parent. ARCH keeps the old key as dangling. STACK says "unknown". FEATURES says clear or mark stale. PITFALLS says "pruned".
- **Recommendation:** keep the old key and tolerate it everywhere as "pruned"; never fail. Schedule rehash as its own phase beside the command phases.

### D15. `--auto-snapshot`
- **ARCH:** makes a tag at clean unmount.
- **PITFALLS:** one immutable tag per clean unmount grows without limit. Remove the option or make it a pin with TTL.
- **Recommendation:** make it a pin with a default TTL, or remove it. Reversible.

### D16. Names, IDs and display
- Allow duplicate names (issue #88). Resolution order: exact full ID, then exact name across the kinds the command accepts, then unique ID prefix. More than one match is "ambiguous" and lists candidates. Reject empty names, leading `-`, control characters, over 255 bytes, and names that parse as a UUID or a number. Normalize to NFC.
- UUIDv7 prefix trap (all agree): the first 8 hex digits are the clock for about 65 s. Researchers differ on the minimum prefix (STACK 8, FEATURES 4, PITFALLS 6).
- **Recommendation:** shortest-unique-prefix display, minimum 6 for input, full ID in `--json`. The default root is a registry property; `root delete` of it needs `--force`.

### D17. Request spool details
- All agree: separate `ctl/` spool, not the GC thread, per-request names, JSON, stale files removed at daemon start.
- **Minor conflict:** STACK uses `.req/.running/.result` with a 500 ms poll. ARCH uses `.req/.running/.res` with a 200 ms poll. Pick one in the plan.
- **PITFALLS goes further:** only commands that need mount memory (commit, clone `--commit`, delete of a held ref, GC) go through the daemon; create, pin add and tag of a hash could run offline if the registry has its own lock. That depends on D1.
- **Also open:** `--wal no-wal` mounts (refuse registry writes, or write the segment record directly); read-only mount refuses with a clear message; mode 0700 on `ctl/`.

### D18. Minor calls
- Hand-written UUIDv7 (all recommend) versus `uuid` with `v7` and `rng` (acceptable).
- Whether to delete the unused workspace deps `bincode`, `redb`, `tokio` (optional).
- Commit domain separation (`slicefs-commit-v1\0` prefix) versus an explicit `target_kind` only. The prefix is optional hardening once D3 is explicit.
- `root clone` of a mounted source: last committed state by default, `--commit` to commit first.
- `root list` and `pin list` read segments directly without the daemon (ARCH and FEATURES: yes).
- Extending a pin's TTL: `root set` versus re-add.

## Implications for Roadmap

Seven phases, matching ARCHITECTURE.md's build order and PITFALLS' ordering rule: GC from the registry lands with the registry, before any command can make a second ref. Phase numbers are relative; the roadmapper renumbers.

### Phase 1: Registry, commit objects, format 9, tags replace snapshots
**Rationale:** Everything depends on it, and it carries the milestone's crash-safety risk.
**Delivers:** `commit.rs`, `registry.rs`; `RootUpdate` v2 with checkpoint, `RefPut`, `RefDel`; `StoreState` and one replay function; commit object and seed written in `finish_inner` under `commit_lock`; `seed` makes the default branch and node ID; format 9 with the `refs` flag; every root collector reads `Registry::gc_roots`; `SnapshotRecord`, `snapshot_roots` and the `snapshot` CLI removed; tag mount reuses the old snapshot mount path.
**Avoids:** P1, P6, P7, P10, P13, P19, P20.
**Resolve first:** D1, D6, D7, D8, D9.

### Phase 2: GC hardening for refs
**Rationale:** Make the mark correct for every ref kind and every interleaving before commands create refs freely.
**Delivers:** explicit `target_kind` roots; frozen registry capture with `gc_begin_full`; closure check or publish-then-verify for raw-hash targets; expiry as an explicit record with one `now` and a high-water guard; missing-commit error that names the ref; registry epoch in the `skip_due_gc` test; benchmark of mark cost at 1 / 100 / 10k refs.
**Avoids:** P2, P3, P4, P5, P12, P17.
**Resolve first:** D3, D5, D12, D13.

### Phase 3: Offline root and pin commands
**Delivers:** `root create / list / set / unset / clone / delete`, `pin add / list / rm` through `append_registry_segment` (no rotation, so a pending log survives); strict selector resolution; shortest-unique-prefix display; UUIDv7 helper; TTL parser; delete refuses the mounted, default or last root without `--force`; `--json` with a schema version.
**Avoids:** P11, P14, P15, P22, P25, P26.
**Resolve first:** D11, D16.

### Phase 4: Mount, write log owner, temp branches
**Rationale:** The write log has no root identity today. This is the highest-risk integration after Phase 1.
**Delivers:** `mount --root`, `--commit <hash> --temp`, per-root flock, owner ref and head commit in `RootUpdate`, `recover_pending_log`, `switch_base` before the first op, tag read-only mount, temp-ref sweep with default TTL, orphan reaping, promote to branch, `--auto-snapshot` decision.
**Avoids:** P8, P10, P16, P28.
**Resolve first:** D4, D10, D15.

### Phase 5: `root commit` and `--snapshot`
**Delivers:** shared commit function (objects, sync, record, sync), CAS head move, offline `root commit` (recover a leftover log, then commit), `--snapshot` (tag from the commit just returned), idempotent no-change reply.
**Avoids:** P7, P13.

### Phase 6: `ctl/` spool for live operations
**Delivers:** `ctl.rs` client and thread (separate from the GC thread), JSON op set, heartbeat reuse, stale cleanup, flock-first online/offline decision, read-only mount refusal, live acceptance for #88-#91.
**Avoids:** P9, P10, P21.
**Resolve first:** D17.

### Phase 7: Rehash over refs, crash model, docs
**Delivers:** rehash translating commits, tags and pins (parents first, dangling parents kept as pruned); `write_switch_segment(base, registry)`; extended crash model and `crash.yml` rounds with create, clone, pin, delete, commit and kill during a request; `docs/design/registry.md`, `store-format.md`, `write-log.md`, `docs/user/limits.md`.
**Avoids:** P20, P23.
**Resolve first:** D14.

### Phase Ordering Rationale
- Registry, then collectors, then commands, then mount, then live ops: no ref may exist that GC cannot see.
- Offline commands come before mount: `append_registry_segment` needs no FUSE and gives a testable path.
- The write-log owner work (Phase 4) precedes `root commit` (Phase 5), because an offline commit on a dirty log is the replay path.
- The live spool is last: it is a transport over finished operations, and #87 will replace it.
- Rehash needs only Phases 1-2 and can run beside Phases 3-5.

### Research Flags
Needs deeper research (`/gsd-plan-phase --research-phase <N>`):
- **Phase 1:** record layout and lock rule; whether `wal/buffered.rs` strategies sync non-`Op` records (not verified).
- **Phase 2:** spike on the GC race protocol (D12) and the mark-cost fix (D13).
- **Phase 4:** spike on reusing `start()` for `recover_pending_log` without FUSE; cross-root crash matrix.
- **Phase 6:** small design review of spool names, timeouts and `--wal no-wal`.

Standard patterns (skip research): Phase 3, Phase 5, Phase 7.

## Confidence Assessment

| Area | Confidence | Notes |
|------|------------|-------|
| Stack | HIGH | Repo read, crates.io versions checked; RFC 9562 layout from memory; `uuid` v7 build not tried. |
| Features | MEDIUM-HIGH | Git, ZFS, btrfs and restic behavior is well known; Kopia and Dolt GC details MEDIUM; fit with internals read from PROJECT.md and a file listing only. |
| Architecture | MEDIUM | Today's code is HIGH; the new design is a proposal; node ID place and `mount --temp` shape are LOW. |
| Pitfalls | HIGH for code facts, MEDIUM for prior art and fixes | Nothing was run; clock and tombstone rules are design reasoning. |

**Overall confidence:** MEDIUM-HIGH. The shape and stack are settled across all four files. None of the open decisions blocks starting Phase 1 once D1 and D6-D9 are answered.

### Gaps to Address
- Sync behavior of `wal/buffered.rs` strategies for non-`Op` records: check in Phase 1 planning.
- Registry checkpoint size at 10k refs is an estimate (about 100-150 B per ref): measure in the Phase 2 benchmark.
- Lock rank for the registry lock and the per-root lock: add to the debug rank checker before first use.
- Clone of a mounted source shares inode numbers with the source: harmless in v2.4; note for #92 and sync.
- Dolt, IPFS and Perkeep GC concurrency details are MEDIUM, and no authoritative IPFS pin-versus-GC race write-up was found.

## Sources

### Primary (HIGH confidence)
- Repository code read on 2026-11-29: `crates/metadata`, `crates/slicefs-cli`, `crates/chunk-store/src/mark.rs`, `docs/design/{store-format,write-log,chunk-store,metadata-maps}.md`.
- GitHub issues #86, #88, #89, #90, #91.
- crates.io API: `uuid` 1.29.3, `getrandom` 0.4.3, `humantime` 2.4.0, `jiff` 1.0.3.

### Secondary (MEDIUM confidence)
- git, OpenZFS, btrfs, restic, Dolt, Perkeep and Nix documented behavior, from established knowledge (not re-fetched).
- git-gc docs and lore thread on the gc-vs-ref-update race; containerd GC and leases; IPFS pinning docs.
- RFC 9562 UUIDv7 layout (from memory).

### Tertiary (LOW confidence)
- Kopia pin behavior (community posts only).
- Registry checkpoint size at 10k refs (estimate).

---
*Research completed: 2026-11-29*
*Ready for roadmap: yes (after the owner answers D1, D6-D9, or accepts the roadmap defaults)*
