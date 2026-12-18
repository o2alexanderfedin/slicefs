---
phase: 62-chunk-index-layout-measurement
plan: 04
subsystem: benchmarks
tags: [index-bench, chunk-index, store-model, s3-emulator, get-count, merge-cost, measurement]

requires:
  - phase: 62-01
    provides: mapped reader (RunLayout, Source), layouts mode, table.py
  - phase: 62-02
    provides: shards mode, full merge of shard 0
  - phase: 62-03
    provides: Linux runner (not used here)
provides:
  - "index-bench layouts --store none|mem|dir|s3 --batch LIST --latency-ms LIST: the runs and shards as snapshot objects of a store, with exact counts"
  - "JSON list `store`: publish, lookup batches (all ids and shard 0 before and after its merge), one merge through the store"
  - "feature `s3` and layouts.sh emulator OUT: confirmation run on a versitygw container of its own name"
  - "IDX-03 table in tables.md"
affects: [62-05, 62-06, 57]

actuals:
  tokens: 14100
  tasks: 3
  commits: 3

plan_head_before: 3637952d364041d738b5723e7cd10d1bdd70a4ef
plan_head_after: c3b29611a8687841a6690512b9ce0e79fcddc128

tech-stack:
  added: []
  patterns: [counting layer that is not a SharedPacks (one call = one S3 request), page source with one slot per page kind so sorted ids give one GET per distinct page, cold batch (slots cleared), model time = local ms + requests x L (serial)]

key-files:
  created:
    - benchmarks/index-bench/src/store.rs
  modified:
    - benchmarks/index-bench/src/layouts.rs
    - benchmarks/index-bench/src/main.rs
    - benchmarks/index-bench/src/mapped.rs
    - benchmarks/index-bench/src/sharded.rs
    - benchmarks/index-bench/tests/layouts.rs
    - benchmarks/index-bench/table.py
    - benchmarks/index-bench/layouts.sh
    - benchmarks/index-bench/Cargo.toml
    - Cargo.lock

key-decisions:
  - "IDX-03 is not marked complete: this plan is the bench part only; the runs at 10M and 100M (62-05) and the doc section (62-06) come later, as for IDX-01 and IDX-02"
  - "The shard 0 batch size is the count found (recorded in `size`), as the plan says"
  - "Removal requests are counted as ceil(names / 1000) calls (the page of the S3 backend of the bench); one call for the 3 to 20 inputs of a merge"

requirements-completed: []

duration: 11 min of agent time after the read of the plan (the macOS host was busy, load about 40)
completed: 2026-12-18
status: complete
---

# Phase 62 Plan 04: The runs and shards as objects of a store (IDX-03, bench part) Summary

**`index-bench layouts --store mem|dir|s3` puts the run files of each shard count as snapshot objects and gives the exact GETs, bytes and requests of cold lookup batches and of one merge, with a modelled time (local ms + requests x added latency, serial). The counts of `dir` and of a versitygw container are the same.**

## Accomplishments

- `store.rs`: `Store` wraps a `SharedPacks` backend and counts: GETs and bytes, put requests and bytes, removal requests. It does not implement `SharedPacks`, so a whole-object copy is one GET (the S3 form) also on `mem` and `dir`, where the default `snap_copy` reads ranges.
- Put requests follow crates/storage-s3/src/shared.rs: 1 for an object of at most 16 MiB, else create + parts + complete. The code also follows `part_size` (parts double after 1,000 parts), so it is exact above 16 GiB where `2 + ceil(len / 16 MiB)` is not. No object in these runs is that large.
- Publish: after the build and the IDX-02 lookups, each run file of each shard is one object. Key: tag byte 1 and BLAKE3 of `<pid>/<S>/<shard>/<file name>` (the conformance tests use tag byte 1; `check_key` is for text value keys, not for `PackKey`).
- Lookup batch: B ids sorted by id, all hits (`k * N / B`) or all misses (`N + 1e9 + k`); for each shard the map in RAM first, then the runs newest first, each only for the ids no newer run had. `StoreSource` keeps the last page of each kind (block, filter part, each fence level); the ids are sorted, so this is one GET per distinct page. All slots are cleared at the start of each batch (cold). Page hashes are checked as the engine does. Every answer is checked; a short read or a wrong answer exits 1. Duplicate ids (B above N) are accepted.
- Shard 0 batches (first batch size, ids of shard 0 only) are read before and after the merge; after it shard 0 has one run, the new object.
- Merge through the store: each input object is got whole into a sink (1 GET each), `index::merged` merges the local copies (the same bytes), the output is put as one new object, the inputs are removed with one call. JSON `merge_input` says how the bytes are read.
- `layouts.sh emulator OUT`: builds with `--features s3`, reads the image pin from scripts/storage-s3/emulator.sh, makes `slicefs-index-bench-s3-<pid>` on 127.0.0.1 with the test keys, waits (60 tries of 0.5 s), runs `dir` then `s3`, removes the container by exact name in an EXIT trap.
- `--store s3` accepts only an endpoint that starts with `http://127.0.0.1:` and takes keys from `INDEX_BENCH_S3_*`; no AWS login chain. Without the feature it exits 1.
- `table.py` writes `### IDX-03`: a publish table, a batch table (scope `all`, `shard 0 before merge`, `shard 0 after merge`; GETs, GET bytes, local ms, model ms at each latency) and a merge table (GETs, bytes in, put requests, bytes out, removal requests, local ms, model ms).
- 10 layouts tests and 2 smoke tests pass; clippy with `-D warnings -D clippy::allow_attributes_without_reason` passes with and without the feature `s3`. `layouts.sh smoke` writes IDX-01, IDX-02 and IDX-03.

## JSON keys of one entry of `store` (read by plans 62-05 and 62-06)

