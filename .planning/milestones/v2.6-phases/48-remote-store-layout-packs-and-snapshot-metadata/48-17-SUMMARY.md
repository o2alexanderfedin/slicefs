---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 17
subsystem: metadata
tags: [refcount, "165", metadata-store, tests]
status: complete
requires: [48-01]
provides: [DictMetadataStore with no count API, testkit with no count rows]
affects: [48-18]
tech-stack:
  added: []
  patterns: [liveness from the tree walk only; tracer test with collect + scrub_commit]
key-files:
  created:
    - crates/metadata/tests/no_refcount_tests.rs
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/src/closure.rs
    - crates/metadata/src/rehash/mod.rs
    - crates/metadata/src/testkit.rs
    - crates/metadata/src/pmap.rs
    - crates/metadata/tests/commit_bench.rs
    - crates/metadata/tests/commit_counter_tests.rs
    - crates/metadata/tests/commit_crash_tests.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/metadata/tests/scrub_walk_tree_tests.rs
    - crates/metadata/tests/slice_refs_tests.rs
    - crates/metadata/tests/support/branch.rs
    - scripts/fault-ledger.tsv
  deleted:
    - crates/metadata/tests/refcount_tests.rs
decisions:
  - "The count map, its REFCOUNTS slot, K_MAP_REFCOUNT, TestTree::Refcount and the rehash rebuild stay (empty) until 48-18; record 197 bytes, header slicefs-store 10"
  - "pmap.rs MapTree::for_each_value and overlay pending removed in 48-17 (orchestrator order: develop must stay clippy -D warnings clean)"
metrics:
  completed: 2026-12-11
estimate:
  tokens: 80000
actuals:
  tokens: 17000    # chars/4 over the crates+scripts diff (68 KB)
  tasks: 3
  commits: 8       # git rev-list --count plan_head_before..HEAD: 3 task commits + 1 merge of develop + 4 docs commits of 48-05 that came in with the merge (4 with --first-parent)
plan_head_before: ffe86f21fb521a61dade776290398ffe91370773
plan_head_after: 10fd84fa56f41eb78c80f5ed7393980ad2f50f6f
---

# Phase 48 Plan 17: The metadata store has no count API (#165, part 2) Summary

`DictMetadataStore` lost `increment_refcount`, `decrement_refcount`, `change_refcount`, `get_refcount`, `saturated_refcount_count` and the deferred `refcount_error` check at commit; the testkit writes an empty count map; no metadata test makes or reads a count; a tracer shows shared content and an unlink commit, collect, reopen and scrub clean with no count call.

