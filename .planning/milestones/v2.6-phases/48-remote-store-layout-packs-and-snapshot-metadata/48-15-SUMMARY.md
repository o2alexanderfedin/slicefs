---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 15
subsystem: slicefs header, metadata refs, rehash
status: complete
tags: [OBJ-01, OBJ-02, D-03, D-06, format-11]
requires: [48-03, 48-05, 48-12, 48-13, 48-14, 48-18]
provides:
  - "FORMAT_NUMBER 11, FORMAT `slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)`"
  - "M2 for a format 10 header"
  - "RefCopy::copy of a tag publishes a new snapshot object (rehash)"
affects: [48-16]
tech-stack:
  added: []
  patterns: []
key-files:
  created: []
  modified:
    - crates/slicefs/src/header.rs
    - crates/slicefs/src/stats.rs
    - crates/metadata/src/names.rs
    - crates/slicefs/src/rehash.rs
    - crates/slicefs/src/content.rs
    - crates/slicefs/src/scrub.rs
    - crates/object-core/src/extsort.rs
    - crates/slicefs-cli/tests/store_header_tests.rs
    - crates/slicefs-cli/tests/engine_layout_tests.rs
    - crates/slicefs-cli/tests/commit_object_tests.rs
    - crates/slicefs-cli/tests/rehash_tests.rs
    - crates/slicefs-cli/tests/hash_change_tests.rs
    - crates/slicefs-cli/tests/s3_front_tests.rs
    - crates/slicefs-cli/tests/common/mod.rs
    - crates/slicefs-cli/tests/statfs_tests.rs
    - scripts/docker-linux-test/crash.sh
key-decisions:
  - "RefCopy::copy: snapshot = (src.kind == Tag); every copied tag gets a snapshot object, also a tag that clone_ref made without one in the source (plan text: a tag uses the snapshot publish; branch and pin plain)"
  - "Messages that name the current number use FORMAT_NUMBER (msg_interim_flat_maps, the node-line and engine-flag M9 reasons)"
  - "No new incompat flag; the FORMAT-file fixtures (9, 10, 6) stay older"
  - "Doc notes for store-format.md / storage-many-writers.md left to 48-16 (its files_modified); PR says Part of #419, not Fixes"
pr: 532
metrics:
  duration: "about 30 min"
  completed: 2026-12-12
actuals:
  tokens: 8800    # about 35200 chars / 4 of git diff plan_head_before..plan_head_after -- crates scripts
  tasks: 3
  commits: 5
plan_head_before: 6bc6cba803767e09ea705fa9057fc5059a2864d3
plan_head_after: c1d5bbf237f48f370cc1dac4c105cba19486fed9
---

# Phase 48 Plan 15: Store format 11 Summary

The store header is now `slicefs-store 11 (engine store: hash-keyed packs, snapshot objects, commits and refs)`; a format 10 header is refused with M2 ("store format 10 is not supported: this SliceFS reads format 11, and no migration tool exists ... docs/user/upgrade.md"), and `slicefs rehash` copies a tag with a new snapshot object under the hash of the copy.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/532 (head c1d5bbf2, base develop, not merged; head contains origin/develop 6bc6cba8)
- crash.yml (optional, not waited for): run 48971526794 on c1d5bbf2 (`mode=both rounds=50`). Run 48971188398 on e8b80625 failed at setup: "the store is not of format 10: 11" (crash.sh check, fixed in c1d5bbf2).
- `gh pr checks 532` snapshot at e8b80625: Release scripts pass; Linux and macOS pending.

## Commits

