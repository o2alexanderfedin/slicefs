---
phase: 62-chunk-index-layout-measurement
plan: 01
subsystem: benchmarks
tags: [index-bench, chunk-index, mmap, mincore, layouts, measurement]

requires:
  - phase: 47-engine-index
    provides: engine index with filter parts, fence pages and page cache (#227)
provides:
  - "index-bench layouts mode: current, mapped (option 2 of #110) and mapped-checked on the same run files"
  - "layouts.sh smoke|table and table.py (IDX-01 table)"
  - "Linux pressure counters and cgroup facts in the JSON (read by plans 62-03 and 62-05)"
  - "host feasibility runs at 10M and 100M ids"
affects: [62-02, 62-03, 62-04, 62-05, 62-06, 57]

actuals:
  tokens: 12700
  tasks: 3
  commits: 4

plan_head_before: 3815f899bb1bc23e6ad0bb313530efffe2e74790
plan_head_after: 5279c79817d0ac1d9fb309cbf752316bd8c292cc

tech-stack:
  added: [libc (bench dependency, workspace), blake3 (bench dependency, workspace)]
  patterns: [named-file scratch with exact counters, private copy of the run layout checked against file lengths, interleaved passes with reversed order in even rounds]

key-files:
  created:
    - benchmarks/index-bench/src/layouts.rs
    - benchmarks/index-bench/src/mapped.rs
    - benchmarks/index-bench/tests/layouts.rs
    - benchmarks/index-bench/layouts.sh
    - benchmarks/index-bench/table.py
    - .planning/phases/62-chunk-index-layout-measurement/runs/host-10m-feasibility.json
    - .planning/phases/62-chunk-index-layout-measurement/runs/host-100m-feasibility.json
  modified:
    - benchmarks/index-bench/src/main.rs
    - benchmarks/index-bench/Cargo.toml
    - Cargo.lock
    - docs/design/unsafe-review.md

key-decisions:
  - "Pass order is 0-based: order 0 is the first layout of a round"
  - "A layout that fills the page cache (current) gets its heap from the live heap after its last pass; mapped layouts get the heap after the build plus their own table heap, because the cache is empty then"
  - "Resident bytes: the boundary page between data and side regions counts with the side region"
  - "IDX-01 is not marked complete: this plan is the bench part only; memory-pressure runs and the doc section come in plans 62-03, 62-05 and 62-06"

patterns-established:
  - "die(): every failure in the layouts mode removes the work folder before exit 1"

requirements-completed: []

duration: 16min
completed: 2026-12-18
status: complete
---

# Phase 62 Plan 01: Layouts mode of index-bench Summary

**`index-bench layouts` measures the current layout, option 2 (mapped) and mapped-checked on the same run files with ids made one at a time; a 100M-id host run finished in 402 s with 2.2 MB heap after the build.**

## Accomplishments

- `layouts` mode: builds the index with `index::settle` and `index::find` (the steps of `Index::add`), product defaults from `Tuning::default()`, a named-file scratch `Files` with exact write and read counters. Every answer of every layout is checked; a wrong answer exits 1 and removes the work folder.
- `mapped.rs`: private copy of the run layout (commit 696e79cc), page decode independent of the byte source (`Source` trait), read-only `mmap` with `MADV_RANDOM`, `mincore` for resident bytes. Every run checks the file lengths against the copy.
- `mapped-checked` adds the hash checks of `read_page` and `FileRun::block`.
- JSON: commit, machine, load before and after, args, build facts (runs, files, file_bytes, bytes_written, side_bytes, data_bytes, heap_after), per layout heap, mapped and resident bytes, per pass ns, reads, runs checked, major faults and storage read bytes (Linux; null on macOS), cgroup facts, `mem_available`, `heap_peak`, `exe_bytes`.
- `layouts.sh smoke|table` and `table.py` write an IDX-01 table; exact numbers that differ between runs are shown with all values and "differs".
- Smoke test `tests/layouts.rs` (4 tests) and the old smoke tests pass; clippy with `-D warnings -D clippy::allow_attributes_without_reason` and `unsafe-count.sh` pass (`files=37 tokens=174`).

## Feasibility runs (macOS host, release, commit f22f3f2e, layouts current,mapped,mapped-checked, 20000 lookups, 1 pass)

Machine: MacPro7,1, x86_64, 32 cores, 192 GiB RAM.

| Fact | 10M | 100M |
|---|---|---|
| Elapsed wall time (s) | 36 | 402 |
| build.ms | 33273 | 392746 |
| build.bytes_written | 4737605632 | 61937553408 |
| build.file_bytes | 560013312 | 5601660928 |
| build.side_bytes | 17825792 | 178008064 |
| build.data_bytes | 542187520 | 5423652864 |
| build.runs / files | 4 / 4 | 9 / 9 |
| build.heap_after (B) | 498287 | 2161457 |
| load before | 35.38 33.85 39.63 | 33.71 33.73 39.26 |
| load after | 34.13 33.81 39.35 | 29.63 30.64 35.63 |

100M timeout: T100 = max(3600, 15 x 36) = 3600 s (the 15 x elapsed of the 10M run is 540 s, so the floor of 3600 s applied). The run ended in 402 s, exit 0. Work folder was removed; free disk was 429 GiB before and 428 GiB after.

Lookup values at one pass (ns per lookup, hit / miss; busy machine, load about 30):

| Layout | 10M | 100M |
|---|---|---|
| current | 9907 / 1906 | 39648 / 28533 |
| mapped | 1769 / 774 | 2772 / 1292 |
| mapped-checked | 29153 / 16229 | 45201 / 34230 |

Heap per id at 100M: current 0.196 B (page cache full at 16 MiB), mapped 0.022 B; mapped 1.78 B per id (178008064 B side regions). These are one pass on a busy machine and are not the measurement runs of plan 62-05.

## Deviations from Plan

**1. [Process] Extra commit for the feasibility JSON files.** The runs took the code of commit f22f3f2e so that the JSON `commit` names code that exists; the two JSON files were committed after the runs (5279c798). So the plan has 4 task commits, not 3.

**2. [Rule 3 - Blocking] `layouts.sh smoke` uses `cargo run --release` instead of `cargo build` plus `target/release/...`.** This honors a `CARGO_TARGET_DIR` that is not the repo `target` folder.

No product code changed: nothing under `crates/` or `vendor/` (guard prints present).

## Issues Encountered

None. No auth gates. No timeouts.

## Known Stubs

None.

## Threat Flags

None. The only new unsafe surface is `mapped.rs` (read-only map of the bench's own files), which is in the plan's threat model (T-62-02) and has review entry and count line in `docs/design/unsafe-review.md`.

## af:plain

| file | kind | af:plain | same-facts |
|---|---|---|---|
| docs/design/unsafe-review.md | edit | yes | ok |

## Self-Check: PASSED

All 7 created files and the 4 commits (8c2256d7, 1da43eaf, f22f3f2e, 5279c798) were found.
