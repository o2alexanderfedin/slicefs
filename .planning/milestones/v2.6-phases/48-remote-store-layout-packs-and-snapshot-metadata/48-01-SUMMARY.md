---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 01
subsystem: slicefs file system, scrub, slicefs-cli tests
tags: [refcount, "#165", D-05, scrub]
requires: []
provides: [write path with no count update, scrub without saturated_blocks, count-free slicefs-cli tests]
affects: [48-17, 48-18]
key-files:
  created: [crates/slicefs-cli/tests/count_free_tests.rs]
  modified:
    - crates/slicefs/src/filesystem.rs
    - crates/slicefs/src/scrub.rs
    - crates/slicefs-cli/tests/lock_stats_report.rs
    - crates/slicefs-cli/tests/lock_free_io.rs
    - crates/slicefs-cli/tests/coverage_boost_tests.rs
    - crates/slicefs-cli/tests/dir_link_tests.rs
    - crates/slicefs-cli/tests/e2e_filesystem_tests.rs
    - crates/slicefs-cli/tests/integration_tests.rs
    - crates/slicefs-cli/tests/posix_compliance_tests.rs
    - crates/slicefs-cli/tests/race_closed_size_tests.rs
    - crates/slicefs-cli/tests/write_path_tests.rs
    - docs/user/scrub.md
decisions:
  - "The content release after an unlink (release_content, reclaim_hook, the freed plumbing) is removed with the counts: its only work was the decrements"
  - "Scrub step 4 keeps load_from_root and its 'metadata tree corrupt' error; only the count goes"
  - "lock_stats_report no longer asks for store and wal_queue: no code takes them since 41-13 / 41-17 (the test failed on develop)"
status: complete
completed: 2026-12-11
pr: 506
pr_head: ed38c9d442e60e91dda657b84f25765770486160
crash_run: 48871330641
commits: 2
plan_head_before: 34a0698e9f52e038dc4d540807e2a307996080e2
plan_head_after: ed38c9d442e60e91dda657b84f25765770486160
actuals:
  tokens: 15700
  tasks: 3
  commits: 2
---

# Phase 48 Plan 01: The file system stops using the count table Summary

