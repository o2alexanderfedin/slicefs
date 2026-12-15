---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 16
subsystem: storage-engine (dedup, writer, snap_file), chunk-store (front), slicefs-cli tests, storage-s3 tests
tags: [D-9, D-10, OBJ-04, seed, dedup, base-snapshot-lookup]
status: complete
requires: ["49-03 (SnapFile)", "49-07 (--dedup-from, open_lean)", "49-10"]
provides:
  - "storage_engine::dedup::{BaseLookup, BaseCounts}: open(store, snaps, t), find(id) -> Result<Option<PackName>>, reads, unread, found, counts, cache_bytes, cache_peak"
  - "DedupMap::of_bases (crate): the map is built from the same base readers"
  - "Writer::base_lookup(); map_hit falls back to BaseLookup::find on a map miss"
  - "Tuning::base_page_cache_bytes (32 MiB for all bases, an equal part per base)"
  - "SnapFile::open_with(store, name, cache, reads counter) (crate)"
  - "ChunkStore::base_counts() -> Option<BaseCounts>"
  - "snapshot::{LOC_ENTRY, DICT_ENTRY} are pub"
affects: [49-17 (seed print of the counts), 49-20]
tech-stack:
  added: []
  patterns: ["one SnapFile per base shared by the map build and the lookups", "advisory lookup: gone/damaged base dropped and counted at open or at lookup"]
key-files:
  created:
    - crates/slicefs-cli/tests/seed_dedup_tests.rs
    - crates/storage-s3/tests/base_lookup_requests.rs
  modified:
    - crates/storage-engine/src/dedup.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/snap_file.rs
    - crates/storage-engine/src/snapshot.rs
    - crates/storage-engine/tests/dedup.rs
    - crates/chunk-store/src/engine.rs
    - scripts/storage-inventory.sh
    - docs/user/README.md
decisions:
  - "BaseLookup opens every --dedup-from base (not only the first dedup_snapshots); the map reads the first dedup_snapshots of the same readers"
  - "A map budget of 0 reads no base for the map (no walk for nothing)"
  - "base_page_cache_bytes is one budget for all bases, split equally"
  - "Reuse the FIFO PageCache of SnapFile (49-03), not a new LRU cache"
  - "A transient backend error in a lookup is an error of the put (as in the map build); only NotFound/Corrupt drop a base"
metrics:
  completed: 2026-12-13
estimate:
  tokens: 110000
  tasks: 3
actuals:
  tokens: 13329   # 53,316 chars / 4 of git diff 881899c4..37d8008d -- crates scripts (own commits)
  tasks: 3
  commits: 14     # git rev-list --count 881899c4..HEAD; 8 first-parent (7 own + 1 merge), 6 came with the merge of develop (49-13)
plan_head_before: 881899c45194291e60c066a094033dd308975a59
plan_head_after: da288ffe61d2b772735f9dab275e8f68eccb7a89
pr: 572
crash_run: https://github.com/o2alexanderfedin/slicefs/actions/runs/49086440800
---

# Phase 49 Plan 16: seed dedup against base snapshots (D-9) Summary

