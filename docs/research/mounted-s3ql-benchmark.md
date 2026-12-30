# SliceFS versus S3QL: local mounted SDK diagnostic (2026-12-29 UTC)

All four arms passed: eight real FUSE mounts, twelve complete SDK tree
integrity checks, and twelve offline Go compile/run checks. Each arm used a
fresh store; the two orders were reversed. This is a diagnostic (two
independent trials per product), not a statistically conclusive ranking.

## Measurements

Same public Go SDK releases 1.23.5/1.23.6/1.23.7 (678.72 MiB logical regular
file data) as the [mounted benchmark](mounted-filesystem-benchmarks.md).
Normal mounted POSIX copy, no native snapshot or archive restore, separate
file/directory fsync and clean unmount. The table gives each round's sum of
three copy and fsync measurements, and actual allocation after clean
populate unmount (store + local cache/metadata/journal, excluding shared
fixtures and tools).

| Round/order | Product | Copy (s) | Fsync (s) | Sum (s) | Allocated (MiB) | Apparent (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 0 / 1 | SliceFS 2.9.2 | 59.67 | 29.88 | 89.55 | 129.14 | 129.07 |
| 0 / 2 | S3QL 6.3.1 | 374.86 | 79.83 | 454.68 | 170.09 | 131.67 |
| 1 / 1 | S3QL 6.3.1 | 364.35 | 86.00 | 450.36 | 170.05 | 131.68 |
| 1 / 2 | SliceFS 2.9.2 | 35.81 | 14.95 | 50.77 | 129.13 | 129.08 |

Copy + fsync median of two round sums: 70.16 s versus 452.52 s (6.45×
ratio of medians; paired round ratios 5.08× and 8.87×). Allocation median
129.14 vs 170.07 MiB (24.1% lower). Apparent sizes are similar (129.07 vs
131.68 MiB); allocation includes backing layout and local metadata/cache,
not merely content deduplication. Allocation after read unmount: 129.14
vs 179.24 MiB. Neither comparable encryption nor crash durability is
established. A clean remount is not a power-loss test.

The following are medians of six per-version measurements per product
(three versions in two rounds, not six independent replicate stores).

| Metric | SliceFS 2.9.2 | S3QL 6.3.1 |
| --- | ---: | ---: |
| First tool execution (ms) | 103.87 | 524.93 |
| First metadata walk (s) | 2.139 | 1.737 |
| Repeat metadata walk (s) | 1.600 | 1.591 |
| Binary read after execution (ms) | 118.15 | 113.97 |
| Repeated binary read (ms) | 122.29 | 51.32 |
| First offline compile/run (s) | 15.329 | 13.341 |
| Repeat with warm local build cache (s) | 1.478 | 0.719 |

SliceFS wins this populate/first-execution workload; S3QL wins clean
compile/run, warm builds and repeated binary reads, and has a faster
first metadata walk. Host contention and product settings can affect
the elapsed times. Do not combine these results with the different
JuiceFS run into a ranking. No p95/p99, WAN, concurrency, CPU or RSS
claim. Use at least four independent balanced replicates for a more
robust comparison. The first mount-to-stat readiness measurement uses
1 s polling, not a precise latency.

## Reproduction

- Linux x86_64 nested Docker on Intel Mac Pro, Ubuntu 24.04 pinned base
  digest `sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09`;
  observed image ID
  `sha256:5eeeb5afe9b43516cbc25a759f8316acd9c56e4d5a0f1949e96dcc8f8515c40d`.
  Actual /dev/fuse open and filesystem type verified for each mount;
  no host cache dropping. No exclusive-host guarantee.
- SliceFS 2.9.2 official Linux release SHA-256
  `e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b`;
  default zstd, two mount workers, independent local journal directories.
- [S3QL 6.3.1](https://github.com/s3ql/s3ql/tree/d359a7405f77cf51d29b96fd3d9662e3578a124e)
  pinned source commit, locked uv 0.9.21 installation, uv.lock SHA-256
  `2e5fae8ac6d19f8e2292ec9b74c46a66efa87b13a500e2a67c91818483926e9a`;
  local backend, plain store (no encryption), lzma-6, two connection/thread
  limits and 64 MiB cache, independent cache paths. The compression
  algorithms and durability contracts differ; this is a product workload
  comparison, not an equal compression/physical durability experiment.
- Same SDK fixtures and independent exact manifest verification of
  14,738/14,738/14,740 paths in each arm; Go source/output/cache outside
  mount, mounted compiler/toolchain; `GOMAXPROCS=2`. Process-cold remount
  is not a guaranteed cold kernel cache; first binary read follows execution.
- [Exact orchestration](../../benchmarks/real-workloads/mounted-s3ql.sh)
  and [workload](../../benchmarks/real-workloads/mounted_sdk.py).
  Use a dedicated Linux FUSE container, pinned Ubuntu image and
  python3/python3-dev/python3-venv, curl, ca-certificates, fuse3,
  libfuse3-dev, util-linux, procps, psmisc, pkg-config, g++,
  libsqlite3-dev, libssl-dev and git installed. Supply a fresh private
  `WORKROOT`, absolute `BENCH`, checked-out pinned `S3QL_SOURCE`
  and `S3QL_COMMIT`. No host socket or production store. The harness
  refuses missing FUSE access and uses actual mounted paths.
- Sanitized [144 operation records](data/mounted-s3ql-operations-2026-12-29.jsonl),
  [56 allocation component records](data/mounted-s3ql-allocation-2026-12-29.jsonl),
  [four trial records](data/mounted-s3ql-trials-2026-12-29.jsonl),
  and [dependency versions](data/mounted-s3ql-dependencies-2026-12-29.txt).
  Complete raw measurements are retained; only private runner paths/logs
  are omitted. Recompute sums and per-version medians directly from JSONL.
