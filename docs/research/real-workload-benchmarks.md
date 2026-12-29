# Real-world workload benchmarks

This page reports measured customer workflows, not isolated microbenchmarks. Each
scenario has a stated workload, comparison boundary, data-integrity checks and
limitations. See [#880](https://github.com/o2alexanderfedin/slicefs/issues/880)
for the broader qualification plan. Results do not imply one universal speedup.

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
deployment win against prebuilt downloads. A separate S3 publication and
delivery benchmark will use the unchanged official archives and measure actual
client/server stream bytes and end-to-end restoration plus executable
readiness. Test installed-version delta delivery and retained-version activation
separately. No network, native mount, single-file recovery, GC under load,
interruption/durability or long-term retention outcome is inferred from this
experiment. Further customer scenarios (shared filesystem, ML datasets,
build/agent workspaces and recovery under load) remain unmeasured here.
