# Checkpoint fsync follow-up after #810

**Keep #812 in draft.** On this runner the 4-writer mixed stream used 2,436 backing sync calls with batching and 2,530 on #809 (−3.7%). Both produced zero counted device flushes. Mixed p95 rose from 42.13 to 46.48 ms. There is no demonstrated throughput advantage over #809.

[Matched workflow](https://github.com/o2alexanderfedin/slicefs/blob/6932ac10ec8b54070ec79c1618e3beb82b0f3096/.github/workflows/current-812.yml) · [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51491131439) · [Raw measurements and scripts](https://github.com/o2alexanderfedin/slicefs/tree/4d4399619eef33b86065e218e5e3874c1a147352/docs/research/batch-812/followup/)

The control is develop `b132e03f5aa20882073f39462fee7954d706a0ff`. #809 is `25d562da47c1faa86f4c34e459ba10f6bef5ce77`. The candidate benchmark tree `6932ac10ec8b54070ec79c1618e3beb82b0f3096` has the Rust sources of #812 at `eff1bae6ca63528cf0a017f2e48ba2231421d3eb`. The checks use the original four-arm procedure described in [the first report](../README.md). All 64 matched trials, ten tracing trials and sixteen pack trials verified every output byte and EOF after reopen.

The runner presented sda. For fresh data at four writers the median of the eight paired #812/#809 throughput ratios was 0.9985, with three wins. Comparing the separate medians below gives a slightly different ratio. This run had very different absolute performance from the prior NVMe run even for direct access. Do not attribute differences between jobs to #810.

## Refreshed measurements

One or four clients. Each class has 32 timed batches per arm, 128 MiB each across all clients, writing 1 MiB per request with one fsync and close per file. The full stream includes two warmups per round plus teardown. Throughput is the median of eight round rates. Latencies are nearest-rank application fsync durations in ms. Counts sum all rounds. File and Dir are successful backing fsync calls, Data is fdatasync. Cuts count completed publications during write batches. Device × divides partition writes by logical bytes. Only the full stream includes final global sync in device accounting. No backing sync failed. Parent-device explicit flush completions were zero in every window including full teardown. The backing counts do not measure physical media operations.

### 4 writers, fresh

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | Calls | File | Dir | Data | Backing total | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 394.15 | 289.16 | 341.15 | 345.78 | 346.35 | 346.43 | 128 | 128 | 0 | 0 | 128 | 0 | 1.0006 |
| develop | 195.14 | 80.96 | 194.96 | 229.77 | 260.5 | 283.32 | 128 | 128 | 245 | 121 | 494 | 0 | 2.0045 |
| #809 | 326.91 | 19.87 | 42.07 | 45.88 | 48.7 | 53.87 | 128 | 467 | 774 | 62 | 1303 | 60 | 1.04 |
| #812 | 329.31 | 20.82 | 45.56 | 48.13 | 54.24 | 57.54 | 128 | 467 | 768 | 53 | 1288 | 59 | 1.0475 |

### 4 writers, duplicate

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | Calls | File | Dir | Data | Backing total | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 396.42 | 288.49 | 334.33 | 342.9 | 346.01 | 346.05 | 128 | 128 | 0 | 0 | 128 | 0 | 1.0006 |
| develop | 399.29 | 25.29 | 121.06 | 131.62 | 139.79 | 141.29 | 128 | 0 | 0 | 93 | 93 | 0 | 1.0008 |
| #809 | 426.34 | 15.63 | 32.93 | 35.77 | 41.22 | 49.9 | 128 | 162 | 244 | 79 | 485 | 33 | 0.0332 |
| #812 | 430.25 | 17.22 | 29.62 | 36.03 | 41.14 | 58.59 | 128 | 153 | 232 | 59 | 444 | 32 | 0.017 |

### 4 writers, full stream

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | Calls | File | Dir | Data | Backing total | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 429.3 | 288.49 | 334.7 | 343.18 | 346.13 | 346.43 | 320 | 320 | 0 | 0 | 320 | 0 | 1.0007 |
| develop | 244.42 | 33.56 | 137.35 | 195.74 | 260.5 | 283.32 | 320 | 240 | 439 | 291 | 970 | 0 | 1.6085 |
| #809 | 346.4 | 16.86 | 37.86 | 42.13 | 48.02 | 53.87 | 320 | 898 | 1459 | 173 | 2530 | 124 | 0.6435 |
| #812 | 345.25 | 19.75 | 42.43 | 46.48 | 54.24 | 58.59 | 320 | 875 | 1421 | 140 | 2436 | 119 | 0.6375 |

### 1 writer, fresh

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | Calls | File | Dir | Data | Backing total | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 396.64 | 269.87 | 312.3 | 312.7 | 323.78 | 323.78 | 32 | 32 | 0 | 0 | 32 | 0 | 1.0003 |
| develop | 164.55 | 2.76 | 3.55 | 5.06 | 5.27 | 5.27 | 32 | 128 | 252 | 32 | 412 | 0 | 2.0037 |
| #809 | 164.48 | 12.26 | 13.37 | 15.15 | 15.27 | 15.27 | 32 | 300 | 513 | 0 | 813 | 32 | 1.0149 |
| #812 | 163.93 | 12.42 | 13.32 | 13.97 | 14.1 | 14.1 | 32 | 300 | 517 | 0 | 817 | 32 | 1.0149 |

### 1 writer, duplicate

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | Calls | File | Dir | Data | Backing total | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 393.63 | 280.39 | 316.13 | 326.98 | 327.4 | 327.4 | 32 | 32 | 0 | 0 | 32 | 0 | 1.0003 |
| develop | 226.55 | 2.9 | 5.34 | 5.93 | 8.97 | 8.97 | 32 | 0 | 0 | 32 | 32 | 0 | 1.0004 |
| #809 | 227.35 | 10.84 | 14.68 | 15.27 | 19.42 | 19.42 | 32 | 128 | 188 | 0 | 316 | 32 | 0.0031 |
| #812 | 226.47 | 10.98 | 14.27 | 17.4 | 19.12 | 19.12 | 32 | 128 | 189 | 0 | 317 | 32 | 0.0031 |

### 1 writer, full stream

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | Calls | File | Dir | Data | Backing total | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 425.07 | 269.87 | 313.28 | 318.53 | 327.4 | 327.4 | 80 | 80 | 0 | 0 | 80 | 0 | 1.0004 |
| develop | 178.25 | 2.82 | 4.46 | 5.27 | 8.97 | 8.97 | 80 | 240 | 448 | 96 | 784 | 0 | 1.6078 |
| #809 | 181.19 | 12.11 | 13.66 | 15.15 | 19.42 | 19.42 | 80 | 600 | 985 | 0 | 1585 | 80 | 0.6108 |
| #812 | 180.48 | 12.22 | 13.88 | 14.1 | 19.12 | 19.12 | 80 | 600 | 992 | 0 | 1592 | 80 | 0.6108 |

## Which part of fsync is slow?

[Phase workflow](https://github.com/o2alexanderfedin/slicefs/blob/9644ac376394c5e93dd82645ac5bf52542d563f0/.github/workflows/phases-812.yml) · [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51491290171)

Five paired rounds on a separate ext4 runner exposed as sda, four independent writers, with 80 measured calls per arm per class. We added timestamps only to disposable release builds of #809 and #812. C timing records cover backing sync calls over 1 ms. Per-stage p50 and p95 below are milliseconds for calls entering that stage. They cannot be added as percentiles. The total covers FUSE callback entry through just before the success reply. It excludes kernel scheduling and request pool queue time. This job did not reproduce the earlier NVMe runner's 400 ms p95, so its breakdown does not establish the cause of that particular tail.

| Fresh stage | #809 p50 / p95 | #812 p50 / p95 | #812 entries |
|---|---:|---:|---:|
| Whole callback | 20.24 / 44.89 | 23.69 / 46.34 | 80 |
| File flush and shared gate admission | 0.58 / 35.40 | 0.61 / 35.40 | 80 |
| Adaptive gather | — | 2.96 / 3.89 | 39 |
| Waiting on the leader | — | 23.59 / 41.55 | 7 |
| Head lock | 0.01 / 0.01 | 0.01 / 0.02 | 39 |
| Exclusive gate acquisition | 3.57 / 5.13 | 2.37 / 6.01 | 39 |
| Content sync under exclusive gate | 14.55 / 27.30 | 16.38 / 25.17 | 38 |
| Cut and relog | 1.01 / 4.57 | 0.75 / 4.74 | 38 |
| Tree preparation after cut | 0.26 / 0.40 | 0.26 / 0.47 | 38 |
| Metadata object sync | 1.60 / 2.12 | 1.38 / 2.46 | 38 |
| Head publication | 1.86 / 4.22 | 1.89 / 4.07 | 38 |
| Journal retirement or fallback | 6.25 / 7.18 | 6.40 / 8.58 | 38 |
| Final WAL check | 0.01 / 0.02 | 0.01 / 0.02 | 39 |

For fresh #812 calls, 39 leaders, 7 followers and 34 ordinary fences account for all 80 callbacks. One leader found a checkpoint was no longer due. The initial content sync consumed 33.1% of aggregate callback time. The existing begin/finish log omits this step. During these intervals we saw 38 sync calls on files over 1 MiB taking more than 1 ms. Their median file size was 17.72 MiB and their median syscall latency was 5.48 ms. The surrounding content sync does additional work.

Of 420.1 ms spent between callback entry and file fence across those 80 calls, 273.3 ms overlapped another caller holding exclusive access. This is timing overlap, not proof of exactly that much lock wait. Across the eight longest callbacks, mean total was 48.17 ms, including 17.53 ms in content sync, 13.48 ms before the file fence and 2.44 ms gathering. Increasing the gather limit alone is poorly supported.

Repeated content changes the picture. #812 callback p95 was 34.52 ms. Median content sync was 0.02 ms and journal retirement was 7.10 ms. Pre-fence work accounted for 42.0% of aggregate callback time. Waiting for a leader accounted for 21.0%.

## Does sealing earlier help?

[Pack experiment](https://github.com/o2alexanderfedin/slicefs/blob/08d0971d1a20b4ba4cae5b095e190f7908ce97df/.github/workflows/pack-sensitivity.yml) · [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51491427710)

Separate sda runner, four paired rotations of the four targets. Only the ordinary pack rollover threshold changes in this disposable build. The test leaves small and large object paths, sync calls and ordering intact. Every trial opens a fresh mount. Each target has 64 fresh application fsyncs. Device ratios here are fresh batch windows only.

| Target MiB | Fresh MiB/s | p50 ms | p95 ms | p99 ms | Backing syncs | Cuts | Device × |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 32 | 327.23 | 18.80 | 46.32 | 49.70 | 603 | 28 | 1.0441 |
| 16 | 335.18 | 20.02 | 37.28 | 40.58 | 727 | 24 | 1.0364 |
| 8 | 338.29 | 12.43 | 30.14 | 36.85 | 1,098 | 26 | 1.0518 |
| 4 | 336.74 | 8.53 | 26.55 | 34.73 | 1,656 | 20 | 1.0670 |

Moving to 8 MiB reduced fresh p95 by 34.9% and raised backing syncs by 82.1%. The device reported zero explicit flushes in this experiment, including teardown. A count of file sync calls cannot substitute for physical flush counts. Smaller packs also mean more objects to index and collect. Keep the 32 MiB default. Recheck 16 MiB on target storage with read and GC measurements before considering a policy change.

The three experiments use different hosted jobs. Compare paths within each job only. All three use Linux 7.0.0-1024-azure on ext4. These runs test performance and byte-for-byte readback. See the [original report](../README.md) for the separate failure and recovery qualification, branch visibility and downgrade caveats. No production code or durability ordering changed in this follow-up.

## Reproduction

In the [archive](https://github.com/o2alexanderfedin/slicefs/tree/4d4399619eef33b86065e218e5e3874c1a147352/docs/research/batch-812/followup/), run `python3 report.py newrun.jsonl`, `python3 phases.py trace.jsonl` and `python3 size.py size.jsonl`. Standard depth keys are 0 direct, 1 develop, 2 #809, 3 #812. For the separate size sweep depths 2 to 5 mean 32, 16, 8 and 4 MiB. Phase tuples contain round, arm, step, class, thread events, slow backing syncs and application timings. Events use microseconds relative to the first event of the batch. Application timings are in seconds.
