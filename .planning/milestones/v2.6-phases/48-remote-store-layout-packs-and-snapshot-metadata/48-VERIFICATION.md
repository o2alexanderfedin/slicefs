---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
verified: 2026-12-15T02:54:46Z
status: passed
score: 4/4 must-haves verified (SC2 wording by owner override)
verified_code: "origin/develop 9338c6b6 (merge of PR #619), read in the worktree"
covered_files:
  - .github/workflows/storage-s3.yml
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-01-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-01-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-02-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-02-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-03-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-03-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-04-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-04-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-05-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-05-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-06-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-06-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-07-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-07-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-08-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-08-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-09-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-09-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-10-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-10-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-11-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-11-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-12-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-12-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-13-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-13-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-14-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-14-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-15-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-15-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-16-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-16-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-17-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-17-SUMMARY.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-18-PLAN.md
  - .planning/phases/48-remote-store-layout-packs-and-snapshot-metadata/48-18-SUMMARY.md
  - crates/chunk-store/src/engine.rs
  - crates/metadata/src/names.rs
  - crates/metadata/tests/no_refcount_tests.rs
  - crates/metadata/tests/snapshot_tags_tests.rs
  - crates/slicefs-cli/tests/root_commit_tests.rs
  - crates/slicefs-cli/tests/seed_snapshot_tests.rs
  - crates/slicefs/src/ctl.rs
  - crates/slicefs/src/header.rs
  - crates/slicefs/src/seed.rs
  - crates/storage-engine/src/collect.rs
  - crates/storage-engine/src/dedup.rs
  - crates/storage-engine/src/pack.rs
  - crates/storage-engine/src/reader.rs
  - crates/storage-engine/src/snap_make.rs
  - crates/storage-engine/src/snapshot.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/tests/collect_snapshots.rs
  - crates/storage-engine/tests/dedup.rs
  - crates/storage-engine/tests/pack_keys.rs
  - crates/storage-engine/tests/seal.rs
  - crates/storage-engine/tests/snapshot.rs
  - crates/storage-engine/tests/snapshot_publish.rs
  - crates/storage-engine/tests/snapshot_store.rs
  - crates/storage-engine/tests/tiers.rs
  - crates/storage-s3/src/lib.rs
  - crates/storage-s3/src/shared.rs
  - crates/storage-s3/tests/emulator.rs
  - crates/storage-s3/tests/layout.rs
  - crates/storage/src/shared.rs
  - crates/storage/src/shared_dir.rs
  - docs/design/storage-many-writers.md
  - docs/design/store-format.md
  - scripts/storage-s3/emulator.sh
covered_digest: "v4:sha256:b6c87bfe7866dd0300d5361de51fe2b293503c83d8643451e8e5f0ff7f6c2401"
behavior_unverified: 0
overrides_applied: 1
overrides:
  - must_have: "Files smaller than the minimum chunk size go into immutable packs of about 8 MiB, with one zstd frame per entry and the BLAKE3 of the pack as its key (OBJ-01, SC2)"
    reason: "Owner answer of 2026-12-15: accept OBJ-01. Each entry is compressed on its own. pack::compress (crates/storage-engine/src/pack.rs) keeps the zstd frame only when it is at least 1/16 shorter than the entry; else the pack keeps the raw bytes (kind 0, stored length = raw length), so data that does not compress is not made longer. One writer puts the entries of local packs and of S3 packs. 'BLAKE3' means the default store hash (CONTEXT D-06). PR #630 adds end-to-end tests of raw entries: kind in the pack table, mixed packs, read back after a new mount, scrub, collector copy and rehash."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:19:55Z"
re_verification:
  previous_status: human_needed
  previous_score: 3/4
  updated: "2026-12-15T04:19:55Z"
  change: "Record update. The owner accepted the OBJ-01 wording on 2026-12-15: an entry that zstd cannot make at least 1/16 shorter is stored raw (kind 0). SC2 is passed by override. PR #630 adds tests of raw entries; no engine code changed."
