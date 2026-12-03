---
phase: 36-rehash-crash-tests-and-docs
plan: 01
subsystem: rehash
status: complete
tags: [rehash, commits, refs, parents, OPS-01]
requires: [31-09]
provides: [rehash parent remap, parents-first rewrite]
affects: [crates/slicefs-cli/src/rehash.rs, docs/design/chunk-store.md]
tech-stack:
  added: []
  patterns: [explicit-stack dependency order over the live commits]
key-files:
  created: []
  modified:
    - crates/slicefs-cli/src/rehash.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - docs/design/chunk-store.md
decisions:
  - "Rehash rewrites the live commits (head commit and ref targets) parents first; a live parent gets its new hash, a parent that is not live keeps its old hash and reads as pruned"
  - "A child commit gets a new object also when only a parent moved (third clause of the write condition)"
metrics:
  duration: 95min
  completed: 2026-12-01
actuals:
  tokens: 6200
  tasks: 2
  commits: 2
plan_head_before: 66c3591d0b84b9655e305c28ba8d062292d21f18
plan_head_after: 561a123
---

# Phase 36 Plan 01: Rehash parent remap Summary

`slicefs rehash` now gives the new hash to each live parent. The rewrite runs parents first, in dependency order: an explicit stack over the live commits (the head commit and the ref targets), not the registry order. A child gets a new commit object when its tree changed, when its own key has another hash, or when one of its parents moved. A parent that is not live keeps its old hash and reads as pruned.

## Commits

| Task | Commit | What |
|------|--------|------|
| 1 (tracer) | e40f87f | `parents_first` in `rehash.rs`, parents mapped through `commit_map`, the third write clause, the module doc and the loop comment; two changed tests and two unit tests |
| 2 | 561a123 | the chain, moved-parent and chain rerun tests; `docs/design/chunk-store.md` "Rehash (#62)" |

## What was built

- `rehash.rs`: `fn parents_first(&[(ObjectKey, Commit)]) -> Vec<usize>` puts each live parent before its child. It uses one `HashMap` index, one state byte per commit and an explicit stack (no recursion). Its memory is bounded by the live commit count, and the registry caps that count. The walk also ends on a cycle; the unit test `parents_first_ends_on_a_cycle` shows it. In `rewrite_and_switch`, `parents = c.parents.map(commit_map.get(p).unwrap_or(p))`, and the write condition is `tree != c.tree || key.tag() != target.tag() || parents != c.parents`. `registry.remap_targets` uses the same `commit_map` as before.
- Tests in `rehash_tests.rs`:
  - `a_store_with_a_tag_rehashes_every_ref_to_sha256` (changed): main's one parent is the tag's new commit. That commit reads and its tree is the tag's new tree. The tag's commit keeps no parents. A second run moves no ref.
  - `a_rehash_keeps_the_new_head_commit_and_a_mount_accepts_it` (changed): the seed commit is not live, so it keeps its old hash and does not read. Scrub is clean.
  - `a_three_level_chain_is_rewritten_parents_first` (new): C0 has `v1`, C1 has `v2` and `p1`, C2 is main. The test asserts that the registry order is main, then `v2`, then `v1`. After the rehash the links are main -> v2' -> v1' and `p1 == v2'`. Every ref reads the same files, scrub is clean, and a second run says "no root changed" with equal targets. Then each ref opens through `mount::start(StartArgs { root: Some(..) })` and `common::dump` of the mount is the same as the ref's tree: `v1`, `v2` and `p1` read-only, main writable (opened last).
  - `a_chain_after_a_stop_at_each_step_then_rerun` (new): for each `Step`, the chain links hold after the stop and a run again, and the run after that says "no root changed".
  - `a_moved_parent_gives_a_new_child_commit` (new): main's tree key does not change, main gets a new commit object, and its parent is v1's new commit.
- `docs/design/chunk-store.md` "Rehash (#62)": the rule. The live commits are the head commit and the ref targets. A live parent gets its new hash (parents first). A parent that is not live keeps its old hash and reads as pruned. A child gets a new object when a parent moved. Grep found no other text in `docs/`, `README.md`, `cli.rs` or the code that says the parents are copied as they are. `metadata-maps.md` "Rehash" and the `Rehash` help text do not name parents.

## TDD record

