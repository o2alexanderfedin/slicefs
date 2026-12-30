# Mounted filesystem workload qualification

Status: six independent balanced local mounted FUSE rounds completed;
the [S3QL 6.3.1 local double-order diagnostic](mounted-s3ql-benchmark.md) also passed; further competitor/environment qualification remains pending. The existing [artifact retention and delivery report](real-workload-benchmarks.md)
is supplemental. Do not use tar, restic, or a full materialization operation as
the comparator for live filesystem access.

## Six independent balanced mounted trials (2026-12-29 UTC)

**Qualified result:** every arm in every one of six fully balanced order
permutations mounted successfully, completed the normal POSIX workload,
unmounted/remounted, executed and built/ran the Go program, and verified the
complete file manifest. That is 18 independent fresh stores, 36 real mounts
and 54 verified SDK trees (14,738 / 14,738 / 14,740 paths in each arm).
No archive or library-only shortcut was used.

The same three pinned SDKs total 678.72 MiB of logical regular-file data.
Configuration is identical to the diagnostic below, except that every
permutation is represented and stores are removed only after unmount.
Each arm occurred twice in each of the three execution positions. The
container base digest was unchanged; actual balanced image ID
`sha256:982afa5f56a9ffcd1cd5e5d72a78ccf4714a83eb847ad26d7762ceb111e5f604`.
The independent client remounts and mount identity checks are retained.

### Balanced results

Each displayed cell is the median of six independent rounds, followed by
the observed min–max. Copy and fsync are **sums** over the three SDK
versions within each round; tool/read/build values are the within-round
median of three distinct SDK versions. The paired ratio column is the
median of the six **same-round** JuiceFS/SliceFS 2.9.2 ratios, not the ratio
of separate medians. Larger than 1 favors SliceFS for elapsed time or
allocation. No p95/p99 or significance claims are justified by six
independent rounds.

| Metric | SliceFS 2.8.0 | SliceFS 2.9.2 | JuiceFS 1.4.2 | Paired ratio (range) |
| --- | ---: | ---: | ---: | ---: |
| POSIX copy (s) | 32.81 (29.34–39.11) | 29.83 (28.79–38.88) | 134.94 (128.33–135.93) | 4.44× (3.47–4.65) |
| File/directory fsync (s) | 10.51 (9.27–14.20) | 11.67 (9.62–19.28) | 45.08 (42.62–46.67) | 3.80× (2.21–4.67) |
| Copy + fsync (s) | 42.91 (39.64–53.31) | 40.78 (39.49–55.27) | 180.19 (171.67–182.09) | 4.33× (3.15–4.61) |
| Allocated after populate unmount (MiB) | 129.13 (129.12–129.14) | 129.12 (129.11–129.14) | 369.84 (369.82–369.85) | 2.86× (2.864–2.865) |
| Allocated after read unmount (MiB) | 129.13 (129.12–129.14) | 129.12 (129.12–129.15) | 365.98 (365.97–365.98) | 2.83× (2.834–2.835) |
| Apparent after populate (MiB) | 129.07 (129.06–129.08) | 129.06 (129.06–129.08) | 249.61 (249.59–249.61) | 1.93× (1.934–1.934) |
| First tool execution (ms) | 103.60 (72.37–122.42) | 85.98 (77.76–98.92) | 256.74 (215.18–347.25) | 2.86× (2.40–4.47) |
| First metadata walk (s) | 1.34 (1.23–1.84) | 1.32 (1.17–1.81) | 3.78 (3.31–3.81) | 2.75× (2.10–3.23) |
| Repeat metadata walk (s) | 1.11 (1.06–1.97) | 1.18 (1.01–1.91) | 3.61 (3.32–3.89) | 3.13× (1.88–3.74) |
| Binary read after execution (ms) | 118.42 (112.18–188.78) | 112.60 (109.00–131.89) | 106.34 (92.00–120.75) | 0.89× (0.77–1.09) |
| Repeated binary read (ms) | 118.59 (109.52–169.56) | 112.16 (109.32–122.28) | 51.45 (41.14–53.30) | 0.44× (0.37–0.48) |
| First offline Go compile/run (s) | 14.12 (13.82–30.96) | 14.06 (13.22–14.56) | 11.94 (10.77–12.49) | 0.83× (0.75–0.90) |
| Repeat with warm local build cache (s) | 1.36 (1.29–1.59) | 1.32 (1.24–1.41) | 1.50 (1.27–1.69) | 1.12× (0.99–1.30) |
| Clean populate unmount (s) | 0.39 (0.25–1.61) | 0.39 (0.33–1.36) | 0.14 (0.12–0.17) | 0.37× (0.11–0.46) |
| Clean read unmount (s) | 0.14 (0.12–0.23) | 0.14 (0.12–0.15) | 0.20 (0.17–0.24) | 1.49× (1.33–1.65) |

