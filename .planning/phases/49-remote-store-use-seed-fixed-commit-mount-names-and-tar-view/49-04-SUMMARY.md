---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 04
subsystem: metadata
tags: [tar-view, commit-object, format-11, D-1, D-2, collector, rehash, scrub]
status: complete
requires: [49-05]
provides:
  - "metadata::commit::View, VIEW_TAR_V1 = 1, COMMIT_VERSION_VIEW = 2, Commit.view: Option<View>"
  - "SliceRefs::refs(K_COMMIT) gives the tree (K_ROOT) and the view root (K_SFM)"
  - "chunk_store::file::FileWriter::push_chunk(store, id, len) and file::for_each_entry(store, key, f(id, len))"
  - "metadata::rehash::copy_view(src, dst, old) -> ObjectKey"
affects: [49-17, 49-18, 49-20]
tech-stack:
  added: []
  patterns: ["a commit with no view is written as version 1 (bytes unchanged); version 2 appends the view"]
key-files:
  created:
    - crates/metadata/tests/commit_view_tests.rs
  modified:
    - crates/metadata/src/commit.rs
    - crates/metadata/src/refs.rs
    - crates/metadata/src/closure.rs
    - crates/metadata/src/store.rs
    - crates/metadata/src/rehash/mod.rs
    - crates/chunk-store/src/file.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs/src/scrub.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/metadata/tests/slice_refs_tests.rs
    - crates/metadata/tests/support/branch.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
decisions:
  - "An unknown view kind does not decode (CommitError::Bad): a collector stops instead of dropping the link"
  - "The closure walk reads and decodes the commit object itself (no caller change in names.rs)"
  - "Scrub names a bad view object with the use '(tar view of commit <16 hex>)' under the first ref of each commit, per commit (not per tree)"
  - "Rehash copies a view entry by entry with its chunk bounds kept (no re-chunk), so the view bytes stay the same"
metrics:
  duration: "about 3 h 10 min (worktree 15:09 to about 18:20 local; most of it test runs)"
  completed: 2026-12-12
actuals:
  tokens: 16600    # chars/4 of git diff 20c35fb4..712d8259 (the plan commits)
  tasks: 3
  commits: 15    # MEASURED: git rev-list --count 20c35fb4..17c4752e = 4 plan commits + 1 merge + 10 commits of develop (49-03, PR #539)
plan_head_before: 20c35fb4d7d462649590ebebacebb3d936812571
plan_head_after: 17c4752ed1d69cceeb5d618a279df141f3c7953c
pr: 543
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49046536905
---

# Phase 49 Plan 04: Commit object v2 with a tar view link Summary

The commit object gets one optional strong link to a tar view (an SFM1 manifest, D-1 and D-2): a commit with a view is version 2, a commit with no view keeps its version 1 bytes, and every walker of a commit (collector and snapshot object through `SliceRefs`, the closure walk of a tag of an older commit, scrub, rehash) follows the link.

