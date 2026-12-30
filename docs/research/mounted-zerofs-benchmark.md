# SliceFS versus ZeroFS: local mounted SDK diagnostic (2026-12-29 UTC)

All four arms passed: eight actual FUSE mounts, twelve complete SDK tree
integrity checks and twelve offline Go compile/run checks. Each arm used
a fresh store and the two orders were reversed. This is a diagnostic
(two independent trials per product), not a statistically conclusive
ranking.

## Measurements

The same public Go SDK releases 1.23.5/1.23.6/1.23.7 (678.72 MiB logical
regular file content) as the [mounted benchmark](mounted-filesystem-benchmarks.md)
were copied through normal mounted POSIX paths. No native snapshot or
archive restore was used. File/directory fsync, clean unmount, server
shutdown, remount, and read/build checks are separate phases.

| Round/order | Product | Copy (s) | Fsync (s) | Sum (s) | Store allocated (MiB) | Local total allocated (MiB) |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 0 / 1 | SliceFS 2.9.2 | 38.53 | 16.80 | 55.32 | 129.14 | 129.14 |
| 0 / 2 | ZeroFS 1.2.5 | 81.29 | 39.95 | 121.24 | 639.58 | 1663.40 |
| 1 / 1 | ZeroFS 1.2.5 | 80.45 | 38.57 | 119.02 | 647.13 | 1628.73 |
| 1 / 2 | SliceFS 2.9.2 | 31.33 | 8.78 | 40.11 | 129.14 | 129.14 |

Copy + fsync median of two round sums: **47.71 s versus 120.13 s
(2.52× ratio of medians)**; paired round ratios 2.19× and 2.97×.
Store-only allocated median: **129.14 vs 643.35 MiB (79.9% less)**.
Apparent store-only sizes: 129.08 vs 643.04 MiB. These include product
metadata/layout, compression and any deduplication; they are not a
direct isolated measure of deduplication ratio.

Local total allocation includes all store, config and cache paths
after clean populate unmount and server shutdown, excluding fixtures
and tools. The median is 129.14 vs 1646.06 MiB. ZeroFS reported a configured
disk cache of 0.064 GB but the actual cache file occupied about 1002.71
MiB allocated / 1024.00 MiB apparent (median). Therefore the persistent
store comparison excludes those local cache files. After read and second
clean shutdown, the two independent cache directories are both retained
for measurement: total allocation 129.15 vs 2669.74 MiB, store
129.14 vs 643.14 MiB. This is **not** a claim that ZeroFS needs two
simultaneous caches in normal use or that the configured size is always
the physical allocation. No equivalence in encryption or power-loss
durability has been established.

The following are medians of six per-version measurements per product
(three versions in two rounds, not six independent replicate stores).

| Metric | SliceFS 2.9.2 | ZeroFS 1.2.5 |
| --- | ---: | ---: |
| First tool execution (ms) | 103.92 | 232.02 |
| First metadata walk (s) | 2.011 | 4.032 |
| Repeat metadata walk (s) | 1.454 | 3.679 |
| Binary read after execution (ms) | 115.21 | 132.01 |
| Repeated binary read (ms) | 116.60 | 98.99 |
| First offline compile/run (s) | 18.772 | 17.003 |
| Repeat with warm local build cache (s) | 1.291 | 1.833 |

SliceFS wins populate, persistent storage, first execution, metadata
walk and warm build in this configuration; ZeroFS wins clean compile/run
and repeated binary reads. Startup/shutdown are separate: populate
mount readiness median 1.014 and 1.023 s respectively (1-second polling,
not precise latency); ZeroFS server-to-socket 1.006 s and clean server
shutdown 1.008 s, in addition to the mount. Populate clean unmount
0.481 vs 1.010 s. Host contention, writeback, encryption, compression
and caching settings can affect these results. No p95/p99, WAN,
concurrency, CPU or RSS claim. Do not aggregate these medians with
separately run S3QL or JuiceFS trials into a product ranking. At least
four independent balanced replicates and writeback-on/off experiments
would strengthen the comparison. Clean remount is not a crash test.

## Reproduction

- Linux x86_64 nested Docker on an Intel Mac Pro, Ubuntu 24.04 pinned
  base digest `sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09`;
  observed built image ID
  `sha256:1f1a729da5d080c21f5cbfc74b1647bc963b8c41a8cc092842d1db288447237c`.
  16 visible CPUs, no exclusive-host guarantee or host cache dropping.
  Actual /dev/fuse open and filesystem identity verified for every mount.
- SliceFS 2.9.2 official Linux release SHA-256
  `e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b`;
  default zstd, two workers, independent local journal directories.
- [ZeroFS 1.2.5](https://github.com/Barre/ZeroFS/tree/c705ca9411e9a6a73b843ea56fc6cdef9d2d618b)
  official release asset `zerofs-pgo-multiplatform.tar.gz` SHA-256
  `af0a6a5e85bfcba96d5b2bb81608584d03b9543cde22b8dac432f5ad336a4647`,
  Linux x86_64 PGO executable version verified, local file:// store,
  zstd-3, encrypted storage with synthetic test password, 0.064 GB disk
  cache setting / 0.25 GB memory cache setting and separate cache paths;
  observed WAL disabled. Native ZeroFS FUSE client talks to its local
  9P server over Unix socket, `--writeback false` (synchronous client
  write-through rather than its default writeback). The server's
  persistence semantics still differ from SliceFS. Client SIGTERM invokes
  its clean unmount handler; then server is stopped and awaited before
  allocation and independent read remount. No kernel 9P or NFS mount.
- Exact same mounted SDK workload at source revision
  `593aacc9a34674a5203e5871455fc17fc5835b26`;
  complete independent manifest verification of 14,738/14,738/14,740
  paths per arm, Go source/output/cache outside mount, mounted
  compiler/toolchain, `GOMAXPROCS=2`. Process-cold remount is not a
  guaranteed cold kernel cache; first binary read follows execution.
- [Exact orchestration](../../benchmarks/real-workloads/mounted-zerofs.sh)
  and [workload](../../benchmarks/real-workloads/mounted_sdk.py).
  Run only inside a dedicated Linux FUSE container with the pinned Ubuntu
  base and python3, curl, ca-certificates, fuse3, util-linux, procps, file,
  libssl3t64 and libfuse3-3 installed. Supply a fresh private
  `WORKROOT` and absolute `BENCH`; no host socket or production store.
  The harness refuses missing FUSE access and uses actual mounted paths.
- Sanitized [152 operation records](data/mounted-zerofs-operations-2026-12-29.jsonl),
  [64 allocation component records](data/mounted-zerofs-allocation-2026-12-29.jsonl),
  [four trial records](data/mounted-zerofs-trials-2026-12-29.jsonl),
  [calculated summary](data/mounted-zerofs-summary-2026-12-29.json)
  and [dependency versions](data/mounted-zerofs-dependencies-2026-12-29.txt).
  Complete raw measurements retained; private paths/logs omitted.
  Recompute sums and per-version medians directly from JSONL.