The robust result is **4.33× median paired faster copy + fsync** and
**65.1% lower allocated disk footprint** than JuiceFS under this specific
local workload, with all paired rounds favoring SliceFS. First executable
use and metadata walks also favored SliceFS. JuiceFS won repeated binary
read, first compile/run and clean populate unmount. The balanced comparison
does not show a large consistent gain for 2.9.2 over 2.8.0 in this workload:
copy + fsync only 1.045× median paired, range 0.717–1.145. The single
diagnostic below materially overstated the version-to-version speedup.
Retain both favorable and unfavorable measurements.

Allocation includes backing store, SQLite database and WAL/SHM where
applicable, client/journal/cache directories and the empty unmounted
mountpoint. It excludes fixtures, downloaded tool binaries, logs and the
external Go build cache. Apparent versus allocated bytes distinguish the
compressed logical stored footprint from block allocation; neither is a
pure deduplication ratio. These are local product configurations with
different cache and durability semantics; equivalent physical durability
under crash/power loss has not been established. The host is not guaranteed
exclusive and no cache dropping was performed. Mount readiness is dominated
by the same one-second polling cadence. CPU/RSS, remote S3 request/wire
bytes, tail latency and distributed workloads remain open.

### Raw evidence and reproduction

- [Exact six-permutation orchestration](../../benchmarks/real-workloads/mounted-balanced.sh)
  and [same SDK harness](../../benchmarks/real-workloads/mounted_sdk.py).
  Use a fresh dedicated Linux FUSE-enabled container with no host Docker
  socket, and the prerequisites/configuration below.
- [648 sanitized operation/verification records](data/mounted-sdk-balanced-operations-2026-12-29.jsonl)
  and [288 allocation component records](data/mounted-sdk-balanced-allocation-2026-12-29.jsonl).
- [18 per-round aggregates](data/mounted-sdk-balanced-rounds-2026-12-29.jsonl).
  Raw trial positions are embedded in the operation and allocation records.
  [Summary generator](../../benchmarks/real-workloads/summarize_mounted_balanced.py)
  reconstructs all aggregates from these sanitized records.
- No private runner URLs, logs, machine identifiers or scratch paths are
  included. The original successful test recorded each actual FUSE arm
  and all six permutations.

Next: qualify S3QL as a block-deduplicating FUSE comparator, ZeroFS with
its real FUSE client, then comparable products using the same S3-compatible
endpoint. Keep local, remote and distributed scenarios distinct.

## Measured diagnostic: local mounted Go SDK workload (2026-12-29 UTC)

**All three arms passed real Linux FUSE mounts** and nine independent full-tree
manifest checks. Each mounted SDK executed and compiled/ran a small Go program
offline, using a separate local build cache. This is a single diagnostic round
with three different SDK releases, not three independent repetitions of the
same workload. Do not treat ratios here as a general or statistically qualified
performance claim.

### Results (actual mounted POSIX operations)

Each arm wrote and retained Go SDK versions 1.23.5, 1.23.6 and 1.23.7
(678.72 MiB total logical regular-file content). Copy and fsync values are
sums of the three operations; read/compile values are medians of the three
distinct versions. Seconds unless otherwise specified.

