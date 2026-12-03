---
phase: 32-gc-hardening-and-registry-scale
plan: 04
subsystem: metadata
tags: [gc, mark, prolly, visited-set, temp-space, rust]

requires:
  - phase: 32-gc-hardening-and-registry-scale
    provides: "registry capture and floor per GC run (plan 32-03)"
provides:
  - "prolly::visit_skipping(ctx, root, skip, f): skip asked for the root and every child, leaves included, before the load; visit delegates to it"
  - "Seen: exact, capped visited set of prolly nodes, one set per map, 16 MiB total as an entry count, leaves at most a quarter"
  - "for_each_referenced_skipping (strict, with the set); the lenient walk (scrub) and tree_nodes pass none"
  - "mark_with(seen_max); live_objects_partition makes its own set per call"
  - "temp_keys / EXTRA_ROOT_KEYS: the temp-space estimate counts the largest root plus a fixed amount per other root"
affects: [32-05 registry scale bench, 33 ref commands]

actuals:
  tokens: 6700
  tasks: 3
  commits: 3

plan_head_before: 17536ac
plan_head_after: b178be9edb79932148ffcf5bbbc2a613698b3c9a

tech-stack:
  added: []
  patterns:
    - "A node is recorded after it loaded and before its entries go to the mark; a hit is skipped before the load (the first visit of the same call already gave its node and all entry keys)"
    - "One visited set per mark call, per map; a cap only costs a repeat walk, never a missed object"

key-files:
  created: []
  modified:
    - crates/prolly/src/visit.rs
    - crates/prolly/src/lib.rs
    - crates/prolly/src/tests.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/gc/mod.rs
    - crates/metadata/tests/gc_prolly_tests.rs

key-decisions:
  - "SEEN_ENTRY_BYTES = 64, so SEEN_CAP_BYTES (16 MiB) is 262,144 entries; leaves take at most 65,536 of them; EXTRA_ROOT_KEYS = 4,096 (as planned)"
  - "Seen has a with_default_cap constructor used by live_objects_partition; mark_with takes the entry count for tests"

status: complete
---

# Phase 32 Plan 04: Visited set in the strict mark, temp-space estimate Summary

The strict GC mark walks (`live_objects_exact` through `mark`, and `live_objects_partition`) now keep one exact visited set of prolly nodes (internal nodes and leaves) per map, made fresh in each call. A node that an earlier root of the same call walked is skipped before it is loaded. Two roots that share a 100,000-file state cost one walk plus the changed path. Scrub never skips. The temp-space check no longer scales with the number of roots.

## What was built

- **`prolly::visit_skipping`:** the skip callback is asked for the root and for every child (leaves included) before `load_child`. A skipped node costs no read and does not reach `f`. `visit` is a call of it with a skip that is always false; its signature is unchanged.
- **`Seen` (`gc/mod.rs`):** five `HashSet<ObjectId>` (one per map), an entry count, a leaf count, a cap. `insert` is a no-op at the cap, and for a leaf at a quarter of the cap. It grows on demand (no `with_capacity`).
- **`store.rs`:** `walk_tree` takes `Option<&mut Seen>` and a map index; it records each node after it loaded and before its entries go to the callbacks. One private function `for_each_referenced_with` serves the strict walk, the skipping walk and the lenient walk; the lenient one and `tree_nodes` pass no set.
- **`temp_keys`:** `file_roots + min(sum, largest + EXTRA_ROOT_KEYS * (n - 1))`, all saturating; `check_temp_space` collects the per-root estimates into it.

## Tests

