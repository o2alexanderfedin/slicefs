# index-bench: the engine index before and after the redesign

This page compares the engine index before the redesign of #227 (the old
code) with the index after the redesign (the new code). The new index keeps
the filter parts and the fence pages of its runs in a scratch file and reads
them through a page cache of at most `Tuning::index_cache` bytes. The old
index kept the filter and the fences of each run in RAM.
[BASELINE.md](BASELINE.md) gives the first numbers of the old code.

## Code and machine

- Old code: commit `14847162e646bdd036e51858a07897864c0ae1c7`, the commit
  that BASELINE.md names. It has the bench fix below as a local change,
  which is not in git.
- New code: commit `875df4a804c6d5a9deb9a0922f0f85b85733b13e`. Its index is
  the index of `develop` at `3492bda5` (plans 47-03 and 47-05).
- Machine: Intel Xeon W-3245 at 3.20 GHz, 32 logical cores, 192 GiB RAM,
  macOS 26.2, x86_64. The old runs and the new runs were done on this machine
  one after the other.
- Load: other work ran on the machine at the same time. The 1-minute load
  average was 7.8 to 10.5 (see each run). Thus the ns values change by up
  to 30 % between two runs of the same code. The byte counts and the read
  counts are exact. They do not change with the load.
- Build: `--release`. The scratch files are in the temp folder of the OS.
  The OS page cache was warm.

## A fix of the bench (commit 875df4a8)

The first runs showed that the bench did not count the bytes that the index
takes after the build:

- The bench freed the id list at the end of the build. Then the live heap
  went below the start value, so the bench did not count the cache that the
  lookups fill. Now the build reads the list by reference, and the bench
  frees the list after the report.
- The bench read `Index::peak_bytes` after the cold lookups, when the cache
  is empty. Now it reads the model peak after each kind of lookup and keeps
  the largest value.

The same change was applied to the old code. The byte counts of the old code
did not change (345,583, 751,003, 4,859,799 and 10,159,075 bytes, the same as
in BASELINE.md), because the old index has no cache. All numbers on this page
come from the runs with the fix.

## The margins (owner values)

| Constant | Value | Meaning |
|----------|------:|---------|
| `INDEX_RAM_MARGIN` | 1.25 | The structural peak of the index at 10 times the ids is at most 1.25 times the peak at 1 times. |
| `INDEX_LOOKUP_MARGIN` | 2.0 | A warm lookup of the new index takes at most 2.0 times the ns of the old index. |

Both values are in `crates/storage-engine/src/index.rs`. They are owner values
(D-17). The recommended defaults stay until the owner changes them. The bench
compares the warm ns with `INDEX_LOOKUP_MARGIN` (a check by hand, D-25). It
reports the cold ns, but it does not compare them with a margin.

## Run 1: the sizes of the memory test (before PR #499)

The lookup numbers of this run come from the code before PR #499. Run 4
has the numbers after PR #499.

```bash
cargo run --release -p index-bench -- --sizes 20000,200000 --in-ram 1024 --cache 32768 --json old-test.json
cargo run --release -p index-bench -- --sizes 20000,200000 --in-ram 1024 --cache 32768 --json new-test.json --compare old-test.json
```

The pair (old, then new) ran 3 times. The bytes and the reads were the same
in each run. The table gives the third run (load average 8.46 before the old
run, 7.82 after the new run). A cell has the ns for each lookup and the
scratch reads for each lookup.

| Ids | Code | Heap peak | Heap bytes per id | Model peak | Held at end | `hit_warm` | `miss_warm` | `hit_cold` | `miss_cold` |
|----:|------|----------:|------------------:|-----------:|------------:|-----------:|------------:|-----------:|------------:|
| 20,000 | old | 345,583 | 17.28 | 336,768 | 87,152 | 3,786.5 (0.985) | 274.7 (0.024) | 3,764.8 (0.985) | 277.4 (0.024) |
| 20,000 | new | 304,635 | 15.23 | 295,504 | 65,120 | 4,196.6 (1.026) | 437.0 (0.026) | 22,552.4 (5.479) | 12,857.6 (3.012) |
| 200,000 | old | 751,003 | 3.76 | 741,952 | 384,048 | 4,621.7 (1.020) | 356.3 (0.033) | 4,591.4 (1.020) | 359.6 (0.033) |
| 200,000 | new | 305,487 | 1.53 | 296,128 | 47,920 | 14,668.9 (3.435) | 7,924.4 (1.834) | 27,790.0 (6.624) | 17,057.4 (4.043) |

