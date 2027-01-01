# Issue #876: isolated GC retest

The first five-round comparison overlapped compilation and other tests and
reported a 50.5% mean regression. This retest isolates GC, compiles each
release binary before timing, and runs A/B/B/A with 100 measured fresh-store
rounds per arm and five untimed warm-ups. The two versions run the same
1,024-node shared-DAG workload using the MemShared storage backend.

- Baseline: `c2ad796d926784efa74d862b118e38f1c93261f9`.
- Candidate GitHub head during measurement: `dacc9bce31c4b6eabc3f0e68832ca9df98725275`.
- Candidate local commit: `9fa2bed7acb29913db4643337c62d741b5d6a165`, same tree
  `7570585618ab503eccde1203a972cd591d62bcf4`. Harness-only changes made for
  this run are published alongside this report.
- Rust 1.100.0, release, Intel Xeon Platinum 8573C Linux execution environment
  (not the Mac Pro runner), 9 visible CPUs. No concurrent builds or other
  test invocations during the measured phase. External host load is not controlled.
- Setup and surviving-root/chunk verification are outside timing; every
  GC round also checks missing, damaged and skipped counts are zero.
  No round failed. Both versions use the same counting allocator.

| Metric | Baseline | Candidate | Change |
|---|---:|---:|---:|
| Mean | 20.285 ms | 19.058 ms | -6.0% |
| Median (p50) | 17.815 ms | 17.157 ms | -3.7% |
| p95 | 26.779 ms | 24.061 ms | -10.2% |
| p99 | 79.278 ms | 76.445 ms | -3.6% |
| Maximum | 132.552 ms | 96.278 ms | -27.4% |
| Allocator calls / round | 7,113.6 | 4,032.6 | -43.3% |
| Requested allocation bytes / round | 25,026,706.6 | 19,059,045.0 | -23.8% |

The initial mean regression did not reproduce. Both candidate arms have lower
mean latency than either baseline arm; all pooled latency percentiles above
also improve. The p99 in the first candidate arm exceeds the first baseline
arm, so the very high tail is still variable. No rare-tail or production
latency guarantee follows from 200 observations per version. Extra peak live
heap during GC is essentially unchanged (approximately 4.85 MB), despite
lower allocation traffic. The results establish the absence of the earlier
large slowdown for this particular in-memory workload, not for arbitrary
stores, S3 or concurrent production use.

Evidence: [raw samples](samples.csv), [per-arm allocator/timing metrics](arm-metrics.csv),
[pooled and arm latency statistics](gc-summary.csv), [environment](environment.txt).
The self-hosted CI comparison remains pending; the repository's runner
settings reported no configured self-hosted runners when inspected.