**PR #509** (`feature/48-17-count-api` into `develop`), head `10fd84fa`. Head contains current `develop` (1bf23c9f, the merge of #508). Not merged (orchestrator gate).

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 2a5ac9ca | feat(48-17): the metadata store has no count API (#165) |
| 2 | cddb55f9 | test(48-17): metadata tests without count rows |
| 3 (deviation) | 13489129 | refactor(48-17): remove the MapTree methods that only the count API used |
| - | 10fd84fa | Merge branch 'develop' into feature/48-17-count-api (docs of 48-05 only) |

## Deleted tests

| Test | Why |
|------|-----|
| `crates/metadata/tests/refcount_tests.rs` (whole file: `test_increment_refcount_from_zero`, `test_decrement_refcount`, `test_get_refcount_unknown_returns_zero`, `test_two_inodes_sharing_same_content_digest_have_refcount_two`, `test_refcounts_survive_commit_load_round_trip`, `refcounts_from_threads_lose_nothing`) | only subject was the count table |
| `store.rs::test_refcount_saturates` | tested saturation of the removed increment |
| `store.rs::test_refcount_decrement_saturated` | tested the removed decrement |
| `store.rs::test_saturated_refcount_count` | tested the removed `saturated_refcount_count` |
| `store.rs::refcount_changes_follow_the_tree` | tested the read-modify-write of the removed API |
| `store.rs::a_dropped_refcount_change_is_never_committed` | tested the removed deferred count error; item removed from row 33 of `scripts/fault-ledger.tsv` |
| `rehash/mod.rs::a_stale_refcount_is_dropped_and_counted` | needed the API to make a stale row (48-18 removes the stale count) |
| `pmap.rs::for_each_value_sees_each_key_once_across_a_flush` | tested only `MapTree::for_each_value`, removed (deviation 1) |

## Changed tests (kept their main check)

- `store.rs`: `the_walk_gives_the_pages_and_the_keys_of_the_lists` no longer checks the count tree (it is empty); it checks manifest-before-xattr order. `a_failed_commit_before_install_requeues_every_overlay` and `a_failed_commit_after_install_keeps_the_state` lost their count side checks.
- `closure.rs`, `rehash/mod.rs`: `add_file` makes no count; the rehash `tree()` oracle has no count column.
- `commit_crash_tests.rs`: no count model, no walk of the count slot, no `const REFCOUNTS`; `TREES` has 4 trees; the `TestTree::Refcount` match arms are `unreachable!` (48-18 removes the variant). `random_op` rolls `below(82)` (the 18 % count steps are gone; unlink is the last arm). The three fault-ledger tests keep their names and pass.
- `commit_counter_tests.rs`: `one_change_in_every_tree` asserts the count tree has 0 entries and writes 0 nodes, and checks heights/work over the other four trees (slack `2 * trees`, now 8 instead of 10: lower, not raised). `a_bulk_store_is_the_store_of_the_product_calls` still gives the same root record (both sides have an empty count map).
- `slice_refs_tests.rs::the_writers_of_the_maps_files_lists_roots_and_commits_write_their_kinds`: `K_MAP_REFCOUNT` left the expected kinds (no node of that kind is put now).
- `commit_bench.rs`, `commit_tests.rs`, `scrub_walk_tree_tests.rs`, `support/branch.rs`: count calls removed.
- The `197` pins stay (48-18 changes them).

## Deviations from Plan

**1. [Orchestrator order] `pmap.rs` edited: `MapTree::for_each_value` and the overlay `pending` removed.** The plan said not to edit `pmap.rs` and to leave the unused method for 48-18. Both methods became `dead_code` warnings, and `scripts/safety/clippy.sh` uses `-D warnings`. The orchestrator ordered the removal in this PR. The unit test of `for_each_value` went with it. 48-18 has no unused `MapTree` method left to remove from `pmap.rs` (it still moves the `Site::Refcounts` test sites).

**2. [Rule 2 - stronger tracer] The tracer also runs a collection.** The tracer runs `collect` before the reopen. It checks that the shared content stays for A and that the content only C held is gone, then runs `scrub_commit`. This shows liveness comes from the tree walk. The test has no RED state: it calls no count method, so it would also pass on develop. It is a guard, not a TDD red/green pair.

**3. [Rule 1] One test needed a fix that the plan's facts did not list.** `slice_refs_tests.rs::the_writers_of_the_maps_files_lists_roots_and_commits_write_their_kinds` expected a node of kind `K_MAP_REFCOUNT`. It failed in a deterministic way because no code writes the count map now. It was not a flake. The fix is at the cause (the expected kinds list), not a weaker bound.

**4. Two stale doc comments in `store.rs` were reworded.** These were `manifest_digest` ("leaks a refcount") and `referenced_roots` ("with no refcount"). The module lock-order note on refcount changes was also removed.

## Verification

- `cargo test -p metadata --test no_refcount_tests`: 1 passed.
- `cargo test -p metadata --lib`: 177 passed (before the pmap test removal).
- `cargo test -p metadata --no-fail-fast` (final code): 21 binaries, 294 passed, 0 failed.
- `cargo test --workspace --no-fail-fast`: exit 0, 2482 passed, 0 failed. This run tested the code before the `pmap.rs` removal (metadata unittests: 177). The final metadata run and the workspace `clippy.sh` cover the `pmap.rs` change. The later merge of `develop` brought docs only.
- `scripts/safety/clippy.sh` (RUST_STABLE=stable): `CLIPPY result=ok`, `UNSAFE result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- Acceptance greps: no `pub fn increment/decrement/get_refcount/saturated_refcount_count` or `refcount_error` in `store.rs`; `REFCOUNTS` is still in `store.rs`; the fault ledger has no `a_dropped_refcount_change_is_never_committed`; `refcount_tests.rs` is gone; `commit_crash_tests.rs` has 0 `REFCOUNTS`; 0 hits of the API/testkit names in `crates`.
- crash.yml (optional, not awaited): run 48926527829 (`mode=both rounds=50`).

## Notes for plan 48-18

- No unused `MapTree` method is left in `pmap.rs` (see deviation 1).
- `TestTree::Refcount` is now only reached by `fail_next_flush`/`set_flush_hook_of` in `store.rs` and by the `unreachable!` arms in `commit_crash_tests.rs`. Remove the variant together with them.
- The rehash `stale_refcounts` stat and `refcount_tree` still run (they copy an empty map).

## Known Stubs

None.

## Issues filed

None. No flake seen.

## Self-Check: PASSED

- FOUND: crates/metadata/tests/no_refcount_tests.rs (on the branch)
- FOUND: 2a5ac9ca, cddb55f9, 13489129, 10fd84fa (ancestors of the pushed head)
- PR #509 open into develop