- RED (Task 1): `a_store_with_a_tag_rehashes_every_ref_to_sha256` failed with "main names the tag's new commit". Left: the tag's old BLAKE3 commit (`0x1e...`). Right: the new SHA-256 commit (`0x12...`). `a_rehash_keeps_the_new_head_commit...` passed at once, as expected (a pruned parent keeps its old hash in both versions).
- Task 2 tests passed at once on the Task 1 code. Each was made to fail once:
  - Mutation 1, a loop in registry order `0..old.commits.len()`: the chain test, the chain rerun test, the tag test and the moved-parent test all failed ("main follows v2").
  - Mutation 2, the clause `|| parents != c.parents` removed: only `a_moved_parent_gives_a_new_child_commit` failed ("main names a new commit object"). That is the P2 case.
  - `rehash.rs` was restored with `git checkout` after each mutation, and `git status` showed it clean.

## Deviations from Plan

1. **[Rule 3 - Fixture] Moved-parent fixture needs one xattr.** The plan's fixture (one seeded file, then with SHA-256 the mount removes it and writes one file) leaves the seed's empty `xattr_data` node with BLAKE3. So main's tree tags were `{0x12, 0x1e}`, not pure SHA-256. The smallest fixture that gives a pure SHA-256 tree adds one `test_setxattr` on the new file. With it, all five maps (manifest, refcounts, xattrs, inodes, directories) are written again. The test doc records this.
2. **Branch name.** The plan said `feat/phase-36-rehash-parents` from `develop`. The orchestrator gave `feat/phase-36-plan-01` from `origin/plan/phase-36`, and the work is on that branch. The agent-namespace commit check was not applied because the launcher named this branch.
3. **Gate run twice.** The first plan gate failed in two test binaries that this plan does not touch. On the host, `flusher_tests::the_flusher_skips_a_cell_with_a_step_in_flight` failed ("parked: Timeout"). In Docker, 6 `ctl_spool_tests` failed. The logs show I/O stalls (an index seal of 20.5 s), and the host load average was 33 while two other plans ran at the same time. `flusher_tests` alone passed 26/26. A second full run (`--no-fail-fast`, and Docker `test`) was green.

## Gate results

- `scripts/safety/clippy.sh`: EXIT=0 (`CLIPPY ... result=ok`, `UNSAFE ... result=ok`), before each commit.
- `cargo test --workspace`: EXIT=0 before commit 1 (109 ok). On the final tree, with `--no-fail-fast`: EXIT=0, 109 `test result: ok`, 0 FAILED.
- `scripts/docker-linux-test/run.sh test` (own volume `slicefs-target-36-01`, removed after): EXIT=0, 110 `test result: ok`, 0 FAILED.
- Quick checks: `rehash_tests` 32/32, `registry_gc_tests rehash_keeps_every_ref` 1/1, `scrub_report_tests` 9/9, `rehash::tests` 2/2.
- Acceptance greps: 'copied as they are' 0 in `rehash.rs` and in the tests; 'parents first' 2; both new test fns 1; 'same time, node, message and parents' 0 in `chunk-store.md`.

## Findings (not fixed, out of the plan's files)

- `RefEntry.parent` (the commit that a ref was made from, shown by `root list` as `parent`) is not remapped by `Registry::remap_targets` (`registry.rs:645`), which maps only `target`. After a rehash, `root list` shows the old hash in that column. The field is not a GC root, so no data is at risk. A fix belongs in `registry.rs` (a remap of `parent` too), which is not in this plan's file list.

- Fixed after the coordinator asked for it (the commit after `939991e`): `Registry::remap_targets` now maps the `parent` of a ref with the same old-to-new map (a key out of the map keeps its old hash). Tests: `registry::tests::remap_targets_maps_the_parent_too` and `rehash_tests::root_list_shows_the_new_parent_of_a_clone_after_a_rehash` (RED: the parent stayed `1e...`). Doc: `chunk-store.md` "Rehash (#62)". Gates: clippy EXIT=0, workspace EXIT=0 (109 ok), Docker `test` EXIT=0 (110 ok).

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/src/rehash.rs, crates/slicefs-cli/tests/rehash_tests.rs, docs/design/chunk-store.md
- FOUND: e40f87f, 561a123 (ancestors of HEAD)
