# Phase 31: Registry, commits and format 9 - Context

**Gathered:** 2026-11-29
**Status:** Ready for planning

<domain>
## Phase Boundary

A store has a ref registry outside the metadata tree. Every commit writes an immutable, content-addressed commit object with weak parents. Snapshots are replaced by tags. GC gets its roots from the registry alone. Store format is 9. Requirements: CMT-01..03, REG-01, REG-02, REG-03, REG-05, GC-01.

Not in this phase: root/pin CLI commands (Phase 33), `mount --root`, temp branches and write-log owner (Phase 34), frozen registry capture and publish-then-verify (Phase 32), `ctl/` spool (Phase 35), rehash over refs (Phase 36).

</domain>

<decisions>
## Implementation Decisions

### Owner decisions (from milestone definition, not reopened)
- Registry checkpoint travels as one CRC-framed record inside each `RootUpdate`; between commits, changes are `RefPut` / `RefDel` records, synced before the call returns under every `--wal` strategy (D1).
- Format 9, no migration, no compat work, no alias for removed commands; a store of format 8 or older is refused (D9 and the standing no-compat rule).
- Pins target commits only (D3), so every ref target is a commit hash; no `target_kind` field is needed.
- Per-root flock (`roots/<id>.lock`) is in scope for the milestone (D11); this phase needs it only if a code path here must decide "mounted"; otherwise it lands in Phase 33.

### Decided autonomously
- [Commit object] Q: "Commit record layout?" → Selected: "versioned canonical binary: version byte, tree hash (32 B), parent count + parent hashes, time u64 Unix seconds, node ID (16 B), optional message (length-prefixed UTF-8)" — format can change freely under the no-compat rule.
- [Commit object] Q: "Domain separation for commit bytes?" → Selected: "a fixed `slicefs-commit-v1\0` prefix inside the encoded object so a commit never decodes as another object kind" — internal encoding, cheap to change before release.
- [Commit object] Q: "Where is the commit written?" → Selected: "in `finish_inner` under `commit_lock`, as one `put_node`, before the `RootUpdate` seed that names it" — local to the commit path.
- [Commit object] Q: "Unchanged-tree check?" → Selected: "compare the new tree hash with the parent commit's tree hash; equal means no object and no record, return the current commit hash" — local logic.
- [Registry] Q: "In-memory shape?" → Selected: "`BTreeMap<RefId, RefEntry>` in a pure `registry.rs` in the `metadata` crate; soft limit about 10k refs, measured in Phase 32" — no whole-map concern at this size; prolly map is FUT-04.
- [Registry] Q: "Ref ID generation?" → Selected: "hand-written UUIDv7 (48-bit ms time + random), no new crate" — internal helper.
- [Registry] Q: "Registry decode failure?" → Selected: "hard error: mount and GC refuse; never skip" — required by success criterion 3 and GC-01.
- [Format] Q: "Node ID?" → Selected: "16 random bytes made at `seed`, stored as a `node <hex>` line in `FORMAT`" — D6.
- [Format] Q: "Default branch?" → Selected: "`seed` makes one branch at an empty-tree commit and records it as the default (a registry property)" — cheap to change.
- [Snapshots] Q: "How to remove snapshots?" → Selected: "delete `SnapshotRecord`, `snapshot.rs` (both crates), `snapshot_roots`, the `snapshot` CLI and `--auto-snapshot` outright; rewrite snapshot tests as tag tests; a tag mount reuses the old read-only snapshot mount path" — D9, D15.
- [GC roots] Q: "Root collection?" → Selected: "one `Registry::gc_roots()` that returns the target commit of every live ref plus the mounted state; the mark marks each commit object and its tree, never its parents; every GC path (online, background, offline `gc`, `gc --full`, rehash, scrub) calls it; delete the old collectors so the compiler finds callers" — P1 avoidance.
- [WAL] Q: "Sync of registry records?" → Selected: "append and sync directly (return errors), not through the batched `Op` path; research must confirm how `wal/buffered.rs` and the strategies treat non-`Op` records" — research flag from the summary.
- [Readers] Q: "Missing parent?" → Selected: "read as 'pruned' in mount, scrub and any log walk; never a damage report" — CMT-03.
- [Research OQ1] Q: "CMT-02 versus the write-log cut?" → Selected: "an unchanged tree writes no commit object and moves no head or ref, returns the current commit key, but still installs a root segment with the same head and current registry (so the log rotates; segment_files stays 2)" — local to finish_inner.
- [Research OQ2] Q: "--wal no-wal semantics?" → Selected: "no-wal drops Op records only; roots and registry records are persisted and synced (a PerOp-based strategy with log_ops false); NoWal unit struct stays for in-memory tests; update help text and docs/user/limits.md" — needed by success criterion 3.
- [Research OQ3] Q: "How much rehash in Phase 31?" → Selected: "the minimum that keeps a store mountable: RootSet = tree roots of all ref-target commits; write a new commit per old commit (new tree, parents copied as-is, read as pruned), remap ref targets and head, GC with the new roots; Phase 36 finishes parent mapping, scrub, crash rounds, docs" — keeps rehash tests and CI green.
- [Research OQ4] Q: "First commit of seed?" → Selected: "the imported tree, no parent; the empty-tree commit belongs to root create (Phase 33)" — corrects the earlier line above.
- [Research OQ5] Q: "Tag mount now?" → Selected: "delete mount --snapshot and StartArgs.snapshot_ref now; tag mount comes in Phase 34 from git history" — corrects the earlier reuse line.
- [Research OQ6/OQ7] Q: "Tree field and RootUpdate root?" → Selected: "33-byte ObjectKey (tag + digest); RootUpdate keeps the tree root beside the commit key, mount checks they agree" — internal layout.
- [Research OQ8] Q: "Dormant segment compactor and background GC?" → Selected: "delete compaction.rs, GarbageCollector, spawn_background_gc/GcHandle and their tests; online GC at mount (mandatory) is a different path and stays" — dead code that would copy registry records; restorable from git.
- [Research OQ9/OQ10] Q: "refs flag release word; seed on an existing store?" → Selected: "v2.5; seed refuses a directory whose segments/ already holds a segment" — cheap to change.