On a miss of the advisory dedup map, a lean writer now looks the object up in the location tables of its `--dedup-from` base snapshots (`BaseLookup`, one `SnapFile` reader per base, one page at a time, bounded page cache), so a second seed of a changed tree stores only the changed chunks, also chunks of 1 MiB and more.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/572 (base develop, head da288ffe61d2b772735f9dab275e8f68eccb7a89, contains origin/develop 3b900a41; not merged). "Part of #281".
- Crash run (optional, mode both, rounds 50, dispatched once, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49086440800

## Commits (first parent)

| Hash | Message |
|------|---------|
| 242ee221 | test(49-16): seed dedup against a base snapshot (RED) |
| 2838245a | feat(49-16): base snapshot lookup on a map miss (D-9) |
| 9d8ee0c4 | test(49-16): advisory base lookup and its page cache bound |
| d1662de7 | test(49-16): S3 request count of base lookups |
| 0c6d177a | feat(49-16): counts of the base lookup on the chunk store front |
| 37d8008d | docs(49-16): reflow the doc of map_hit |
| ff8f12ff | Merge remote-tracking branch 'origin/develop' (49-13) |
| da288ffe | docs(49-16): --dedup-from finds objects of all sizes |

## Tracer pack bytes (`seed_dedup_tests`, tree A 25.3 MB: 20 files, 8 of 3 MiB; B changes 64 KiB of one big file)

| Case | with `--dedup-from t1` | no base |
|---|---|---|
| 4/8/32 KiB profile, map | 89,509 | 25,493,919 |
| 4/8/32 KiB profile, map 0 | 89,505 | 25,493,915 |
| 1/2/4 MiB profile (all chunks one-entry packs), map 0 | 2,770,837 | 25,311,024 |

Finding: on develop the default-profile case with the map already deduped (136 KB): a hit on a small node reads the table of its ordinary pack, and that table brings all middle-size chunks of the pack into the index. The map-0 cases (25 MB on develop) are the RED evidence for D-9.

## S3 GET counts (`base_lookup_requests`, stub; base 1,000 objects of 5,000 bytes, 4 KiB snapshot pages; writer puts 1,000 new + 1,000 base objects)

| Base | snap_get | pack_table_get | snap GETs per new object |
|---|---|---|---|
| 73,318 bytes, whole (<= snapshot_whole_max) | 1 | 1 | 0.001 |
| same, ranged (13 loc pages, 1 dict page), map | 15 | 1 | 0.015 |
| same, ranged, map 0 | 15 | 1 | 0.015 |

Bound asserted: snap GETs <= 1 (open) + loc pages + dict pages (two-level roots would add index pages; this base has one level). Planner risk on S3 cost: the FIFO cache also evicts the dictionary page (see deviation 5), which adds GETs on a ranged base. A ranged base whose location pages exceed the cache (32 MiB = 128 pages of 256 KiB = about 685,000 locations) costs about one GET per lookup miss when ids are random; plus one table GET per found pack (per object for one-entry packs). Bases up to `snapshot_whole_max` (64 MiB) cost one GET in total. Page-cache test: 10,000 random lookups on a 200-page base with a 4-page cache made 11,816 reads; cache peak 16,200 of 16,384 bytes.

## Tests

- Before the develop merge: `cargo test -p storage-engine` 299 passed, 0 failed; `MODEL_RUNS=200 cargo test -p storage-engine --test model` passed (545 s); `cargo test -p storage-s3` 36 passed, 6 ignored; `cargo test -p chunk-store` 147 passed, 3 ignored; `cargo test -p slicefs-cli` 1,130 passed, 0 failed, 14 ignored; macOS CI set (`--features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests`) 9 passed, 5 ignored.
- After the merge of develop (49-13): `cargo test -p storage-engine` 302 passed, 0 failed, 2 ignored; `-p storage-s3 --test base_lookup_requests` 2 passed; `-p slicefs-cli --test seed_dedup_tests --test seed_existing_tests` 9 passed; `-p chunk-store --lib` 56 passed.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok (before and after the merge). `cargo clippy -p storage-engine -p chunk-store --all-targets -- -D warnings` (no features): clean.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- After the merge: `cargo test -p slicefs` (the seed crate, production caller of `open_lean`): 582 passed, 0 failed.
- The model run (200 runs) was before the merge of 49-13. The model (`conformance/model.rs`, `tests/model.rs`) opens no lean writer, so this plan's change does not reach it.
- `cargo test --workspace` as one command was not run (Task 3 verify); the crates changed by this plan were run in full. No flake seen.

## TDD Gate Compliance

- Task 1: RED 242ee221 (on develop: map-0 cases store 25 MB; observed with the fallback disabled, 25,311,034 bytes). GREEN 2838245a.
- Tasks 2 and 3: tests written after the feat commit (as in the plan order); mutation check: with the base fallback disabled, 5 engine tests fail (`a_gone_base_gives_no_entry`, `a_base_hit_after_the_pack_is_gone_stores_a_copy`, `a_base_finds_objects_of_every_size`, `a_base_hit_keeps_its_pack_through_a_round`, `the_map_stays_in_its_budget`) and 2 of 3 tracer cases fail.

## Deviations from Plan

1. **[Rule 3] `snap_file.rs`, `snapshot.rs`, `chunk-store/src/engine.rs`, `scripts/storage-inventory.sh`** (outside `files_modified`): `SnapFile::open_with` (cache size + read counter); `LOC_ENTRY`/`DICT_ENTRY` pub for page counts in tests; `ChunkStore::base_counts` pass-through (+ test); one inventory rule for the open of a base.
2. **[Rule 1] Map build shares the base readers** (`DedupMap::of_bases`): otherwise a small base cost at least 2 GETs (map ranges + whole copy); Task 3 needs exactly 1. `DedupMap::build` now opens through `BaseLookup` too; a map budget of 0 reads nothing.
3. **Test changed:** `the_map_stays_in_its_budget` asserted a duplicate per dropped map entry; with D-9 the base finds them, so it now asserts no copy and `found == dropped + 1` (the root node).
4. **"The seed prints the count" not done:** `seed.rs` belongs to plan 49-17 (PR #571 open, not merged at push time). The count is exposed as `ChunkStore::base_counts()`; the print is one line after 49-17 merges. Open truth.
5. **Cache is FIFO, not LRU:** the plan says LRU; the 49-03 `PageCache` (FIFO, byte limit) is reused. Measured cost: in `the_page_cache_stays_in_its_budget` (200 loc pages, 4-page cache) 10,000 lookups made 11,816 reads; about 1,900 are reads of the one dictionary page again after FIFO evicted it. At the default budget (128 pages) the cost is smaller; an LRU cache removes it. Open for a later plan.
6. **Task 3 bound:** the plan's bound (loc index pages + distinct loc pages touched) omits the open GET and dictionary pages, and the map build walks all loc pages; the asserted bound is 1 + loc pages + dict pages.
7. **Tracer:** three cases instead of one plus a map-0 variant, because the default-profile case with the map passes on develop (see Finding). The big-profile bound is 3 MiB + 1 MiB, not 1 MiB (its changed chunks can be the whole 3 MiB file).
8. **[Rule 2] Stale text:** `docs/user/README.md` said `--dedup-from` finds only small objects; the doc of `ChunkStore::open_lean` said the same. Both fixed in da288ffe (docs file outside `files_modified`; not in PR #571).
9. Crash run with rounds=50 (exec rules), plan said 10. Branch `feature/49-16-base-lookup` as planned. STATE.md, ROADMAP.md, REQUIREMENTS.md not touched; this SUMMARY is not committed.

## Threat model

- T-49-36: advisory; the pack table read decides the hit; tests for a gone base (before and after the open) and a gone pack.
- T-49-37: page cache with a byte budget (`base_page_cache_bytes`), test with 4 pages; GET counts measured and printed in tests.

## Issues filed

None. No flake seen.

## Known Stubs

None.

## Self-Check: PASSED

- `pub struct BaseLookup` in crates/storage-engine/src/dedup.rs; `fn a_seed_with_a_base_stores_only_new_chunks` in crates/slicefs-cli/tests/seed_dedup_tests.rs; `fn the_page_cache_stays_in_its_budget` in crates/storage-engine/tests/dedup.rs; `fn a_small_base_costs_one_get` in crates/storage-s3/tests/base_lookup_requests.rs; commits 242ee221, 2838245a, 9d8ee0c4, d1662de7, 0c6d177a, 37d8008d, ff8f12ff, da288ffe are ancestors of origin/feature/49-16-base-lookup.
