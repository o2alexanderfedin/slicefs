---
phase: 62-chunk-index-layout-measurement
plan: 02
subsystem: benchmarks
tags: [index-bench, chunk-index, shards, merge-size, layouts, measurement]

requires:
  - phase: 62-01
    provides: layouts mode, mapped reader, scratch with exact counters, table.py
provides:
  - "index-bench layouts --shards S,S: option 1 of #110 (shards by id range), product merge rule in each shard"
  - "JSON list `shards` with runs per shard, runs checked per lookup, bytes written, largest file, lookup ns, full merge of shard 0"
  - "IDX-02 table in tables.md"
affects: [62-03, 62-04, 62-05, 62-06, 57]

actuals:
  tokens: 7500
  tasks: 2
  commits: 2

plan_head_before: f3bff1ef54346f53dc372b2afd53ffe887ecf935
plan_head_after: 323fc9374fa5d1c65f31c5aa425e74100024c66c

tech-stack:
  added: []
  patterns: [one build for S = 1 shared by IDX-01 and IDX-02, shard folders shard-<k> with one scratch each and one shared page cache, merge size measured as exact counter deltas]

key-files:
  created:
    - benchmarks/index-bench/src/sharded.rs
  modified:
    - benchmarks/index-bench/src/layouts.rs
    - benchmarks/index-bench/src/main.rs
    - benchmarks/index-bench/tests/layouts.rs
    - benchmarks/index-bench/table.py
    - benchmarks/index-bench/layouts.sh

key-decisions:
  - "IDX-02 is not marked complete: this plan is the bench part only; the runs at 10M and 100M (62-05) and the doc section (62-06) come later, as for IDX-01 in plan 01"
  - "Per-shard JSON: ns is a list with one value for each measured pass, so table.py gives median [min-max]"
  - "heap_peak and the cgroup facts of the JSON stay at the point after the IDX-01 passes; the shard work comes after them"

requirements-completed: []

duration: 30min
completed: 2026-12-18
status: complete
---

# Phase 62 Plan 02: Option 1 (shards by id range) in the layouts mode Summary

**`index-bench layouts --shards 1,4,16,64,256` builds S shards with one map of in_ram / S entries each and the product merge rule, and gives per S the runs per shard, the runs a lookup checks, all bytes written, and the exact bytes of one full merge of shard 0.**

## Accomplishments

- `sharded.rs`: S shards, each with its own map, runs and scratch folder `shard-<k>`; one shared `PageCache`. The shard of an id is `(prefix * S) >> 64` over id bytes 1..9, the bytes of the filter part. A shard flushes when its map has `in_ram / S` entries and puts its runs together with `index::settle`.
- S = 1 is the same code path (one shard, the full in_ram). The S = 1 index is built once and serves the IDX-01 passes and the S = 1 entry; the IDX-01 `Mapped` layouts are dropped before the full merge removes their files. Other S are built, measured and dropped one at a time (disk holds one index).
- `--shards LIST` (default `1`), `--layouts none`. A shard count with `in_ram / S` below 64 exits 1.
- Each entry of the JSON list `shards` has the keys listed below. Lookup ns come from the current layout through the shards; runs checked come from a mapped reader on the files of each shard, paired per shard.
- `full_merge`: `index::merged` on all runs of shard 0, then the old runs drop (their files go). Checks: entries in equal entries out, one file left, the file length equals the length of the copied run layout for its entries, every lookup id of shard 0 answers right through the mapped reader on the new file. Any failure exits 1 and removes the work folder.
- `table.py` writes `### IDX-02`, one row for each (os, ids, S). `layouts.sh smoke` has a second case `--layouts none --shards 1,4`.
- 8 tests in `tests/layouts.rs` pass (3 new for shards), the smoke tests pass, clippy with `-D warnings -D clippy::allow_attributes_without_reason` passes. No unsafe code was added.

## JSON keys of one entry of `shards` (read by plans 62-04 and 62-05)