Ratios between the two sizes (200,000 ids over 20,000 ids):

| Code | Heap ratio | Model ratio |
|------|-----------:|------------:|
| old | 2.173 | 2.203 |
| new | 1.003 | 1.002 |

The new index takes the same RAM at 20,000 and at 200,000 ids.

`--compare`, new over old, warm ns for each run:

| Ids | Kind | Run 1 | Run 2 | Run 3 | Reads ratio |
|----:|------|------:|------:|------:|------------:|
| 20,000 | `hit_warm` | 0.841 | 1.099 | 1.108 | 1.042 |
| 20,000 | `miss_warm` | 0.850 | 1.598 | 1.591 | 1.092 |
| 200,000 | `hit_warm` | 3.612 | 3.161 | 3.174 | 3.367 |
| 200,000 | `miss_warm` | 24.052 | 22.277 | 22.241 | 55.910 |

The old run 1 was slow (5,020.7 ns for `hit_warm` at 20,000 ids, against
3,786.5 ns in run 3), so the ratios of run 1 at 20,000 ids are low.

Exit code of `--compare`: 2 in all 3 runs. The kinds above the margin are
`hit_warm` and `miss_warm` at 200,000 ids. At this size, the store is larger
than the cache budget (32 KiB). The filter parts and the fence pages of the
runs do not stay in the cache. Thus a "warm" lookup reads 3.435 pages (hit)
or 1.834 pages (miss) from scratch. These lookups are not warm, and the
margin does not apply to them (phase decision D-25: the warm margin is for a
store that the budget covers). This is the cost of a fixed RAM budget. At
20,000 ids, the budget covers the store, and the warm ratios are below 2.0.

Cold ratios, new over old, run 3 (reported, not compared with a margin):
`hit_cold` 5.990 at 20,000 ids and 6.053 at 200,000 ids; `miss_cold`
46.344 and 47.436. The old index has no cache, so its cold lookups are the
same as its warm lookups. A new cold lookup reads the filter part of each run,
and for a hit also the fence pages and the block.

## Run 2: the sizes of the issue (before PR #499)

The lookup numbers of this run come from the code before PR #499. Run 4
has the numbers after PR #499.

```bash
cargo run --release -p index-bench -- --sizes 1000000,4000000 --in-ram 32768 --cache 16777216 --json old-issue.json
cargo run --release -p index-bench -- --sizes 1000000,4000000 --in-ram 32768 --cache 16777216 --json new-issue.json --compare old-issue.json
```

Load average: 7.82 before the old run, 8.49 after the new run.

| Ids | Code | Build ms | Heap peak | Heap bytes per id | Model peak | Held at end | `hit_warm` | `miss_warm` | `hit_cold` | `miss_cold` |
|----:|------|---------:|----------:|------------------:|-----------:|------------:|-----------:|------------:|-----------:|------------:|
| 1,000,000 | old | 1,359 | 4,859,799 | 4.86 | 5,152,704 | 3,364,608 | 5,368.9 (1.001) | 603.5 (0.034) | 5,328.6 (1.001) | 589.2 (0.034) |
| 1,000,000 | new | 1,227 | 3,318,158 | 3.32 | 3,433,456 | 1,645,376 | 6,481.6 (0.999) | 1,486.3 (0.030) | 27,262.4 (6.209) | 18,002.4 (4.090) |
| 4,000,000 | old | 7,660 | 10,159,075 | 2.54 | 10,475,648 | 7,280,576 | 5,888.6 (1.026) | 763.0 (0.041) | 5,772.3 (1.026) | 763.0 (0.041) |
| 4,000,000 | new | 6,676 | 7,597,650 | 1.90 | 7,386,144 | 242,720 | 7,672.3 (1.023) | 2,137.7 (0.038) | 36,466.3 (8.071) | 23,223.2 (5.132) |

