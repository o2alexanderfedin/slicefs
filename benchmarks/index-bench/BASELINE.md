# index-bench: baseline of the engine index

This page gives the numbers of the engine index before the redesign of
#227. The redesign must keep the RAM of the index in a fixed limit. These
numbers show that the RAM of the index today grows with the ids.

## Code and machine

- Code: commit `14847162e646bdd036e51858a07897864c0ae1c7` (branch
  `feature/47-02-index-bench`). This is the index of today, plus the new
  accessors `held_bytes`, `peak_bytes`, `reset_peak`, `clear_cache` and
  `run_count`. The accessors do not change the index. A later comparison
  makes its worktree of the old code at this commit.
- Machine: Intel Xeon W-3245 at 3.20 GHz, 32 logical cores, 192 GiB RAM,
  macOS 26.2, x86_64.
- Load: other builds and tests ran on the machine at the same time. The
  1-minute load average was 37 to 51 (see each run). Thus the ns values
  are not stable. The byte counts and the read counts are exact. They do
  not change with the load.
- Build: `--release`. The scratch files are in the temp folder of the OS.
  The OS page cache was warm.

## Run 1: the sizes of the issue

```bash
cargo run --release -p index-bench -- --sizes 1000000,4000000 --in-ram 32768 --cache 16777216 --json baseline-issue.json
```

1-minute load average: 40.11 before the run, 37.27 after the run.

| Ids | Build ms | Heap peak | Heap bytes per id | Model peak | Held at end | `hit_warm` ns (reads) | `miss_warm` ns (reads) | `hit_cold` ns (reads) | `miss_cold` ns (reads) |
|----:|---------:|----------:|------------------:|-----------:|------------:|------------------:|-------------------:|------------------:|-------------------:|
| 1,000,000 | 34,891 | 4,859,799 | 4.86 | 5,152,704 | 3,364,608 | 9,407.6 (1.001) | 1,114.8 (0.034) | 9,606.1 (1.001) | 1,078.9 (0.034) |
| 4,000,000 | 120,348 | 10,159,075 | 2.54 | 10,475,648 | 7,280,576 | 9,603.5 (1.026) | 1,172.9 (0.041) | 10,434.7 (1.026) | 1,458.4 (0.041) |

`ratio heap=2.090 model=2.033`

From 1,000,000 to 4,000,000 ids, the heap peak grows by 1.77 bytes per id.
This is 10 bits of filter (1.25 bytes), plus one id of 33 bytes for each
block of 64 entries (0.52 bytes).

## Run 2: the sizes of the memory test

```bash
cargo run --release -p index-bench -- --sizes 20000,200000 --in-ram 1024 --cache 32768 --json baseline-test.json
```

1-minute load average: 37.27 before the run, 51.37 after the run.

| Ids | Build ms | Heap peak | Heap bytes per id | Model peak | Held at end | `hit_warm` ns (reads) | `miss_warm` ns (reads) | `hit_cold` ns (reads) | `miss_cold` ns (reads) |
|----:|---------:|----------:|------------------:|-----------:|------------:|------------------:|-------------------:|------------------:|-------------------:|
| 20,000 | 2,692 | 345,583 | 17.28 | 336,768 | 87,152 | 6,113.0 (0.985) | 554.4 (0.024) | 7,278.5 (0.985) | 530.5 (0.024) |
| 200,000 | 7,310 | 751,003 | 3.76 | 741,952 | 384,048 | 17,603.1 (1.020) | 721.0 (0.033) | 8,783.5 (1.020) | 672.7 (0.033) |

`ratio heap=2.173 model=2.203`

The model ratio at 20,000 and 200,000 ids is 2.203. This is the recorded
red (the expected failure) of the memory test of the redesign. The filter
and the fences (the first id of each block) of today grow with the ids:
the index holds 87,152 bytes at 20,000 ids and 384,048 bytes at 200,000
ids. Thus the ratio is much more than `INDEX_RAM_MARGIN` (1.25).

## Notes

- Today, cold is the same as warm. The index has no cache, so
  `clear_cache` does nothing. The difference between the cold ns and the
  warm ns is noise.
- The tool records `--cache`, but the index of today does not use it.
- A hit reads approximately 1 block from the scratch file. A miss reads a
  block only when the filter gives a false positive (2 % to 4 % of the
  misses).
- At all 4 sizes, the model peak (`Index::peak_bytes`) is within 7 % of the
  heap peak.
- The JSON files are not in git, because they are specific to the machine.
