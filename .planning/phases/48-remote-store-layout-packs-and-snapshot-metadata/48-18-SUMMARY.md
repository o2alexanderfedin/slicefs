---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 18
subsystem: metadata
tags: [refcount, "165", root-record, D-05, D-17]
status: complete
requires: [48-01, 48-17]
provides: [DictMetadataStore with four maps, 164-byte root record, no K_MAP_REFCOUNT, no Site::Refcounts]
affects: [48-15, 48-16]
tech-stack:
  added: []
  patterns: [retired kind numbers stay unused (5 in kinds.rs, 9 in rehash/map.rs)]
key-files:
  created: []
  modified:
    - crates/metadata/src/store.rs
    - crates/metadata/src/refs.rs
    - crates/metadata/src/kinds.rs
    - crates/metadata/src/testkit.rs
    - crates/metadata/src/rehash/mod.rs
    - crates/metadata/src/rehash/map.rs
    - crates/metadata/src/pmap.rs
    - crates/metadata/src/closure.rs
    - crates/metadata/src/scrub_walk.rs
    - crates/chunk-store/src/lock_stats.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs/src/scrub.rs
    - crates/prolly/src/cache.rs
    - crates/prolly/src/lib.rs
    - benchmarks/prolly-bench/src/main.rs
    - crates/metadata/tests/no_refcount_tests.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/metadata/tests/commit_counter_tests.rs
    - crates/metadata/tests/commit_crash_tests.rs
    - crates/metadata/tests/slice_refs_tests.rs
    - crates/metadata/tests/scrub_walk_tree_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/write_log_replay_tests.rs
decisions:
  - "Kind 5 (K_MAP_REFCOUNT) is retired: no constant, an object of kind 5 is Corrupt (unknown kind); the kinds table row says so"
  - "slicefs rehash keeps 'The source store was not changed.' as its own report line"
  - "A 197-byte root record is refused like the old 230-byte one (unit test a_root_record_of_an_old_size_is_refused)"
metrics:
  completed: 2026-12-12
estimate:
  tokens: 85000
actuals:
  tokens: 18200    # chars/4 over the three own commits (72.9 KB of diff)
  tasks: 3
  commits: 15      # git rev-list --count plan_head_before..HEAD: 3 own commits + 2 merges of develop + 10 commits of #510/#511 that came with them (5 with --first-parent)
plan_head_before: bf81bb2f7b2765bbc9507fb3dc234157e44d4220
plan_head_after: 6d0286f8ab2b1e81f9e51ae1cb36587d1ff2bdc3
pr: 512
pr_head: 6d0286f8ab2b1e81f9e51ae1cb36587d1ff2bdc3
crash_run: 48934230019
---

# Phase 48 Plan 18: The reference-count map and its root record slot go (#165, part 3) Summary

`DictMetadataStore` has four maps; the root record is 164 bytes (`LOGICAL_BYTES = XATTR_DATA + D`); `K_MAP_REFCOUNT`, `Site::Refcounts`, the rehash count copy (`refcount_tree`, sorter, `stale_refcounts`, `Kind::RefcountTree`) and the "Stale refcount rows dropped" line are gone. Header stays `slicefs-store 10` (bump is 48-15).

