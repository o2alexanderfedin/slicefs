---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 07
subsystem: chunk-store, slicefs, slicefs-cli
tags: [seed, obj-04, obj-06, d-6, r-1, r-2, r-4, lease]
status: complete
requires: ["49-01 (RefMap::same_tree_tag)"]
provides:
  - "ChunkStore::open_lean(store, snaps, opts) over Writer::open_lean"
  - "ChunkStore::publish_snapshot_tag(tag, root, kind, note) -> Commit; a taken name is Io of kind AlreadyExists"
  - "open::store_io_lean(app, store, snaps)"
  - "seed::SeedOptions { hash, profile, salt, lines, name, dedup_from, hooks } and seed::run_seed_opts"
  - "seed::SeedHooks { after_file, no_renew } (test seam, no static)"
  - "lease::RenewThread::start_seed and lease::seed_lost_text"
  - "CLI: slicefs seed --name NAME, --dedup-from REF (repeatable)"
affects: [49-11, 49-14, 49-16, 49-20]
tech-stack:
  added: []
  patterns: ["lean bare writer + one tag publish with snapshot (R-1)", "look-publish-look D-6 rule on AlreadyExists", "ManualClock long-seed test with a collector round per file and a no-renew control"]
key-files:
  created:
    - crates/slicefs-cli/tests/seed_existing_tests.rs
  modified:
    - crates/chunk-store/src/engine.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/open.rs
    - crates/slicefs/src/lease.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/tests/commit_object_tests.rs
    - crates/slicefs-cli/tests/boundary_salt_tests.rs
    - crates/slicefs-cli/tests/chunk_profile_tests.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - scripts/storage-inventory.sh
    - docs/user/README.md
decisions:
  - "A store has data when the header is there and it has a branch or a tag that is not sys/ (pins count)"
  - "seed --name into a new store takes the new-root path (a named tag, no host branch)"
  - "The root inode of a seed takes the mtime (and ctime) of the source directory, so equal directories give equal trees (D-6)"
  - "seed prints the tag ID (and the name) on stdout; an existing same-tree tag also prints the D-6 note on stderr"
metrics:
  completed: 2026-12-12
  duration: "about 3 h (with a usage-limit pause)"
estimate:
  tokens: 130000
  tasks: 3
actuals:
  tokens: 18400
  tasks: 3
  commits: 16
plan_head_before: 594f7401384d4a8a2d17c1d2a1fb76a2c34a4921
plan_head_after: e2a458e82d805f1b041c8e5dc10a312d51e22e67
---

# Phase 49 Plan 07: seed into a store with data as a new tag, --name (D-6), --dedup-from, renew thread Summary

A seed into a store with data now opens a lean bare writer and publishes one tag with a snapshot object (no branch, no journal, no parent); `--name` follows D-6, `--dedup-from` gives the lean writer its base snapshots, and both seed paths renew their lease from a `RenewThread`.

PR: https://github.com/o2alexanderfedin/slicefs/pull/551 (head e2a458e82d805f1b041c8e5dc10a312d51e22e67). Part of #281.
Crash run (optional, not a merge gate, rounds=50): https://github.com/o2alexanderfedin/slicefs/actions/runs/49059050820 (not waited for).

## Commits (feature/49-07-seed-new-root, first parent)

