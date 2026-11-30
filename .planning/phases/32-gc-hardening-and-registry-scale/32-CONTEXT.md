# Phase 32: GC hardening and registry scale - Context

**Gathered:** 2026-11-30
**Status:** Ready for planning

<domain>
## Phase Boundary

GC stays correct while refs change and when refs are many, and the cost of a large registry is measured before any command creates refs freely (#86). Requirements: GC-02, GC-03, REG-06.

Not in this phase: user commands that create refs (Phase 33), the per-root flock (Phase 33), expiry records (Phase 33), mount `--root` and temp branches (Phase 34), the `ctl/` spool (Phase 35), rehash over refs and crash rounds with refs (Phase 36). No caller outside tests makes refs yet; this phase hardens the API (`put_ref` / `del_ref`) that Phase 33 will call.

</domain>

<decisions>
## Implementation Decisions

### Carried from Phase 31 (not reopened)
- Registry is an in-RAM `BTreeMap` with a full checkpoint in each `RootUpdate`; caps `MAX_REFS` = 16,384 and `MAX_CHECKPOINT_BYTES` = 32 MiB (review WR-04).
- `Registry::gc_roots` is the only root source; the mark takes each target commit and its tree, never parents.
- `put_ref` already refuses a target that is not a commit (`RefChangeError::NotACommit`, WR-02 part 1). Part 2, the race with a running online GC, is this phase (GC-02).
- `gc_roots_at()` records the root and the registry epoch at the first root take of a GC run (WR-06); the online-GC skip uses that.
- No store backward compatibility; format may change freely (still format 9 unless a record layout must change).

### Decided autonomously
- [GC-02 capture] Q: "When is the registry captured?" → Selected: "once, under the same exclusive gate hold as the GC start (`gc_begin_full` or its current equivalent), and that frozen list is used for every partition and every retry of the run" — research D12, PITFALLS P2.
- [GC-02 protocol] Q: "Publish-then-verify or read-under-commit_lock?" → Selected: "a short written spike decides (research D12); default publish-then-verify: the ref is published (synced) first, then its target closure is checked; on failure the ref is deleted and the call fails with an error that names the ref" — the spike result goes in the phase research file; the choice is internal and reversible.
- [GC-02 proof] Q: "How to prove it?" → Selected: "forced interleavings in tests (fault or hook points in GC and in `put_ref`), not timing-based sleeps" — deterministic tests.
- [GC-03] Q: "Mark cost fix?" → Selected: "measure first at 1, 100 and 10,000 refs that share a 1M-inode state; if refs that share one tree cost one walk each, add the cheapest fix that keeps memory bounded (for example skip a root whose tree key was already walked in this run, or reuse the existing live set as the visited check); else document the limit" — research D13. No whole map in RAM: a visited set must be bounded or reuse the existing mark structure.
- [GC-03 scale] Q: "1M-inode fixture cost?" → Selected: "build the fixture with the metadata API (no FUSE); if 1M inodes is too slow for the normal suite, the bench is `#[ignore]` or a bench binary, run by hand, and its numbers are recorded in the docs" — test-time budget.
- [REG-06] Q: "What to measure?" → Selected: "commit time and checkpoint size with 10,000 refs (and 1 and 100 for scale); write the soft limit and the numbers into `docs/user/limits.md`" — research D2 (about 1-1.5 MB per commit expected).
- [REG-06 fix?] Q: "Build a prolly registry if 10k is slow?" → Selected: "no; document the limit (FUT-04 holds the prolly registry)" — owner rule "no work before needed".

- [Research A1] Q: "Closed frozen list or floor?" → Selected: "the registry captured inside the gate hold at GC start is a floor: every part of a partitioned GC uses that captured list plus the current registry and the current head, so a head commit or a ref made between parts is never lost" — correctness; the closed list of the first wording can lose objects.
- [Research A2] Q: "Raw-hash ref during a running GC: refuse (protocol C) or make-and-keep (protocol A)?" → Selected: "protocol C: a target named by a ref or the head is published with no walk; a raw hash is verified first (no lock), then published only if `ChunkStore::gc_state()` shows no GC began or runs; else the call fails with `GcRunning` and names the ref (the caller can retry after the GC)" — no ref can ever point at swept objects, no crash window between publish and verify, no new chunk-store touch API; reversible (no user command calls it before Phase 33). Phase 33 commands show the error and suggest a retry.
- [Research GC-03] Q: "Mark-cost fix?" → Selected: "a capped exact visited set of internal and leaf prolly nodes, leaves capped so internal nodes keep room (one per map, 16 MiB cap, strict mark walks only, not scrub; leaves added at plan check round 1: a leaf ID is its content hash and its first visit in the same mark already gave its entries) with a skip hook in `prolly::visit` checked before the child is loaded; the temp-space estimate follows the set; flip `tag_roots_cost_one_walk_each`; `gc_mark_heap_does_not_grow_with_the_map` must still pass" — measured 4.0 s per distinct root on 1M files (about 11 h at 10,000 refs); the cap keeps memory bounded.
- [Research REG-06] Q: "Fix the registry?" → Selected: "no: 768,896 B checkpoint and flat 97-103 ms commit at 10,000 refs; record the numbers in a new `docs/research/ref-scale.md` and the soft limit in `docs/user/limits.md` and `docs/design/limits.md`; the quadratic `push_commit` (753 ms at 16,384 refs) is recorded, not fixed" — no work before needed.

### Claude's Discretion
- Names of hook points, bench layout, exact wording of errors.
- Whether the measurement lives in a bench crate (`benchmarks/`) or an ignored test.

</decisions>

<code_context>
## Existing Code Insights

- `crates/metadata/src/registry.rs:381` `gc_roots`, `:395` `gc_roots_lenient`.
- `crates/metadata/src/store.rs:1487` `put_ref`, `:1571` `registry_epoch`, `:1587` `gc_roots`, `:1595` `gc_roots_at`.
- `crates/slicefs-cli/src/online_gc.rs:301` online-GC skip with the registry epoch; partitioned fallback takes roots again (WR-06 note).
- `crates/slicefs-cli/src/filesystem.rs` `gc_start_with`; `crates/metadata/src/gc/mod.rs` mark.
- `crates/slicefs-cli/tests/registry_gc_tests.rs`: fixture with one ref of each kind.
- Phase 31 review (`.planning/phases/31-registry-commits-and-format-9/31-REVIEW.md`) WR-02 and WR-06 notes.

</code_context>

<specifics>
## Specific Ideas

- Research: `.planning/research/SUMMARY.md` D2, D12, D13; `PITFALLS.md` P2, P3, P4, P5, P12, P17.
- The old test `snapshot_roots_cost_one_walk_each` recorded one walk per root as an accepted cost; check whether a tree-key skip removes it.

</specifics>

<deferred>
## Deferred Ideas

- Registry as a prolly map (FUT-04).
- Grace period for objects of a just-deleted ref (PITFALLS D12 note) unless the spike shows it is needed for correctness.

</deferred>