| Task | Hash | Message |
|------|------|---------|
| 1 RED | c950a330 | test(48-15): a new store is format 11, a format 10 store is refused (RED) |
| 1 | 8cd8fb56 | feat(48-15): store format 11 (#281, #419, #165) |
| 2 RED | 0d0b5548 | test(48-15): rehash of a snapshot tag gives a new snapshot object (RED) |
| 2 | e8b80625 | feat(48-15): rehash writes new snapshot objects under the new hash |
| 3 (deviation) | c1d5bbf2 | fix(48-15): crash.sh expects store format 11 |

## Format changes in format 11 (listed in the PR body)

| Plan | PR | Change |
|------|----|--------|
| 48-01, 48-17, 48-18 | #506, #509, #512 | No reference-count map; root record of four map roots, 164 bytes |
| 48-06 | #511 | Old S3 `pack/<id>` and `root/<key>` layer gone |
| 48-07 | #510 | Pack tail holds the origin (writer id, number) under the tail hash |
| 48-08 | #517 | Pack key = store hash of the pack bytes; `pack/<h2>/<hex>` on all backends; records code (key, length) |
| 48-10 | #520 | Snapshot objects at `snap/<h2>/<hex>`; `snap/` in `STORE_DIRS` |
| 48-11 | #523 | `snap` field of a commit record; tag and last seed commit have a snapshot object |
| 48-12 | #530 | `Gc` record has two snapshot lists after `doomed`; an older `gc/state` does not parse |

## Tests that changed

- New `store_header_tests::a_format_10_store_is_refused`: header-only store with the format 10 first line; gc, seed, rehash, open, stats, scrub, open_read_only and mount all give M2 with 10 and 11; the store tree (without the empty `lock-<space>` files) does not change; rehash makes no copy.
- New `rehash_tests::rehash_writes_new_snapshot_objects`: SHA-256 seed, `RefMap::tag` (snapshot key byte 0x12), a pin, a second branch; copy to BLAKE3-256: tag snapshot key byte 0x1e and a file under `snap/`, pin and branch `snap` None, no `pack/` or `snap/` name shared with the source, `small.txt` reads back through the tag.
- `engine_layout_tests`: `a_new_store_says_format_10_with_the_engine_flag` renamed to `..._format_11_...` and expects 11; the newer-format fixture is `slicefs-store 12`.
- `commit_object_tests::seed_makes_a_node_and_one_branch`, `s3_front_tests::seed_write_commit_reopen_on_s3`: expect `slicefs-store 11 `.
- `store_header_tests::the_format_lives_in_the_sys_format_tag`: format 11.
- `header.rs` unit tests: test `FORMAT`/`FIRST` constants at 11; newer fixture 12; `older_and_newer_formats_are_refused` has a format 10 row; `the_engine_flag_is_in_every_format_10_header_and_is_incompat` renamed to `..._format_11_...`. FORMAT-file fixtures 9/10/6 kept.
- `stats.rs` unit tests: `Some(11)`, JSON `format` 11, `Store format     : 11` (two places).
- Comment-only: `hash_change_tests.rs` (2), `rehash_tests.rs` (1), `common/mod.rs`, `statfs_tests.rs`, `scrub.rs` (pack form `pack/<h2>/<hex>`), `extsort.rs` module doc, `content.rs` `REHASH_TMP_DIR` doc, `rehash.rs` step 4 doc.
- `metadata/tests/slice_refs_tests.rs:414` not changed: `b"slicefs-format 10\n"` is the free bytes of a `K_FORMAT` node fixture, not a header that is parsed.

## Test output lines

- RED 1: `commit_object_tests` `test result: FAILED. 6 passed; 1 failed` (line 107); `a_format_10_store_is_refused` FAILED (FORMAT_NUMBER 10).
- `cargo test -p slicefs-cli --no-fail-fast --test store_header_tests --test engine_layout_tests --test commit_object_tests`: ok 7, ok 16, ok 23.
- `cargo test -p slicefs --lib header`: ok 47 passed; `--lib stats`: ok 22 passed.
- RED 2: `rehash_writes_new_snapshot_objects` FAILED "the copied tag has a snapshot object"; after the fix ok 1 passed.
- `cargo test -p slicefs-cli --no-fail-fast --test rehash_tests --test hash_change_tests`: ok 5, ok 47.
- `cargo test -p metadata --no-fail-fast --test slice_refs_tests --test snapshot_tags_tests`: ok 12, ok 2.
- `cargo test -p slicefs-cli --features s3 --test s3_front_tests`: ok 0 passed, 5 ignored (needs an S3 emulator; not run).
- `cargo test --workspace --no-fail-fast` on e8b80625: exit 0, 168 result lines, 2516 passed, 0 failed, 30 ignored.
- `cargo clippy --workspace --all-targets`: warnings only in `vendor/fuser`, `benchmarks/prolly-bench/src/whole.rs` and `slicefs-cli/tests/multi_handle_posix.rs` (all pre-existing, no changed file).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok` (only the vendored fuser warnings).
- `scripts/storage-inventory.sh --self-test`: 0; `--gate`: 0.
- Acceptance greps: `pub const FORMAT_NUMBER: u32 = 11;` 1; `store format 10 only` 0; `fn a_format_10_store_is_refused` 1; `fn rehash_writes_new_snapshot_objects` 1; `<writer>/<number>-<length>` 0; refcount in extsort.rs/content.rs 0; `starts_with("slicefs-store 10 ")` 0; `git merge-base --is-ancestor origin/develop HEAD` exit 0; PR count 1.

## Deviations from Plan

1. **[Rule 1] `crates/slicefs/src/stats.rs` outside the file list:** four unit-test assertions of the format number (`Some(10)`, JSON 10, `Store format : 10` twice) failed after the bump; set to 11.
2. **[Rule 1] Tree check of the new tracer skips `lock-*` files:** a refused command can make an empty `lock-<space>` file of the directory medium before it reads the header (the seeded format 8 test does not see it, because a seeded store has them). The files hold no data; the check compares all other paths.
3. **`rehash.rs` module doc (step 4)** changed (outside the file list): it said that no object is written for the other refs; a tag now writes one snapshot object.
4. **Tag copy rule:** `snapshot = src.kind == Tag` (plan text), so a tag that `clone_ref` made with no snapshot object gets one in the copy. Existing rehash tests (dry run = real, resume after crash, round trips) pass with no change.
5. **`slice_refs_tests.rs`** in the plan list, not changed (see above).
6. **`s3_front_tests` literal** is only compiled here; the test needs an S3 emulator (ignored).
7. **`extsort.rs` doc** also dropped the stale `ChunkStore::gc_finish_full` (no such function) and lists the current users.
8. **[Rule 1] `scripts/docker-linux-test/crash.sh`** (c1d5bbf2): its setup refused any store whose `Store format` stats line was not 10; the first crash run failed at setup. Now 11. `scripts/release/make-notes.sh` reads `FORMAT_NUMBER` from header.rs (its self-test fixture with 10 is self-contained; not changed).
9. Existing behaviour not fixed: a refused command on a header-only store leaves an empty `lock-branch` file (directory medium lock made before the header read).
10. GSD state steps (STATE.md, ROADMAP.md, REQUIREMENTS.md, windows ledger, docs commit) skipped per the owner rules; this SUMMARY is written in the main checkout and not committed.

## Notes left for 48-16 (docs, in its files_modified)

- 48-14: `store-format.md` "Per-medium parts" lacks `lock-snap`, `temp/<hex>.part`, `temp/snap-<hex>.part`; the layout section still has "does not write them yet". #419 can close with these.
- 48-11 / 48-14: `storage-many-writers.md` still says the engine "does not write" snapshot objects.
- 48-08: `store-format.md` "This build does not write them yet" and "Format 10 names" stale for packs.
- 48-07: `store-format.md` "Pack keys": "This build does not use them yet" stale for the pack tail.
- 48-09: `store-format.md` names `small_object_max`; it is now a real `Tuning` field.
- 48-13: `storage-many-writers.md` has no text for the order of a lean writer (lease, `gc/state`, table read at the first hit in a pack).
- 48-12: the `Gc` byte table with the two snapshot lists after `doomed`.
- 48-18: doc lines that name the count table or the stale rehash line: `docs/user/README.md:128, :149`; `docs/design/metadata-maps.md:4, :25, :36, :132-133, :149`; `docs/design/chunk-store.md:139, :303, :331, :374`; `docs/design/store-format.md:154, :868, :880, :987, :1205, :1207`.
- 48-04: snapshot object byte layout table for `store-format.md`.
- 48-15: `chunk-store.md` "Rehash": a copied tag gets a new snapshot object; a pin and a branch do not.
- New message texts of this PR for `docs/user/upgrade.md` quotes: M19 says "reads store format 11 only"; the M9 reasons say "a format 11 header needs a node line" / "... needs the engine flag"; M2 says "this SliceFS reads format 11".
- `docs/user/README.md` stats example: `Store format     : 10` (if shown) becomes 11.
- Code comment kept: `storage-engine/src/conformance/mod.rs:123` "a round of the format 10 rules" (describes the old move rule, still true as history).

## af:plain

| Text | Status |
|------|--------|
| PR #532 body | af:plain (writing-plainly) applied |

## Issues filed

None. No flake seen (all failures were the expected RED runs and deterministic format pins).

## Self-Check: PASSED

- FOUND: c950a330, 8cd8fb56, 0d0b5548, e8b80625, c1d5bbf2 (ancestors of the pushed head c1d5bbf2)
- FOUND: `fn a_format_10_store_is_refused`, `fn rehash_writes_new_snapshot_objects` on the branch
- PR #532 open into develop (`gh pr list ... --jq length` = 1); `git merge-base --is-ancestor origin/develop HEAD` exit 0