| Hash | Message |
|------|---------|
| f56eea04 | test(49-07): seed into a store with data (RED) |
| 9c460c42 | feat(49-07): seed writes a new root into a store with data (OBJ-04) |
| 3fa08db7 | test(49-07): seed --name and --dedup-from (RED) |
| 986dbe43 | feat(49-07): seed --name (D-6) and --dedup-from |
| f5453a20 | fix(49-07): a seed gives its lease back on each error; lost lease text |
| 3fe1ddb6 | test(49-07): a long seed keeps its packs (R-2) |
| 71be6fbf | docs(49-07): seed into a store with data, --name and --dedup-from |
| d7ffdeab | test(49-07): a seed beside a writable mount makes a tag |
| e2a458e8 | Merge remote-tracking branch 'origin/develop' (#548, fix #540) |

`commits: 16` = `git rev-list --count 594f7401..HEAD` (it also counts the 7 develop commits of the merge); 8 own commits and 1 merge on the first parent.

## New CLI options

- `slicefs seed --name NAME` (`allow_hyphen_values`): the name of the tag. With it, a seed into a new store makes a tag too.
- `slicefs seed --dedup-from REF` (repeatable, newest first, default none): refs whose snapshot objects the lean writer reads. A ref with no snapshot object, or a ref that does not resolve, is refused before any write.

## M20 text changes (for plan 49-20)

- `seed::msg_store_has_data` is removed; `header::msg_store_exists` stays (the header create uses it).
- `docs/design/store-format.md`: the M20 row still says that seed refuses a store with data. Seed now makes a new tag there. Not changed here (plan 49-20).
- `docs/user/README.md`: the seed section is rewritten in this PR (the old line "A store is made one time. If the store is there, `seed` is refused" is gone).
- Tests that asserted M20 now assert a new tag and the same header bytes: `commit_object_tests::a_second_seed_makes_a_tag_and_keeps_the_header`, `boundary_salt_tests::an_existing_store_refuses_another_salt`, `chunk_profile_tests::seed_refuses_another_profile_and_changes_nothing`, `store_header_tests::a_second_seed_keeps_the_header` (outside `files_modified`), and `slicefs` `mount::tests::a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop` (a seed beside a mount makes a tag; the mount keeps its lease).

## Tests

- `cargo test -p slicefs-cli --test seed_existing_tests --test seed_snapshot_tests`: 8 + 1 passed (also after the develop merge). `seed_existing_tests` passed 5 times in a row (about 40 s each; the 3 long-seed tests take most of it).
- `cargo test -p slicefs-cli --test seed_existing_tests --test commit_object_tests --test boundary_salt_tests --test chunk_profile_tests`: 8, 7, 12, 10 passed. `--test store_header_tests`: 23 passed.
- `cargo test -p slicefs-cli --lib cli`: 41 passed. `cargo test -p slicefs --lib seed`: 11 passed. `-p slicefs --lib mount::tests::`: 51 passed.
- `cargo test --workspace --no-fail-fast` (timeout 1800): 1958 passed, 1 failed (the mount test above, then fixed in d7ffdeab); the 1800 s limit cut the run in `seed_existing_tests`. The rest of `slicefs-cli` (16 test binaries from `seed_existing_tests` to `write_path_tests`): 172 passed, 0 failed. `-p storage-cli -p slicefs-traits`: 7 passed. These wide runs were before the merge of develop (#548).
- At the head after the merge (e2a458e8): `cargo test -p storage -p storage-engine -p storage-s3 -p chunk-store --no-fail-fast`: 506 passed, 0 failed.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok` (before and after the develop merge).
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0 (after the rule update below). `scripts/time-inventory.sh --gate`: exit 0.
- CI of PR #551 at the time of the report: macOS cargo test, macOS FUSE-T mount, release scripts pass; Linux (Docker) pending.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Equal directories gave different trees, so D-6 could not hold for a seed**
- **Found during:** Task 2 (`seed_with_a_name_follows_the_name_rule` failed: NameTaken for the same directory).
- **Issue:** `DictMetadataStore::new` stamps the root inode with the time now; 49-01 had seen the same effect.
- **Fix:** the seed sets the root mtime and ctime from the source directory (`dir_mtime`). This also changes the new-store path (the root time is now the source mtime). Plan 49-11 (D-4, directory mtime) covers the other directories.
- **Commit:** 986dbe43

**2. [Rule 1 - Bug] A NameTaken exit left the writer lease**
- **Found during:** review before Task 3.
- **Fix:** `finish()` stops the renew thread and closes the front on every exit; a lost lease ends the seed with `lease::seed_lost_text`.
- **Commit:** f5453a20

**3. [Rule 3 - Blocking] storage-inventory gate**
- New source reads in `run_seed_opts` and `dir_mtime` were unclassified. The rules now name `run_seed_opts`, the `source_meta` field, `dir_mtime`, and `has_refs` (was `has_branch`).
- **Commit:** f5453a20

**4. [Rule 1 - Bug] Two more tests expected M20**
- `store_header_tests::a_second_seed_is_refused` and the `slicefs` mount lease test. Both now state the new rule. **Commits:** 9c460c42, d7ffdeab

### Other deviations

- Code order: the renew thread, `SeedOptions`/`SeedHooks`, `--name` and `--dedup-from` plumbing went into the Task 1 feat commit (9c460c42), and the M20 test updates too (the removed `msg_store_has_data` would not compile otherwise). So the Task 3 tests (3fe1ddb6) have no RED commit; the evidence that the renew thread matters is the control test `a_long_seed_with_no_renew_thread_loses_its_lease` (a round ends the lease after `expire`, later rounds free the seed's packs, and the seed fails with the lost-lease text and makes no tag).
- `--dedup-from` test measures the growth of the pack bytes (with the bases vs. with none), not put counts: `ChunkStore::put_counts` counts hits and new objects alike.
- `--dedup-from` with a store that has no header is refused with "the store has no refs" (no ref can resolve).
- The long-seed tests use `renew` 3 min, `poll` 1 min, the default `expire` (15 min), `pack_bytes` 128 KiB and `max_object` 64 KiB, so packs seal during the seed and the run takes about 40 s of real time.
- Crash run with `rounds=50` (exec rules), not 10 (plan).
- `lease.rs`: a new `start_seed` variant with `seed_lost_text` (allowed by the plan).
- `writer.rs` was not touched (fix #540 works there).
- STATE.md, ROADMAP.md and REQUIREMENTS.md not touched (plan rule).

## Issues filed

None. No flake was seen.

## Known Stubs

None. `--dedup-from` finds only objects below the minimum chunk today (the lean writer's advisory map); plan 49-16 adds all sizes (D-9).

## Self-Check: PASSED

All 9 first-parent commits are ancestors of HEAD (e2a458e8); `crates/slicefs-cli/tests/seed_existing_tests.rs` exists; the acceptance greps give 0, 1, 2, 6, 0, 1, 1. SUMMARY written in the main checkout only (not committed).