| Metric | SliceFS 2.8.0 | JuiceFS 1.4.2 | SliceFS 2.9.2 |
| --- | ---: | ---: | ---: |
| POSIX copy (three SDKs) | 54.36 | 126.54 | 30.66 |
| File/directory fsync (three SDKs) | 33.18 | 43.26 | 12.29 |
| Copy + measured fsync sum | 87.54 | 169.80 | 42.95 |
| Backing + metadata + client allocation after clean populate unmount (MiB) | 129.15 | 369.84 | 129.13 |
| Same allocation after clean read unmount (MiB) | 129.16 | 365.98 | 129.14 |
| Backing + metadata + client apparent bytes after populate (MiB) | 129.08 | 249.61 | 129.07 |
| Mounted executable first use (ms) | 91.9 | 228.9 | 94.3 |
| First metadata walk | 3.37 | 3.52 | 3.20 |
| Repeat metadata walk | 3.49 | 3.35 | 3.09 |
| Binary read after execution (ms) | 107.7 | 86.7 | 100.2 |
| Repeated binary read (ms) | 109.9 | 45.0 | 94.1 |
| First offline Go compile + run | 13.02 | 10.51 | 12.15 |
| Repeat with warm local Go build cache | 1.07 | 1.30 | 1.21 |

**Observed in this diagnostic:** SliceFS 2.9.2 copied the three SDKs in
4.13× less elapsed time than JuiceFS (1.77× vs SliceFS 2.8.0); its subsequent
fsync operation sum was 3.52× faster than JuiceFS. The combined **measured**
copy + fsync sum was 3.95× faster. The total allocated store/metadata/client
footprint after clean populate unmount was 65.1% smaller than JuiceFS (129.13
vs 369.84 MiB), with deduplicated content and compressed storage contributing
to this product-level result. This is not a pure deduplication ratio: JuiceFS
stored approximately 249.61 MiB apparent including metadata, with substantially
higher physical allocation from the local object layout and allocation granularity.
Its repeated binary read and clean Go compile/run were faster than SliceFS.
Both favorable and unfavorable outcomes are retained.

Mount-to-stat was approximately 1.01 s for each initial mount/remount because
the readiness loop polls at one-second resolution. Do not interpret that as
a precise comparative mount latency. Measured fsync covers the files and
directories of each copied version tree; fsync of its parent directories,
clean unmount and full manifest verification are outside this sum.
Allocation includes each trial's separate store, local journal/cache and
metadata files after clean unmount; it excludes common downloaded fixtures,
tools and workflow logs. There were no remaining mounts.

### Configuration, reproducibility, and limits

- Linux x86_64 in isolated nested Docker on an Intel Mac Pro; Ubuntu 24.04
  base digest `sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09`;
  diagnostic image ID `sha256:ea32b57652b26e58d8cd86c43f006a8cc961ac9889f96f9a091cbbf69fd9d156`.
  Actual FUSE device opened, each of the six mounts independently confirmed
  via Linux mountinfo. All arms run on the same isolated scratch storage;
  no claim of a particular bare-metal filesystem or exclusive CPU.
- Actual sequence: SliceFS 2.8.0 → JuiceFS 1.4.2 → SliceFS 2.9.2;
  each creates a fresh backing store, mounts, copies independently expanded
  pinned SDKs via `cp -a --reflink=never`, explicitly fsyncs, cleanly unmounts,
  records allocation, remounts with an independent local cache/journal
  path, executes, reads, builds and checks manifests. No seed, tar
  materialization, or in-process library shortcut is timed. No native clone
  or snapshot is used in this test. Nine manifests verified path, type, mode,
  size/hash and symlink target (14,738/14,738/14,740 paths per arm).
- SliceFS release SHA-256: v2.8.0
  `313553753740811f5f33c87a1368ecf1be2509b9644def732650a46b9d562cc6`,
  v2.9.2
  `e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b`.
  JuiceFS v1.4.2 linux-amd64 release:
  `79648a0a67145bf42ca4e8336578c13a5bbc9a0bd34df340b3b93dac1e975247`
  (official GitHub asset digest). SDK hashes are pinned in the harness.