| Code | Heap ratio | Model ratio |
|------|-----------:|------------:|
| old | 2.090 | 2.033 |
| new | 2.290 | 2.151 |

`--compare`, new over old:

| Ids | Kind | ns ratio | Reads ratio |
|----:|------|---------:|------------:|
| 1,000,000 | `hit_warm` | 1.207 | 0.998 |
| 1,000,000 | `miss_warm` | 2.463 | 0.897 |
| 1,000,000 | `hit_cold` | 5.116 | 6.203 |
| 1,000,000 | `miss_cold` | 30.552 | 122.060 |
| 4,000,000 | `hit_warm` | 1.303 | 0.998 |
| 4,000,000 | `miss_warm` | 2.802 | 0.939 |
| 4,000,000 | `hit_cold` | 6.317 | 7.870 |
| 4,000,000 | `miss_cold` | 30.437 | 125.118 |

Exit code of `--compare`: 2, for three causes:

1. `miss_warm` at 1,000,000 ids: 2.463, more than `INDEX_LOOKUP_MARGIN` (2.0).
2. `miss_warm` at 4,000,000 ids: 2.802, more than `INDEX_LOOKUP_MARGIN`
   (2.0). In the runs before the bench fix (the same lookup code), the ratios
   were 2.588 and 3.120.
3. The model ratio of the new code, 2.151, is more than `INDEX_RAM_MARGIN`
   (1.25).

About cause 1 and cause 2: the reads ratio is approximately 1. Thus these
lookups are warm, and the extra time is CPU time. A warm hit takes 1.21 to
1.30 times the old time, which is below the margin. The cause of the slower
warm miss comes from the code. It was not measured. A miss looks in each run
(4 runs at 1,000,000 ids, 5 at 4,000,000 ids). For each run, the new lookup
locks the mutex of the cache, finds the page in a map, updates the LRU order
(least recently used first) in a second map, and clones an `Arc`. The old
lookup read a filter in RAM, with no lock. Issue #496 records this slower warm miss.
PR #499 (merged on 2026-12-11) fixed it. Run 4 shows the warm ratios
after the fix.

About cause 3: at these sizes, the store is smaller than the cache budget
(16 MiB). The cache keeps all filter parts and fence pages that the lookups
read. Thus the cache grows with the ids until it gets to the budget. From
1,000,000 to 4,000,000 ids, the heap grows by 1.43 bytes for each id (old
code: 1.77 bytes). This growth stops at the budget. The model gives the
bound: the cache budget, plus the map in RAM (32,768 entries), plus the
temporary buffers of a merge. This was not measured above 4,000,000 ids.
Run 3 shows the same sizes with a cache that is smaller than the store.

## Run 3: the sizes of the issue with a small cache (new code only)

```bash
cargo run --release -p index-bench -- --sizes 1000000,4000000 --in-ram 32768 --cache 1048576 --json new-small.json
```

This run is an extra run. It shows the RAM of the new index when the store is
larger than the cache budget (1 MiB). Load average: 8.49 before, 8.13 after.

| Ids | Heap peak | Heap bytes per id | Model peak | `hit_warm` | `miss_warm` | `hit_cold` | `miss_cold` |
|----:|----------:|------------------:|-----------:|-----------:|------------:|-----------:|------------:|
| 1,000,000 | 3,164,444 | 3.16 | 3,433,456 | 9,150.3 (1.568) | 3,593.3 (0.471) | 27,190.5 (6.209) | 17,821.5 (4.090) |
| 4,000,000 | 3,170,508 | 0.79 | 3,433,888 | 20,690.4 (3.848) | 15,829.3 (2.930) | 36,291.5 (8.071) | 23,244.8 (5.132) |

`ratio heap=1.002 model=1.000`. When the store is larger than the budget, the
RAM of the index does not grow with the ids. The lookups then read more pages
from scratch.

## Run 4: the lookups after PR #499 (2026-12-15)

This run measures again the lookups of Run 1 and Run 2, with the code after
PR #499. The commands are the same as in Run 1 and Run 2. One pair (old,
then new) ran for each size set.

- Old code: commit `14847162`, with the bench fix of commit `875df4a8` as a
  local change (not in git), the same as before. The old code has no
  `--cache` argument for `Index::new`, so that one line of the fix keeps the
  old call.