human_verification: []
resolved_human_verification:
  - test: "Owner decision on the wording 'one zstd frame per entry' of OBJ-01 and SC2. The code stores each entry on its own: as one zstd frame when the frame is shorter, else as the raw bytes (pack.rs line 9, kind 0 or 1 in the table). Accept this reading with an override, or ask for a code change."
    expected: "An override entry for SC2 in this frontmatter (suggested text in the section Human Verification Required), or a new issue that changes the pack format"
    why_human: "The requirement text says 'one zstd frame per entry'. An entry that zstd cannot make shorter (for example random or already compressed data) is stored raw, with no zstd frame. The phase CONTEXT (line 21) and the design doc (store-format.md line 327) describe this rule, but no override and no owner line records that the rule meets the requirement text. Searched: the decision, replan and wording lines of 48-03-SUMMARY.md, the comments of #281, and the body of PR #507 (the owner-approved texts); none mentions zstd or a frame. Only the owner can accept the deviation."
---

# Phase 48: Remote store layout: packs and snapshot metadata Verification Report

**Phase Goal:** A remote store keeps small files in few packs, and each seed, tag and explicit snapshot in one metadata object. A large tree of small files costs few objects, and a known small file is not stored again.
**Verified:** 2026-12-15T02:54:46Z
**Status:** passed (SC2 wording by owner override)
**Re-verification:** Record update on 2026-12-15T04:19:55Z. The owner accepted the OBJ-01 wording on 2026-12-15 (a raw entry when the zstd frame is not at least 1/16 shorter). PR #630 adds end-to-end tests of raw entries. No engine code changed.