- SliceFS: default store settings, two mount workers, default per-op WAL and
  zstd, access times disabled by default. JuiceFS: local file storage,
  SQLite metadata URL with `_sync=FULL`, zstd compression, no writeback
  option, disk data cache size 0, periodic metadata backup disabled for
  this local isolated SQLite test; default relatime and other settings.
  `GOMAXPROCS=2` for Go processes. Encryption and failure/durability
  equivalence are not established.
- Process-cold remount, not a guarantee of cold kernel/server cache.
  The first binary read follows execution, not a cold standalone random read.
  The tiny Go program's source, output and build cache live outside the
  mounted tree; compilation uses the mounted toolchain. This measures
  toolchain-access latency, not a large codebase build in the mount.
  CPU/RSS, actual S3 requests, concurrent clients, GC, WAN, p95/p99,
  per-version underlying physical delta and native clone/rollback remain
  unmeasured in this diagnostic. One ordered round may be confounded by
  host contention or warming; repeat balanced independent trials.
- [Exact workload](../../benchmarks/real-workloads/mounted_sdk.py),
  [diagnostic orchestration](../../benchmarks/real-workloads/mounted-local.sh),
  [108 sanitized operation/verification records](data/mounted-sdk-diagnostic-2026-12-29.jsonl)
  and [24 allocation component records](data/mounted-sdk-allocation-2026-12-29.jsonl).
  The data are extracted from the archived successful CI artifact and omit
  internal runner and scratch identifiers. Run the orchestration within a
  dedicated Linux FUSE-enabled container with no host socket, python3 3.11+,
  curl, fuse3, util-linux, procps, tar and sufficient scratch disk. Set
  `WORKROOT` to a fresh private scratch directory and `BENCH` to the
  absolute path of the workload Python script. The script refuses a missing
  FUSE device and verifies actual mounts, performs only public downloads and
  does not contact paid object stores.

## Comparators, grouped by equivalent storage and semantics