- New code: `develop` at `9f6d0dfd`, after PR #499.
- Machine: the same machine as above. Load average: 13.20 before the old
  run of the issue sizes, 10.72 after the new run; 10.36 before the old run
  of the memory test sizes, 8.00 after the new run. The load was higher than
  in Run 1 and Run 2.

The sizes of the issue (`--sizes 1000000,4000000 --in-ram 32768 --cache 16777216`):

| Ids | Code | Heap peak | Model peak | `hit_warm` | `miss_warm` | `hit_cold` | `miss_cold` |
|----:|------|----------:|-----------:|-----------:|------------:|-----------:|------------:|
| 1,000,000 | old | 4,859,799 | 5,152,704 | 5,515.2 (1.001) | 629.9 (0.034) | 5,459.2 (1.001) | 606.0 (0.034) |
| 1,000,000 | new | 3,307,270 | 3,433,456 | 5,703.9 (0.999) | 726.2 (0.030) | 28,037.7 (6.209) | 18,480.6 (4.090) |
| 4,000,000 | old | 10,159,075 | 10,475,648 | 5,920.6 (1.026) | 773.8 (0.041) | 6,164.8 (1.026) | 806.1 (0.041) |
| 4,000,000 | new | 7,555,170 | 7,386,144 | 6,362.1 (1.023) | 1,059.1 (0.038) | 37,151.7 (8.071) | 25,335.2 (5.132) |

`--compare`, new over old:

| Ids | Kind | ns ratio | Reads ratio |
|----:|------|---------:|------------:|
| 1,000,000 | `hit_warm` | 1.034 | 0.998 |
| 1,000,000 | `miss_warm` | 1.153 | 0.897 |
| 1,000,000 | `hit_cold` | 5.136 | 6.203 |
| 1,000,000 | `miss_cold` | 30.495 | 122.060 |
| 4,000,000 | `hit_warm` | 1.075 | 0.998 |
| 4,000,000 | `miss_warm` | 1.369 | 0.939 |
| 4,000,000 | `hit_cold` | 6.026 | 7.870 |
| 4,000,000 | `miss_cold` | 31.429 | 125.118 |

Each warm ratio is below `INDEX_LOOKUP_MARGIN` (2.0). Before PR #499, the
`miss_warm` ratios were 2.463 and 2.802 (Run 2). Exit code of `--compare`:
2, for one cause only: the model ratio of the new code, 2.151, is more than
`INDEX_RAM_MARGIN` (1.25). This is cause 3 of Run 2: at these sizes the
store is smaller than the cache budget, so the cache grows with the ids until
it gets to the budget.

The sizes of the memory test (`--sizes 20000,200000 --in-ram 1024 --cache 32768`),
warm ns ratios, new over old: `hit_warm` 1.045 and `miss_warm` 1.207 at
20,000 ids; `hit_warm` 3.111 and `miss_warm` 22.942 at 200,000 ids. Exit
code of `--compare`: 2, for the two kinds at 200,000 ids. As in Run 1, the
store at 200,000 ids is larger than the cache budget (32 KiB), so these
lookups are not warm (3.435 and 1.834 scratch reads for each lookup), and the
margin does not apply to them (D-25). The heap ratio of the new code is
1.003, and the model ratio is 1.002.

## The put path with threads

```bash
cargo test -q --release -p storage-engine --test put_bench -- --ignored --nocapture
```

The bench puts 1 GiB of objects of 8 KiB (131,072 objects) into a store in a
temp folder of macOS, not in Docker. It ran 3 times for each code, old and
new one after the other, with no other bench at the same time. Load average:
8.10 to 10.52. The values are MiB/s.

| Threads | Old, runs 1 to 3 | New, runs 1 to 3 |
|--------:|-----------------:|-----------------:|
| 1 | 283.4, 284.5, 281.9 | 282.9, 279.4, 276.6 |
| 4 | 472.2, 455.6, 481.8 | 477.6, 466.5, 465.2 |
| 8 | 350.9, 480.5, 463.8 | 442.8, 474.3, 470.5 |

The put path shows no clear change. At this size the cache budget covers the
index of the writer. The 350.9 MiB/s of the first old run at 8 threads is
noise.
