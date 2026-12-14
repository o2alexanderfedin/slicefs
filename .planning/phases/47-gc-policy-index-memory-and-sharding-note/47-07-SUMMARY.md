---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 07
subsystem: storage-engine index
tags: [index, memory, bench, ARCH-02, "#227"]
status: complete
requires: ["47-02: index-bench, BASELINE.md, peak_bytes", "47-03: fence tree and PageCache", "47-05: filter parts"]
provides:
  - "tests/index_memory.rs: CI memory test at 20,000 and 200,000 ids against INDEX_RAM_MARGIN"
  - "benchmarks/index-bench/RESULTS.md: old vs new at 20k/200k and 1M/4M ids, small-cache run, put_bench"
  - "docs/design/limits.md: Pack index memory bullet"
  - "index-bench fix: heap and model peak now count the cache after the build"
affects: [47-08]
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - crates/storage-engine/tests/index_memory.rs
    - benchmarks/index-bench/RESULTS.md
  modified:
    - benchmarks/index-bench/src/main.rs
    - docs/design/limits.md
decisions:
  - "index-bench reads the id list by reference and samples peak_bytes after each lookup kind (the old bench missed the cache growth after the build)"
  - "Warm-miss slowdown at 1M/4M ids (2.463, 2.802 > 2.0) goes to the owner and to issue #496; no margin, budget or size changed"
metrics:
  duration: "about 1 h 10 min"
  completed: 2026-12-11
actuals:
  tokens: 4750     # chars/4 of git diff plan_head_before..HEAD (19,006 chars)
  tasks: 2         # Task 3 is a non-blocking owner decision, open
  commits: 3
plan_head_before: 3492bda563ff3c560245d60802dbf039599b4355
plan_head_after: 06aed53b2921aee54ead0deac150140a88789286
---

# Phase 47 Plan 07: index memory test at two sizes, bench before and after Summary

A CI test shows that the structural peak of the engine index is the same at 20,000 and at 200,000 ids (ratio 1.002, margin 1.25; the old code gave 2.203). The bench compared the old and the new index on one machine. RAM is flat when the store is larger than the cache budget. The warm miss is 2.463 and 2.802 times slower at 1M and 4M ids, which is above `INDEX_LOOKUP_MARGIN` (2.0). Issue #496 records it, and the owner has the question on #227.

PR: #497 (head `06aed53b2921aee54ead0deac150140a88789286`), base `develop`. The head contains `origin/develop` (3492bda5). No crash run: no product code changed (a test, the bench and docs only).

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 5555736a | test(47-07): the index RAM is the same at 20,000 and at 200,000 ids |
| 2 (fix) | 875df4a8 | fix(47-07): index-bench sees the bytes of the index after the build |
| 2 | 06aed53b | docs(47-07): index bench before and after, and the index RAM limit |

## Memory test (Task 1)

- `the_index_ram_does_not_grow_with_the_ids`: `peak_bytes` 295,504 at 20,000 ids, 296,128 at 200,000 ids, ratio 1.002, `INDEX_RAM_MARGIN` 1.25. Test time 0.61 s (debug build).
- The peak is the merge transient of the build with an empty cache (the lookups come after the adds; the 32 KiB cache plus the map is less than that transient). It does not include a full cache on top of the transient.
- Red (old code, BASELINE.md): model ratio 2.203 (336,768 vs 741,952 bytes), heap ratio 2.173.
- The temp dir of each size is empty after the index is dropped.

## Bench (Task 2), old `14847162` vs new `875df4a8`

Machine: Intel Xeon W-3245, 32 logical cores, 192 GiB, macOS 26.2; load average 7.8 to 10.5.