The write path of the file system makes no reference-count update, `slicefs scrub` has no saturated-blocks line or JSON field, and no slicefs-cli test reads a count. PR **#506** (`feature/48-01-refcount-callers` into `develop`), head `ed38c9d4`; the "before" commit for the 48-18 bench is the `develop` commit just before the merge of #506 (at PR open: `34a0698e`).

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 7d292a0b | feat(48-01): the file system makes no count update (#165) |
| 2 | ed38c9d4 | test(48-01): slicefs-cli tests and the scrub page without counts |
| 3 | - | no code change (workspace test, gates, PR) |

## What changed

- `filesystem.rs`: no `increment_refcount` / `decrement_refcount` / `get_refcount` (0 lines, was 16). Sites: `to_overlay`, `step_publish`, `flush_cell`, `setattr_size_closed`, the open truncate-to-0 path, symlink, and the content release after unlink.
- `release_content`, `reclaim_hook`, `test_set_reclaim_hook` and the `freed` values (`reclaim_inode`, `drop_last_link`, `unlink_held`, `rename_held`) are removed; `unlink_held` and `rename_held` are folded into `unlink_logged` and `rename_logged`. The unlink no longer reads the manifest node of a deleted inode. The truncate-to-0 step no longer reads the manifest (it fed only a decrement). `last_committed_root` stays: it still guards the installs.
- `scrub.rs`: no `saturated_blocks` (0 lines with "saturated", was 24). Step 4 still loads the head tree and reports `metadata tree corrupt`.
- `stats.rs` not edited; `content_stats` stays (1 hit). Header stays `slicefs-store 10`.

## Deleted tests

| Test | Why |
|------|-----|
| `write_path_tests::test_release_increments_refcount` | only a count |
| `posix_compliance_tests::test_dedup_refcount_incremented_for_identical_content` | only a count (shared manifest is covered by `write_path_tests::test_two_identical_files_share_content_digest`) |
| `posix_compliance_tests::test_dedup_refcount_decremented_on_overwrite` | only a count |
| `coverage_boost_tests::test_fsync_twice_with_same_content_skips_refcount_increment` | only a count (named in the plan) |
| `dir_link_tests::test_unlink_with_nlinks_1_deletes_inode_and_decrements_refcount` | only a count (named in the plan) |
| `lock_free_io::an_unlink_releases_the_content_with_no_stripe_held` | the release with no stripe held is gone; the orphan at last close is covered by `dir_link_tests::unlink_and_last_close_never_leak_an_orphan` and `multi_handle_posix::open_count_tracks_handles_and_orphans` |
| `scrub.rs::test_scrub_saturated_blocks_zero_for_clean_store` | only the removed field |
| `scrub.rs::test_scrub_report_saturated_blocks_field_exists` | only the removed field |

Changed, main check kept: `e2e_filesystem_tests` (two tests; one renamed `test_dedup_5_copies_delete_3_keeps_2`), `integration_tests` (`test_dedup_refcount_is_correct` renamed `test_dedup_unlink_of_one_copy_keeps_the_others`), `coverage_boost_tests` (four tests; `..._decrements_refcount` renamed `test_write_fallback_with_prior_committed_root`), `race_closed_size_tests` (two tests), `lock_free_io` (one test), `write_path_tests` (one test), the inline test `a_streaming_shrink_to_a_nonzero_size_switches_to_an_overlay`, `scrub.rs::test_scrub_report_serializes_to_json`.

## Verification

- `cargo test -p slicefs-cli --test count_free_tests`: RED first (failed on the "no count field" assert, JSON had `saturated_blocks`), then `1 passed`.
- `cargo test -p slicefs-cli --features lock-stats --test lock_stats_report`: ok.
- `cargo build --workspace --all-targets`: ok.
- The eight Task 2 test binaries: all ok (105, 30, 74, 53, 32, 38, 3, 23 passed).
- `cargo test --workspace`: exit 0, 160 binaries, 2487 passed, 0 failed, 31 ignored.
- `scripts/safety/clippy.sh`: `result=ok`; `cargo clippy -p slicefs -p slicefs-cli --all-targets`: no warning in changed lines.
- `storage-inventory.sh --self-test` and `--gate`: exit 0.
- `docs-check.py pages docs/user/scrub.md`: `pages: ok`; `same-facts`: ok.
- Acceptance greps: filesystem.rs count calls 0; scrub.rs "saturated" 0; `fn content_stats` 1; `slicefs-store 10` in header.rs present; `"refcounts"` in lock_stats_report.rs 0; slicefs-cli tests count calls 0; scrub.md "saturated" 0.
- crash.yml run 48871330641 dispatched (mode=both, rounds=50), not waited for (optional).

## af:plain

| Page | Change | af:plain | docs-check |
|------|--------|----------|------------|
| docs/user/scrub.md | changed | yes | ok |

The change only deletes text (three `Saturated blocks : 0` lines and the `saturated_blocks` JSON row); af:plain found no change needed in the text around it. The PR body went through af:plain too.

## Deviations from Plan

**1. [Rule 1/2 - dead code] The content release after an unlink is removed, not only its decrements.**
- Found during: Task 1. `release_content` read the manifest node of each reclaimed inode only to drop counts; without them it is a store read for nothing.
- Fix: removed `release_content`, `reclaim_hook`, `test_set_reclaim_hook` and the `freed` plumbing; folded `unlink_held`/`rename_held` into the `*_logged` functions. Commit 7d292a0b.

**2. [Rule 3 - blocking] `lock_free_io.rs` changed in Task 1, not Task 2.** Its test used `test_set_reclaim_hook`, so Task 1 would not build with `--all-targets` without it.

**3. [Rule 1 - pre-existing bug] `lock_stats_report` failed on develop.** `Site::Store` and `Site::WalQueue` are never taken (last users removed in 41-13 and 41-17), so the test failed with "no samples for lock site store". The test no longer asks for them. Also: the plan's premise that `refcounts` gets no samples is not true yet (n=68: the commit still writes the map); the label is removed as planned. The dead variants `Site::Store` and `Site::WalQueue` stay in `crates/chunk-store/src/lock_stats.rs` (a plan 48-18 file).

**4. Scrub step 4 keeps the tree load.** Only the count and the `refcount tree corrupt` branch go; `metadata tree corrupt` stays (a real check).

## Notes for plans 48-17 and 48-18

- `DictMetadataStore::manifest_entries` and `manifest_digest` have no caller in `crates/slicefs` any more (`manifest_digest` is used in `crates/metadata/tests/commit_crash_tests.rs`).
- `saturated_refcount_count` has no caller outside `crates/metadata`.
- Comments that still name counts, outside this plan's files: `crates/slicefs-cli/tests/streaming_tests.rs` (4 lines, comments and test names only), `crash_recovery_tests.rs:181`, `write_log_replay_tests.rs:857`, `crates/slicefs/src/content.rs:298` (rehash).

## Issues filed

None. No flake seen.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/count_free_tests.rs (in the worktree, commit 7d292a0b)
- FOUND: 7d292a0b, ed38c9d4 (ancestors of the PR head)
- PR #506 open, base develop