| Key | Meaning |
|---|---|
| `shards` | S |
| `shard_in_ram` | entries of the map of each shard (in_ram / S) |
| `build_ms` | build time |
| `bytes_written` | exact bytes of all flushes and merges, all shards |
| `largest_file` | largest length any file reached during the build (before the full merge) |
| `runs`, `flushes` | {min, max, mean} over the shards, after the build |
| `files`, `file_bytes`, `side_bytes`, `heap_after` | after the build |
| `lookup.hit`, `lookup.miss` | {`runs_checked`: exact mean runs checked per lookup, `ns`: list, one value per measured pass} |
| `full_merge` | `shard` (0), `runs_in`, `entries`, `bytes_read`, `bytes_written` (counter deltas of the scratch of shard 0), `out_bytes`, `ms`, `before` and `after` {`hit`, `miss`}: mean runs checked for the lookup ids of shard 0 (null if none) |

`bytes_read` counts what the merge reads through the scratch (the blocks); filter parts and fence pages are not read by a merge.

## Smoke case facts (ids 20000, in_ram 1024, cache 16384, lookups 2000; macOS host, release)

Flushes per shard (ids / in_ram): 19 for S = 1 (19 flushes of 1024, 544 entries stay in the map) and 19 for each shard of S = 4 (19 flushes of 256, 4864 entries per shard in runs).

| | S = 1 | S = 4 |
|---|---|---|
| runs per shard (min, max) | 3, 3 | 3, 3 |
| flushes per shard (min, max) | 19, 19 | 19, 19 |
| runs checked per hit / per miss | 2.715 / 3.000 | 2.715 / 3.000 |
| bytes written by the build | 5090560 | 5885184 |
| largest file | 929792 | 234496 |
| full merge of shard 0: runs in, entries | 3, 19456 | 3, 4864 |
| full merge bytes read / written / out_bytes | 1055488 / 1096448 / 1096448 | 263872 / 276160 / 276160 |
| runs checked per hit before to after (shard 0 ids) | 2.7145 to 0.973 | 2.752 to 0.977 |
| runs checked per miss before to after | 3 to 1 | 3 to 1 |

As measured: with one map of in_ram / S entries per shard, each shard gets as many flushes as the unsharded index (19 and 19), and the runs per shard do not fall with S (3 and 3). The bytes written by the build rise with S in this case (5090560 to 5885184). A shard kept at one run gives a miss that checks 1 run.

A larger check (not a result run; ids 2000000, in_ram 16384, cache 16 MiB, lookups 20000, 1 pass, host, release; 80 s for the three shard counts together): runs per shard min-max 5-5 (S = 16), 4-6 (S = 64), 4-6 (S = 256); flushes per shard 121-122, 120-123, 117-126. Runs checked per miss 5.000, 4.950, 5.101. Full merge of shard 0 (bytes written): 7006720 (S = 16), 1755776 (S = 64), 455104 (S = 256). With 1306 files open at S = 256 there was no "too many open files" error (`ulimit -n` 1048576 on the host). Linux runs in Docker need the same limit checked by plan 62-05.

## Deviations from Plan

**1. [Process] `src/main.rs` changed.** It needs `mod sharded;` and is not in `files_modified` of the plan.

**2. [Behavior] `load` "after" is read after the shard work, not after the IDX-01 passes.** `heap_peak` and the cgroup facts stay at the point after the IDX-01 passes, as in plan 01. The default `--shards 1` means every run of the mode now ends with a full merge of the whole S = 1 index; at 100M this adds one merge of about the size of the index.

No product code changed: nothing under `crates/` or `vendor/` (guard prints present).

## Issues Encountered

None. No auth gates. No timeouts.

## Known Stubs

None.

## Threat Flags

None. The maps of a shard are dropped before its merge (T-62-05); the merge output length is checked against the copied layout; answers are checked after the merge. Run counts and bytes are exact and deterministic; `table.py` marks differences between runs with "differs" (T-62-06).

## Self-Check: PASSED

`sharded.rs` found; commits a4204250 and 323fc937 found.