- `prolly --lib visit`: 9 passed (3 existing, 6 new: no skip equals `visit`, skipped subtree, skipped child and skipped leaf never loaded, skipped root, skip asked before every load).
- `metadata --lib gc::`: 19 passed (was 13; new: `the_visited_set_marks_the_same_objects_at_every_cap` at caps 0, 1, 2, 4, 8 and the default, `scrub_reports_damage_under_a_shared_node_for_every_root`, 4 `temp_keys_*`). The scrub test asserts that the damaged node is a leaf of the directory map under an internal root, so a skipping scrub would fail it.
- `gc_prolly_tests`: 8 passed. `tag_roots_share_walked_subtrees` (100,000 files, manifest tree height 3) prints: 1 root 3,042 inserts; 2 roots 3,051 inserts; extra 9; 3 changed manifest nodes. Then a full GC; every node and content key of both roots reads.
- Mutation check by hand: `mark` with a cap of 0 (the old behavior) gives 2 roots 5,688 inserts, extra 2,646, and the test fails ("the second root cost 2646 inserts for 3 changed nodes"). Source restored.
- `gc_prolly_memory_tests` (`gc_mark_heap_does_not_grow_with_the_map`): 1 passed. `ref_race_tests` 11, `gc_tests` 3, `slicefs-cli` `scrub_report_tests` 8, `registry_gc_tests` 14, `gc_online_tests` 17: all passed.
- `cargo test --workspace` (host) before the Task 2 and Task 3 commits: 1969 and 1973 passed, 0 failed, 15 ignored (1961 before this plan).
- `cargo clippy --workspace --all-targets`: no warning in `crates/` (two existing warnings in `benchmarks/prolly-bench`, and the vendored fuser).
- `scripts/docker-linux-test/run.sh test`: exit 0, 2082 passed, 0 failed, 15 ignored.
- Acceptance greps (comments excluded): `pub fn visit_skipping` 1; `SEEN_CAP_BYTES` 5 in gc/mod.rs; `for_each_referenced_skipping(` 2; `visit_skipping(` in store.rs 1; `Seen` in the lenient walk 0; `with_capacity` 0; `EXTRA_ROOT_KEYS` 6; `fn temp_keys` 1; old test name 0.

## Commits

- 1e45319 feat(32-04): prolly::visit_skipping, a skip callback asked before a node is loaded
- 7754240 feat(32-04): capped visited set of prolly nodes in the strict mark walks (GC-03)
- b178be9 feat(32-04): temp-space estimate counts the largest root plus a fixed amount per other root (GC-03)

## Deviations from Plan

**1. [Test of existing behavior changed] `the_streamed_mark_gives_the_live_set_of_the_key_lists`.** It pinned the old rule that a tree node is added once per root (it counted the tree nodes of every root with duplicates). With the set, each distinct node is added once, so the expected add count uses the distinct tree nodes. The marked set it checks is unchanged.

**2. Task 1 commit gate.** The Task 1 commit was made after `cargo test -p prolly` (54 passed) and `cargo check --workspace --all-targets`, not the full workspace test (the change is an added function and an unchanged-behavior delegation). The workspace test ran before the Task 2 and Task 3 commits.

**3. Ledger.** The ledger file was written after Task 1 (base 17536ac, the HEAD at plan start); `git rev-list --count 17536ac..HEAD` gives 3.

**4. `scrub_reports_damage_under_a_shared_node_for_every_root` damages the last node of `tree_nodes`** (a leaf of the directory map, shared by both roots because the edit changes the manifest map only) instead of choosing a leaf through the map trees by hand; the test asserts it is a leaf and not the root of an internal-rooted map.

## Known Stubs

None.

## Threat Flags

None. T-32-11 (a skip that hides a live object): exact set, insert only after a load, strict walks end the mark on any error, fresh set per call, same marked set at caps 0, 1, 2, 4, 8 and the default, full GC readback. T-32-12: 16 MiB total cap as an entry count, grows on demand, memory test passes. T-32-13: lenient walk takes no set, shared-damage test. T-32-14: `temp_keys`.

## GC-03 status

Open on purpose. The fix and its estimate are in; GC-03 closes after the 32-05 bench measures the per-ref cost that remains.

## Self-Check: PASSED

Files found: the six modified files and this summary. Commits 1e45319, 7754240 and b178be9 are ancestors of HEAD. 
