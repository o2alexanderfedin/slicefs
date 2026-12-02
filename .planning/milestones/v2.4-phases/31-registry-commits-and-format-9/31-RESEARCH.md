# Phase 31: Registry, commits and format 9 - Research

**Researched:** 2026-11-29
**Domain:** Rust workspace (crates `metadata`, `chunk-store`, `slicefs-cli`): crash-safe segment records, content-addressed commit objects, a ref registry, GC roots, store header
**Confidence:** HIGH for facts about today's code (read this session); MEDIUM for the proposed layouts (recommendations, nothing built or run)

Tag rules used below: `[VERIFIED: path:lines]` means I opened the file with `Read` this session (a quote or a value follows when the claim is a discrete value). `[CITED: path:lines (grep/sed)]` means I saw the line in grep or sed output only: re-read it before you edit. `[ASSUMED]` means training knowledge or my own proposal. Every record layout, type number and API name in this file is a recommendation (`[ASSUMED]` by nature); the planner may change them (CONTEXT: "Exact record type numbers, field order and the replay function shape" are Claude's discretion).

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions

### Owner decisions (from milestone definition, not reopened)
- Registry checkpoint travels as one CRC-framed record inside each `RootUpdate`; between commits, changes are `RefPut` / `RefDel` records, synced before the call returns under every `--wal` strategy (D1).
- Format 9, no migration, no compat work, no alias for removed commands; a store of format 8 or older is refused (D9 and the standing no-compat rule).
- Pins target commits only (D3), so every ref target is a commit hash; no `target_kind` field is needed.
- Per-root flock (`roots/<id>.lock`) is in scope for the milestone (D11); this phase needs it only if a code path here must decide "mounted"; otherwise it lands in Phase 33.

### Decided autonomously
- [Commit object] Q: "Commit record layout?" -> Selected: "versioned canonical binary: version byte, tree hash (32 B), parent count + parent hashes, time u64 Unix seconds, node ID (16 B), optional message (length-prefixed UTF-8)" - format can change freely under the no-compat rule.
- [Commit object] Q: "Domain separation for commit bytes?" -> Selected: "a fixed `slicefs-commit-v1\0` prefix inside the encoded object so a commit never decodes as another object kind" - internal encoding, cheap to change before release.
- [Commit object] Q: "Where is the commit written?" -> Selected: "in `finish_inner` under `commit_lock`, as one `put_node`, before the `RootUpdate` seed that names it" - local to the commit path.
- [Commit object] Q: "Unchanged-tree check?" -> Selected: "compare the new tree hash with the parent commit's tree hash; equal means no object and no record, return the current commit hash" - local logic.
- [Registry] Q: "In-memory shape?" -> Selected: "`BTreeMap<RefId, RefEntry>` in a pure `registry.rs` in the `metadata` crate; soft limit about 10k refs, measured in Phase 32" - no whole-map concern at this size; prolly map is FUT-04.
- [Registry] Q: "Ref ID generation?" -> Selected: "hand-written UUIDv7 (48-bit ms time + random), no new crate" - internal helper.
- [Registry] Q: "Registry decode failure?" -> Selected: "hard error: mount and GC refuse; never skip" - required by success criterion 3 and GC-01.
- [Format] Q: "Node ID?" -> Selected: "16 random bytes made at `seed`, stored as a `node <hex>` line in `FORMAT`" - D6.
- [Format] Q: "Default branch?" -> Selected: "`seed` makes one branch at an empty-tree commit and records it as the default (a registry property)" - cheap to change.
- [Snapshots] Q: "How to remove snapshots?" -> Selected: "delete `SnapshotRecord`, `snapshot.rs` (both crates), `snapshot_roots`, the `snapshot` CLI and `--auto-snapshot` outright; rewrite snapshot tests as tag tests; a tag mount reuses the old read-only snapshot mount path" - D9, D15.
- [GC roots] Q: "Root collection?" -> Selected: "one `Registry::gc_roots()` that returns the target commit of every live ref plus the mounted state; the mark marks each commit object and its tree, never its parents; every GC path (online, background, offline `gc`, `gc --full`, rehash, scrub) calls it; delete the old collectors so the compiler finds callers" - P1 avoidance.
- [WAL] Q: "Sync of registry records?" -> Selected: "append and sync directly (return errors), not through the batched `Op` path; research must confirm how `wal/buffered.rs` and the strategies treat non-`Op` records" - research flag from the summary.
- [Readers] Q: "Missing parent?" -> Selected: "read as 'pruned' in mount, scrub and any log walk; never a damage report" - CMT-03.

### Claude's Discretion
- Exact record type numbers, field order and the replay function shape (`StoreState`).
- Test layout: a registry fixture with one ref of each kind, run through every GC path.

### Deferred Ideas (OUT OF SCOPE)
- Registry as a prolly map (FUT-04).
- Pins on file manifests or subtrees (FUT-01, FUT-02).

Not in this phase (from the Phase Boundary): root/pin CLI commands (Phase 33), `mount --root`, temp branches and write-log owner (Phase 34), frozen registry capture and publish-then-verify (Phase 32), `ctl/` spool (Phase 35), rehash over refs (Phase 36).
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| CMT-01 | Each commit writes an immutable, content-addressed commit object (tree hash, parents, time in Unix seconds, node ID, optional message) | "Commit object" layout; `finish_inner` placement (Finding F4, Pattern 2) |
| CMT-02 | A commit whose tree hash equals its parent's writes nothing and returns the current commit hash | Open Question OQ1: the log generation must still be closed; `write_log_tests.rs:56` |
| CMT-03 | Parent links are weak: GC marks a commit but never follows parents; readers treat a missing parent as "pruned" | `Registry::gc_roots` puts the commit in `file_roots` and its tree in `meta_roots` (verified mark code); no reader in this phase follows parents |
| REG-01 | Ref registry outside the metadata tree: UUIDv7 ID, kind, target commit, creation time, optional parent, properties | `RefEntry` layout, `Registry` API |
| REG-02 | Whole registry is one CRC-framed checkpoint inside each `RootUpdate`; changes between commits are `RefPut`/`RefDel`, synced before return under every `--wal` strategy | `RootUpdate` v2, WAL findings F1-F3, `put_ref`/`del_ref` flow |
| REG-03 | Format 9; `seed` makes node ID and one default branch; older format refused | Header section (`node` line, `refs` flag, M2/M3/M17/new arm) |
| REG-05 | Snapshots removed; tags replace them | Snapshot deletion inventory; tag tests at registry level |
| GC-01 | Every GC (online, background, offline `gc`/`gc --full`, rehash, scrub) gets roots from one registry function; GC refuses if the registry did not load whole | Collector table, `GcRoots` two-list shape, hard-error reader |
</phase_requirements>

## Project Constraints (from CLAUDE.md and owner memory)

There is no `./CLAUDE.md` in the repository. Constraints that apply (global `~/.claude/CLAUDE.md` and the owner's memory index):
- "Avoid doing things with little to no value." Prefer the smallest change that meets a requirement (for example thin loader wrappers over 83 test call-site edits; see F13).
- No store backward compatibility, no migration, no alias for removed commands (memory: `no-store-backward-compat`, REG-03).
- Do no work before it is needed (memory: `no-work-before-needed`): no expiry logic, no flock, no selector code in this phase.
- RAM stays bounded; never a whole file in RAM (memory: `no-whole-file-in-ram`). The registry is the accepted O(refs) exception (D2, soft limit about 10k refs).
- Linux FUSE tests run in Docker (OrbStack) via `scripts/docker-linux-test/run.sh`; never mount anything on the macOS host (task constraint, memory `docker-linux-fuse-testing`).
- Keep waits short in tests; no long Boost runs (memory `test-time-budget`).
- Reversible tech choices: decide and report; one-way doors are asked (memory `delegates-reversible-choices`). This file marks which is which.
- Never mention licensing in public GitHub text (memory `no-license-in-issues`): irrelevant here, but keep it out of any doc the plan writes.
- Parallel or background agents use their own git worktree (memory `use-worktrees-for-agents`); `.planning/config.json` has `use_worktrees: false` and `parallelization: true`, so the planner must keep wave plans that touch the same file (`store.rs`, `header.rs`) serial.

## Summary

Phase 31 adds a registry of refs to the segment files, a commit object to every commit, format 9, and one root function for GC, and it deletes snapshots. The crash-safety risk of the milestone sits here. Seven facts in today's code decide the design, and four of them contradict or refine the CONTEXT text. They are collected in "Findings that change the plan" (F1-F13). The most important:

- **WAL sync (F1).** `PerOpWal::log_mutation` syncs non-`Op` records, but `FlushOnFsyncWal` and `PeriodicWal` use the trait default `log_mutation` (`append` then `write_out`), and `BufferedLog::write_out` writes nothing below 4 MiB and never syncs. So the safe path for a registry record is `append`, `write_out`, `flush_and_sync`, with the error returned. `log_wal_entry` swallows errors today and must not be used.
- **`--wal no-wal` persists no root at all today (F2).** `NoWal` has no segment; `cut()` gives `None`, so `finish_inner` takes the "log with no generations" branch, where `log_wal_entry` and `rotate` do nothing. Criterion 3 ("synced ... also under `--wal no-wal`") therefore needs `create_wal(NoWal)` to give a strategy that still writes non-`Op` records. A separate "new segment at max id + 1" writer is unsafe while a segment WAL is live.
- **The reader cannot refuse (F3).** `SegmentReader::next` returns the `None` from `parse_*`, so a CRC-valid record that fails to decode ends the iteration exactly like a torn tail. A new `SegmentEntry::Bad` variant (or equivalent) is needed so replay can return a hard error.
- **CMT-02 versus the write-log cut (F4/OQ1).** `begin_commit` cuts the log before any tree hash exists, and old segments are deleted only when a root segment is written. `write_log_tests.rs:56` asserts two segment files after commits that change nothing. "No record" can only mean "no commit object and no head move"; the root segment with the unchanged head must still be written. This goes to Open Questions with a recommendation.
- **Two root lists (F5).** A commit object is a file value, not a root record. `gc_on_open_store`, its partitioned fallback and `scrub_objects` take only meta roots today. `Registry::gc_roots` must return `{meta_roots, file_roots}` and these signatures change.
- **Rehash needs a minimum (F6).** A commit embeds the tree key, so a root-only rehash plus its final full GC would leave the head naming a deleted tree. Phase 36 owns "rehash over refs", so the minimum for Phase 31 goes to Open Questions.

**Primary recommendation:** Build `commit.rs` and `registry.rs` as pure modules; make `RootUpdate` v2 one record `[version, owner, commit, tree root, registry checkpoint]`; add `RefPut`/`RefDel`; replace the two segment loaders by one `scan_store` returning `StoreState` (keep the old function names as thin wrappers so about 80 test call sites do not change); change `NoWal` to keep non-`Op` records; write the commit object in `finish_inner` before the seed; give `DictMetadataStore` setters (not constructor arguments) for refs so the 118 `new(` and 115 `load_from_root(` call sites stay as they are.

## Findings that change the plan

**F1. WAL strategies and non-`Op` records (open question of the Phase 31 flag: answered).**
- `PerOpWal::log_mutation` syncs non-`Op` records: [VERIFIED: crates/metadata/src/wal/per_op.rs:257-261] `let lsn = self.append(entry)?; self.write_out(lsn)?; if !matches!(entry, WalEntry::Op { .. }) { super::sync_current(&self.writer, |_| Ok(()), || {})?; }`. This syncs only the current segment, not the segments left behind by a cut (`Behind`).
- `FlushOnFsyncWal` and `PeriodicWal` do not override `log_mutation` (they forward `append`, `write_out`, `flush_and_sync`, `rotate`, `cut`, `install_root` to `BufferedLog`); the trait default is `append` then `write_out` [VERIFIED: crates/metadata/src/wal/mod.rs:100-103 `fn log_mutation(&self, entry: &WalEntry) -> Result<(), WalError> { let lsn = self.append(entry)?; self.write_out(lsn) }`]. `BufferedLog::write_out` [VERIFIED: crates/metadata/src/wal/buffered.rs:164-169]: `if self.pending.lock().bytes <= BUFFER_CAP_BYTES { return Ok(()); }`. So a `RefPut` logged through `log_mutation` is only held in RAM (4 MiB cap) under both buffered strategies. The same holds today for `SnapshotRecord` (`create_snapshot` -> `log_wal_entry`): it is a latent durability bug under buffered strategies, and the snapshot code goes away in this phase anyway.
- `DictMetadataStore::log_wal_entry` swallows the error: [VERIFIED: crates/metadata/src/store.rs:670-678] it calls `self.note_wal_failure(&e)` and returns `()`.
- **Right path:** a new `WalStrategy::log_durable(&self, entry) -> Result<(), WalError>` whose default is `append`, `write_out`, `flush_and_sync` (`flush_and_sync` also settles segments left behind by a cut, and writes the held records out). No strategy needs an override except `NoWal` (F2). The store method refuses while the log is marked failed: [VERIFIED: store.rs:566-570] `flush_wal` already returns `Err(... "an earlier write-log append failed; nothing is durable until the next commit")` when `wal_fail_seq != wal_fail_cleared`; `put_ref`/`del_ref` must do the same check first (a record after a torn record cannot be read back).

**F2. `NoWal` writes nothing, not even a root.**
- [VERIFIED: crates/metadata/src/wal/no_wal.rs:10-25] `NoWal` implements only `append` (`Ok(Lsn(0))`), `write_out`, `flush_and_sync`, `shutdown`, all `Ok`. The trait defaults [VERIFIED: wal/mod.rs:113-115, 122-124, 131-133]: `rotate` -> `Ok(())`, `cut` -> `Ok(None)`, `install_root` -> `Ok(())`.
- [VERIFIED: store.rs:1310-1331] with `cut == None`, `finish_inner` calls `self.log_wal_entry(&WalEntry::RootUpdate { root: root_digest })` (a no-op for `NoWal`) and `wal.rotate(&seed)` (a no-op). So no `RootUpdate` is ever written under `--wal no-wal`: after unmount the next mount loads the root of `seed`. [VERIFIED: crates/slicefs-cli/src/mount.rs:306-312] `"no-wal" => WalConfig::NoWal`; [VERIFIED: wal/mod.rs:430] `WalConfig::NoWal => Ok(Box::new(NoWal))`.
- Criterion 3 asks for a synced registry record "also under `--wal no-wal`". **Recommendation (reversible, Claude's discretion; confirm in OQ2):** keep the unit struct `NoWal` for pure in-memory tests, and make `create_wal(WalConfig::NoWal, ...)` return a `PerOpWal` constructed with `log_ops: false` (its `append` of an `Op` returns `Ok(Lsn(0))` and queues nothing; `cut`, `install_root`, `log_durable` work as for `PerOp`). Then "no-wal" means "no request records", which matches the CLI help text, and roots and registry records are persisted. Update `docs/user/limits.md:42` and the `cli.rs:68` help line.
- **Do not** write registry records to a separate "segment at max id + 1" while a segment WAL is live. [VERIFIED: wal/mod.rs:280-286, 296-321] a cut creates segment `loc.1 + 2` and reserves `loc.1 + 1` as `root_id`; [CITED: segment/writer.rs:112-116 (sed)] `SegmentWriter::new` opens with `.create(true).truncate(true)`. A segment appended at `max + 1` has exactly the reserved root id (truncated by `write_root_segment`), and the second one collides with the cut's next segment. That path is safe only offline (Phase 33's `append_registry_segment`), which is not in this phase.
- Directory sync: [CITED: crates/metadata/src/segment/writer.rs:112-130 (sed)] `SegmentWriter::new` does not sync the directory, and `create_wal` does not either. After a cut, `write_root_segment` syncs the directory [VERIFIED: wal/mod.rs:359-362]. A registry record that is the first record of a fresh mount segment is therefore durable against a daemon crash but not proven against power loss until a directory sync. Recommendation: sync the `segments/` directory once in `load_store_with` after `create_wal` (one call; cheap).

**F3. A decode failure cannot be told from a torn tail.**
- [VERIFIED: segment/reader.rs:97-104] `Some(RecordType::RootUpdate) => return SegmentEntry::parse_root_update(&payload)`, and `parse_root_update` [VERIFIED: segment/mod.rs:534-538] returns `None` when `payload.len() < KEY_BYTES`. An iterator `None` ends the segment silently. `None => continue` skips unknown types [VERIFIED: reader.rs:103].
- Needed: a variant `SegmentEntry::Bad { record_type: u8, reason: String }` (a CRC-valid, in-sequence record that does not decode). The reader yields it; `scan_store` returns `Err` on it. Keep skipping the legacy type 0x01 only. Type 0x03 (`SnapshotRecord`) becomes retired: treat it and any other unknown type as `Bad` (format 9 builds never write one, and an older or newer build is refused by the format number first).
- To keep the reader cheap, the reader yields raw payloads for the new records (`RootUpdate` keeps `registry: Vec<u8>` bytes, `RefPut(Vec<u8>)`, `RefDel([u8;16])`), and the decode of a checkpoint happens in `scan_store`, where it can return `Err`.
- Memory: a checkpoint is read into one `Vec<u8>` (at most `MAX_PAYLOAD` = 64 MiB [VERIFIED: segment/mod.rs:388]; about 1.5 MB at 10k refs). This is the accepted O(refs) cost of D1/D2.

**F4. Where the commit object is written.** [VERIFIED: store.rs:1272-1273] `let root_digest = w.put_node(&root_bytes); w.result().map_err(...)?;` then trees are installed (1277-1286), then `begin_put_sync`, `begin_commit_sync`, `cs.sync()` (1295-1299), `pre_root_sync` (1302-1305), then the seed (1310). Put the commit object with the same `NodeWriter w` right after `root_digest` and before `w.result()`: it is then covered by the existing sync and by the existing error path, and it is durable before the seed names it. `CommitStats` must not count it (`commit_counter_tests.rs:57` asserts `stats.nodes_written == t.apply.nodes_written + 1` [CITED: grep]).

**F5. `gc_roots` returns two lists and signatures change.** [CITED: gc/mod.rs `mark()` lines 133-160 (sed)]: `file_roots` keys go into the key sorter and are opened with `for_each_file_object`; `meta_roots` are walked with `for_each_referenced`. A commit is a file value (`put_node` -> `put_value`) so its key belongs in `file_roots`; `commit.tree` belongs in `meta_roots`. Today: [VERIFIED: slicefs-cli/src/gc.rs:110-114, 124, 144] `gc_on_open_store(cs, roots: &[ObjectKey], full)`, the partitioned fallback `Ok((roots.to_vec(), Vec::new(), b))`, and `live_objects_exact(cs, roots, &[], no_stop)` pass no file roots. `scrub_objects(cs, roots: &[ObjectKey], found)` [CITED: gc/mod.rs:425-429 (sed)] takes none either. All of these change to take `&GcRoots` (or two slices). `OnlineGc::new(cs, meta_roots, file_roots)` and `live_objects_exact*` already take both and need no change [CITED: gc/mod.rs:45-51, 511-512 (sed)].

**F6. Rehash would break the head.** [VERIFIED: rehash.rs:262-263] after the switch, `let roots: Vec<_> = std::iter::once(new.current).chain(new.snapshots.iter().map(|s| s.root)).collect(); let freed = gc::gc_on_open_store(&cs, &roots, true)?;`. A commit object embeds the tree key under the old hash; a root-only rehash leaves the head naming a tree that the full GC then deletes. See OQ3.

**F7. Offline `slicefs gc` runs a segment "compactor" today.** [VERIFIED: gc.rs:198-200] `let gc = GarbageCollector::new(segs_dir); let stats = gc.run_gc(&mut io, &roots)`. [CITED: gc/mod.rs:570-577 (sed)] `run_gc` ignores `io` and `roots` and calls `run_gc_inner`, which calls `compact_segment` on every segment; [CITED: gc/mod.rs `run_gc_inner` (sed): `let compact_id = seg_id + 100_000; // temp id for compacted output`] it writes a copy of each segment under id + 100000 and does not delete the original. `compact_segment` has an exhaustive `match` on `SegmentEntry` [CITED: compaction.rs:50-76 (cat)]. `spawn_background_gc` [VERIFIED: gc/background.rs:94-100] never fires (`orphan_count = 1`) and calls `store.snapshot_roots()`. Recommendation (reversible): delete `compaction.rs`, `GarbageCollector`, `spawn_background_gc`/`GcHandle`, the `segment_gc` field of `Started` in `mount.rs`, and the tests `gc_tests.rs` compaction cases and `crash_recovery_tests.rs:195` use. This removes two of the "collectors", removes a path that copies registry records into higher segment ids, and needs no new arms. Fallback if the owner wants them kept: add arms and call `gc_roots` in `background.rs:99`.

**F8. The CONTEXT says "tree hash (32 B)"; the real key is 33 bytes.** [VERIFIED: crates/slicefs-traits/src/key.rs:4-10] `pub const TAG_BYTES: usize = 1;`, `pub const DIGEST_BYTES: usize = 32;`, `pub const KEY_BYTES: usize = TAG_BYTES + DIGEST_BYTES;`. The tag names the hash, so the commit must store the 33-byte `ObjectKey` (rehash and the SHA-256 option depend on the tag). Read "32 B" in CONTEXT as "a full key".

**F9. `seed` imports a tree; "empty-tree commit" does not apply to it.** [CITED: seed.rs:90-114 (sed): `run_seed_with_salt` builds the tree from `source_dir`, calls `meta_store.commit()`, then writes `RootUpdate`]. The first commit of the default branch has the imported tree (an empty directory gives an empty-root tree). The "empty-tree commit" in CONTEXT is `root create` (Phase 33). Recommend: seed makes the default branch at its first commit with no parent. See OQ4.

**F10. No tag can be created or mounted by a CLI command in Phases 31-33; the CONTEXT line "a tag mount reuses the old read-only snapshot mount path" is Phase 34 work.** [VERIFIED: ROADMAP.md:207] "No user command makes a second ref before Phase 33, and no tag can be mounted before Phase 34, so the criteria of Phases 31 and 32 are seen through `seed`, mount, `gc`, scrub, the removed `snapshot` command and registry-API tests." Phase 31 deletes `--snapshot` and `StartArgs.snapshot_ref` ([VERIFIED: mount.rs:387-388, 468, 502-515]); the code block that loads a second `DictMetadataStore::load_from_root` on a root and adds `MountOption::RO` is small and stays in git history for Phase 34. Tag tests are registry-API tests plus `load_from_root(commit.tree)` and a GC run. OQ5.

**F11. Format 8 was never released.** [VERIFIED: docs/design/store-format.md:3-5] "The format is not frozen yet"; [VERIFIED: store-format.md:360] M17: "The format number is 7 (a store of release v2.3.0)". So format 8 exists only in development builds, and "refused with a clear message" is for those builds. A number bump to 9 is still the owner's rule (REG-03). The number alone makes an older build refuse [CITED: header.rs `parse` (sed): `n if n > FORMAT_NUMBER => return Err(refuse(msg_newer(store, n)))`], and criterion 1 asks for the `incompat` flag as well; the policy [CITED: store-format.md "Rule for later phases: a new setting line always comes with a flag" (sed)] needs a flag for the `node` line. Add both (cost: one `KNOWN_FLAGS` entry and one pairing rule).

**F12. Constructor fan-out.** 118 `DictMetadataStore::new(` and 115 `load_from_root(` call sites and 58 `set_wal(` [CITED: grep -c over crates]. Keep both constructors unchanged; add `&self` setters like `set_pre_root_sync(&self, ...)` [VERIFIED: store.rs:557-559]. A store with no refs attached is "detached": see Architecture, Pattern 6.

**F13. Test fan-out and low-churn wrappers.** `load_store_from_segments(` / `scan_store_with_log(` / `load_store_with_log(` have 83 call sites in 21 test and source files [CITED: grep]. About 60 of them destructure `(root, _)` or `(_, _, log)`. If the old names stay as three-line wrappers over the new `scan_store` (second element `Registry` instead of `Vec<SnapshotEntry>`, first element the tree root `head.root`), those sites compile unchanged. Only the sites that use the snapshot list change (`rehash_tests.rs`, `snapshot_switch_gc_tests.rs`, `replay_memory_tests.rs:136-139`, `tests/common/mod.rs:51-54`, `write_log_tests.rs:72-77`). Production code uses `StoreState` directly. This is a planner call; ARCHITECTURE.md asked for one `StoreState` type without wrappers.

## Architectural Responsibility Map

Single-process library plus CLI; "tiers" are crates and layers.

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| Commit object encode/decode/write/read | `metadata` (`commit.rs`, pure + `NodeWrite`/`NodeRead`) | - | No FUSE knowledge; testable without a mount |
| Registry data model, checkpoint codec, `gc_roots` | `metadata` (`registry.rs`, pure) | - | Same; `gc_roots` needs only `NodeRead` |
| Record types, `StoreState`, replay | `metadata::segment` | `metadata::wal` (writing) | One replay function; writers keep the CRC frame |
| Durable `RefPut`/`RefDel`, head move at commit | `metadata::store` (`commit_lock`) | `metadata::wal` (`log_durable`) | Same lock as the commit; no FUSE gate needed |
| Node ID line, `refs` flag, format number | `slicefs-cli::header` | `seed.rs` | Store header lives in the CLI crate |
| Mount: find tree from head commit, attach registry | `slicefs-cli::mount` | `metadata::store::attach_refs` | Mount already owns store load |
| GC roots at every GC path | `metadata` (`Registry::gc_roots`) | `slicefs-cli` gc/online_gc/scrub/rehash callers | One function, many callers (GC-01) |
| Snapshot removal | both crates | scripts, CI, docs | Compiler finds code callers; scripts need a grep |

## Standard Stack

### Core
No new crate. [CITED: crates/metadata/Cargo.toml dependencies (sed)] `slicefs-traits`, `chunk-store`, `prolly`, `thiserror`, `tracing`, `libc`, `crc32c = "0.6"`, `parking_lot`; dev: `proptest`, `tempfile`, `chunk-store` with `test-hasher`.

| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `crc32c` | 0.6 (already used by `frame_record`) | CRC of every record frame | One crash-safety story; do not add an inner CRC |
| `thiserror` | workspace 2 | typed `RegistryError`, `CommitError` | already the error style |
| `proptest` | workspace 1 (dev) | round-trip and "never panic on garbage" tests for decoders | already a dev-dependency of `metadata` |
| `tempfile` | workspace 3 (dev) | store dirs in tests | already used |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| hand-written UUIDv7 (decided) | `uuid` crate with `v7` | decided: no new crate; the helper is about 20 lines over an injected `(ms, [u8;10])` |
| `bincode` (in `[workspace.dependencies]`, unused) | - | do not start using it for objects or records (SUMMARY.md) |
| `/dev/urandom` read inside `metadata` | injected randomness | keep `metadata` pure: the CLI supplies random bytes (`content.rs:124` `random_salt` reads `/dev/urandom` [CITED: grep]) |

**Installation:** none.

**Version verification:** no package is added, so no registry check applies.

## Package Legitimacy Audit

None. This phase installs no external package, so the Package Legitimacy Gate (`gsd_run query package-legitimacy check`) has nothing to check. Packages removed from consideration: none. Packages flagged `[SUS]`: none. If a plan adds a crate (for example `getrandom`, `uuid`), it must run the gate first and gate the install behind `checkpoint:human-verify`; the owner decision says no new crate.

## Architecture Patterns

### System Architecture Diagram

```
                    seed (CLI)                                   mount (CLI)
 FORMAT: slicefs-store 9 + node <hex> + incompat refs  <----  header::check (node line -> node_id)
        |                                                          |
        v                                                          v
 DictMetadataStore (detached)  --attach_refs(owner,node,registry)-->  scan_store(segments/) -> StoreState
   commit() -> finish_inner                                           { head{owner,commit,root}, registry, log }
        |                                                                   |
        |  [under commit_lock = PreparedCommit._serial]                     |  hard Err on Bad record / bad checkpoint
        |  1 put root record  -> root_digest                                |  read_commit(head.commit).tree == head.root ?
        |  2 tree == head tree ?  yes: keep head, no commit object          v
        |                         no : put commit object (parents=[head])   load_from_root(head.root); set_wal; replay log
        |  3 install trees, sync chunk store, pre_root_sync
        |  4 seed = RootUpdate v2{owner,commit,root,checkpoint(registry copy, owner.target=commit)}
        |  5 wal.install_root(cut, seed)  (or rotate when cut == None)
        |  6 in-memory head, last_root, registry updated
        v
 segments/segment-N.seg   RootUpdate(v2) | RefPut | RefDel | Cut | Op ...
        ^
        |  put_ref/del_ref (live): commit_lock -> refuse if wal failed -> wal.log_durable(rec)? -> registry.lock() apply -> epoch++
        |
 GC paths -------------------------------------------------------------------------------------------
  online (filesystem.rs gc_start_with) ----+
  offline gc / gc --full (gc.rs gc_report) -+--> one root function --> GcRoots{meta_roots=[tree...], file_roots=[commit...]}
  rehash (rehash.rs step 6) ----------------+                              |
  scrub (scrub.rs)  ------------------------+                              v
                                                       mark(): file_roots -> for_each_file_object; meta_roots -> for_each_referenced
                                                       (parents of a commit are never read)
```

### Recommended Project Structure
```
crates/metadata/src/
  commit.rs          NEW  Commit, encode/decode (prefix, version), write_commit(NodeWrite), read_commit(NodeRead)
  registry.rs        NEW  RefId (UUIDv7), RefKind, RefEntry, Registry (BTreeMap), checkpoint codec, apply_put/apply_del, gc_roots, epoch
  segment/mod.rs     MOD  RecordType::{RefPut=0x05, RefDel=0x06}, RootUpdate v2, SegmentEntry::Bad, StoreState, scan_store (+ wrappers)
  segment/reader.rs  MOD  yield raw payloads / Bad instead of returning parse None
  segment/switch.rs  MOD  write_switch_segment(dir, head, registry); tests rewritten
  segment/compaction.rs  DEL (F7)
  wal/mod.rs, per_op.rs, buffered users  MOD  WalEntry::{RootUpdate(Box<RootState>), RefPut(Vec<u8>), RefDel([u8;16])}, log_durable, NoWal change
  store.rs           MOD  RefState (owner, node_id, last_commit, registry, epoch), attach_refs, put_ref/del_ref, finish_inner, gc_roots; snapshot code DEL
  snapshot.rs        DEL
  gc/background.rs, GarbageCollector in gc/mod.rs  DEL (F7)
  rehash/mod.rs      MOD  RootSet becomes a list of tree roots (OQ3)
crates/slicefs-cli/src/
  header.rs          MOD  FORMAT_NUMBER 9, node line, refs flag, messages
  seed.rs            MOD  node id, owner id, commit, initial segment
  mount.rs           MOD  scan_store, attach_refs, drop snapshot_ref/auto_snapshot
  filesystem.rs      MOD  gc_start_with roots; destroy path (auto-snapshot removed)
  gc.rs scrub.rs stats.rs rehash.rs oplog.rs online_gc.rs main.rs cli.rs lib.rs   MOD
  snapshot.rs        DEL
```

### Pattern 1: RootUpdate v2 (one record, all-or-nothing)
**What:** `RecordType::RootUpdate` (0x02) payload (recommendation):
```
off  size  field
0    1     version = 2
1    16    owner RefId   (the ref this base belongs to; Phase 34 uses it as the write-log owner)
17   33    commit key    (head commit object)
50   33    root key      (cache of commit.tree; mount checks equality with read_commit(commit).tree)
83   4     registry_len u32 LE
87   n     registry checkpoint bytes
```
Fixed header 87 bytes. The registry checkpoint (also recommendation):
```
0    1     version = 1
1    1     has_default u8 (0/1)
2    16    default RefId (present only if has_default)
..   4     n_refs u32 LE
..         n_refs x ( entry_len u32 LE, RefEntry bytes ), sorted by RefId
```
**RefEntry bytes** (also the `RefPut` payload):
```
16 id | 1 kind (0 branch, 1 tag, 2 pin, 3 temp) | 1 flags (bit0 has_parent, bit1 has_expiry)
33 target (commit key) | 8 created_at u64 LE (Unix s) | [33 parent] | [8 expires_at u64 LE]
2 n_props u16 LE | n_props x ( 1 key_len, key UTF-8, 2 val_len u16 LE, val UTF-8 )   (BTreeMap order)
```
`RefDel` (0x06) payload: 16-byte id. `RefPut` (0x05) payload: one `RefEntry`; the last record for an id wins. Decode bounds every length (`n_props` at most 64, key at most 64 bytes, value at most 1024 bytes, `entry_len` must match, no trailing bytes, `n_refs` times minimum entry size must fit the payload) and returns `Err`, never panics. `expires_at` is stored but ignored by Phase 31 (no lazy expiry in readers: PITFALLS P4/D5; the explicit `RefDel` is Phase 33). Retired: 0x03.

**When to use:** every writer of a root segment (`finish_inner` seed, `write_switch_segment`, `seed`) builds the same `RootState` and calls the one encoder.
**Source:** [ASSUMED] design; follows ARCHITECTURE.md D1 and the verified frame format in `segment/mod.rs`.

### Pattern 2: Commit object (domain-separated, canonical)
```
18  prefix  b"slicefs-commit-v1\0"
1   version = 1
33  tree key
1   n_parents (0 or 1 in this phase; at most 255)
33n parents
8   time u64 LE, Unix seconds
16  node id
4   msg_len u32 LE, then msg UTF-8 (decode cap 64 KiB)
```
114 bytes for one parent and no message. `decode` checks the prefix, version, lengths, UTF-8 and "no trailing bytes", and returns two named things: `tree` (strong) and `parents` (weak); there is no `children()` method (PITFALLS P13). Written with `NodeWrite::put_node` [CITED: store_io.rs:30-35 (sed) trait `NodeWrite { fn put_node(&mut self, bytes: &[u8]) -> ObjectKey; }`]. Message: `None` for timer, unmount and recovery commits. The key is the hash of the bytes, so equal bytes (same tree, parent, second, node, message) give the same key. The in-bytes prefix is only a decoding guard: the chunk-store hash is over the raw bytes, so a user file with these bytes is the same object. Pinning an arbitrary user-supplied hash (Phase 33) must still verify that the object is one the store made; note this for Phase 33.

### Pattern 3: Live registry change = `commit_lock`, durable record, then memory
```rust
// Source: proposal; mirrors commit_root (store.rs:1469-1475, which takes commit_lock before it logs)
pub fn put_ref(&self, entry: RefEntry) -> Result<(), MetaError> {
    let _serial = self.commit_lock.lock();                 // Rank::Rename, same lock as PreparedCommit._serial
    self.check_wal_not_failed()?;                          // same test as flush_wal (store.rs:566-570)
    let rec = WalEntry::RefPut(entry.encode());
    self.wal_required()?.log_durable(&rec)?;               // append, write_out, flush_and_sync; error returned
    let mut st = self.refs.lock();                         // Rank::Store leaf, no I/O under it
    st.registry.apply_put(entry);
    st.epoch += 1;                                          // GC "unchanged" skip (P12)
    Ok(())
}
```
Why it is safe: the registry copy for a seed is taken in `finish_inner` while `_serial` is held [VERIFIED: store.rs:1209-1212, 169-171: `PreparedCommit` holds `_serial: sync::MutexGuard<'a, ()>` from `begin_commit` to the end of `finish_commit`], so a `put_ref` waits for a running commit (seconds on a large store; acceptable for control operations) and a record before the cut is in memory before the copy. A record after install goes to the segment after the root segment, which `remove_segments_before(cut.root_id)` keeps [VERIFIED: wal/mod.rs:367-377].
- Never copy the registry in `begin_commit` (ARCHITECTURE.md anti-pattern 2: the snapshot list is copied at the cut today: [VERIFIED: store.rs:1197] `snapshots: self.list_snapshots()`).
- Never call `put_ref` from inside the commit path: `commit_lock` is `Rank::Rename`, and [VERIFIED: sync.rs:199] "The same rank panics for `Gate`, `Rename` and `Cell`". Debug builds panic on a double take.
- When no WAL is attached (`wal == None`, pure in-memory tests), `put_ref` applies to memory only; with a WAL it is a hard requirement that the record is durable first.
- A record that is written but whose sync fails may still be on disk after a crash while memory says "absent": acceptable, the caller got an error.

### Pattern 4: Replay is one function
```rust
// Source: proposal (replaces the duplicated loaders at segment/mod.rs:65-116 and 148-223)
pub struct StoreState { pub head: Option<Head>, pub registry: Registry, pub log: WriteLog }
pub struct Head { pub owner: RefId, pub commit: ObjectKey, pub root: ObjectKey }
pub fn scan_store(dir: &Path) -> Result<StoreState, StoreError>;   // Err on Bad, on checkpoint/RefPut decode error
```
Semantics: segments in numeric id order [VERIFIED: segment/mod.rs:352-362 `segment_order`]; `RootUpdate` sets `head` and replaces `registry` wholesale with its checkpoint (so a `RefDel` in an older, not yet removed segment cannot resurrect a ref); later `RefPut`/`RefDel` apply in file order, **regardless of the `broken` flag** (they are individually synced and independent of `Op` records); `Cut`/`Op` logic of `scan_store_with_log` is unchanged. Pass 2: [VERIFIED: segment/mod.rs:330] `Some(SegmentEntry::SnapshotRecord { .. }) | Some(SegmentEntry::Cut { .. }) => {}` becomes `RefPut | RefDel | Cut => {}` (a `RefPut` inside the log span must not count as an `Op` and must not be a "changed" error).
Crash cases (all give a consistent head+registry): torn root segment (CRC stop, older segments intact); crash between root-segment sync and removal of older segments (the later checkpoint wins); crash after the cut and before `install_root` (a `RefPut` can only be in the old segment, because `commit_lock` blocks it during the cut window [ASSUMED from the lock rule above], and replays on the old base).

### Pattern 5: GC roots from one function
```rust
pub struct GcRoots { pub meta_roots: Vec<ObjectKey>, pub file_roots: Vec<ObjectKey> }
// Registry::gc_roots(&self, mounted: Option<(&ObjectKey /*commit*/, &ObjectKey /*tree*/)>, io: &mut impl NodeRead)
//   for each ref of every kind (no expiry test): read_commit(target) -> file_roots.push(target); meta_roots.push(commit.tree)
//   mounted state: push the same two for the head (covers a detached store)
//   never reads commit.parents; Err names the ref id when a commit is missing or does not decode
```
Dedupe the lists (many refs share a tree). Two entry points over one core: `StoreState::gc_roots(&mut io)` (offline paths) and `DictMetadataStore::gc_roots()` (online; reads through its own `NodeReader`). A missing commit is an `Err` before any sweep (the GC calls `gc_abort()` as it does for a failed mark).

### Pattern 6: Detached stores keep 230 test call sites unchanged
`DictMetadataStore::new` and `load_from_root` give a store with `RefState { owner: None, node_id: [0;16], registry: empty, last_commit: None, epoch: 0 }`. A commit in this state still writes a commit object (parents from `last_commit`) and a `RootUpdate` v2 with `owner = RefId::NIL` and an empty registry. `attach_refs(&self, RefsInit { owner, node_id, registry, head_commit })` makes it a real mounted store (mount, seed). With an owner set, `finish_inner` upserts the owner's entry (kind Branch, `created_at` now if new) with `target = new commit` in the copy that goes into the seed. This avoids random-number code inside `metadata` and avoids changing any constructor.

### Pattern 7: Mount finds the tree from the head commit
`load_store_with` (mount.rs:87-166) today: [VERIFIED: mount.rs:136-155] `load_store_from_segments`, `last_root.ok_or_else(...)`, `DictMetadataStore::load_from_root(io.clone(), &root)`, `meta.set_snapshots(snapshots)`. New: `scan_store`; `state.head` or the existing "no committed state found" error; open `node_io`; `read_commit(&mut node_io, &head.commit)` and require `commit.tree == head.root` (else `MetaError::Corrupted` naming both); require `registry.get(head.owner)` has `target == head.commit` when `head.owner != NIL`; `load_from_root(io, &head.root)`; `meta.attach_refs(...)` with `node_id` from `header::Header` (`Opened.header`, a new `Header::node()` accessor, error if absent in a format 9 store). Same change in `load_store_read_only_with` (mount.rs:177-221, [VERIFIED: 206-219]). A missing parent is never read here.

### Anti-Patterns to Avoid
- **Seeding the registry as several records** (`[RootUpdate, RefPut, ...]`): the root segment is written at its final name and can be torn between records (ARCHITECTURE.md anti-pattern 1).
- **Skipping unknown or undecodable record types** in format 9 replay (P6, F3).
- **Lazy expiry in `gc_roots`** (P4/D5): Phase 33 owns expiry as an explicit synced record; in Phase 31 `gc_roots` marks every ref regardless of `expires_at`.
- **A second sync primitive for the registry** (P7: "A registry write that uses its own `fsync` call"): use `flush_and_sync`.
- **Two sources of truth for tags** (P20): remove `SnapshotRecord`, the snapshot maps and CLI in this phase, not later.
- **`Option`-branches in `finish_inner` for "no refs"**: use the detached state of Pattern 6 so one code path runs in tests and in production.

## Don't Hand-Roll

| Problem | Don't Build | Use Instead | Why |
|---------|-------------|-------------|-----|
| Record framing and CRC | a new frame or an inner CRC | `frame_record` / `SegmentWriter::write_entry` (CRC32C over type, len, seq, payload) | torn-tail rule and sequence check already proven [VERIFIED: segment/mod.rs:390-401] |
| Durable ordering of objects before a record | a new sync order | the existing `finish_inner` order (`cs.sync()`, `pre_root_sync`, then seed) | P7: a new path repeats the dangling-ref mistake |
| Atomic head + registry move | several seed records | one `RootUpdate` v2 record | a multi-record seed can tear |
| Content addressing of commits | a second hash function | `NodeWrite::put_node` (write hash, tag in key) | rehash and SHA-256 option depend on the tag |
| Hex and random for node ID | new crates | the `header.rs` hex helpers (`salt_hex`, `parse_salt_hex` pattern) and `content::random_salt`-style `/dev/urandom` read | already in the tree |
| Lock-order bookkeeping | ad-hoc mutex | `sync::Mutex::new(Rank::Store, ...)` for the registry (leaf) and `commit_lock` (`Rank::Rename`) | debug rank checker |

**Key insight:** every piece of crash-safety machinery already exists (frame, cut, install_root, sync order). The phase's risk is in adding records and roots at the edges (rotation seeds, reader skips, root lists), not in new mechanisms.

## Runtime State Inventory

Phase 31 is a format bump plus the removal of the `snapshot` command group, `--snapshot` and `--auto-snapshot`.

| Category | Items Found | Action Required |
|----------|-------------|------------------|
| Stored data | Stores of format 8 (development builds only; format 8 never shipped, [VERIFIED: store-format.md:360] v2.3.0 is format 7) and older: segments with `SnapshotRecord` (0x03) and bare 33-byte `RootUpdate` payloads | No migration. `header::parse` refuses numbers below 9 with `msg_older` (new arm for 8) or M17 for 7. Code edit only: new arms and messages |
| Live service config | None. The only "services" are CI and scripts: `.github/workflows/ci.yml:53` ("snapshots" in a step name), `:59-63` (step "Snapshot delete, then GC and scrub (#90)" runs `run.sh snapshot-delete` and greps `snapshot-delete: PASS`); `scripts/docker-linux-test/run.sh:19,69` (`snapshot-delete` mode), `snapshot-delete.sh`; `verify-phases.sh:29-33` (`snapshot create --name base`, `mnt ... --snapshot base`) and `:243-250` (`snapshot create`, `snapshot list`); `crash.sh:15,34,72,208-235,299,343-375,411` (snapshot rounds, `CRASH_PLANT=snap<R>`, `--snapshot $n`); `upgrade-copy.sh:3-17` (copies v2.3.0 snapshots into a new store and checks their names) [CITED: grep] | Delete the CI step, the `snapshot-delete` mode and script, the snapshot lines of `verify-phases.sh` and `crash.sh`. `upgrade-copy.sh` and `docs/user/upgrade.md:8,48` ("Copy the snapshots too (optional)"): drop the snapshot copy (nothing in the new store can hold a v2.3.0 snapshot until Phase 33) and say "format 9". Removed, not rewritten |
| OS-registered state | None (no launchd/systemd units; verified by absence in `scripts/`) | None |
| Secrets/env vars | None. `SLICEFS_*` variables are test knobs; none names snapshots | None |
| Build artifacts / installed packages | None that carry the old name. `target/` is untracked build output | None |

**Nothing found in OS-registered state, secrets and build artifacts:** verified by grep over `scripts/`, `.github/` and `crates/` for `snapshot`; the chunk-store "snapshot" hits are unrelated (`index.rs` `Snapshot` of memtable runs, `lock_stats::snapshot()`) [CITED: grep output, `crates/chunk-store/src/index.rs:17,265-695`, `lock_stats.rs:148-157`] and stay.

### Snapshot reference inventory (delete or rewrite)

Code (the compiler finds callers once these are removed):
- `crates/metadata/src/snapshot.rs` (`SnapshotEntry`) and `pub mod snapshot;` [CITED: crates/metadata/src/lib.rs:19 (grep)].
- `crates/metadata/src/segment/mod.rs`: `SNAPSHOT_*` consts (36-41), `RecordType::SnapshotRecord` (410), `SegmentEntry::SnapshotRecord`, `parse_snapshot_record`, `as_snapshot_entry`, `last_per_version`, loaders' snapshot lists [VERIFIED: read in full].
- `crates/metadata/src/segment/switch.rs`: `write_switch_segment(dir, root, &[SnapshotEntry])` and 8 tests that use `snap(...)`/`rec(...)` [VERIFIED: switch.rs:61-105, 107-278].
- `crates/metadata/src/wal/mod.rs:45` `WalEntry::Snapshot`, `per_op.rs` `wal_entry_to_segment` arm, `buffered.rs` `record_len` [VERIFIED].
- `crates/metadata/src/store.rs`: `snapshots_by_version`, `snapshots_by_name` (fields, `new`, `load_from_root`), `PreparedCommit.snapshots` (201, 1197), `rotate_wal` (594-607), the seed loops (1311-1314), `set_snapshots` (1367), `create_snapshot` (1383), `list_snapshots`, `find_snapshot`, `snapshot_roots` (1451), `commit_root` (1469), and about 20 unit tests (`test_create_snapshot_*`, `test_find_snapshot_*`, `test_snapshot_roots_*`, `test_hashmap_*snapshot*`, `make_snapshot`) [CITED: grep, store.rs 3385-3700].
- `crates/metadata/src/gc/mod.rs` (docs and `GarbageCollector`), `gc/background.rs:99`, `rehash/mod.rs:78-83` `RootSet.snapshots`, `:663-708`.
- `crates/slicefs-cli/src/snapshot.rs` (whole file, 122 matches), `lib.rs:26`, `main.rs:5,25-35,95-100`, `cli.rs` (`--snapshot`, `--auto-snapshot`, `Snapshot` subcommand and `SnapshotAction`, tests at 593+), `mount.rs` (`StartArgs.snapshot_ref/auto_snapshot` 387-390, 464-468, 502-529, `run_mount` args 679-696, 765-766, tests 1458-1471), `filesystem.rs` (`auto_snapshot` field 1211, 1316, `set_auto_snapshot` 1655-1657, destroy 5737-5738, tests 7036-7044, 7303-7307), `fuse_callbacks.rs:192,197` (debug prints), `header.rs:352-355` `msg_ro_auto_snapshot`, and text at 672, 715-737 (`snapshot create or snapshot switch` in M13-M15), `content.rs:31` (comment), `stats.rs` (snapshot stats 91-121, 265-325, 345-371, tests 557-646), `scrub.rs` (`RootLabel`, 117-193, 394-412), `rehash.rs` (161-166, 243, 262-272, 315-318), `gc.rs` (10, 30, 107, 180-189).
- `slicefs-traits/src/metadata.rs:143,218` mention "filesystem snapshot" as a concept in docs only: leave.

Tests to rewrite as registry-API tag tests (not patch): `crates/slicefs-cli/tests/snapshot_switch_gc_tests.rs` (whole file, becomes "a tag whose commit was superseded is kept by GC; deleting the ref frees it": registry `put_ref`/`del_ref`), `rehash_tests.rs` (41 matches; `seeded_with_snapshot` -> `seeded_with_tag`), `e2e_filesystem_tests.rs` (794-864, 1010-1019), `integration_tests.rs` (738-797), `gc_sweep_tests.rs:55-64`, `scrub_report_tests.rs:119` (damage lists "the paths of each snapshot" -> each tag), `store_header_tests.rs` (`ro_compat_mount_refuses_hash_and_auto_snapshot` ~156; line 244 uses `commit_root` to plant a flat-map root: replace with a tiny test-only helper that writes a `RootUpdate` v2 segment), `crash_recovery_tests.rs`, `coverage_boost_tests.rs:224` (`test_set_auto_snapshot_mutates_field`: delete), `write_log_tests.rs:56-79`, `wal_tests.rs:60` (`test_per_op_wal_log_mutation_snapshot`), `metadata/tests/gc_tests.rs` (compaction tests: delete with F7; `test_gc_preserves_snapshot_blocks` 263, `test_snapshot_roots_includes_all_anchors` 307: rewrite), `gc_prolly_tests.rs` (`a_node_shared_with_a_snapshot_survives_gc` 275, `snapshot_roots_cost_one_walk_each` 339: rewrite over `gc_roots`), `segment_store_tests.rs:91`.

Docs to update: `README.md:10,60,112,172`, `docs/design/store-format.md` (header grammar, flag list, M2/M3/M12-M15/M17/M19, "Parse order" step 1 "If the number is not 8"), `docs/design/limits.md:22,72-84`, `docs/user/limits.md:42,127-138,179-180`, `docs/user/upgrade.md:8,48`, `docs/design/write-log.md` (snapshot mentions), `docs/design/metadata-maps.md`, `docs/user/scrub.md`. The full design page `docs/design/registry.md` is Phase 36 (OPS-03); add only what the phase changes.

## Collectors of GC roots today, and their replacement

Lines marked * were seen by grep/sed only: re-read before editing.

| # | Path | Today | After |
|---|------|-------|-------|
| 1 | online GC: `crates/slicefs-cli/src/filesystem.rs:2456-2462` [VERIFIED] (2444-2455 CITED) `let mut meta_roots = vec![root]; for r in self.meta.snapshot_roots() {...}` then `OnlineGc::new(..., meta_roots, file_roots)` | commit-cut root + snapshot roots | after `commit_cut`: `self.meta.gc_roots()?` merged with the open-file `file_roots` already gathered above; on `Err`, `self.content.gc_abort()` and return `(false, "GC start: ...")` as the commit-failed branch does (2446-2451) |
| 2 | partitioned fallback of the same path: `filesystem.rs` `gc_online_paced` closure `start` (2515-2520*) via `gc.into_roots()` | same `OnlineGc` | unchanged (`into_roots` already returns both lists [CITED: gc/mod.rs:522-524 (sed)]) |
| 3 | background GC `crates/metadata/src/gc/background.rs:99` [VERIFIED] `store.snapshot_roots()` | dormant thread | deleted with F7 (else `store.gc_roots()`) |
| 4 | offline gc `crates/slicefs-cli/src/gc.rs:180-195` [VERIFIED] | `load_store_from_segments`, `roots` = root + snapshots, `gc_on_open_store(&cs, &roots, full)` | `scan_store`, open `io` first, `state.gc_roots(&mut io)?`, `gc_on_open_store(&cs, &gcroots, full)`; remove 198-200 (`GarbageCollector`) |
| 5 | `gc_on_open_store` / `gc_exact` `gc.rs:110-157` [VERIFIED] | `&[ObjectKey]`, `live_objects_exact(cs, roots, &[], ...)`, fallback `Ok((roots.to_vec(), Vec::new(), b))` | take `&GcRoots`; pass `file_roots` in both places |
| 6 | rehash GC `rehash.rs:262-263` [VERIFIED] | `new.current` + snapshot roots | the new `GcRoots` of the rewritten state (OQ3) |
| 7 | rehash input `rehash.rs:161-166*`, `metadata/src/rehash/mod.rs:78-83, 663-708` `RootSet` | `{current, snapshots}` | list of tree roots of ref-target commits (OQ3) |
| 8 | scrub `scrub.rs:394-412` [VERIFIED] | live + `"snapshot"` labels | one root per distinct commit tree, labelled by ref kind and id prefix; commit objects added to `scrub_objects` as file roots; a missing head commit is a finding that names the ref; a missing parent is never read |
| 9 | stats `stats.rs:265-293*` | snapshot list | ref counts by kind (informational; not a GC path) |
| 10 | `DictMetadataStore::snapshot_roots` `store.rs:1451` | map of snapshots + `current_root()` | deleted; replaced by `gc_roots()` |
| 11 | online GC "unchanged" skip `online_gc.rs:280-282, 294` [VERIFIED] | `current_root() == last_root && !has_uncommitted_changes()` | add `&& fs.meta().registry_epoch() == last_epoch` and record `last_epoch` at 294 (P12). `rechecked` logic unchanged |

"How the mounted state is covered": `gc_roots` includes the head commit and its tree even if no ref names it (detached store, or a crash window), so GC never frees the state that is mounted.

## Common Pitfalls

### Pitfall 1: A root collector that still reads `snapshots`
**What goes wrong:** one of the 11 places above keeps a private root list; GC frees a tag's data.
**How to avoid:** delete `snapshot_roots` and `SnapshotEntry` first so the compiler finds every caller; add a grep check `grep -rn "snapshot_roots\|SnapshotEntry\|list_snapshots" crates` returning nothing; run the one-ref-of-each-kind fixture through all paths.
**Warning signs:** a caller that builds `meta_roots` by hand.

### Pitfall 2: Registry lost at the next commit seed
**What goes wrong:** a record (RefPut) is not in the seed and the older segment is deleted.
**How to avoid:** seed = one `RootUpdate` v2 with the whole checkpoint, copied in `finish_inner` under `commit_lock`. Test: create refs, commit three times (rotations), kill, replay, compare with a model.

### Pitfall 3: `RefPut` counted as a log record or "changed" error
**What goes wrong:** `WriteLogRecords::next` (segment/mod.rs:325-336) errors on records it does not expect, or `ops` count drifts, so replay says "the write log changed while it was read".
**How to avoid:** add `RefPut | RefDel` to the skip arm; test: `RefPut` between two `Op` records and across a cut.

### Pitfall 4: Undecodable registry skipped
F3. Test: a CRC-valid `RootUpdate` v2 whose checkpoint has a bad length, a `RefPut` with a bad kind byte, and a bad commit object: mount, offline `gc`, `scrub`, `stats` and `rehash` all return `Err` and delete nothing.

### Pitfall 5: Unchanged tree handled by skipping the root segment
`begin_commit` already cut the log. See OQ1; test `write_log_tests.rs:56` (rewritten) still expects two segment files.

### Pitfall 6: Buffered strategy loses a registry record
F1. Test each strategy: `put_ref`, then read the segment files with a second reader without calling `flush_wal`/`shutdown`, and assert the record is there and that `disk_syncs()` advanced (`#[cfg(test)]` counter on `SegmentWriter`, used in `per_op.rs` tests).

### Pitfall 7: `commit_lock` taken twice
`put_ref` called from a thread that holds the commit lock panics in debug builds (`Rank::Rename`). Keep the registry methods out of `finish_inner`; the seed copy uses `self.refs.lock()` (Rank::Store) only.

### Pitfall 8: Test object counts shift
Every changed commit now adds one small object, and a superseded commit object is garbage at once (weak parent). Tests that assert exact object or `removed_objects` counts (`gc_prolly_tests.rs`, `gc_sweep_tests.rs`, `gc_cli_tests.rs`, `crash_recovery_tests.rs:190`) need a tolerance or an expectation of "+1 per commit". Do not count the commit object in `CommitStats` (F4).

### Pitfall 9: `GcRoots` file roots forgotten in the partitioned fallback
`Ok((roots.to_vec(), Vec::new(), b))` (gc.rs:124) silently drops the commit objects; the partitioned path then frees them. Test the fallback with the fixture (the repo already forces it with `gc_sort_chunk_ids`/no-space helpers in `gc/mod.rs` tests).

### Pitfall 10: Scrub reports a pruned parent as damage
Scrub does not read parents in this phase; keep it that way. Test: delete the parent commit object, run `scrub`, assert zero findings and exit 0.

### Pitfall 11: Header parse accepts a format 9 store without node or flag
Add the pairing rule (node line and `refs` incompat flag together; a format 9 header must have both), test all four combinations like `boundary_salt_pairing` [CITED: header.rs:1219].

### Pitfall 12: Reseed of an existing store
`seed` overwrites `segment-000001.seg` and ignores later segments [CITED: seed.rs 107-114 (sed); `SegmentWriter::new` truncates (writer.rs:112-116, sed)]. With a registry this can create a second default branch or drop refs. OQ10.

## Code Examples

### Record types and the retired snapshot type
```rust
// Source: proposal; replaces segment/mod.rs:406-428 (RecordType as read this session)
#[repr(u8)]
pub enum RecordType { RootUpdate = 0x02, Cut = 0x04, RefPut = 0x05, RefDel = 0x06, Op = 0x10, EofMarker = 0xFF }
// from_u8: 0x01 -> None (legacy, skipped); 0x03 and any other unknown -> reader yields SegmentEntry::Bad
```

### Seed written by `finish_inner` (replaces store.rs:1310-1314)
```rust
// Source: proposal
let (commit_key, tree_unchanged) = /* see OQ1 */;
let state = self.refs.lock().seed_state(commit_key);   // clones registry, sets owner.target = commit_key; no I/O
let seed = vec![WalEntry::RootUpdate(Box::new(RootState {
    owner: state.owner, commit: commit_key, root: root_digest, registry: state.registry.encode_checkpoint(),
}))];
// then exactly as today: install_root(cut, &seed) when p.cut is Some, else rotate(&seed)
```

### `StoreState` consumers
```rust
// Source: proposal
let state = metadata::segment::scan_store(&segs)?;           // Err on Bad / bad checkpoint
let head = state.head.ok_or("no committed state found")?;
let mut io = crate::content::store_io(store_path)?;          // open before roots (gc.rs:193 today opens after)
let roots = state.registry.gc_roots(Some((&head.commit, &head.root)), &mut io)?;
gc_on_open_store(&cs, &roots, full)?;
```

### Header: node line, flag, format 9 (changes in header.rs)
```rust
// Source: proposal against header.rs as read (FORMAT_NUMBER line 26, FORMAT line 28, assert line 448)
pub const FORMAT_NUMBER: u32 = 9;
pub const FORMAT: &str = "slicefs-store 9 (store header with feature flags, commits and refs)\n";
pub const REFS_FLAG: &str = "refs";          // incompat; release word: [ASSUMED] "v2.5" (BOUNDARY_SALT_RELEASE is "v2.4")
// Line::Node([u8; 16]) <-> "node <32 lowercase hex>"; parse: exactly 2 words; at most one; pairs with the incompat flag
// parse(): n < 9 arms: 0..=4 / 5 / 6 / 7 (M17) as today, new `8 => msg_older(store, "store format 8, no commits or refs")`;
//          const _: () = assert!(FORMAT_NUMBER == 9);   // the existing assert at line 448 must change with the bump
// KNOWN_FLAGS: add REFS_FLAG;  marker_with_salt(...) gains the node and writes "node <hex>\nincompat refs <release>\n"
```
`create_with` (header.rs ~762) generates the node (16 random bytes) when it creates a header; an existing header keeps its node. `content.rs:696` (`marker(DEFAULT_HASHER)` equality) and the header unit tests take a fixed node through a `marker_with_node` variant. Messages to change: M2 range text, M3 ("larger than 9"), M12 (delete with `--auto-snapshot`), M13-M15 (drop "snapshot create or snapshot switch"), M17 ("reads store format 9 only"), M19 ("store format 9"), `msg_flat_maps`, `msg_interim_flat_maps`, `msg_newer`. The Kani harness [CITED: header.rs "mod proofs"] covers byte-level helpers; a `parse_node_hex` should follow `parse_salt_hex` and may be added to it (optional).

## State of the Art

| Old Approach | Current Approach | When Changed | Impact |
|--------------|------------------|--------------|--------|
| Snapshots as `SnapshotRecord` + two in-RAM maps | Tags as refs in the registry | this phase | one source of truth; GC reads one list |
| `RootUpdate` = bare 33-byte key | `RootUpdate` v2 = owner, commit, root, checkpoint | this phase | head and registry move atomically |
| `(root, snapshots)` / `(root, snapshots, log)` tuples | `StoreState` from one replay | this phase | no duplicated loader |
| mark roots = `&[ObjectKey]` | `GcRoots { meta_roots, file_roots }` | this phase | commit objects are marked |

**Deprecated/outdated:** `GarbageCollector`/`compact_segment` (F7), `snapshot_roots`, `commit_root` and `rotate_wal` (base switch returns in Phase 34 as `switch_base`).

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | Release word for the `refs` flag is `v2.5` (GSD v2.4 ships as v2.5.0 by the memory "GSD v2.2 shipped as v2.3.0") | Header | cosmetic text in messages; owner can change |
| A2 | `cargo test -p metadata` and the non-FUSE `slicefs-cli` tests run natively on macOS; FUSE and the Linux-only tests need Docker | Validation | a quick-run command that does not work; fall back to `run.sh test` |
| A3 | A checkpoint is about 100-150 B per ref (about 1-1.5 MB at 10k refs) | Pattern 1 | measured in Phase 32; no Phase 31 impact |
| A4 | UUIDv7 layout per RFC 9562: 48-bit ms, version nibble 7, 12 random bits, variant `10`, 62 random bits | Registry | wrong bits break only sort order and prefix display; test against the RFC example |
| A5 | Changing `--wal no-wal` to keep non-`Op` records is acceptable | F2, OQ2 | a different rule would change criterion 3 testing |
| A6 | Skipping the root segment of an unchanged commit is unsafe; writing it with the identical head is right | OQ1 | if the owner wants literally "no write", segments pile up (see OQ1 evidence) |
| A7 | A `RefPut` cannot be appended between `cut` and `install_root` because `commit_lock` is held from `begin_commit` to the end of `finish_commit` | Pattern 4 | if wrong, a record could land in a segment that `remove_segments_before` deletes; verified only through the guard type, not by a test |
| A8 | Old segments are deleted in directory order, so a partial removal is possible and harmless | Pattern 4 | none: the later checkpoint replaces the registry wholesale |
| A9 | The dormant compactor can be deleted without breaking a documented feature | F7 | a test or doc that names it; grep shows only `gc_tests.rs`, `crash_recovery_tests.rs`, `gc.rs` |
| A10 | `seed` on an existing store is not a supported flow | OQ10 | a test that seeds twice breaks |

## Open Questions

1. **OQ1 - What does CMT-02 mean for the write log?** (blocks the `finish_inner` design)
   - What we know: CONTEXT: "equal means no object and no record, return the current commit hash". `begin_commit` cuts the log first [VERIFIED: store.rs:1153-1162]; old segments are deleted and `wal_fail_cleared` advances only in `install_root` [VERIFIED: store.rs:1317-1319; wal/mod.rs:347-365]. [VERIFIED: crates/metadata/tests/write_log_tests.rs:56-79] "each_commit_rotates_the_log_to_one_segment_and_keeps_snapshots" runs `log_op` + `commit()` three times with no tree change and asserts `segment_files(&dir).len() == 2`. Skipping `install_root` would leave one extra segment (a `Cut` file) per unchanged commit; online GC calls `commit_cut` on every run, so an idle mount would add a file per GC.
   - What's unclear: whether "no record" means "no commit object and no head or ref change" (my reading) or literally no `RootUpdate`.
   - Recommendation: on an equal tree hash, write **no commit object**, keep `owner.target` and the head commit, return the current commit key, but still call `install_root` with a seed whose `commit` and `root` equal the current head and whose registry is the current copy. Acceptance test: after N unchanged commits the chunk store has no new object, `head.commit` is identical, and `segment_files == 2`. Ask the owner to confirm the wording of CMT-02 (it is reversible).

2. **OQ2 - `--wal no-wal` semantics** (criterion 3)
   - Known: F2.
   - Unclear: owner expectation of "no-wal".
   - Recommendation: option A of F2 (a `PerOp`-based strategy that drops `Op` records and persists everything else). Fallback if rejected: make `put_ref` return a clear error under `NoWal` and test only the three real strategies (then criterion 3 fails for no-wal by definition).

3. **OQ3 - Minimum rehash in Phase 31** (GC-01 lists rehash)
   - Known: F6; `RootSet {current, snapshots}`; rehash tests (`rehash_tests.rs`, 41 snapshot mentions) must keep passing in some form.
   - Unclear: how much of Phase 36's "rehash over refs and commits" is pulled forward.
   - Recommendation: the minimum that keeps a store mountable: `RootSet` becomes the distinct tree roots of all ref-target commits (plus the head); after `rehash_roots`, write one new commit object per old commit (new tree key; `parents` copied unchanged; they are weak and may now name an old-hash object, which readers treat as pruned; time, node and message copied), map every ref target and the head through the old-to-new commit key map, and call `write_switch_segment(dir, head, registry)`; GC with `GcRoots` of the new state. Phase 36 then adds parent mapping, scrub integration, crash rounds and docs. The alternative (refuse `rehash` on format 9 until Phase 36) breaks the existing rehash tests and CI; reject it.

4. **OQ4 - First commit of `seed`.** Recommend: the default branch's first commit has the imported tree and no parent (F9). The "empty-tree commit" is `root create` (Phase 33).

5. **OQ5 - Tag mount in Phase 31.** Recommend: delete `--snapshot`; no mount-by-ref until Phase 34 (F10). CONTEXT's reuse note is carried by git history; Phase 34's research should start from the deleted `mount.rs:505-516` block.

6. **OQ6 - Commit tree field width.** Use the 33-byte key (F8); CONTEXT's "32 B" is shorthand.

7. **OQ7 - Does `RootUpdate` repeat `commit.tree` as `root`?** Recommend yes (33 bytes): offline loaders and about 60 tests get the tree root without opening the chunk store; mount checks equality (Pattern 7). Costs one consistency check.

8. **OQ8 - Delete the dormant compactor and background GC (F7).** Recommend yes. Reversible.

9. **OQ9 - `refs` release word.** `v2.5` [ASSUMED] (A1).

10. **OQ10 - `seed` on an existing store.** Recommend: refuse when `segments/` already contains a segment file ("the store has data; seed a new directory") [ASSUMED]; check first with `grep -rn "run_seed" crates/slicefs-cli/tests` whether a test seeds twice. Alternative: keep node ID from the header and replace registry (a silent drop of refs).

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| Rust toolchain (`~/.cargo/bin/cargo`, not on PATH in this shell) | all tests | yes | cargo 1.95.0-nightly (2026-01-30), rustc 1.95.0-nightly | use the full path or `scripts/docker-linux-test/run.sh test` |
| Docker (OrbStack) | `run.sh test|all|verify`, Linux FUSE | yes | Docker 29.8.2 | none needed for registry/GC unit tests |
| `cargo-kani` | header proofs (optional) | yes (`~/.cargo/bin/cargo-kani`) | not run | skip |
| `gsd-tools.cjs` (node) | planning commit | yes | `~/.claude/gsd-core/bin/gsd-tools.cjs` | `git commit` |
| FUSE on macOS host | mounts | not used | - | never mount on the host |

**Missing dependencies with no fallback:** none. **With fallback:** `cargo` on PATH.

## Validation Architecture

`workflow.nyquist_validation` is `true` in `.planning/config.json` [VERIFIED: config.json `"nyquist_validation": true`], so this section applies.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust built-in test harness; `proptest` 1 for codec properties; `tempfile` 3 |
| Config file | none (workspace `Cargo.toml`); tests in `crates/*/tests/*.rs` and `#[cfg(test)]` modules |
| Quick run command | `PATH=$HOME/.cargo/bin:$PATH cargo test -p metadata --lib registry commit segment` and `... cargo test -p metadata --test <file>` [A2] |
| Full suite command | `scripts/docker-linux-test/run.sh test` (runs `cargo test -q --workspace` in the container [CITED: run.sh `test)` case (sed)]) |
| Kill/crash rounds | `scripts/docker-linux-test/run.sh crash kill` (by hand; Phase 36 extends) |

### Phase Requirements -> Test Map
| Req ID / criterion | Behavior | Test Type | Automated Command | File Exists? |
|--------------------|----------|-----------|-------------------|-------------|
| SC1, REG-03 | `seed` writes format 9, `node <32 hex>`, `incompat refs`, one default branch; format 8 and older refused with the message; unknown-flag build refuses | unit + integration | `cargo test -p slicefs-cli --lib header` ; `--test store_header_tests` | header unit tests exist (update); `store_header_tests.rs` exists (update); new node/flag pairing tests: Wave 0 |
| SC2, CMT-01 | after commit the store holds a commit object decoding to tree, parent, time, node, message | unit | `cargo test -p metadata --test commit_tests` | Wave 0 (new) |
| SC2, CMT-02 | tree equal to the parent's: no new object, same head, returns same commit, log generation closed (2 segment files) | integration | `cargo test -p metadata --test write_log_tests` | exists; rewrite `each_commit_rotates...` |
| SC3, REG-02 | `RootUpdate` v2 round trip; torn record at every byte of the last record gives the old consistent state; kill at each `CommitFault` point leaves head+registry together | unit/crash | `cargo test -p metadata --test commit_crash_tests --test segment_registry_tests` | `commit_crash_tests.rs` exists (extend with a fault point between commit object and seed); `segment_registry_tests.rs` Wave 0 |
| SC3, REG-02 | `RefPut`/`RefDel` synced before return under per-op, flush-on-fsync, periodic, no-wal (second reader sees it; `disk_syncs` advanced) | unit | `cargo test -p metadata --lib wal` / `--test wal_tests` | Wave 0 (new tests in `wal_tests.rs`) |
| SC3, GC-01 | registry that does not decode refuses mount, offline gc, scrub, stats, rehash and deletes nothing | integration | `cargo test -p slicefs-cli --test registry_gc_tests` | Wave 0 (new) |
| SC4, REG-05 | `snapshot` CLI, `--snapshot`, `--auto-snapshot`, `SnapshotRecord`, `snapshot_roots` gone | compile + grep | `cargo build --workspace` and `! grep -rn "snapshot_roots\|SnapshotRecord\|SnapshotEntry\|auto_snapshot" crates` | n/a |
| SC4, GC-01 | fixture with a branch, tag, pin and temp ref (registry API) keeps all objects through online GC (`gc_start`, full and partitioned), offline `gc`, `gc --full`, rehash, scrub | integration | `cargo test -p slicefs-cli --test registry_gc_tests` | Wave 0 (new) |
| SC4 | deleting a ref (`del_ref`) frees only its unique objects at the next GC; the "unchanged" skip does not hide it (epoch) | integration | `... --test registry_gc_tests` + `online_gc.rs` unit `skip_due_gc` epoch case | Wave 0 |
| SC5, CMT-03 | parent object deleted: mount, scrub, stats read with zero findings; GC marks the commit and not its parents (1000-commit chain, GC, store = one state + one commit object per ref) | integration | `cargo test -p metadata --test gc_prolly_tests` (new case) and `registry_gc_tests` | Wave 0 |
| REG-01 | `RefEntry` encode/decode round trip; bad kind, bad length, trailing bytes, huge `n_props` return `Err` and never panic | unit + proptest | `cargo test -p metadata --lib registry` | Wave 0 |
| Lock rank | `put_ref` during a commit waits; double `commit_lock` panics only in debug (do not do it) | unit | `cargo test -p metadata --lib store` | Wave 0 |

### Sampling Rate
- **Per task commit:** the quick command for the touched crate (`cargo test -p metadata --lib` or one `--test` file), under about 30 s each [A2].
- **Per wave merge:** `scripts/docker-linux-test/run.sh test`.
- **Phase gate:** full suite green, then `/gsd-verify-work`. Boost mounts and long crash rounds are not part of this phase (memory `test-time-budget`).

### Wave 0 Gaps
- [ ] `crates/metadata/tests/commit_tests.rs` - CMT-01/02 (injectable clock: add `DictMetadataStore::test_set_clock`)
- [ ] `crates/metadata/tests/segment_registry_tests.rs` - REG-02 (torn at each byte, `Bad` -> `Err`, `StoreState`, `RefPut` in a log span, replay order across segments, older-segment `RefDel`)
- [ ] `crates/metadata/src/registry.rs` and `commit.rs` unit and proptest modules - REG-01
- [ ] `crates/metadata/tests/wal_tests.rs` additions - four strategies, error returned, refusal after a failed append
- [ ] `crates/slicefs-cli/tests/registry_gc_tests.rs` - SC4/SC5/GC-01 fixture (one ref of each kind through every GC path, plus the partitioned fallback and a missing parent)
- [ ] `tests/common/mod.rs` helper `attach_default_refs(&DictMetadataStore)` and an updated `reload_and_replay_with` (it calls `set_snapshots` today [CITED: tests/common/mod.rs:54 (sed)])
- [ ] a fault point `CommitFault::AfterCommitObject` (between commit object and seed) in `store.rs` (existing enum at 102-117)
- Framework install: none.

## Security Domain

`security_enforcement` is absent in `.planning/config.json`, so this section applies. SliceFS is a local file system; there is no network surface in this phase.

### Applicable ASVS Categories
| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication / V3 Session | no | - |
| V4 Access Control | no (per-user ACL is FUSE `DefaultPermissions`; unchanged) | - |
| V5 Input Validation | yes: segment payloads, `FORMAT`, commit objects are untrusted bytes | bounded, total decoders returning `Err`; `MAX_PAYLOAD`; `MAX_HEADER`; proptest "garbage never panics" |
| V6 Cryptography | partly: commit IDs use the store write hash (BLAKE3-256 default); node ID and ref IDs are random, not secret | no hand-rolled crypto; `/dev/urandom` (already used for the boundary salt) |

### Known Threat Patterns
| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| Malformed registry or commit bytes panic the daemon | DoS | decoders are total; fuzz-style proptest; `Bad` -> `Err` at mount |
| Registry silently skipped, so GC frees live data | Tampering / data loss | hard error on decode, `refs` incompat flag, GC refuses |
| A user file whose bytes look like a commit is taken as one (P19) | Spoofing | typed refs (all targets are commits), prefix check on decode; Phase 33 `pin add <hash>` must verify the object is reachable from a known commit or created by the store |
| A record after a torn write is trusted | Tampering | CRC + sequence stop in the reader; refuse `put_ref` while the log is marked failed |
| Wrong ref gets the write log | Integrity | Phase 34 (owner id is already in `RootUpdate`) |
| Resource use from huge `n_refs`/`n_props` | DoS | check `n_refs * min_entry <= payload_len` before allocating; caps on prop counts and sizes |

## Sources

### Primary (HIGH confidence: files opened with Read this session)
- `crates/metadata/src/segment/mod.rs`, `segment/reader.rs`, `segment/switch.rs`, `segment/compaction.rs` (full)
- `crates/metadata/src/wal/mod.rs`, `wal/no_wal.rs` (full); `wal/per_op.rs` 256-275; `wal/buffered.rs` 160-169
- `crates/metadata/src/store.rs` 96-435, 545-695, 1050-1480, 1307-1338 (full ranges read)
- `crates/slicefs-cli/src/mount.rs` 1-560; `gc.rs` 107-157, 178-206; `filesystem.rs` 2454-2462; `online_gc.rs` 276-296; `scrub.rs` 393-412; `rehash.rs` 258-266; `header.rs` 20-29, 436-452
- `crates/chunk-store/src/sync.rs` 196-221; `crates/slicefs-traits/src/key.rs` 1-20; `crates/metadata/tests/write_log_tests.rs` 54-84
- `.planning/phases/31-.../31-CONTEXT.md`, `REQUIREMENTS.md`, `ROADMAP.md` (Phase 31 and notes), `STATE.md`, `research/SUMMARY.md`, `research/ARCHITECTURE.md` (full), `research/PITFALLS.md` (P6, P7, P12, P13, P19, P20 read), `docs/design/store-format.md` 1-6, 158-161, 360 (Read) and 1-230, 337-361 (sed)

### Secondary (MEDIUM confidence: grep/sed output only)
- `crates/metadata/src/gc/mod.rs` (mark, scrub_objects, GarbageCollector via sed), `gc/background.rs`, `store_io.rs`, `seed.rs`, `stats.rs`, `oplog.rs`, `cli.rs`, `snapshot.rs` (both crates), test file counts, scripts and CI files

### Tertiary (LOW confidence)
- RFC 9562 UUIDv7 layout and registry size per ref: training knowledge and the earlier estimate (A3, A4)

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH (no new crate; dependency list read)
- Architecture: MEDIUM-HIGH (code facts HIGH; layouts and APIs are proposals)
- Pitfalls: HIGH for code-derived ones (F1-F13), MEDIUM for test-count effects (not run)

**Research date:** 2026-11-29
**Valid until:** 2026-12-29 (the code moves with Phases 31-36; re-check `store.rs` line numbers before editing)