### Claude's Discretion
- Exact record type numbers, field order and the replay function shape (`StoreState`).
- Test layout: a registry fixture with one ref of each kind, run through every GC path.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `crates/metadata/src/segment/` (`writer.rs`, `reader.rs`, `switch.rs`, `compaction.rs`): segment records, `RootUpdate`, seeds at commit.
- `crates/metadata/src/snapshot.rs` and `crates/slicefs-cli/src/snapshot.rs`: the read-only snapshot mount path to reuse for tags, then delete.
- `crates/metadata/src/gc/mod.rs` and `gc/background.rs`: root collection, `live_objects_exact`, `run_partitioned`, `OnlineGc::into_roots`.
- `crates/slicefs-cli/src/header.rs`: `FORMAT_NUMBER = 8` (line 26), with a `const` assert at line 448 that must change with the bump.
- `crates/slicefs-cli/src/seed.rs`: store creation.

### Established Patterns
- `SegmentReader` skips unknown record types today, so registry records must be hard errors on decode failure.
- Every commit seed deletes older segments; the registry must be in every seed.
- WAL strategies: `wal/per_op.rs`, `wal/periodic.rs`, `wal/flush_on_fsync.rs`.

### Integration Points
- `store.rs` `finish_inner` (commit and seed under `commit_lock`).
- `filesystem.rs` `gc_start_with`, `gc.rs` offline paths, rehash `RootSet`, scrub.
- `mount.rs`, `cli.rs`, `main.rs`, `fuse_callbacks.rs`, `oplog.rs`: snapshot references to remove.

</code_context>

<specifics>
## Specific Ideas

- Research file: `.planning/research/SUMMARY.md` (D1-D18), `ARCHITECTURE.md`, `PITFALLS.md` (P1, P6, P7, P10, P12, P13, P19, P20).
- The GC "unchanged" skip must still work: "changed" is the tree hash; the skip also needs a registry epoch (P12).

</specifics>

<deferred>
## Deferred Ideas

- Registry as a prolly map (FUT-04).
- Pins on file manifests or subtrees (FUT-01, FUT-02).

</deferred>