**PR #512** (`feature/48-18-refcount-slot` into `develop`), head `6d0286f8`, contains current `develop` (dabc2e6b, merge of #511). Not merged (orchestrator gate).

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | c1fb53e7 | feat(48-18): remove the reference-count map and its root record slot (#165) |
| 2 | 20880e4d | test(48-18): tests without the count slot and kind |
| - | 687cf649 | Merge branch 'develop' (brings #510, plan 48-07) |
| 3 (deviation) | fb72f782 | fix(48-18): prolly-bench reads the 164-byte root record |
| - | 6d0286f8 | Merge branch 'develop' (brings #511, plan 48-06) |

## Pool bench (D-05)

Method: `scripts/docker-linux-test/run.sh pool-bench` with `POOL_BENCH_N=n POOL_BENCH_ROUNDS=3` (trace off, 16 clients, 64 MiB files, 250 files per client in the metadata phase), release build, each tree with its own target volume (`slicefs-48-18-before-target`, `slicefs-48-18-target`). Order: before n=1, after n=1, before n=4, after n=4, before n=8, after n=8, back to back, 2026-12-12 04:35 to 04:55 UTC. Container: `nproc` 32, `uname -r` 7.2.12-orbstack-00394-gbecdd6130068. Host (macOS) load 10.5 to 17 during the runs (other agents active). The bench scripts are the same in both trees (`git diff 0f18c618 HEAD -- scripts/docker-linux-test/` is empty). All 18 runs (and 6 check runs) have 0 mismatches.

- **Before:** `0f18c6182a626cc049a9f9390ff2c4d369c18f0a` (first parent of `ffe86f21`, the merge of #506 / plan 48-01).
- **After:** `fb72f782` (this branch before the merge of #511; #511 deletes an unused storage layer only).

Plans merged between the two commits: 48-01 (#506), 48-05 (#508, docs), 48-17 (#509), 48-07 (#510, pack tail), and this plan 48-18. (#511 / 48-06 is in the PR head but not in the benched "after".)

Medians of 3 runs (trace off) per worker count — **before** (`0f18c618`):

| workers | create files/s | stat ops/s | read ops/s | unlink ops/s | write MB/s | read MB/s | rand-write MB/s | rand check MB/s | VmHWM M (max) MiB | max_queue_wait_ms (max) |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 4237.3 | 58823.5 | 910.5 | 2809.0 | 75.6 | 478.3 | 54.0 | 200.9 | 33 | n/a (no pool) |
| 4 | 8080.8 | 64516.1 | 1024.6 | 3134.8 | 112.9 | 438.0 | 63.9 | 375.0 | 33 | 1378 |
| 8 | 8048.3 | 56338.0 | 971.6 | 3149.6 | 94.8 | 389.4 | 65.4 | 316.7 | 33 | 1586 |

**After** (`fb72f782`):

| workers | create files/s | stat ops/s | read ops/s | unlink ops/s | write MB/s | read MB/s | rand-write MB/s | rand check MB/s | VmHWM M (max) MiB | max_queue_wait_ms (max) |
|---|---|---|---|---|---|---|---|---|---|---|
| 1 | 4504.5 | 60606.1 | 943.4 | 31250.0 | 64.3 | 503.2 | 55.2 | 214.1 | 32 | n/a (no pool) |
| 4 | 7604.6 | 65573.8 | 1008.1 | 36363.6 | 116.8 | 391.7 | 57.0 | 327.4 | 32 | 1294 |
| 8 | 8421.1 | 59701.5 | 1014.2 | 37037.0 | 90.5 | 432.6 | 62.5 | 296.8 | 32 | 7767 |

The change: unlink is about 11x faster (2.8-3.1k to 31-37k ops/s) because an unlink no longer reads the manifest and changes counts (plan 48-01). Create, stat and read are within run-to-run spread. The metadata-mount VmHWM drops 1 MiB.

Against Phase 21 (`pool-bench-NOTES.md`, 1 worker: create 5000.0, stat 57971.0, read 11527.4, unlink 27972.0): the "before" unlink (2809) had fallen about 10x below Phase 21, so "after" (31250) is back at about the Phase 21 level, not a net 11x gain over it. Small-file read is about 910 to 943 ops/s in both trees here against 11527 in Phase 21; that gap is the same in both trees and is not explained here (the bench path or the code may have changed since Phase 21; not called a regression).

Observation (not investigated further): at 8 workers the write-mount max queue wait was > 3 s in 3 of 6 "after" runs (7767, 3516, 9536 ms; the second set of 3 n=8 runs per tree was made only to check this) and at most 1586 ms in all 6 "before" runs. Median write MB/s is about the same (90.5 and 101.3 after vs 94.8 and 95.1 before). The "after" tree also contains 48-07 (pack tail in `storage-engine` writer). This plan does not touch the content write path. Logs: scratch `48-18-scratch/bench` and `bench2` (not in the repo). Filed as issue #513 (next step: N=8 at `bf81bb2f` against `383f9349` separates #510 from this plan).

## Deleted tests

None. Renamed: `store.rs::a_230_byte_root_record_is_refused` -> `a_root_record_of_an_old_size_is_refused` (checks 230 and 197 bytes). Renamed: `commit_tests::typed::the_root_record_links_the_five_map_roots` -> `the_root_record_links_the_four_map_roots`.

## Changed tests

- `no_refcount_tests.rs`: new tracer `the_root_record_has_four_maps` (164 bytes, `SliceRefs.refs(K_ROOT)` gives exactly the four map roots with their kinds, a record with the old count slot is Corrupt, a fresh read-only store reads the file back).
- `commit_tests.rs`: 164 bytes, four roots, short record `rec[..163]`.
- `commit_counter_tests.rs`: `TREE_FIELDS` has 4 offsets (the old 5th offset read past the 164-byte record: panic), 164-byte bound, `trees.len() == 4`, the count-tree branch removed; `loading_a_large_store_reads_a_few_nodes` bound `misses + 4 <= 4 * (h + 1)` (was `+ 5 <= 5 * (h + 1)`: lower, not raised; there are four root checks now).
- `slice_refs_tests.rs`: no count kind in the kind lists; `the_kind_numbers_are_fixed` without 5; `an_unknown_kind_is_corrupt` also checks kind 5; hand-made record 164 bytes; `a_real_node_under_a_wrong_kind_is_ok_or_corrupt` needs at least 16 real nodes (was 18: one map kind less gives 2 nodes less; the run gave 17).
- `commit_crash_tests.rs`: the three `TestTree::Refcount` `unreachable!` arms removed with the variant.
- `slicefs-cli/tests/store_header_tests.rs`: the planted flat-map record has 4 fields (164 bytes); with 5 it would be refused by the length check, not with M19.
- `slicefs-cli/tests/rehash_tests.rs`: expects the line `The source store was not changed.` in place of the stale count line.
- `store.rs` unit test `root_record_layout`: `LOGICAL_BYTES` 148, `INODE_COUNT` 156, `SIZE` 164.

## Deviations from Plan

1. **[Rule 3] `Kind::RefcountTree` removed in Task 1, not Task 2.** After `refcount_tree` went, the variant was dead code (clippy `-D warnings`). The number 9 stays unused with a comment.
2. **[Rule 1] Files outside the plan list.** `commit_crash_tests.rs` (variant arms), `store_header_tests.rs` (hand-built 197-byte record), `benchmarks/prolly-bench/src/main.rs` (a copy of the root layout: the workspace smoke test failed with "root record of 164 bytes, want 197"; own commit fb72f782). Comment-only "five maps" -> "four maps" fixes in `closure.rs`, `scrub_walk.rs`, `slicefs/src/scrub.rs`, `prolly/src/cache.rs`, `prolly/src/lib.rs`, `scrub_walk_tree_tests.rs`, `write_log_replay_tests.rs`. None overlaps the files of #510 or #511.
3. **[Rule 2] T-48-01:** the tracer also asserts that a record with the old count slot is Corrupt, and the store unit test refuses a 197-byte record.
4. **Tracer RED not captured.** The tracer was written after the removal and passed at once; on `develop` it fails by construction (the record there is 197 bytes), but no RED run was recorded.
5. `pmap.rs`: the two tests take `Site::InodeData` (kind 7, leaves with no links), not `Site::ManifestData` (whose leaves would be read as manifest pages). The doc comments of the `ObjectKey` key and `u64` value impls no longer say `refcounts`; the impls stay (a pmap test uses them).
6. **Bench order:** alternated before/after per worker count (not all "before" first), so the host load affects both trees alike. A second n=8 pair was run to check the queue-wait outlier.
7. **Plan state files** (STATE.md, ROADMAP.md, REQUIREMENTS.md) not touched (plan rule 1).
8. **No green full workspace run on the final code.** The one full `cargo test --workspace` ran on the head with #510 and ended 2487 passed, 1 failed (`prolly-bench` smoke). After the fix only `cargo test -p prolly-bench` (8 passed) ran; after the merge of #511 only clippy.sh, the gates and two metadata test binaries ran. PR CI is the full check. Snapshot of `gh pr checks 512` at PR open: Release scripts pass; Linux and macOS jobs pending.

## Verification

- `cargo test -p metadata --test no_refcount_tests`: 2 passed (also on the final head).
- `cargo build --workspace`: ok (only the pre-existing `vendor/fuser` warnings).
- `cargo test -p metadata -p chunk-store --no-fail-fast`: 437 passed, 0 failed (first run found the two layout pins above; fixed at the cause).
- `cargo test -p slicefs-cli --test rehash_tests`: 46 passed. `--test store_header_tests`: 22 passed. `--features lock-stats --test lock_stats_report`: 1 passed. `cargo test -p chunk-store --features lock-stats --lib lock_stats`: 1 passed.
- `cargo test --workspace --no-fail-fast` (after merging #510): 2487 passed, 1 failed (`prolly-bench` smoke, the layout copy); after the fix `cargo test -p prolly-bench`: 8 passed. No full workspace run on the final head (deviation 8). `slice_refs_tests` re-run on the final head: 12 passed.
- `scripts/safety/clippy.sh` (RUST_STABLE=stable) on the final head: `CLIPPY result=ok`, `UNSAFE result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0. `scripts/fault-ledger.sh --strict`: `LEDGER ok rows=22`.
- Acceptance greps: `LOGICAL_BYTES = XATTR_DATA + D` 1; non-test files with `REFCOUNTS|K_MAP_REFCOUNT|Site::Refcounts|stale_refcounts` 0; all `.rs` hits 0; `"refcounts"` in lock_stats.rs 0; `slicefs-store 10` in header.rs 8; `197` in metadata tests 0; `Stale refcount` in rehash_tests 0; `RefcountTree` in rehash/map.rs 0.
- crash.yml (optional, not awaited): run 48934230019 (`mode=both rounds=50`).

## Doc lines that still name the count table or the stale line (plan 48-16 aligns them)

- `docs/user/README.md:128` (`refcount_distribution` JSON field of stats — still produced by `slicefs stats`), `:149` (`Stale refcount rows dropped: 0. ...`).
- `docs/design/metadata-maps.md:4, :25, :36, :132-133, :149`.
- `docs/design/chunk-store.md:139` (five maps incl. refcount), `:303`, `:331` (refcount sort), `:374` (stale line).
- `docs/design/store-format.md:154` (format 11 note), `:868, :880` (refcounts map), `:987` (`| 148 | 33 | REFCOUNTS |`), `:1205` (root record: five map roots incl. refcount (5)), `:1207` (kind 5 row). Lines `:936-:967, :1166-:1169` are the Phase 25 layout research (synthetic refcount rows).

## Known Stubs

None.

## Issues filed

- #513 (bug, performance): pool bench, longer write-mount queue waits at 8 workers in the "after" tree (3 of 6 runs > 3 s, 0 of 6 before).

No flake seen (both test failures were deterministic layout pins, fixed at the cause).

## Self-Check: PASSED

- FOUND: crates/metadata/tests/no_refcount_tests.rs with `fn the_root_record_has_four_maps` (on the branch)
- FOUND: c1fb53e7, 20880e4d, fb72f782, 6d0286f8 (ancestors of the pushed head)
- PR #512 open into develop; `git merge-base --is-ancestor origin/develop HEAD` exits 0