**Code under check:** `origin/develop` at `9338c6b6` (merge of PR #619), read in the worktree. This head also contains the code of Phases 49 to 51. Some plan truths of Phase 48 were true at their merge and a later phase changed them on purpose. The table "Plan must-haves" marks these as "superseded" and names the later decision. They are not failures.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | The pack retention rule (the open question of #281) is decided and written in the design doc before the pack writer merges. | VERIFIED | `docs/design/store-format.md` has the line `decision retention = O1` (line 167) and the sections "Kept snapshots" and "Retention" (lines 241 to 270): a pack stays whole while a kept snapshot names it; the collector does not copy objects out of it and writes no `moved/` record for it. The 48-03 SUMMARY has the same decision lines and the #281 decision comment. Merge order from `gh pr view` (UTC): PR #507 (owner text) 2026-12-12T02:31:33Z; PR #508 (retention rule in the design doc, commit `efe90f25`) 03:19:17Z; PR #510 (first pack writer change: tail with origin) 04:13:45Z; PR #517 (pack key = hash) 06:11:47Z; PR #522 (size classes) 07:47:54Z. Thus the rule was on `develop` before each pack writer PR merged. |
| 2 | Files smaller than the minimum chunk size go into immutable packs of about 8 MiB, with one zstd frame per entry and the BLAKE3 of the pack as its key. A chunk of at least `large_object_min` (default 1 MiB) keeps one object (a one-entry pack); smaller chunks go into packs. Every object is written with `If-None-Match: *`. A test on the S3 emulators shows a small count of pack objects for many small files, and no overwrite of an existing key. | PASSED (override) | All parts are present and tested, except one point of wording. **Sizes:** `Tuning::default()` has `small_object_max` 4 KiB, `large_object_min` 1 MiB, `small_pack_bytes` 8 MiB (`store.rs:326-328`). `ChunkStore::prepare` sets `small_object_max` to the profile minimum, capped at `large_object_min` (`chunk-store/src/engine.rs:287-289`). `Writer::put_as` picks the class: a node goes to an ordinary pack, a raw size of `large_object_min` or more gets a one-entry pack, a raw size below `small_object_max` goes to a small pack (`writer.rs:973-978`). Test `pack_counts_per_class`: 64 MiB of 2 KiB objects give at most 9 small packs, and each 1 MiB object has a pack of its own. **Key:** `pack::key_of` is the store hash of all bytes of the pack (`pack.rs:76`). The default hasher is BLAKE3 (`object-core/src/hash.rs:158`). A store made with `seed --hash sha256` uses SHA-256 keys. CONTEXT D-06 says: "BLAKE3 in the roadmap text means the default hash". The emulator log shows keys that start with `1e` (the BLAKE3 tag). **Immutable, create-once:** S3 pack PUT has `if_none_match("*")` (`storage-s3/src/shared.rs:122`); the multipart complete of a snapshot object has `if_none_match("*")` (`shared.rs:210`); a value is created with `If-None-Match: *` and changed only with `If-Match` (`storage-s3/src/lib.rs:612-615`). These are the only S3 write calls. CONTEXT D-08 names packs, large chunks, snapshot objects and the header as the objects; values (`name/`, `branch/`, `lease/`, `gc/`) keep their mark rule. Stub test `small_files_go_into_a_few_packs` checks every PUT: each pack or snapshot PUT has `If-None-Match: *`, and no PUT is unconditional. **Emulator test:** `pack_layout_on_a_server` (ignored, run by `scripts/storage-s3/emulator.sh`): 1,000 files of 2 KiB give 1 to 4 pack objects, one snapshot object, and a second write of other bytes to a pack key gives `AlreadyExists` and the first bytes stay. **Wording point:** each entry is compressed on its own, but an entry is stored raw when its zstd frame is not shorter (`pack.rs:9`, `kind` 0 or 1). The text says "one zstd frame per entry". **Owner override of 2026-12-15:** accepted. The exact rule: the frame is kept only when it is at least 1/16 shorter (`pack::compress`). |
| 3 | A seed, a tag and an explicit snapshot (`slicefs root commit --snapshot`) each have one metadata object with all tree nodes of the commit and a location table `blake3 -> (pack, offset, length)`. A timed branch commit writes only its changed nodes, into packs by object kind. The tree stays content-addressed, so a diff between two snapshots still works. | VERIFIED | **Object:** `snap_make.rs` walks the tree in sorted levels on the external sorter, gives every node to `SnapshotBuilder`, and joins every reached id (nodes and data) with the pack tables into the location table (id, pack index, offset, stored, raw, kind; `snapshot.rs`). The key of the object is the store hash of its bytes; it is stored once at `snap/<h2>/<hex>`. **Callers:** tag: `RefMap::tag` calls `adopt_commit(.., snapshot = true)`, then `publish_from_with_snapshot` (`metadata/src/names.rs:1150-1153, 1276-1278`); a new tag of a commit uses `publish_with_snapshot` (`names.rs:1249`); seed: `cs.commit_branch_with_snapshot` (`slicefs/src/seed.rs:370`); explicit snapshot: `root commit --snapshot` goes to `ctl.rs` `commit()`, which calls `refs.tag(..)` (`ctl.rs:409-414`). Tests (CI run 49442488992, macOS `cargo test --workspace`, all ok): `a_tag_has_a_snapshot_object`, `a_pin_has_no_snapshot_object`, `a_clone_tag_has_a_snapshot_object`, `seed_ends_with_a_snapshot_object`, `snapshot_makes_a_tag_at_the_printed_commit`, `online_snapshot_tags_the_reply_commit`, `a_tag_reader_reads_from_the_snapshot_object`, `a_bad_node_in_the_object_is_damaged`. **Branch commit:** `put_as` returns an id that the index or the map has and stores nothing (`writer.rs:959-962`), so a commit stores only new nodes; a node goes to an ordinary pack, data goes by size class (`writer.rs:973-978`; test `each_object_goes_to_its_tier` asserts that nodes are in the ordinary pack). `a_branch_commit_has_no_snapshot_object` shows that a branch commit and a plain tag make no snapshot object. No test counts the objects that a second branch commit stores; the evidence for "only its changed nodes" is the index hit in `put_as` and the tier test. **Diff:** `two_snapshots_differ_only_on_the_changed_path` (engine, published tags) and `two_snapshots_differ_only_in_changed_ids` (object format). There is no product `diff` command; the criterion asks only that the tree stays content-addressed. **Hash wording:** the location table key is the store hash (BLAKE3 by default); CONTEXT D-06 states this reading for pack keys and location table keys. |
| 4 | A small file that is in the location table of a recent snapshot is not packed again. A test with a removed table entry stores a duplicate and returns the right bytes. | VERIFIED | `dedup.rs` `DedupMap` reads the location tables of the first `dedup_snapshots` snapshot objects (newest first), keeps entries below `small_object_max` within `dedup_map_bytes`, and drops and counts the rest. `Writer::open_lean` builds it (`writer.rs:492-502`); `put_as` and `pin` ask `map_hit` after the index (`writer.rs:960`). Test `dedup_advisory`: (a) a lean writer with snapshot S1 puts file F again: no second copy, and the commit keeps the pack of the hit; (b) with S1b (S1 with the entry of F removed, built with the real builder), F is stored a second time, and a reader reads the exact bytes of F. Passed in CI run 49442488992. Scope note: Phase 48 built the engine part only (D-11, narrowed). The product caller came in Phase 49: `seed` and `import` with `--dedup-from` open `ChunkStore::open_lean` (`seed.rs:308, 417`; `chunk-store/src/engine.rs:318-323`). |

**Score:** 4/4 truths verified (SC2 wording by owner override)

### Plan must-haves (merged in; none reduce the roadmap scope)

All plan truths of 48-01 to 48-18 map to the 4 rows above or to the rows below. Truths that a later phase changed on purpose are "superseded"; they held at their merge.

| Plan truth | Status | Evidence |
|------------|--------|----------|
| 48-01, 48-17, 48-18: no reference-count API, no count map, root record of 164 bytes with four map roots | VERIFIED | `the_root_record_has_four_maps` and `a_commit_needs_no_count` exist; `the_root_record_has_four_maps` passed in CI run 49442488992; #165 is CLOSED |
| 48-01, 48-17, 48-18: the header stays `slicefs-store 10` in these plans | superseded (as planned) | 48-15 (PR #532) made the one bump to 11; `a_format_10_store_is_refused` passed in CI |
| 48-02, 48-05, 48-16: design docs for the format 11 layout, decision lines, kept snapshots | VERIFIED | `store-format.md` lines 160 to 300; decision lines are code spans, as written in 48-03 SUMMARY |
| 48-04: snapshot object format, bounded builder RAM, two-level index, corrupt input gives `Corrupt` | VERIFIED | `tests/snapshot.rs`: `the_builder_ram_does_not_grow_with_the_nodes`, `a_two_level_index_reads_back`, `corrupt_bytes_give_corrupt` |
| 48-06: old one-writer layer gone (Packs, Roots, open_writer) | VERIFIED | PR #511 merged; emulator run 48926453913 green on its branch (48-06 SUMMARY) |
| 48-07: pack tail holds writer id and number; equal objects of two writers get two keys; a retry gets a new key | VERIFIED | `tests/seal.rs`: `the_tail_names_the_writer_and_the_number`, `equal_objects_of_two_writers_get_two_keys`, `a_retry_gets_a_new_key` |
| 48-08: pack key 33 bytes, `pack/<h2>/<hex>` on all backends, create-once | VERIFIED | `a_pack_is_stored_under_the_hash_of_its_bytes` passed in CI; emulator keys `pack/42/1e42...` |
| 48-08, 48-11: the commit record carries the pack list (key, length); `Commit.packs` equals the snapshot dictionary | superseded by Phase 49 | `store-format.md` decision lines `commit-pack-list = paged-object-all-commits` and `snapshot-pack-list = in-snapshot-object` (owner, 2026-12-12): no commit record holds a pack list now |
| 48-09: three size classes; bounded writer RAM | VERIFIED | Truth 2; `a_bad_tier_tuning_is_refused`, `full_small_packs_stay_and_early_ones_merge` |
| 48-10: `snap_write` with S3 multipart, create-once on complete | VERIFIED | `shared.rs:209-210`; emulator test `snapshot_objects` ok on both servers in run 49438803529 |
| 48-11: snapshot build RAM does not grow with the node count | VERIFIED (nodes) | `the_build_ram_does_not_grow_with_the_nodes`. The build still holds the pack list of the dictionary in RAM (O(packs)); open issue #557 |
| 48-12: O1 freeze in the collector; snapshot objects collected | VERIFIED | `collect.rs` `frozen` (lines 488 to 571); `a_snapshot_tag_keeps_its_packs_whole`, `the_collector_reads_no_node_of_a_snapshot_tag`, `a_deleted_snapshot_tag_frees_its_object_and_packs` passed in CI |
| 48-13: no production code calls `Writer::open_lean` in this phase | superseded by Phase 49 | `seed.rs` (Phase 49, `--dedup-from`) calls it now; this was the plan (D-11) |
| 48-14: layout parity of directory and S3; copy test; OBJ-01 pack test; NVMe KV text | VERIFIED | `the_same_workload_gives_the_same_names`, `a_directory_store_moves_to_s3_and_back_by_copy`, `small_files_go_into_a_few_packs`, `a_second_put_keeps_the_first_bytes` passed in CI |
| 48-15: `FORMAT_NUMBER` 11; rehash writes new snapshot objects | VERIFIED | `header.rs`; `rehash_writes_new_snapshot_objects` passed in CI |

### Required Artifacts

`gsd-tools query verify.artifacts`, run from the worktree on each plan: 48-01 2/2, 48-02 1/1, 48-03 1/1, 48-04 3/3, 48-05 2/2, 48-06 2/2, 48-07 2/2, 48-08 2/2, 48-09 2/2, 48-10 3/3, 48-11 3/3, 48-12 2/2, 48-13 2/2, 48-14 3/3, 48-15 3/3, 48-16 2/2, 48-17 2/2, 48-18 2/2. All passed.

| Artifact | Status | Details |
|----------|--------|---------|
| `crates/storage-engine/src/pack.rs` | VERIFIED | tail with origin, `key_of`, one entry per object (raw or one zstd frame) |
| `crates/storage-engine/src/store.rs` | VERIFIED | `small_object_max`, `large_object_min`, `small_pack_bytes` with defaults |
| `crates/storage-engine/src/snapshot.rs` | VERIFIED | 1,431 lines; builder and ranged reader |
| `crates/storage-engine/src/snap_make.rs` | VERIFIED | 500 lines; level walk, join, build, upload |
| `crates/storage-engine/src/dedup.rs` | VERIFIED | 386 lines; `DedupMap`, `BaseLookup` |
| `crates/storage-engine/src/collect.rs` | VERIFIED | frozen packs, snapshot object life cycle |
| `crates/storage/src/shared.rs`, `crates/storage-s3/src/shared.rs` | VERIFIED | `PackKey`, `SnapName`, `snap_write` with multipart and `If-None-Match: *` |
| `crates/storage-s3/tests/layout.rs`, `crates/storage-s3/tests/emulator.rs` | VERIFIED | stub tests and `pack_layout_on_a_server` |
| `docs/design/store-format.md` | VERIFIED | decision lines, kept snapshots, retention, format 11 tables |

### Key Link Verification

`gsd-tools query verify.key-links` (worktree): 27 of 28 links verified. The one other link (48-04: `snapshot.rs` to `object-core/src/hash.rs`, pattern `stream(`) failed only because the tool cannot compile the pattern (RE2 syntax). Checked by hand: `snapshot.rs:666` calls `hasher.stream()`, and `hash.rs:30` has `fn stream`. All 28 links are wired. Read by hand too: `names.rs` tag path calls `publish_from_with_snapshot`; `seed.rs:370` calls `commit_branch_with_snapshot`; `writer.rs` lean writer uses `DedupMap::of_bases`.

### Data-Flow Trace (Level 4)

Not applicable: no rendered data. The data paths that matter (a file into a pack and back, a tag through its snapshot object, a map hit) are covered by the read-back asserts of the tests above.

### Behavioral Spot-Checks

No local test was run. The evidence is CI on the same code.

| Behavior | Command / evidence | Result | Status |
|----------|--------------------|--------|--------|
| Workspace tests on the verified head | ci.yml run 49442488992 on `9338c6b6` | success (macOS `cargo test --workspace`, Linux in Docker, Release scripts); 192 `test result: ok` lines in the macOS log, no failed line | PASS |
| Phase 48 tests by name | macOS job log of run 49442488992 | `dedup_advisory`, `pack_counts_per_class`, `each_object_goes_to_its_tier`, `small_files_go_into_a_few_packs`, `a_second_put_keeps_the_first_bytes`, `a_tag_has_a_snapshot_object`, `seed_ends_with_a_snapshot_object`, `snapshot_makes_a_tag_at_the_printed_commit`, `two_snapshots_differ_only_on_the_changed_path`, `a_snapshot_tag_keeps_its_packs_whole`, and others: all `ok` | PASS |
| Emulator: few packs, no overwrite, multipart create-once | storage-s3.yml run 49438803529 (push to `main`, head `2aaef965`) | versitygw and rustfs jobs: `pack_layout_on_a_server` and `snapshot_objects` in "6 passed; 0 failed"; the log shows 2 `pack/` keys and 1 `snap/` key for 1,000 files of 2 KiB. Both two-machine jobs: success | PASS |
| The emulator run tested the verified code | `git diff --quiet 2aaef965 9338c6b6 -- crates scripts .github Cargo.lock` | exit 0 (no difference) | PASS |

Earlier emulator runs on the plan branches (from the SUMMARYs, checked with `gh run list`): 48926453913 (48-06), 48937699276 (48-08), 48943333382 (48-10), 48960093742 (48-14), all success.

### Probe Execution

No probes. The plans declare no `probe-*.sh` script.

### Requirements Coverage

The 48 SUMMARY files have no `requirements` (or `requirements-completed`) key in their frontmatter. This is a record gap only. The plans declare their requirements, and the code evidence is in the rows below.

| Requirement | Source Plan | Description (short) | Status | Evidence |
|-------------|-------------|---------------------|--------|----------|
| OBJ-08 | 48-03, 48-05, 48-12, 48-16 | Retention rule decided (O1 Freeze) and written down before OBJ-01 ships | SATISFIED | Truth 1; collector freezes the packs of kept snapshots (48-12) |
| OBJ-01 | 48-02, 48-06 to 48-10, 48-14 to 48-16 | Small files in about 8 MiB immutable packs, one zstd frame per entry, BLAKE3 key; one-entry pack from 1 MiB; `If-None-Match: *` | NEEDS SATISFIED (override) | Truth 2: all parts present and tested on both S3 emulators. An entry that zstd cannot make at least 1/16 shorter is stored raw. Owner override of 2026-12-15; PR #630 tests raw entries end to end |
| OBJ-02 | 48-01, 48-04, 48-10 to 48-12, 48-15 to 48-18 | One metadata object for seed, tag and explicit snapshot; branch commit writes only changed nodes; diff works | SATISFIED | Truth 3 |
| OBJ-03 | 48-13 | A known small file is not packed again; the map is advisory | SATISFIED | Truth 4 (engine in Phase 48; product caller `seed --dedup-from` in Phase 49) |

No orphaned requirements: REQUIREMENTS.md maps OBJ-01, OBJ-02, OBJ-03 and OBJ-08 to Phase 48, and each is claimed by a plan. OBJ-04 to OBJ-07 belong to Phase 49.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| (122 files changed by the 17 phase code and docs PRs) | - | `TBD` / `FIXME` / `XXX` / `todo!` / `unimplemented!` | none | No hit in the files that still exist |

Info items (not blockers):

- Open follow-up issues (tech debt, checked with `gh issue view`): #513 (pool bench: longer queue waits at 8 workers), #516 (a pack with an unreadable table stays, so each later `gc` fails), #557 (snapshot build keeps the pack list of its dictionary in RAM, O(packs)), #569 (collector pack listing and reader slot table are O(packs) in RAM), #573 (snapshot page cache is FIFO, not LRU). The requirement texts of OBJ-01, OBJ-02, OBJ-03 and OBJ-08 say nothing about RAM, so #557 and #569 do not make a requirement fail. They are against the project rule "no whole map in RAM" and stay open for that reason. #521 and #531 (found during the phase) are CLOSED.
- Pack key hash: a store made with `seed --hash sha256` (opt-in, incompat flag `hash-sha256`) has SHA-256 pack keys and location keys, not BLAKE3. CONTEXT D-06 records that "BLAKE3" in the roadmap text means the default hash, and the owner rule is one hash for each store. Default stores use BLAKE3.
- Values (refs, leases, `gc/state`) change with `If-Match`, not `If-None-Match: *`. CONTEXT D-08 limits "every object" to packs, large chunks, snapshot objects and the header. No S3 write is unconditional (stub test `small_files_go_into_a_few_packs`).

### Human Verification Required

#### 1. Wording "one zstd frame per entry" (OBJ-01, SC2): accepted

The owner accepted the override on 2026-12-15. It is in the frontmatter. The text below is the record of the item.

**Test:** Read `crates/storage-engine/src/pack.rs` lines 9 and 140 to 180. Each entry of a pack is compressed on its own. The pack keeps the zstd frame only when the frame is shorter than the raw bytes; else it keeps the raw bytes (`kind` 0). Decide if this meets "one zstd frame per entry".
**Expected:** The owner accepts the reading with an override, or files an issue to change the pack format.
**Why human:** The text says "one zstd frame per entry". Data that does not compress (media, archives, random bytes) gets no frame. The phase CONTEXT (line 21) and `store-format.md` (line 327) describe the rule, but no owner line ties it to the requirement text. The decision, replan and wording lines of 48-03-SUMMARY.md, the comments of #281 and the body of PR #507 do not mention zstd or a frame.

To accept the deviation, add this to the frontmatter of this file:

```yaml
overrides:
  - must_have: "Files smaller than the minimum chunk size go into immutable packs of about 8 MiB, with one zstd frame per entry and the BLAKE3 of the pack as its key"
    reason: "Each entry is compressed on its own. The pack keeps the zstd frame when it is shorter, else the raw bytes (kind 0), so data that does not compress is not made longer. 'BLAKE3' means the default store hash (CONTEXT D-06)."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
```

### Gaps Summary

No code gap was found. All four criteria have code on `develop` and tests that pass in CI on the verified code, with the S3 emulator test green on both servers. The retention rule merged at 03:19:17Z UTC, before the first pack writer PR at 04:13:45Z UTC. One wording point was open: an entry that zstd cannot make at least 1/16 shorter is stored raw, but the text says "one zstd frame per entry". The owner accepted this rule by override on 2026-12-15, so the status is `passed`. #513, #516, #557, #569 and #573 are open tech debt; no requirement text of this phase depends on them.

---

_Verified: 2026-12-15T02:54:46Z_
_Verifier: Claude (gsd-verifier)_