| Key | Meaning |
|---|---|
| `shards` | S |
| `backend` | `mem`, `dir` or `s3` |
| `model` | `serial`: the requests are counted one after the other, so model ms is an upper bound |
| `publish` | `objects`, `bytes`, `requests` (put requests) |
| `batches` | list of {`size`, `kind` (hit or miss), `gets`, `get_bytes`, `local_ms`, `model_ms` {"<L>": local_ms + gets x L}}; the keys of `model_ms` are the texts of `--latency-ms` |
| `shard0_batches` | {`before`, `after`}: lists as in `batches`, for ids of shard 0 only; `size` is the count found |
| `merge` | `gets`, `get_bytes`, `puts` (requests), `put_bytes`, `deletes` (requests), `local_ms` (get + merge + put + remove), `model_ms` (requests = gets + puts + deletes), `inputs` {`objects`, `bytes`} |
| `merge_input` | text: whole objects into a sink; the merge reads the local copies |

The top-level `args` also has `store`, `batch` and `latency_ms`.

## Emulator check (ids 20000, in-ram 1024, shards 1,4, batch 1000 and 100000; macOS host, versitygw by the pin of emulator.sh)

`layouts.sh emulator` exited 0. The python check printed `ok`: publish, batch GETs and bytes, and the merge counts of `dir` and `s3` are equal. No `slicefs-index-bench-s3-*` container was left; `slicefs-lab-versitygw` and `lpm-concx-*` were not touched.

| S | batch (kind) | GETs | GET bytes | local ms dir | local ms s3 |
|---|---|---|---|---|---|
| 1 | 1000 hit | 307 | 1074640 | 27.31 | 781.50 |
| 1 | 1000 miss | 16 | 62416 | 10.20 | 47.73 |
| 1 | 100000 hit | 318 | 1112832 | 1631.12 | 2464.09 |
| 1 | 100000 miss | 223 | 782992 | 935.91 | 1481.44 |
| 1 | shard 0 before, 1000 hit / miss | 265 / 16 | 927568 / 62416 | 26.62 / 9.83 | 565.82 / 43.37 |
| 1 | shard 0 after, 1000 hit / miss | 303 / 19 | 1058256 / 72208 | 22.07 / 4.10 | 641.85 / 41.38 |
| 4 | 1000 hit | 316 | 1112128 | 20.97 | 690.52 |
| 4 | 1000 miss | 39 | 145392 | 11.09 | 94.68 |
| 4 | 100000 hit | 328 | 1153792 | 1382.92 | 2180.25 |
| 4 | 100000 miss | 272 | 954368 | 944.15 | 1610.40 |
| 4 | shard 0 before, 1000 hit / miss | 68 / 18 | 238592 / 64992 | 16.13 / 9.20 | 163.33 / 49.67 |
| 4 | shard 0 after, 1000 hit / miss | 78 / 25 | 272064 / 88048 | 11.19 / 4.31 | 184.54 / 54.89 |

| S | publish objects / bytes / requests | merge GETs / bytes in | put requests / bytes out | removal requests | local ms dir | local ms s3 |
|---|---|---|---|---|---|---|
| 1 | 3 / 1112832 / 3 | 3 / 1112832 | 1 / 1096448 | 1 | 9.61 | 35.91 |
| 4 | 12 / 1170176 / 12 | 3 / 292544 | 1 / 276160 | 1 | 3.37 | 16.89 |

As measured: counts are exact and equal on `mem`, `dir` and `s3`; the times differ (the s3 times are real HTTP to a local container on a busy host). At this size a shard 0 hit batch needs more GETs after the merge than before it (265 to 303 at S = 1, 68 to 78 at S = 4), and a miss batch of 1000 also needs more (16 to 19, 18 to 25), though the merge leaves one run. These are small-case facts, not results of the phase; the result runs come in plan 62-05. Ties between runs of equal size are ordered by the pairing of `pair_files` (as in the mapped layouts of plan 62-01); the counts are the same on all backends.

## Deviations from Plan

**1. [Process] `src/mapped.rs`, `src/main.rs` and `tests/layouts.rs` changed in Task 1, and `src/layouts.rs` gave `pair_files`.** `Source` now gives its bytes by a generic associated type (a store page is an `Rc<[u8]>`, a map page is a slice), `RunLayout` has `slots` and `slot`, and `main.rs` has `mod store;`. These are bench-only changes needed by the plan; `mapped.rs` and `main.rs` are not in `files_modified`.

**2. [Behavior] `--batch` default is `1000,100000` from Task 3, not from Task 2.** The plan names this default in Task 2. The Task 2 commit had the default `1000`. It was corrected in the Task 3 commit, before the emulator check. The tests and the smoke case give `--batch` explicitly.

**3. [Process] The batch entries of Task 1 held miss batches only; Task 2 added hit batches.** As the plan orders it.

No product code changed: nothing under `crates/` or `vendor/` (guard prints present). `Cargo.lock` has one new edge (`storage-s3` in `index-bench`) and no new package.

## Issues Encountered

A first start of the emulator check failed at once with the usage line (an empty `OUT` after a failed `sed -i` on macOS; no container was made). It was started again with the right path. No auth gates. No timeouts.

## Known Stubs

None.

## Threat Flags

None. T-62-10 to T-62-12 are mitigated as planned: only the test keys of the environment and an endpoint on `http://127.0.0.1:`; one container named `slicefs-index-bench-s3-<pid>`, removed by exact name, image by digest, port on 127.0.0.1 only; the JSON says `serial` and how merge input is read, and `dir` and `s3` counts were compared.

## Self-Check: PASSED

`benchmarks/index-bench/src/store.rs` found; commits 55718706, 2f340328 and c3b29611 found; no `slicefs-index-bench-s3-` container left.