| Product | Local backend | Shared S3 endpoint | Reason |
|---|---|---|---|
| SliceFS v2.9.2 and independently qualified develop | Yes | Yes | Release/candidate A/B with identical format-11 inputs |
| [S3QL](https://github.com/s3ql/s3ql) | Local backend | Compatible endpoint after qualification | Closest functional competitor: FUSE, block deduplication, compression, copy-on-write trees; single-writer semantics |
| [JuiceFS Community](https://juicefs.com/docs/community/architecture/) | Local file store + SQLite | Same S3 service + Redis for distributed test | General POSIX FUSE baseline; count separate metadata service and cache |
| [ZeroFS](https://github.com/Barre/ZeroFS) | Only if supported at pinned revision | Same S3 service | Native FUSE client over its 9P server; do not substitute NFS/kernel mount |
| [s3fs](https://github.com/s3fs-fuse/s3fs-fuse) / [rclone mount](https://rclone.org/commands/rclone_mount/) | Not equivalent | Same S3 service | Read-mostly object-backed filesystem controls; restrict workload to demonstrated overlapping operations |
| Direct local filesystem | Yes | N/A | Reference ceiling only; not a FUSE competitor |

Pin exact build/version/checksums, feature and cache configuration before run.
S3QL encryption and ZeroFS encryption, metadata durability, cache policies,
single-writer vs multiwriter support and compression are explicit differences.
No competitor must emulate a feature it does not provide. Feature gaps are
reported separately rather than timed as a failure or represented as zero.

## Primary real workflows and measurements

| Scenario | Concrete workload | Primary outcomes |
|---|---|---|
| Developer / agent workspace | Mount a public Go SDK plus source tree; stat/list, execute toolchain, compile and run; repeat with trees of 100k+ paths and independent workers | Mount-to-usable, time to first successful build, clean/warm build, metadata latency, peak RAM/CPU, backend/cache allocation |
| Release deployment | Populate successive real SDK or build versions through POSIX; access executable directly from mounted version; first touch, whole tree walk, normal version activation and rollback | Bytes transferred before first useful work, first execution, steady-state throughput, incremental storage, actual boundary to durability; native version switch separate from full-copy workflow |
| Shared dataset / AI | Public image or Parquet dataset, sequential and shuffled minibatches, concurrent readers, small fraction touched | Time to first batch, throughput, p50/p95/p99 when sample size supports them, remote requests/bytes, cache hit rates |
| Repeated versions / dedup | Same files, modified regions, inserted bytes and renames; independent directories then native snapshot/clone if supported | Allocated store + metadata + cache, incremental durable writes, clone/snapshot and rollback elapsed |
| Interactive filesystem / durability | Small-file create/stat/rename/unlink, mixed random read/write and fsync, clean restart, controlled process kill and recovery | Operation latency distributions, throughput, actual acknowledged durability and verified post-restart state; no equivalence claim from fsync alone |
| Multi-client and GC | Separate readers/writers where product supports it, same retained versions, background reclamation | Tail latency, successful operations, space reclaimed, isolation and failure/recovery |

## First mount-level workload

[Mounted SDK harness](../../benchmarks/real-workloads/mounted_sdk.py) operates
only through an actual mounted path; by default it rejects anything other than
a FUSE mount in Linux mountinfo. It does not hide mount costs, invoke seed,
extract archives into the target, or benchmark a CLI restore. Download and
extract exactly the independently pinned SDK fixtures outside the timed run.
Use a fresh, **dedicated** mount and storage/cache directories for every arm;
never point it at a production store. Run:

```sh
# Separate scratch disk, not mounted filesystem:
python3 benchmarks/real-workloads/mounted_sdk.py prepare /tmp/sdk-fixtures
# Mount via the product's documented CLI and measure mount to root usable.
python3 benchmarks/real-workloads/mounted_sdk.py populate /tmp/sdk-fixtures /path/to/mount
# Clean unmount, wait for durable completion according to product contract;
# record allocated backing/metadata/cache bytes and time. Remount with fresh
# client cache for the process-cold read; do not drop host page caches.
python3 benchmarks/real-workloads/mounted_sdk.py read /tmp/sdk-fixtures /path/to/mount
```

Capture JSONL stdout per phase and arm. For local direct reference explicitly
pass `--direct-reference`; do not group it with FUSE. Run every arm in balanced
order across at least four fresh replicates. Populate writes three independently
extracted release trees through normal file APIs with reflink disabled; this
tests storage dedup independent of native copy-on-write/snapshot features.
Record write completion and per-file fsync as separate boundaries; mount/
unmount time, backing volume allocation, metadata storage, client cache and
actual remote traffic are measured by the orchestration around the harness.
A successful read-only workload checks executable version, offline Go
compile/run (isolated local build cache), metadata traversal, file reads and
all three tree manifests. Cold means fresh client process/cache after clean
remount, not guaranteed cold kernel/server storage. First and repeated reads
are separated. Full byte verification is outside timed operations.

## Qualification gate

- Actual mounted FUSE paths (not CLI libraries, tar archives or mock storage).
  Open /dev/fuse, mount and verify filesystem type before collecting measurements.
- Same host, endpoint, concurrency budget, data and cache limits; fresh store
  and independent cache per arm, no host-wide cache dropping. Measure local
  and S3 separately. Record CPU/RSS for **all** product/client/service processes.
- Pin public fixtures and competitor releases, capture exact commands, raw
  samples and per-arm failures; validate expected hashes/types/modes/symlinks,
  build output and readable prior versions after remount.
- Equal function and durability boundaries. Distinguish visible write,
  application fsync, actual remote persistence and clean remount. Report
  unsupported operations and encryption/config differences as limitations.
- Price S3 request/transfer costs only from measured operations, not logical
  input bytes; separate requests, application bytes and wire bytes.
- Publish measurements, including losses/regressions, in this document only
  after actual successful qualification; no extrapolation from archive results.