| Size | Heap peak old / new | Model ratio old / new | warm hit ns ratio | warm miss ns ratio | `--compare` exit |
|------|------|------|------|------|------|
| 20k/200k, cache 32 KiB (3 runs) | 345,583 / 304,635 and 751,003 / 305,487 | 2.203 / 1.002 | 20k: 0.84-1.11; 200k: 3.16-3.61 | 20k: 0.85-1.60; 200k: 22.2-24.1 | 2, 2, 2 |
| 1M/4M, cache 16 MiB | 4,859,799 / 3,318,158 and 10,159,075 / 7,597,650 | 2.033 / 2.151 | 1.207, 1.303 | 2.463, 2.802 | 2 |
| 1M/4M, cache 1 MiB (new only) | 3,164,444 and 3,170,508 | - / 1.000 (heap 1.002) | - | - | 0 (no compare) |

- 200k with 32 KiB: the store is over the budget; "warm" lookups read 3.435 / 1.834 pages, so they are not warm (D-25 gate does not apply).
- 1M/4M with 16 MiB: the store is under the budget; the cache fills (1.43 B/id growth vs 1.77 old) until 16 MiB. Exit 2 also for the model ratio 2.151 > 1.25.
- Warm miss at 1M/4M: reads ratio about 1, so CPU cost. Cause from the code, not measured: per run, cache mutex + BTreeMap get + LRU order update + Arc clone. Issue #496.
- Cold ratios (reported, not gated): hit 5.1 to 6.6, miss 30 to 49.
- put_bench MiB/s, 3 runs each, old / new: 1 thread 283.4, 284.5, 281.9 / 282.9, 279.4, 276.6; 4 threads 472.2, 455.6, 481.8 / 477.6, 466.5, 465.2; 8 threads 350.9, 480.5, 463.8 / 442.8, 474.3, 470.5. No clear change.

## af:plain

| file | change | af:plain | same-facts |
|------|--------|----------|------------|
| docs/design/limits.md | changed | yes | ok |

These texts also went through af:plain: the four analysis paragraphs of RESULTS.md (the rest of RESULTS.md is tables and short STE text written directly), the PR body, the #227 comment and the body of #496.

## Owner question (Task 3)

- #227 comment: https://github.com/o2alexanderfedin/slicefs/issues/227#issuecomment-7628386398
- Answer: open; defaults in force (`INDEX_RAM_MARGIN` 1.25, `INDEX_LOOKUP_MARGIN` 2.0).

## Verification

- `cargo test -p storage-engine --test index_memory`: 1 passed.
- `cargo test -p storage-engine`: 226 passed, 0 failed.
- `cargo test -p index-bench`: 2 passed.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `cargo clippy -p storage-engine -p index-bench --all-targets --features storage-engine/index-internals`: no warning.
- `scripts/safety/clippy.sh`: CLIPPY ok, UNSAFE ok.
- `docs-check.py pages docs/design/limits.md`: ok; `same-facts` draft vs final: ok.

## Deviations from Plan

1. **[Rule 1 - Bug] index-bench did not count the cache.** The id list was moved into the build loop and freed after it, so the live heap fell far below the base and the cache growth of the lookups was not seen; the model peak was read after the cold kinds, when the cache is empty. The first issue-size run reported `ratio heap=1.002 model=1.000`, which was false (real held bytes 7,386,144 at 4M ids). Fix in commit 875df4a8; the same patch was applied, uncommitted, to the old worktree. Old byte counts did not change. All RESULTS numbers come from the fixed runs.
2. **Extra run:** 1M/4M ids with a 1 MiB cache (new code only), to show flat RAM above the budget.
3. **Test-size pair run 3 times** (load noise); the new runs used `--json` and `--compare` in one command instead of a second run.
4. **put_bench ran on the macOS host**, not in Docker (no FUSE involved), old and new the same way.
5. **Branch check of the executor template:** the plan names `feature/47-07-index-memory-test`; only the "not develop/main" check was applied.
6. **State files** were not changed; this SUMMARY is in the main checkout and not committed.

## Issues filed

- #496: Engine index: a warm miss is 2.5 to 2.8 times slower than before the redesign (label performance). No flake was seen.

## Known Stubs

None.

## Threat Flags

None.

## Self-Check: PASSED

- Commits 5555736a, 875df4a8 and 06aed53b are on `feature/47-07-index-memory-test`.
- `crates/storage-engine/tests/index_memory.rs` and `benchmarks/index-bench/RESULTS.md` exist.