PR: https://github.com/o2alexanderfedin/slicefs/pull/543 (head `17c4752e`, contains develop `817024a4`).
Crash run (optional, rounds=50, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49046536905

## Commits

| Commit | Message |
|---|---|
| 1e3dc8ee | test(49-04): commit view link (RED) |
| 570b35f3 | feat(49-04): commit object v2 with a tar view link (D-1, D-2) |
| 3edcec86 | feat(49-04): closure and scrub follow the view link |
| 712d8259 | feat(49-04): rehash copies the tar view |
| 17c4752e | merge of origin/develop (49-03, PR #539) |

## Commit object v2 byte layout (for plan 49-20)

All integers little endian.

| field | bytes |
|---|---|
| prefix | 18: `slicefs-commit-v1` and a zero byte |
| version | 1: value 1 = no view, value 2 = with a view |
| tree | 33 |
| parent count | 1 |
| parents | 33 each |
| time | 8 |
| node | 16 |
| message len | 4 (0: no message) |
| message | UTF-8 |
| view kind | 1, version 2 only: `VIEW_TAR_V1` = 1 |
| view root | 33, version 2 only: root node of the SFM1 manifest |

A version other than 1 or 2, a view kind other than 1, a cut record and trailing bytes are `CommitError::Bad`. `MAX_COMMIT_BYTES` = v1 maximum + 34. Golden v1 bytes (made with the encoder of develop 20c35fb4) are in `commit_view_tests.rs` (`V1_GOLDEN`).

## What was built

- `commit.rs`: `View { kind, root }`, `VIEW_TAR_V1`, `COMMIT_VERSION_VIEW`; encode writes version 1 when `view` is `None`; decode accepts 1 and 2. Unit tests updated (version 3 is Bad, largest commit has a view, proptest covers a v2 prefix).
- `refs.rs`: `commit_refs` returns `(tree, K_ROOT)` and, with a view, `(root, K_SFM)`. So the collector and `snap_make` follow the view with no change of their own.
- `file.rs`: `push_chunk` cuts the buffered bytes (`cut(all)`) and then pushes one level-0 entry; `for_each_entry` walks the tree in order with one path of nodes, and refuses a child of a wrong level or length (`Corrupt`).
- `closure.rs`: the walk reads the commit object, then checks or pins each object of the view (`check_value`); an error names "the tar view of commit X".
- `scrub.rs`: the verify pass already reads the view through `SliceRefs`. The path pass adds one use per commit with a view, path `(tar view of commit <16 hex>)`, under the first ref of the commit (`CommitWalk.first`); a branch that moved on is skipped.
- `rehash/mod.rs`: `copy_view` reads each entry (hash checked), puts it as one chunk under the new hash, `push_chunk`s it; `slicefs/src/rehash.rs` gives each moved commit its copied view.

## Tests

- `cargo test -p metadata --test commit_view_tests`: 5 passed (`a_commit_with_no_view_keeps_its_v1_bytes`, `a_commit_with_a_view_round_trips`, `a_collector_round_keeps_the_view`, `a_tag_has_the_view_in_its_snapshot_object`, `a_tag_of_an_older_commit_pins_its_view`).
- After the merge of develop 817024a4:
  - `test result: ok. 19 passed` (metadata commit_tests), `12 passed` (slice_refs_tests), `10 passed` (names_tests), `2 passed` (snapshot_tags_tests), `177 passed` (metadata --lib, includes `closure::tests::verify_closure_reports_a_missing_view_chunk`), `55 passed` (chunk-store --lib, includes `for_each_entry_gives_the_chunks_in_order_through_levels`, `push_chunk_appends_an_existing_chunk_as_one_entry`), `22 passed` (`cargo test -p slicefs --lib scrub::`, includes `scrub_checks_the_tar_view_of_a_commit`), `1 passed` (slicefs-cli rehash_tests `rehash_copies_the_tar_view`), `15 passed` (slicefs-cli scrub_report_tests).
- `cargo test -p slicefs-cli --test rehash_tests` (before the merge): 48 passed.
- `cargo test --workspace` (before the merge): run 1 exit 101 at one flake (see Issues). Run 2 `--no-fail-fast`: exit 124, cut by `timeout 1800` inside the storage-engine unit tests after 123 test binaries with 0 failed. The parts it did not reach, run alone: `cargo test -p storage-engine --no-fail-fast` exit 0 (271 passed, 2 ignored), and on head 17c4752e `cargo test -p storage-s3 --no-fail-fast` exit 0 (34 passed, 6 ignored emulator tests) and `cargo test --workspace --doc` exit 0.
- After the merge (head 17c4752e): `cargo check --workspace --all-targets` exit 0.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0 (also after the merge).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: exit 0 (`CLIPPY ... result=ok`, `UNSAFE ... result=ok`); only warnings of vendored fuser and unused workspace dependencies, none in changed lines.

## TDD Gate Compliance

- Task 1: RED `1e3dc8ee` = tests plus stubs (field always `None`, encode writes v1, `push_chunk` and `for_each_entry` do nothing). Three of four target tests failed on assertions (version byte, no entries); the golden v1 test passed (as planned: it fixes old bytes). Two chunk-store unit tests failed on assertions. GREEN `570b35f3`.
- Task 2: the tag test failed first with `RefError::Failed("object ... is not there")` (the snapshot build found no pinned view object) after a fixture fix; it passed after the closure change. Committed with the fix in `3edcec86` (no separate RED commit).
- Task 3: `rehash_copies_the_tar_view` failed with "the copy keeps the view" when `slicefs/src/rehash.rs` was put back to its old state; passes with `712d8259`.

## Deviations from Plan

1. **Collector test fixture.** The tests use a folder store with a branch (`StoreIo::open_on`) and write the view commit by hand with `commit_branch`. No production API makes a view (49-17 and 49-18 own that).
2. **Scrub test.** It damages the literal chunk (reported `damaged`), not removes it (`missing`); the use and the view name are checked. It is a unit test in `scrub.rs`, run with `cargo test -p slicefs --lib scrub::`, not in `scrub_report_tests`.
3. **`for_each_entry` callback** returns nothing (plan signature); `copy_view` and the closure walk keep the first error and skip the rest of the walk.
4. **`rehash --dry-run`** does not read views (its input is the tree list only). A real run copies them.
5. **verify_closure unit tests** now pass a real commit object (they passed a root record as the commit before; the walk now decodes the commit).
6. **Process.** Branch `feature/49-04-commit-view-link` (owner rules), not an `agent-*` branch. STATE.md, ROADMAP.md, REQUIREMENTS.md not changed and no docs commit (owner rules); this SUMMARY is not committed. Crash run with rounds=50 (owner rules), not 10 (plan).

## Issues filed

- #541 (bug): flake `front_16mib_chunks_8_writers_stay_below_512mib` timed out after 10 s waiting for a free upload slot during the first full workspace run; it passed alone right after. Not caused by this plan (no change to put or upload).

## Leftovers for plan 49-20 (docs)

- `crates/metadata/src/kinds.rs` module table, row kind 2: still says a commit links only the root record (3); it now also links the view root (1).
- `docs/design/refs.md` "The commit object": the layout has no version 2 view fields.
- The scrub JSON `path` field can now hold `(tar view of commit <16 hex>)`, which is not a path (the `FileUse.path` doc says so).

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/metadata/tests/commit_view_tests.rs; `pub view: Option<View>` in commit.rs (1); `pub fn push_chunk` in file.rs (1); `fn a_commit_with_no_view_keeps_its_v1_bytes` (1); `fn a_collector_round_keeps_the_view` (1); `fn a_tag_of_an_older_commit_pins_its_view` (1); `fn rehash_copies_the_tar_view` (1).
- FOUND commits 1e3dc8ee, 570b35f3, 3edcec86, 712d8259, 17c4752e on PR head.
- The crash run 49046536905 ran on head 17c4752e.
