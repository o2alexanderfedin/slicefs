# Mounted filesystem workload qualification

Status: implementation and qualification in progress; **no measured comparative
FUSE results yet**. The existing [artifact retention and delivery report](real-workload-benchmarks.md)
is supplemental. Do not use tar, restic, or a full materialization operation as
the comparator for live filesystem access.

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
