---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 10
subsystem: storage-engine
status: complete
tags: [D-10, "#515", "#281", pack-list, OBJ-04]
requires: ["49-06"]
provides:
  - "storage_engine::pack_list::{ListBuilder::merge, Merged, find_in, changed_vec, INDEX_BUFFER}"
  - "Writer: no State::base; listing lock; prepare gives fresh packs; delta(base, fresh); commit_on"
  - "conformance::{commit_listed, list_peak, condemn} (test seams)"
affects: [49-13, 49-20]
tech-stack:
  added: []
  patterns: ["a commit list = merge(head list, added, removed); a page with no change keeps its name"]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/pack_list.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/conformance/mod.rs
    - crates/storage-engine/tests/pack_list.rs
    - scripts/storage-inventory.sh
decisions:
  - "A page of the base keeps its name when no added or removed pack is in its key range [first key, first key of the next page) and the open page of the new list is empty there; a page whose merged packs equal its packs keeps its name too (hits name packs that the base has)"
  - "No change at all: the merge gives the base list name and writes nothing (a commit or a tag can name the same list object as the head)"
  - "The index entries of a build go to a plain spool file (32 in RAM), no external sort: they come in key order"
  - "T-49-21: a writer lock `listing` (order: tag, listing, open, flight, held, state) is held from the read of the head list to the swap that names the new list; after a swap with an unknown result the branch is read again (and a commit that landed is found) before the base is read; a head that differs from the base at the swap gives LeaseLost"
  - "Named packs (excluded) are looked for in the base only in the pages whose range can hold them; State::outside remembers the named packs that the head list does not hold, so the next commits do not read those pages again"
  - "Snapshot builds (commit_with_snapshot, publish_with_snapshot) take the merged list in RAM (changed_vec) because snap_make holds its dictionary; hold_packs reads the source list page by page. Issue #557 filed for snap_make"
metrics:
  completed: 2026-12-12
actuals:
  tokens: 15556   # 62,224 chars / 4 of git diff ff9f2c50..2f326dbc -- crates scripts
  tasks: 3
  commits: 14     # git rev-list --count ff9f2c50..HEAD; 7 first-parent (6 own + 1 merge of develop), 7 come from the merge (49-15)
plan_head_before: ff9f2c5034e732b68e78de7d59089a6fcafa19e2
plan_head_after: a951779ad652bc65576bfe0c3048deb884ec4316
---

# Phase 49 Plan 10: consecutive commits share pack-list pages; no whole list in the writer Summary

`ListBuilder::merge` builds each commit's list from the head's list and the packs that came and went; unchanged pages keep their names, and the writer no longer holds any whole pack list (D-10).

- PR: https://github.com/o2alexanderfedin/slicefs/pull/567 (head a951779ad652bc65576bfe0c3048deb884ec4316, base develop, contains origin/develop 633950df; not merged). "Part of #515, Part of #281"; GitHub shows no closing reference.
- Crash run (optional, mode both, rounds 50, on f5b2928d before the last two commits, not waited for; URL also in the PR body): https://github.com/o2alexanderfedin/slicefs/actions/runs/49076222499

## Commits (first parent)

| Hash | Message |
|------|---------|
| e75110d7 | test(49-10): consecutive commits share list pages (RED) |
| fcc7896a | feat(49-10): commits share unchanged pack-list pages (D-10) |
| 18fbae81 | docs(49-10): the doc of InFlight is on InFlight again; lock order text |
| 2f326dbc | chore(49-10): the index spool of a pack-list build is host scratch (storage inventory) |
| f5b2928d | Merge remote-tracking branch 'origin/develop' into feature/49-10-shared-pages (49-15) |
| 84370f45 | refactor(49-10): merged_vec is changed_vec (one pub fn merge) |
| a951779a | fix(49-10): build_list only with the conformance seams (no dead code in a plain build) |

## Object and high-water counts (cut 1 in 64, max 256 packs per page)

| Test | Count |
|------|-------|
| a_commit_with_one_new_pack_writes_at_most_three_list_objects (20,001 packs) | 2 list objects written, 291 pages shared |
| a_removed_pack_changes_one_page (20,001 packs, one condemned and gone) | 2 list objects written |
| the_writer_holds_no_whole_list (50,000 packs, 10 commits) | writer list peak 540 entries (< 2 x 256 + 64); a new open: 0 |
| the_first_commit_after_a_snapshot_head (5,001 packs) | 80 objects in one pass (no shared page), then 2 written |
| a_merge_gives_the_pages_of_a_new_build | 30 random merges: same packs and same page bounds as a new build; no change gives the base, 0 written |
| a_commit_names_more_than_453000_packs (49-06 tracer) | builder peak now 287 entries (was 512) |

Mutation check: with page reuse turned off in `merge`, 5 tests fail (both sharing tests, the merge test, the snapshot-head test, and the 49-06 test that now expects a tag with no change to name the list of the head).

## Holders of a whole list that remain

- Snapshot builds: `snap_make` (`places`: `loaded`, `seen`; `Built.packs`) and its callers (`changed_vec` for snapshot commits and tags; the held `Vec` and `State::adopted` of `publish_from_with_snapshot`). No plan of phase 49 covers this: issue #557 filed.
- Collector (`named`, `Kept.packs`): plan 49-13.
- Plain reader (`Known.packs` slot table): outside #515 (Q-49-3), 49-13 files its issue.

