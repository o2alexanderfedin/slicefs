---
phase: 66-lru-snapshot-page-cache-573
plan: 01
subsystem: storage-engine (snap_file)
tags: [cache, lru, snapshot, dedup, s3-gets]
status: complete
requires:
  - "49-03 SnapFile PageCache (FIFO, byte limit)"
  - "49-16 BaseLookup and the_page_cache_stays_in_its_budget"
provides:
  - "LRU PageCache of SnapFile (slab use-order list, O(1) hit)"
  - "the_dictionary_page_stays_in_the_cache: per-offset read count of the 49-16 base"
affects:
  - "SnapshotReader::with_cache users: SnapFile::open/open_with, store_index readers, BaseLookup"
tech-stack:
  added: []
  patterns: ["use-order list in a slab (copied from index::Pages, #496)"]
key-files:
  created:
    - .planning/phases/66-lru-snapshot-page-cache-573/66-01-PLAN.md
  modified:
    - crates/storage-engine/src/snap_file.rs
    - crates/storage-engine/tests/dedup.rs
    - docs/design/storage-many-writers.md
    - docs/design/tar-view.md
    - docs/user/limits.md
decisions:
  - "66-01: the LRU list of SnapFile's PageCache is its own slab in snap_file.rs, not shared with index::PageCache (other key and page types; the #496 hot path stays as it is)"
  - "66-01: a second put of a kept offset replaces the page and makes it recent; its bytes count once"
metrics:
  duration: "about 1 h"
  completed: 2026-12-23
actuals:
  tokens: 5005    # chars/4 of git diff df680d41..9521fca1 -- crates docs
  tasks: 2
  commits: 5
plan_head_before: df680d418b810d72f3fac393e33ada1527ccb989
plan_head_after: 9521fca157b854b528820a3994647f3a1fe3552e
---

# Phase 66 Plan 01: LRU snapshot page cache Summary

The `PageCache` of `SnapFile` now drops the page used least recently (slab use-order list, O(1) hit), so the dictionary page of a `--dedup-from` base stays in a 4-page cache: 10,493 instead of 11,816 backend reads in the 49-16 case, and one read of the dictionary page instead of 2,464 when every lookup uses it.

## Read counts (base of plan 49-16: 200 location pages of 4 KiB, 1 dictionary page, cache 4 pages, 10,000 lookups, same xorshift seed)

| Case | FIFO (before) | LRU (after) |
|------|---------------|-------------|
| `the_page_cache_stays_in_its_budget` (BaseLookup, 4,888 found, open read included) | 11,816 reads | 10,493 reads |
| Mixed lookups, reads after the open | 11,815 | 10,492 |
| Mixed lookups, reads of the dictionary page | 1,966 (1,965 again) | 639 (638 again) |
| Mixed: re-reads of the dictionary page after fewer than 3 lookups that did not use it | 1,327 | 0 |
| Found-only lookups (`n % count`), reads | 12,320 | 9,858 |
| Found-only lookups, reads of the dictionary page | 2,464 | 1 |

The 638 re-reads left in the mixed case are correct LRU: about half of the lookups find nothing and read only a location page, so a run of such lookups pushes the dictionary page out. The test asserts the LRU rule for that: a re-read comes only after at least 3 lookups in a row that did not use it (0 violations on LRU, 1,327 on FIFO), and the re-reads are below the FIFO 1,965 (`FIFO_DICT_AGAIN`). It does not pin the page.

## Tasks

| Task | Name | Commit | Files |
|------|------|--------|-------|
| plan | 66-01-PLAN.md | 721a7677 | .planning/phases/66-lru-snapshot-page-cache-573/66-01-PLAN.md |
| 1+2 RED | unit tests + read-count test, failing on FIFO | 1573c973 | crates/storage-engine/src/snap_file.rs, crates/storage-engine/tests/dedup.rs |
| 1 GREEN | LRU PageCache, design docs | 752172aa | crates/storage-engine/src/snap_file.rs, docs/design/*.md |
| 2 | assert fewer dictionary re-reads than FIFO; user limit of #573 removed | 9521fca1 | crates/storage-engine/tests/dedup.rs, docs/user/limits.md |

- **SNAPC-01:** `get` with the right hash moves the slot to the tail; `put` removes a kept entry of the same offset, evicts from the head until the page fits, inserts at the tail. A page longer than `max` is not kept. A hash mismatch is a miss and keeps the use order. Memory: `max` bytes of pages plus one slot, one map entry and at most one free index per kept page (room is made before the insert).
- **SNAPC-02:** `the_dictionary_page_stays_in_the_cache` reads the 49-16 base through a closure that records each offset. It finds the dictionary page offset from a found lookup on a reader without cache (2 reads: location page, dictionary page), then asserts 1 read of it in 10,000 found lookups, no too-early re-read in the mixed lookups, and fewer re-reads than the FIFO 1,965. `the_page_cache_stays_in_its_budget` now also asserts reads below the FIFO count 11,816 (`FIFO_READS`).

## TDD evidence

RED on FIFO (commit 1573c973): `a_hit_keeps_a_page` and `a_second_put_of_a_page_counts_once` failed; `the_dictionary_page_stays_in_the_cache` failed ("found lookups read the dictionary page one time", 2,464); `the_page_cache_stays_in_its_budget` failed (11,816 not below 11,816). GREEN after 752172aa: all pass.

## Verification

- `cargo test -p storage-engine`: 502 passed, 0 failed, 2 ignored (40 test binaries + unit tests), doc tests 3 passed. One command passed the 600 s limit (one binary runs about 325 s), so it ran as two commands: the first (stopped by `timeout` while `seal` ran) gave 340 passed in 28 binaries, the second ran the 13 binaries from `seal` on: 162 passed.
- `cargo test -p slicefs --lib`: 710 passed, 0 failed.
- clippy, pinned 1.100.0 (`scripts/safety/toolchains.sh`), `-p storage-engine -p slicefs --all-targets -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- After 9521fca1 (one more assert in the test): the two dedup tests and pinned clippy on storage-engine (all targets) passed again.
- `scripts/time-inventory.sh --gate`: exit 0 (unclassified=0, fixed-wait=0, busy-wait=0). The new test uses only the watchdog; no waits.
- No `unsafe` added, so the unsafe count is unchanged (not run).

## Deviations from Plan

1. **[Rule 2 - stale docs] Docs said the cache is FIFO.** `docs/design/tar-view.md` listed it as a limit (bullet removed); `docs/design/storage-many-writers.md` now says LRU (commit 752172aa); `docs/user/limits.md` listed #573 as a known limit (bullet removed, commit 9521fca1). These short edits were written by hand in plain style, not through the `af:plain` skill.
4. **Behavior change of a second put:** a put of a kept offset (two threads that missed the same page) now replaces the page and makes it recent; before, the first page stayed. Both pages passed the same hash check.
5. **ROADMAP:** the Plans column of v2.9 in the Progress table went from 4 to 6 (63: 1, 64: 3, 65: 1, 66: 1).
2. **Refactor in tests/dedup.rs:** the base build and the xorshift of `the_page_cache_stays_in_its_budget` moved into `page_base` and `lookups`, so the new test reads the same base with the same seed. Same numbers (11,816 on FIFO before the change).
3. **Full test run split in two commands** because of the 600 s limit per command (see Verification).

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/storage-engine/src/snap_file.rs, crates/storage-engine/tests/dedup.rs, 66-01-PLAN.md
- FOUND commits: 721a7677, 1573c973, 752172aa, 9521fca1
