# Checkpoint batching under concurrent fsync

**Keep [#812](https://github.com/o2alexanderfedin/slicefs/pull/812) experimental.** It amortizes publication, but the four-writer latency regression from #809 remains. Across the complete mixed stream it saved 307 of 3,013 backing sync calls (10.2%) and 31 of 179 in-stream publications (17.3%). Paired median throughput fell 2.7%. The block-device flush count did not change.

[Raw observations and report.py](https://github.com/o2alexanderfedin/slicefs/tree/ad3d844d26c90d878d403b052830ad58b6241a8b/docs/research/batch-812/) · Reproduce with `python3 report.py bench.jsonl burst.jsonl`. Depth 0 is direct, 1 is develop, 2 is #809 and 3 is #812. Both runs used four CPUs on Linux 7.0.0-1024-azure, ext4 and Rust 1.100.1. All 96 trials passed byte and EOF checks.

## Reading the tables

Rates are MiB/s. Percentiles and maxima are milliseconds per application fsync. Counts are sums over eight rounds per arm. File and Dir are backing fsync calls, Data is fdatasync. Total sync adds the three. Flush counts explicit block-layer flush completions on the runner's NVMe device. Cuts counts completed publications sampled during the write batches only. Device × is the median ratio of partition bytes written to logical bytes. Only the full-stream tables include warmups and teardown in throughput and sync counts, with device counters sampled through final global sync.

**Physical visibility.** There were zero explicit NVMe flush completions during timed batches for every arm in both jobs. Including warmups and teardown through final global sync there were eight per arm per concurrency, one per trial. Linux can complete a durability operation without a distinct counted flush. The VM exposes neither internal controller syncs nor the number of NAND programs. No reduction in physical flushes was observed.

## Four independent writers

### Fresh data, 128 fsyncs per arm

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 208.72 | 588.45 | 623.12 | 627.77 | 629 | 629.05 | 128 | 0 | 0 | 128 | 0 | 0 | 1.0006 |
| develop | 99.39 | 158.92 | 277.99 | 286.2 | 431.63 | 485.36 | 128 | 247 | 105 | 480 | 0 | 0 | 2.0045 |
| #809 | 152.3 | 146.69 | 403.19 | 408.78 | 418.71 | 418.92 | 621 | 982 | 31 | 1634 | 0 | 95 | 1.0332 |
| #812 | 151.48 | 199.68 | 397.8 | 406.58 | 439.72 | 441.66 | 576 | 941 | 17 | 1534 | 0 | 81 | 1.0357 |

The candidate issued 81 cuts instead of 95 (−14.7%) and 1,534 backing syncs instead of 1,634 (−6.1%). Paired median throughput was 0.8% lower, with three wins in eight rounds. The 2.2 ms p95 difference is small relative to run variation. Median latency increased by 53.0 ms and p99 by 21.0 ms.

Grouping did occur. Of 32 batches, #809 published twice in 2, three times in 29 and four times in 1. With #812 the split was 15, 17 and 0. Sorting the four fsync durations within each batch, the medians by rank were 48, 136, 343 and 387 ms before batching and 38, 171, 382 and 386 ms after. The two middle ranks got slower. The gather deadline alone is at most 16 ms. A plausible explanation is that grouping changes who waits behind a long publication. This experiment cannot attribute the extra time to a specific lock or IO operation. Instrument end-of-flush, head wait, gate wait, pack fence, head publication and WAL retirement separately before increasing the delay.

### Repeated content, 128 fsyncs per arm

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 210.89 | 580.15 | 619.4 | 620.66 | 627.91 | 628.16 | 128 | 0 | 0 | 128 | 0 | 0 | 1.0006 |
| develop | 198.46 | 87.44 | 135.55 | 138 | 162.63 | 182.16 | 0 | 0 | 64 | 64 | 0 | 0 | 1.0006 |
| #809 | 559.43 | 15.61 | 33.21 | 37.51 | 57.46 | 58.65 | 160 | 235 | 75 | 470 | 0 | 36 | 0.0246 |
| #812 | 559.55 | 23.26 | 54.32 | 59.65 | 72.64 | 72.99 | 153 | 231 | 14 | 398 | 0 | 32 | 0.0223 |

The candidate reached one publication per batch. #809 already did that in 28 of 32 batches. Backing syncs fell 15.3%, but p95 rose from 37.51 to 59.65 ms.

### Full mixed stream, 320 fsyncs per arm

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 218.29 | 578.97 | 619.47 | 624.07 | 628.68 | 629.05 | 320 | 0 | 0 | 320 | 8 | 0 | 1.0007 |
| develop | 124.66 | 105.76 | 245.12 | 270.15 | 314.14 | 485.36 | 240 | 444 | 239 | 923 | 8 | 0 | 1.6089 |
| #809 | 221.23 | 52.85 | 385.16 | 399.47 | 418.71 | 420.12 | 1120 | 1771 | 122 | 3013 | 8 | 179 | 0.632 |
| #812 | 214.44 | 50.89 | 386.6 | 395.1 | 418.21 | 441.66 | 1015 | 1644 | 47 | 2706 | 8 | 148 | 0.6351 |

## One independent writer

There are only 32 timed calls per class here, so p99 equals the maximum. One fresh #812 observation reached 93.7 ms. The one-inode path does not intentionally gather.

### Fresh

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 207 | 630.92 | 640.17 | 640.5 | 641.21 | 641.21 | 32 | 0 | 0 | 32 | 0 | 0 | 1.0003 |
| develop | 95.62 | 37.51 | 40.21 | 40.92 | 45.95 | 45.95 | 128 | 247 | 32 | 407 | 0 | 0 | 2.0039 |
| #809 | 116.14 | 14.73 | 15.99 | 16.13 | 27.94 | 27.94 | 300 | 520 | 0 | 820 | 0 | 32 | 1.0151 |
| #812 | 115.94 | 13.99 | 15.71 | 26.68 | 93.7 | 93.7 | 300 | 516 | 0 | 816 | 0 | 32 | 1.0151 |

### Repeated

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 206.02 | 630.76 | 640.79 | 641.3 | 641.44 | 641.44 | 32 | 0 | 0 | 32 | 0 | 0 | 1.0003 |
| develop | 188.82 | 48.36 | 82.42 | 89.81 | 91.18 | 91.18 | 0 | 0 | 32 | 32 | 0 | 0 | 1.0004 |
| #809 | 296.22 | 10.82 | 14.61 | 16.14 | 17.44 | 17.44 | 128 | 189 | 0 | 317 | 0 | 32 | 0.0032 |
| #812 | 296.41 | 10.52 | 13.76 | 14.24 | 18.58 | 18.58 | 128 | 191 | 0 | 319 | 0 | 32 | 0.0032 |

### Full mixed stream, 80 fsyncs per arm

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 210.46 | 630.76 | 640.31 | 640.79 | 641.44 | 641.44 | 80 | 0 | 0 | 80 | 8 | 0 | 1.0004 |
| develop | 120.06 | 38.57 | 64.67 | 76.24 | 91.18 | 91.18 | 240 | 444 | 96 | 780 | 8 | 0 | 1.6085 |
| #809 | 155.16 | 13.86 | 15.94 | 16.14 | 27.94 | 27.94 | 600 | 988 | 0 | 1588 | 8 | 80 | 0.6114 |
| #812 | 156.41 | 12.34 | 15.61 | 16.05 | 93.7 | 93.7 | 600 | 994 | 0 | 1594 | 8 | 80 | 0.6114 |

## Four aligned writers, unique content

### Timed batches, 256 fsyncs per arm

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 235.74 | 134.44 | 137.44 | 145.44 | 146.08 | 146.17 | 256 | 0 | 0 | 256 | 0 | 0 | 1.0022 |
| develop | 102.37 | 36.3 | 44.28 | 44.97 | 46.24 | 46.36 | 64 | 127 | 128 | 319 | 0 | 0 | 2.0051 |
| #809 | 146.83 | 9.69 | 11.79 | 14.2 | 24.64 | 24.66 | 439 | 731 | 2 | 1172 | 0 | 64 | 1.0287 |
| #812 | 145.33 | 9.64 | 11.63 | 15.29 | 24.24 | 24.28 | 439 | 725 | 0 | 1164 | 0 | 64 | 1.0285 |

Both implementations published exactly once per timed batch. The previous exclusive gate and eligibility recheck already coalesced this workload. The count change was only eight calls across 256 fsyncs.

### Full stream, 320 fsyncs per arm

| Path | MiB/s | p50 | p90 | p95 | p99 | Max | File | Dir | Data | Total sync | Flush | Cuts | Device × |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Direct | 237.98 | 126.76 | 137.44 | 145.46 | 146.14 | 146.25 | 320 | 0 | 0 | 320 | 8 | 0 | 1.0025 |
| develop | 102.75 | 35.95 | 39.91 | 44.9 | 45.93 | 46.36 | 128 | 230 | 176 | 534 | 8 | 0 | 2.0159 |
| #809 | 147.18 | 9.61 | 11.77 | 14.2 | 24.63 | 24.66 | 572 | 940 | 2 | 1514 | 8 | 80 | 1.0313 |
| #812 | 145.49 | 9.61 | 11.56 | 13.97 | 24.17 | 24.28 | 572 | 934 | 0 | 1506 | 8 | 80 | 1.0313 |

## Protocol and limits

Stacked on [#809](https://github.com/o2alexanderfedin/slicefs/pull/809) and related to [#718](https://github.com/o2alexanderfedin/slicefs/pull/718), [#721](https://github.com/o2alexanderfedin/slicefs/pull/721) and [#808](https://github.com/o2alexanderfedin/slicefs/issues/808). Use the same experimental `SLICEFS_CHECKPOINT_FSYNC=1` on local writable per-op mounts. The default remains off.

1. Each file fsync first finishes its own flush and writes out the log record. Eligible callers can join the per-mount batch after releasing shared gate access. A member keeps a reference to exactly one result.
2. The leader samples a 64-bit bitmap of recently written inode numbers. With fewer than two bits it skips the wait. Otherwise it gathers until all sampled bits are ready or a fixed deadline passes. The initial allowance is 2 ms, subsequently one eighth of the moving mean of successful fence work, capped at 16 ms. Each new sample weighs 25%. The clock comes from the mount. The wait holds neither the head lock nor the commit gate. Hash collisions and stale hints affect only timing. A single client writing several files can trigger a wait.
3. The leader takes head serialization and exclusive gate access, then closes enrollment before cutting. An already flushed caller that misses the batch must establish its own fence. Writers cannot change the covered state during publication. The leader rechecks eligibility in case an earlier commit already completed the work.
4. Keep #809's durability contract. Require a durable covering head before retiring a generation. A suffix including a re-logged overlay takes the journal sync path. Always check the final WAL fence before success. Waiters observe the same success or error. Dropping an unfinished leader fails its group. The bitmap never authorizes a successful reply.

The implementation leaves #809's earlier branch visibility, extra history, exclusive publication interval and downgrade restriction in place. Recover interrupted checkpoints with a checkpoint-aware binary before downgrade. Memory pressure can still force both copies out. Process crashes and synthetic faults do not establish power-cut behavior of a particular drive.

## Verification

[Debug probes](https://github.com/o2alexanderfedin/slicefs/actions/runs/51485292715) and [release probes](https://github.com/o2alexanderfedin/slicefs/actions/runs/51485676219) passed. Unit tests cover a late join, separate outcomes across generations, bounded timing arithmetic and leader failure. Mounted cases cover a kill before fsync, complete checkpoint, partial overwrite, injected exits immediately before and after the head commit call, a shorter surviving WAL and four simultaneous fsyncs followed by SIGKILL. The single-file cases also check a new write across a second kill.

The [release fault harness](https://github.com/o2alexanderfedin/slicefs/blob/c4fdb1fe4172fa19d42e53b433669a3faee2d3eb/.github/workflows/release-812.yml) additionally extends only the injected failure case's gather limit to five seconds and counts exactly three followers. Failure just before head publication must produce EIO for all four callers. After SIGKILL and ordinary-mode reopen every payload must match. No fault hooks or extended delay ship in the implementation.

## Four-way measurement protocol

* Pinned develop `76db4e6f6b66affb665877899e1adf69b84964e5`, #809 `25d562da47c1faa86f4c34e459ba10f6bef5ce77`, batched `9ca42faaaa142cd2c03567ed60e3d1f14db1bde3`. Each experiment builds all three release binaries with locked dependencies. Direct means buffered access to files on the same ext4 partition using the same Python client. Direct has no FUSE or deduplication overhead.
* Eight rounds per concurrency, with each arm appearing twice in each position. Deterministic random data shared by all four arms of each round. Each arm starts with a fresh directory or seeded mount. Four FUSE workers, one disk writer, helper pool off, no periodic commit or GC. Each client creates one file per batch, writes 1 MiB at a time, calls fsync once and closes. Byte equality and EOF are required on every file after read-only remount or direct reopen.
* [Independent arrivals](https://github.com/o2alexanderfedin/slicefs/blob/d117a14648d217bc7c43770429ccb6c41ef4ae74/.github/workflows/bench-812.yml) · [run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51485469900). One or four clients start together and fsync as they finish. Two fresh 128 MiB warmups, four fresh and four repeated 128 MiB batches under different names, alternating ABBA and BAAB. Total 1,280 MiB per trial, including 768 MiB distinct.
* [Aligned arrivals](https://github.com/o2alexanderfedin/slicefs/blob/875b2c65bf551aca0a5c8ed2d85eb0a10e5d8df6/.github/workflows/burst-812.yml) · [run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51485742133). Four clients rendezvous immediately before fsync. Two warmups and eight timed 32 MiB batches, all unique. Timing of fsync starts after the barrier. Compare within each experiment because runner, arrival pattern and size differ.
* Median round throughput divides total class MiB by summed wall time including creation, writes, waiting, fsync and close. Percentiles use nearest rank across individual application fsyncs. These calls can overlap. Small samples make p99 noisy. Per-round speed ratios are paired before taking their median.
* The [counter shim](https://github.com/o2alexanderfedin/slicefs/blob/d117a14648d217bc7c43770429ccb6c41ef4ae74/scripts/fence_counts.c) issues the corresponding Linux syscalls and counts completed libc fsync and fdatasync calls in shared memory. Mounted cases count the daemon, direct counts the client. File and directory fsync are separate. Raw syscalls bypassing libc would be missed. Counts include metadata work and do not equal the number of publications. Commit counts use the daemon's finish log lines during each batch.
* Block flushes use completed flush requests on the parent block device (field 16 of Linux block stat). The partition's written sectors times 512 give device bytes. These counters include unrelated traffic, may reflect merged requests and cannot reveal physical media operations behind the cloud virtual disk. A global sync precedes each trial. Full device accounting ends after unmount and final global sync. Per-class counters exclude that teardown and can shift across boundaries.