## Tests run

- `cargo test -p storage-engine --test pack_list`: 11 passed (6 old, 5 new); after the develop merge: pack_list 11, fork 22, review 6 passed.
- `cargo test -p storage-engine --no-fail-fast`: 293 passed, 0 failed.
- `MODEL_RUNS=200 cargo test -p storage-engine --test model`: passed (235.3 s).
- `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests` (macOS CI set): 4 + 5 passed, 5 ignored (need an S3 server); again after the develop merge: same.
- `cargo test --workspace --no-fail-fast --exclude storage-engine`: 2,328 passed, 2 failed: `chunk-store front_16mib_chunks_8_writers_stay_below_512mib` (known flake #541, upload slot wait of 10 s real time) and `storage-cli processes a_directory` (known flake #538, 0 reads on a busy host). Host load average was 20 to 30. `a_directory` on develop ff9f2c50 on the same host passed once and failed once with the same counts, so it is not caused by this plan. Comments added to #538 and #541.
- Task 3 criterion "`cargo test --workspace` exits 0" is not met to the letter: the run exited 101 because of the two known flakes above. A rerun of `a_directory` on the branch with `PROCESS_SECONDS=30` passed: 48 puts, 18 killed, 79 reads, 2 collections.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok (before and after the develop merge, on the final head). `cargo clippy -p storage-engine -- -D warnings` with no features: clean after a951779a (`build_list` was dead code in a plain build).
- On the final head: `cargo test -p storage-engine --test pack_list --test fork --test review`: 11, 22, 6 passed.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0 (after one new rule for the index spool).

## Deviations from Plan

1. **[Rule 3] Storage inventory rule.** The index spool uses `std::fs::File` in the scratch folder; the gate flagged 5 unclassified prod hits. Added one host-local rule for `pack_list.rs` in `scripts/storage-inventory.sh` (not in `files_modified`).
2. **[Rule 2] Index buffer.** The plan bound of `2 * max_entries + 64` cannot hold with the 49-06 index sort buffer of `max_entries` entries (page of the base + open page + buffer = 3 x 256). The index entries now go to a plain spool file with 32 entries in RAM (they come in key order, so no sort).
3. **[Rule 2] T-49-21 lock.** The list was built before `held` was taken, so another commit or tag of the same writer, or a commit with an unknown result that landed, could move the head between the build and the swap. Added the `listing` lock and a read of the branch after an unknown swap before the base is read (advisor finding).
4. **[Rule 2] `State::outside` cache.** Without the base in RAM, each commit had to read every page that can hold a pack that the collector named; with thousands of condemned packs that is all pages on each commit. The cache remembers named packs that the head list does not hold.
5. **49-06 test changes:** `every_commit_names_a_list_or_its_snapshot` now expects a tag with no change to name the list of the head (was `!=`); `a_round_frees_a_list_that_no_commit_names` takes out of `old` the pages that the live head shares.
6. The behavior "a new branch from a held commit and an adopted tag name the source's list object" is covered by the 49-06 test `every_commit_names_a_list_or_its_snapshot`; no new test.
7. Task 1 and Task 2 code is in one commit (fcc7896a): both change the same `State::base` removal; the RED commit (e75110d7) has the tests of both tasks and does not compile without the seams (compile-fail RED). The tests were written after a first draft of the code in the same session; the mutation check above shows they fail without page reuse.
8. Branch name `feature/49-10-shared-pages` (coordinator), not the plan's `feature/49-10-list-pages`; crash run with 50 rounds (exec rules), plan said 10.
9. **[Rule 1] Dead code in a plain build** (a951779a): after the change only the seams call `build_list`; a feature-less build warned. It is now `#[cfg(feature = "conformance")]`.
10. STATE.md, ROADMAP.md and REQUIREMENTS.md not touched; this SUMMARY is not committed.

## Threat model

- T-49-21: `listing` lock from the head read to the naming swap; a landed unknown commit is read before the base; a head that differs at the swap gives LeaseLost. The model run (200 runs) passed, but the model uses the default page sizes, so its lists have one page; multi-page sharing under collector rounds is covered by `a_round_frees_a_list_that_no_commit_names` and `a_round_keeps_the_lists_of_live_commits` (small pages), not by the model.
- T-49-22: `a_merge_gives_the_pages_of_a_new_build` reads each merged list back and compares with the expected set and with a new build; merge inputs must be sorted with no duplicates; the builder checks the order also across shared pages.

## Issues filed

- #557: snapshot build keeps all packs of its dictionary in RAM (snap_make).
- No new flake issue: the two failures are known flakes #538 and #541 (comments added).

## Known Stubs

None.

## Self-Check: PASSED

- crates/storage-engine/src/pack_list.rs has `pub fn merge`; crates/storage-engine/tests/pack_list.rs has `fn a_commit_with_one_new_pack_writes_at_most_three_list_objects` and `fn the_writer_holds_no_whole_list`; commits e75110d7, fcc7896a, 18fbae81, 2f326dbc, f5b2928d, 84370f45, a951779a are ancestors of origin/feature/49-10-shared-pages.
