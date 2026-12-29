# Real-world workload benchmarks

This page reports measured customer workflows, not isolated microbenchmarks. Each
scenario has a stated workload, comparison boundary, data-integrity checks and
limitations. See [#880](https://github.com/o2alexanderfedin/slicefs/issues/880)
for the broader qualification plan. Results do not imply one universal speedup.

> **Scope:** The measured archive/backup and full-materialization workflows below
> are supplemental application-level comparisons, not filesystem benchmarks.
> The primary SliceFS performance comparison is live POSIX access through
> mounted FUSE filesystems, described in the
> [mounted filesystem qualification](mounted-filesystem-benchmarks.md).
> The mounted report now includes the first real FUSE diagnostic; see its
> limitations and pending balanced repetitions.

## Local version retention and full restore: Go SDK patch releases

**Measured 2026-12-29 UTC.** Completed all four arms in four interleaved rounds;
48 ingests and 64 full restores succeeded. The workload is storing several
complete SDK versions on local disk and reconstructing each on demand. It
represents artifact retention and backup/restore, not live filesystem or network
deployment performance.

### Results

All space figures are MiB (2^20 bytes); time figures are seconds. Repository
space is allocated bytes from `du -sB1`, not logical file bytes or wire bytes.
The three-version ingestion time is the median of the four per-round sums;
restore time is the median over the 16 restores per arm.

| Metric | SliceFS 2.8.0 | SliceFS 2.9.2 | restic 0.20.0 | tar.gz |
|---|---:|---:|---:|---:|
| First release ingest (s) | 9.19 | 7.88 | 12.34 | 18.56 |
| Second release ingest (s) | 7.65 | 8.23 | 6.74 | 18.46 |
| Third release ingest (s) | 12.61 | 11.19 | 7.28 | 20.09 |
| Total ingest time (s) | 31.58 | 26.89 | 27.13 | 56.86 |
| First release allocation delta (MiB) | 91.85 | 91.85 | 77.53 | 69.91 |
| Second release allocation delta (MiB) | 20.77 | 20.77 | 36.39 | 69.91 |
| Third release allocation delta (MiB) | 47.00 | 47.01 | 44.86 | 69.92 |
| Retained repository allocation (MiB) | 159.65 | 159.64 | 158.88 | 209.73 |
| Additional client cache allocation (MiB) | 0 | 0 | 4.11 | 0 |
| Total ingest child CPU (s) | 33.89 | 32.25 | 40.90 | 55.59 |
| Full restore (s) | 4.17 | 4.41 | 5.28 | 3.37 |
| Rollback to earliest release, full restore (s) | 4.38 | 4.35 | 5.19 | 3.31 |

**Interpretation:** SliceFS 2.9.2 used 23.9% less allocated repository space
and had 2.11× faster cumulative ingestion than recompressing the same extracted
trees with tar.gz. Tar was faster at full restoration. Against restic, total
ingest and retained repository capacity were essentially tied: the favorable
second-version allocation delta (20.77 vs 36.39 MiB) reversed on the third
(47.01 vs 44.86 MiB). SliceFS had a 16.6% lower pooled full-restore median than
restic. Restic encrypts by default, whereas this experiment did not establish
equivalent SliceFS encryption/security guarantees. Do not extrapolate those
numbers to a different security configuration.

SliceFS 2.9.2 improved the median cumulative ingestion time by about 14.9%
relative to 2.8.0, but full restore was approximately 5.7% slower by the pooled
median. Retained space was effectively unchanged. This is a workload-level
comparison between releases, not attribution to a specific optimization.

### Variation

| Per-round cumulative ingest (s) | R0 | R1 | R2 | R3 | Min–max |
|---|---:|---:|---:|---:|---:|
| SliceFS 2.8.0 | 27.72 | 28.37 | 41.54 | 34.80 | 27.72–41.54 |
| SliceFS 2.9.2 | 29.28 | 25.86 | 24.73 | 27.91 | 24.73–29.28 |
| restic 0.20.0 | 20.42 | 27.82 | 288.13 | 26.44 | 20.42–288.13 |
| tar.gz | 49.33 | 74.69 | 63.72 | 50.01 | 49.33–74.69 |

SliceFS 2.9.2 won two of four matched cumulative-ingest rounds against restic.
The slow restic round is retained, not discarded; the cause of contention was
not identified. Restore min–max: SliceFS 2.8.0 3.77–13.93 s, SliceFS 2.9.2
3.81–7.72 s, restic 4.56–7.69 s, tar.gz 2.51–5.67 s. Four replicates are
insufficient for tail-percentile claims.

### Input, methodology and reproducibility

- Actual [Go release downloads](https://go.dev/dl/) linux-amd64 SDK archives
  1.23.5, 1.23.6, 1.23.7; 237,212,974 / 237,214,752 / 237,264,163 logical
  regular-file bytes (678.72 MiB total), 14,738 / 14,738 / 14,740 paths.
  Versions are old test fixtures, not deployment recommendations.
- One isolated x86_64 Linux container on an Intel Mac Pro, Linux kernel
  7.2.12-orbstack, 16 processors and 32,165 MiB memory reported inside the
  container, overlay filesystem in scratch; no exclusive CPU or cold OS cache
  guarantee. Two SliceFS seed workers and restic read concurrency 2;
  `GOMAXPROCS=2`; standard gzip tar. Tool resolution, downloads, manifest
  generation and repository creation are outside operation timing.
- Pinned release binaries: [SliceFS 2.8.0](https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.8.0),
  [SliceFS 2.9.2](https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.9.2),
  [restic 0.20.0](https://github.com/restic/restic/releases/tag/v0.20.0).
  SHA-256 for every download is in the script. The benchmark aborts on a mismatch.
- Each round starts fresh repositories, rotates the four arms in a Latin square;
  each consecutive version has identical source path. SliceFS uses
  `seed --tar-view --jobs 2 --name VERSION` with all prior tags as
  `--dedup-from` newest first. The tar arm creates an independent archive per
  expanded tree and fsyncs archive and parent. Restic backs up to an encrypted
  local repository using a generated test password.
- Restore latest → earliest → latest → middle into distinct empty destinations;
  SliceFS streams `root tar` into tar extraction, restic restores a snapshot,
  tar extracts its archive. External checks compare each relative path, type,
  regular-file/directory mode, file length and SHA-256, and symlink target with
  the independently extracted input tree. No timestamps, ownership, xattrs or
  hard-link equivalence were qualified. Verification and deletion of the output
  are outside restore timing.
- The exact archived [benchmark harness](../../benchmarks/real-workloads/sdk_retention.py)
  and [112 raw measurement records](data/sdk-retention-2026-12-29.jsonl) are
  provided. Run on Linux x86_64 with Python 3, GNU tar, curl, du, bash, internet
  access to the pinned public artifacts and at least 8 GiB free scratch.
  From repository root:

```sh
work=$(mktemp -d /tmp/slicefs-real-workloads.XXXXXX)
WORKROOT="$work" python3 -B benchmarks/real-workloads/sdk_retention.py
# Review "$work/logs/summary.json" and "$work/logs/measurements.jsonl".
# Remove only the created scratch directory when finished.
```

### Limits and next measurements

The archive baseline recompresses the input tree. An SDK distributor would
normally serve the already compressed publisher artifacts (220,943,149 bytes
total). The local ingestion win therefore does not establish a publication or
deployment win against prebuilt downloads. The separate S3 publication and delivery benchmark below uses the unchanged
official archives and measures actual client/server stream bytes and
end-to-end restoration plus executable readiness. Test installed-version delta delivery and retained-version activation
separately. No network, native mount, single-file recovery, GC under load,
interruption/durability or long-term retention outcome is inferred from this
experiment. Further customer scenarios (shared filesystem, ML datasets,
build/agent workspaces and recovery under load) remain unmeasured here.

## S3 publication and full SDK delivery (prebuilt archive baseline)

**Measured 2026-12-29 UTC.** 56 operations in four balanced rounds (24
publications, 32 full client deliveries), all eight arms completed with exact
manifest checks. This follows the local retention experiment but changes the
boundary: the publisher archive baseline uploads the original verified Go SDK
tar.gz files unchanged. SliceFS imports the equivalent expanded SDK trees with
`seed --tar-view --jobs 2` and prior `--dedup-from` refs, then serves each
version through `root tar`. Both arms use the same local VersityGW S3 server.
This is deliberately an end-to-end comparison of two practical workflows, not
an isolated compression or multipart throughput microbenchmark.

### Results

All times are seconds and stream byte quantities are MiB (2^20 bytes).
Upload/download refer to client→S3 and S3→client stream bytes, including
HTTP headers and retries. Total publish metrics are medians of per-round sums;
full delivery is the pooled median over 16 deliveries per arm.

| Metric | SliceFS 2.9.2 | Original publisher tar.gz |
|---|---:|---:|
| Allocated bucket storage, 3 versions (MiB) | 159.64 | 210.72 |
| First publish time (s) | 177.49 | 0.49 |
| Second publish time (s) | 170.77 | 0.53 |
| Third publish time (s) | 172.51 | 0.41 |
| Total publication (s) | 520.77 | 1.43 |
| First publish upload (MiB) | 133.73 | 70.23 |
| Second publish upload (MiB) | 69.38 | 70.23 |
| Third publish upload (MiB) | 95.66 | 70.25 |
| Total publish upload (MiB) | 298.77 | 210.71 |
| First publish download (MiB) | 187.01 | <0.001 |
| Second publish download (MiB) | 213.53 | <0.001 |
| Third publish download (MiB) | 229.48 | <0.001 |
| Total publish download (MiB) | 629.71 | 0.001 |
| Full client delivery + go version (s) | 27.22 | 3.32 |
| Full delivery incoming stream (MiB) | 120.05 | 70.23 |
| Full delivery outgoing stream (MiB) | 5.44 | <0.001 |
| Rollback to first version, full fresh extraction (s) | 27.22 | 3.32 |
| Rollback incoming stream (MiB) | 120.05 | 70.23 |

**Interpretation:** allocated bucket space was 24.2% lower with SliceFS, but
the prebuilt archive won the end-to-end publication and full delivery
workflows decisively. SliceFS spent substantially more time and traffic than
the archive baseline: 41.8% more total uploaded stream bytes and roughly
630 MiB of additional server-to-publisher traffic; its full client delivery was
8.2× slower with 70.9% more incoming bytes. No independent request counts or
per-operation breakdown were collected; these results expose a concrete
amplification problem, not its proven cause. The first publish includes seed
work that is absent when serving an already compressed archive. Compare
versions and backend optimizations with identical input and seed workflow
to isolate implementation-level gains.

Variation across rounds: cumulative publication 407.59–625.00 s (SliceFS)
and 1.28–1.64 s (archive); total publication upload 298.73–298.81 MiB and
210.71 MiB; total publication download 629.34–631.41 MiB and ~0.001 MiB.
Pooled delivery times 19.73–37.62 s and 2.93–9.07 s. No tail-percentile
claims are justified by four rounds.

### Reproduction and measurement boundaries

- Same three official Go SDKs and SliceFS release binary as above; SHA-256
  pinned and checked before use. VersityGW is extracted from a digest-pinned
  public OCI image without requiring a container daemon or privileged access.
  The server listens on loopback with disposable test credentials.
- Four alternating rounds, fresh test buckets and fresh publisher state in
  each arm; consumer local-dir retained across version transitions but each
  materialized output tree deleted after verification. Deliver first → second →
  third → first. Bucket/server and publisher setup outside publication timing.
- Transparent loopback TCP forwarding counts application-stream bytes in both
  directions. It includes request/response headers and retries, not TCP/IP
  framing, actual WAN latency, network egress pricing or request counts.
  Counters require drained connections and reject proxy errors.
- Each delivery runs the restored SDK's `go version` with expected version
  and independently verifies the full path/type/mode/file hash/symlink
  manifest outside the timed operation. This checks materialization and minimal
  executable readiness, not actual compilation or a lazy-mount workflow.
- Run the [exact harness](../../benchmarks/real-workloads/sdk_delivery.py)
  with [OCI extraction helper](../../benchmarks/real-workloads/extract-s3-emulator.py)
  from a Linux x86_64 machine as above, with a curl build supporting
  `--aws-sigv4`, and network access to the pinned public artifacts. It only
  starts a loopback server and does not contact paid cloud storage.
  [56 operation records](data/sdk-delivery-2026-12-29.jsonl) and
  [8 bucket-storage records](data/sdk-delivery-buckets-2026-12-29.jsonl)
  contain every measured sample.

```sh
work=$(mktemp -d /tmp/slicefs-real-workloads.XXXXXX)
WORKROOT="$work" python3 -B benchmarks/real-workloads/sdk_delivery.py
```

### Follow-up

Measure request methods, payload vs headers and pack/index/metadata reads
during each seed and root tar phase. Compare release vs current optimized
backend with identical artifacts and configuration; keep the original prebuilt
archive comparator. Introduce a genuinely incremental consumer that starts
with installed v1 (both arms have the same v1), include preparation cost and
check a tiny offline Go build/run. Evaluate atomic activation of a retained
version separately from a full fresh extraction; both products may switch
a retained tree using a pointer. Do not claim that current SliceFS root tar
reuses an already installed tree or that dedup savings automatically reduce
transfer bytes. Native mount, high RTT, request pricing and crash safety
remain distinct unmeasured scenarios.
