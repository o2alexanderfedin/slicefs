# Same-S3 mounted filesystem comparison: SliceFS and ZeroFS

December 29, 2026. Actual Linux FUSE mounts in an isolated nested container on the same Mac Pro host. SliceFS 2.9.2 vs ZeroFS 1.2.5 (native FUSE client). Both use a fresh loopback VersityGW 1.11.0 POSIX-backed S3 gateway per arm, same three genuine Go SDK trees, equal verified useful output. This is a two-round reversed-order diagnostic, not AWS-network performance, equivalent crash durability, or a general winner claim.

## User-facing results

| Measure | SliceFS 2.9.2 | ZeroFS 1.2.5 |
|---|---:|---:|
| Copy + file/directory fsync, 3 SDKs (median round s) | 41.12 | 129.84 |
| First mounted tool execution (pooled median ms) | 692 | 363 |
| First metadata walk (pooled median s) | 3.744 | 4.433 |
| Repeated binary read (pooled median ms) | 414 | 105 |
| Clean Go compile/run (pooled median s) | 57.57 | 15.99 |
| Warm **local build cache** compile/run (pooled median s) | 11.61 | 2.13 |
| Persistent gateway store after populate (median allocated MiB) | 129.17 | 646.32 |
| Separate local cache after populate (median allocated MiB, excludes IAM/config) | 0.004 | 1023.73 |

SliceFS wins copy+fsync (3.16x ratio) and persistent gateway allocation (~80.0% less). ZeroFS wins first execution, repeated read (3.94x) and clean compile/run (3.60x). This is a major SliceFS read-path optimization target. Raw copy+fsync rounds: SliceFS 41.591/40.649 seconds, ZeroFS 127.615/132.066 seconds. All eight mounts, 12 whole-tree manifests (14,738–14,740 paths each), and actual offline Go compile/run passed. Read phase starts a clean remount and includes full manifest validation after user-facing timed operations; it is not just sequential reads or build. The full manifest walk itself is part of phase request counts, not the per-operation times.

## Request attribution

The exact pinned gateway [file logger implementation](https://github.com/versity/versitygw/blob/v1.11.0/s3log/file.go#L72-L228) writes AWS-style text records. The parser required valid timestamp, operation and HTTP status tokens for every record, matched phase slice line counts, and verified distinct request IDs equal to line count in all arms. The setup bucket creation and readiness requests are excluded. Gateway body-byte counters are not physical transfer bytes: the logger records zero for these streaming GET responses. No wire-byte claim is made.

| Phase | SliceFS (round 0 / 1) | ZeroFS (round 0 / 1) |
|---|---:|---:|
| Populate all gateway requests | 99 / 91 | 1,292 / 1,306 |
| Read all gateway requests | 244,176 / 243,993 | 1,192 / 1,243 |
| Read GetObject requests | 244,128 / 243,945 | 531 / 553 |
| Read distinct GetObject keys | 20 / 19 | 33 / 33 |
| Max GetObject requests to one key | 68,748 / 68,741 | 267 / 266 |

The SliceFS read phase records approximately 450x more GET Object operations (ratio of pooled round means), but requests repeatedly addressing an object key may be different **byte ranges**. The logger does not include Range; no claim of identical repeated data, payload-only overfetch, physical AWS billing, or per-operation request attribution. GET object key classes, exact ranges and first vs repeat operations require a targeted follow-up. Full operation/status counts, per-arm and stage allocation and individual workload timings are in [normalized raw data](data/mounted-zerofs-s3-2026-12-29.json).

## Configuration and reproducibility

- SliceFS 2.9.2 release tar SHA256 e355a080bf06cc561801b358a1b955a550b63746c178173332b95756e09c7a5b; ZeroFS 1.2.5 Linux x86-64 PGO bundle SHA256 af0a6a5e85bfcba96d5b2bb81608584d03b9543cde22b8dac432f5ad336a4647; VersityGW 1.11.0 image digest sha256:8319a530d08d537426e2f855bae5280709795dc73a3f0c347973ef915d6343c5. Gateway bound privately to loopback; synthetic credentials only. Use [existing fixture helper and actual mounted harness](../../benchmarks/real-workloads/mounted-zerofs-s3.sh) with `BENCH` pointing to the shared Go SDK workload helper used by [the earlier benchmark](mounted-filesystem-benchmarks.md), `WORKROOT` pointing to isolated scratch, real /dev/fuse and the pinned gateway executable at /usr/local/bin/versitygw. Do not bind host Docker sockets or expose gateway ports.
- SliceFS uses `--workers 2`, no explicit read-only mode, no scheduler opt-in. The tagged release includes #801 (opt-in SLICEFS_IO_MIB=96), #804 (clean pages on immutable read-only branches without follower), #806 (read-only verified singleton manifest cache). These configurations were not exercised or isolated here. ZeroFS uses encrypted storage, zstd-3, client write-through `--writeback false`, WAL off, configured 0.064 GB disk and 0.25 GB memory cache; actual allocated local cache is ~1 GiB per phase, separately reported. Two retained independent cache directories after read are measurement artifacts, not a necessary production cache budget. Unlike SliceFS, it has large client cache allocation in this test; equal disk/RAM/tail-latency guarantees are not established.
- Default SliceFS regular pack 32 MiB, small pack 8 MiB, backend limit 64 MiB; this workload uses 4/8/32 KiB chunk profile. Tagged S3 reader asks for explicit ranges and read coalescing is bounded; pack maximum alone does not explain the observed request count. See #800 and #880: compare scheduler off/on, explicit immutable read-only vs writable mounts using the same seeded store, first same-range read, same-descriptor replay, fresh-process reopen and small header before full-tree checks. Measure actual requests, ranges, bytes, FUSE callbacks if available, and wall/RSS before considering pack/window sweeps. Then repeat the full SDK workload. Preserve coherence, format and durability; no default switch from this diagnostic.
