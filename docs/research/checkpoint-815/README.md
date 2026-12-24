# Local checkpoint overlap experiment (#815)

**Decision: keep the overlap opt-in.** Faster aggregate writes do not establish lower fsync latency. For workloads sensitive to the tail, keep the #809 checkpoint path. The normal mount default remains unchanged.

## Findings

Four independent series, 100 fresh stores per series. In the final locked run with four writers and new bytes, the candidate reached 343.45 MiB/s versus 329.55 for #809 and 331.05 for #812. The median paired gain over #809 was 3.6% (10/10 rounds faster). The p50/p95/p99 fsync times changed from 15.556/45.912/58.257 ms to 25.901/51.129/57.001 ms. The p95 regression was present in all four series. On the slower retry host, p95 rose from 404 to 584 ms even as paired throughput improved 20%. #812 had the lowest p99 of the three checkpoint variants in the final four-writer fresh run, without a consistent advantage in earlier runs.

The candidate reduces exclusive hold time (28.308 to 3.380 ms median) but holds the head lock across the preliminary I/O. New writes can enter during that period. More callers queue behind a publisher, with 47 instead of 70 completed cuts in fresh groups. Head wait p95 reached 44.039 ms. Some entries only rechecked an already completed cut. Shorter exclusive sections therefore do not translate directly into earlier replies. A possible next experiment is a bounded pre-seal triggered by the writer before the first fsync, still followed by the same mandatory final fence. Do not add another timer to these measurements.

The final four-writer mixed stream recorded 2,614 successful backing sync calls for #815 versus 2,980 for #809, and 0.6365 vs 0.6454 device bytes per logical byte. There is no comparable new gain in the single-writer case. Four-writer read-and-compare rates were 733.9 vs 734.6 MiB/s. GC was 389.1 vs 387.6 ms. Guest flush counters read zero on that VM and ten per arm on the slower retry VM. No claim about physical device flush counts follows.

## What changed

The candidate is [#821](https://github.com/o2alexanderfedin/slicefs/pull/821). Use both `SLICEFS_CHECKPOINT_FSYNC=1` and `SLICEFS_CHECKPOINT_OVERLAP=1` on a local writable per-operation WAL mount. Unset the second variable to fall back to #809.

1. The FUSE flush completes its ordinary shared request. A checkpoint requester snapshots the failure generation, takes the head lock, then rechecks the threshold. Another callback may have retired the journal.
2. The existing callback thread takes a shared gate for the early flush. Writer::flush detaches immutable small and ordinary packs in turn. Its sequence boundary includes earlier in-flight uploads. Detachment releases the open-pack locks before I/O. Concurrent requests can still append. Existing reader visibility, writer lease, in-progress origin tracking, retained buffers and slot waits apply. There is no extra queue or worker. Keep the 32 MiB ordinary pack setting, existing small and large classes and backpressure. The ordinary/small path has at most two open buffers plus the configured seal slots, with separate large-object limits. Retries can copy a pack to stamp a new origin. This is not a bound on total process RSS.
3. Release the shared gate before acquiring the exclusive gate. Recheck shutdown and the threshold. Fence all suffix packs including the last partial pack. Return an error before switching generations if this fails. Run the existing cut begin and finish (streamed manifests, metadata, referenced objects, covered WAL position and head publication). Retain the exclusive gate through publication and the final WAL fence for relogged records. No early success, new on-disk format, change to recovery floor or change to GC ownership.
4. A failed checkpoint increments an in-memory generation while serialized. Other participating requests that sampled the old generation fail. A fresh request can retry. A lock-state assertion checks the checkpoint reply path.

### Why a one-shot out-of-space error was permanent

The first [fault run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51520707467) returned EIO to all three waiters, then EIO on retry. The second flush could not rewrite its retained pack because SharedDir rejected new writes. The handle was marked broken by a single sync failure. This broad rule protects ambiguous publication failures. Here the sync was on an exclusively owned temporary inode before any rename, so no reader could have observed the failed pack. The fix distinguishes StorageFull only there. Propagate the error, discard the private file, retain the sealed data and use a fresh inode on retry. Never resync the suspect inode or reset a broken flag set by another writer. Directory sync failures, other I/O errors, and failures of published state remain fatal to the handle. The private-stage fix applies to the disk backend independently of the experimental scheduling flag.

[Final fault workflow](https://github.com/o2alexanderfedin/slicefs/actions/runs/51523043482) and [instrumentation](https://github.com/o2alexanderfedin/slicefs/tree/3215da67aa3c10477368616e8c959e105adcba3e) ran 18 SharedDir, 31 seal and 2 reply-lock tests. They cover a stalled prefix, concurrent append, failed suffix, retry and a sticky directory failure. On FUSE the disposable build exits on both sides of head publication, exercises overlays, short journal recovery, four writers, GC alongside writes, and another recovery after appending. A barrier aligns three fsync requests and a shim fails one real regular-file sync with ENOSPC. All three calls failed. Retry succeeded and bytes survived two recoveries. The GC probe saw zero damaged or missing objects. These are process and injected-fault tests, not a power-loss test or proof about a device cache.

[Combined strict lint and storage checks](https://github.com/o2alexanderfedin/slicefs/actions/runs/51523101947) also passed with the first-party lint cleanup from #820 applied in a disposable tree.

## Matched controls

Within each independent Ubuntu Actions job, build release binaries from pinned source trees and use one ext4 filesystem on Linux 7.0.0-1024-azure. Direct is ordinary local file access, without O_DIRECT. The other arms use FUSE, four daemon workers, one disk writer, 64 MiB disk staging setting, helper pool off, periodic commits and GC off during measurement. Each job rotates all five positions twice per concurrency, alternating forward/reverse and ABBA/BAAB label order. Per fresh store, two 128 MiB warmups are followed by four new and four repeated 128 MiB groups. Each group writes distinct files in 1 MiB requests from the same seeded corpus and calls fsync once per writer. Across ten rounds that yields 40 or 160 measured calls per data category and arm. A direct file fsync does not separately fence its containing directory. Direct is an API-workload control, not a guarantee of identical namespace recovery.

| Arm | Pinned source | Mode |
|---|---|---|
| direct | host | Python unbuffered writes and os.fsync |
| develop | b7c81487e235ce4264dcd2753d362bf7547bc443 | Includes #809 with checkpoint mode off |
| #809 | 25d562da47c1faa86f4c34e459ba10f6bef5ce77 | Checkpoint on |
| #812 | 2552dbb13cc2373d515540b264e014ece794dc88 | Checkpoint and adaptive gathering |
| #815 | See series below | Checkpoint and overlap, without #812 gathering |

| Series | Candidate | Workflow and harness |
|---|---|---|
| first | 0193aeb2b3532ff62c867a79f28fcbf344960407 | [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51520581867) · [source](https://github.com/o2alexanderfedin/slicefs/tree/08290f1348c8ebd4762caebf17a5df13a6754da1) |
| repeat | 0193aeb2b3532ff62c867a79f28fcbf344960407 | [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51520927985) · [source](https://github.com/o2alexanderfedin/slicefs/tree/fac1cbdb70ec1cc6c6400b0d237937435779b9e7) |
| retry | 88e299d4eb2ac171f2bda5556f8839bac9cdd985 adds ENOSPC handling | [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51521220445) · [source](https://github.com/o2alexanderfedin/slicefs/tree/241665dd0aef3c39ecfb62236fafaef31c07436f) |
| locked | 6ac35e891187016be46c058145bbf5ede4f4015f final gate ownership | [Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51523052690) · [source](https://github.com/o2alexanderfedin/slicefs/tree/35e5e46ae2fe78ce7870274f0b85a0067649e238) |

Compare only arms in the same job. The target hardware was not available. These independent VMs include substantially different direct speeds. Re-run the pinned workflow on the deployment disk before making a default decision.

## Reading the tables

- MiB/s is the median of ten per-round logical rates including write, fsync and close. Paired gains are the median of within-round ratios. Latencies use nearest ranks of individual calls, pooled within a job. Single-writer p99 is the maximum of only 40 samples. `dup` reuses data in new files.
- The temporary trace measures head-lock wait, exclusive gate wait, their per-entry sum and exclusive hold in ms. First records the combined wait only. Measurement ends just before logging and unlocking. Gate entries include waiters that find the cut covered. #812 followers need not enter the gate. Gathering and shared I/O are outside the wait metric. Cuts count logged completions. Tiny sub-microsecond times round to zero.
- WA is the median filesystem block-device sector delta divided by all logical bytes, from after mount through unmount and host sync. This includes warmups, 60% unique bytes and 40% duplicate bytes. Below 1 is possible. It includes other device traffic and is not NAND amplification. The mount's preexisting setup and later readback/GC are excluded.
- Successful libc fsync (file/directory) and fdatasync calls are counted via LD_PRELOAD in the daemon or direct process across ten stores including warmups and teardown. Device flushes use Linux parent block stat field 16, including any host sync effects. A zero counter does not imply zero hardware barriers. The VM cannot report actual physical drive flushes, internal writes or FUA. Subtracting file syncs from device flushes is invalid.
- RSS is median VmHWM before unmount. Direct measures the Python driver including the corpus, SliceFS measures the daemon only. Compare memory only between daemons. Read+compare is a remount, warm-cache verification loop including Python comparison. GC is CLI wall time on these mostly live stores. The last three series verified every file again after GC. This is not a cold read or a garbage-heavy reclamation benchmark.

Rebuild the tables with `python3 summarize.py locked.jsonl retry.jsonl repeat.jsonl first.jsonl`. Each row records one store, including individual fsync seconds, gate nanoseconds, logical order, I/O counters and teardown. The scripts and workflow are retained at the immutable source links above.

## locked

### 1 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 394.97 | 272.602 | 333.059 | 334.736 | 40 | – | – | – | – | – | 0 |
| new | develop | 162.38 | 1.882 | 2.461 | 2.809 | 40 | – | – | – | – | – | 0 |
| new | #809 | 161.19 | 12.529 | 13.464 | 13.704 | 40 | 0.000 | 0.000 | 0.000 | 11.895 | 12.378 | 40 |
| new | #812 | 160.61 | 12.573 | 13.756 | 13.929 | 40 | 0.000 | 0.000 | 0.000 | 11.917 | 12.943 | 40 |
| new | #815 | 160.69 | 12.629 | 14.007 | 15.545 | 40 | 0.000 | 0.000 | 0.000 | 10.142 | 10.891 | 40 |
| dup | direct | 395.43 | 283.432 | 329.391 | 335.014 | 40 | – | – | – | – | – | 0 |
| dup | develop | 209.98 | 2.041 | 6.275 | 10.595 | 40 | – | – | – | – | – | 0 |
| dup | #809 | 211.83 | 11.394 | 16.108 | 20.790 | 40 | 0.000 | 0.000 | 0.000 | 10.562 | 10.835 | 40 |
| dup | #812 | 211.32 | 11.290 | 16.577 | 20.122 | 40 | 0.000 | 0.000 | 0.000 | 10.433 | 11.013 | 40 |
| dup | #815 | 210.17 | 11.343 | 16.140 | 20.715 | 40 | 0.000 | 0.000 | 0.000 | 10.561 | 10.924 | 40 |

new #815 vs #809, median paired throughput -0.4%, faster in 3/10, smaller maximum fsync in 5/10.

dup #815 vs #809, median paired throughput -0.6%, faster in 3/10, smaller maximum fsync in 4/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0004 | 1042.0 | 100 | 0 | 0 | 0 | 5212.5 | – |
| develop | 1.6081 | 84.2 | 300 | 554 | 120 | 0 | 794.5 | 196.8 |
| #809 | 0.6112 | 116.2 | 750 | 1234 | 0 | 0 | 794.5 | 390.0 |
| #812 | 0.6111 | 116.3 | 750 | 1238 | 0 | 0 | 793.3 | 390.1 |
| #815 | 0.6111 | 116.2 | 750 | 1234 | 0 | 0 | 798.5 | 393.0 |

### 4 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 394.33 | 290.751 | 349.940 | 351.219 | 160 | – | – | – | – | – | 0 |
| new | develop | 194.49 | 74.211 | 201.350 | 251.884 | 160 | – | – | – | – | – | 0 |
| new | #809 | 329.55 | 15.556 | 45.912 | 58.257 | 160 | 0.000 | 6.931 | 27.478 | 28.308 | 37.929 | 70 |
| new | #812 | 331.05 | 18.636 | 45.876 | 48.566 | 160 | 0.000 | 7.478 | 7.479 | 28.901 | 33.730 | 77 |
| new | #815 | 343.45 | 25.901 | 51.129 | 57.001 | 160 | 44.039 | 4.856 | 44.040 | 3.380 | 21.339 | 47 |
| dup | direct | 396.24 | 288.864 | 349.665 | 351.125 | 160 | – | – | – | – | – | 0 |
| dup | develop | 399.97 | 17.349 | 132.633 | 136.622 | 160 | – | – | – | – | – | 0 |
| dup | #809 | 421.65 | 15.669 | 40.736 | 48.889 | 160 | 19.123 | 8.275 | 19.123 | 11.630 | 24.071 | 40 |
| dup | #812 | 421.47 | 16.183 | 36.274 | 49.582 | 160 | 0.000 | 8.009 | 8.009 | 12.592 | 22.015 | 40 |
| dup | #815 | 419.39 | 15.900 | 38.900 | 55.026 | 160 | 17.768 | 6.006 | 17.768 | 0.001 | 15.671 | 41 |

new #815 vs #809, median paired throughput +3.6%, faster in 10/10, smaller maximum fsync in 2/10.

dup #815 vs #809, median paired throughput -1.2%, faster in 2/10, smaller maximum fsync in 4/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0007 | 1042.0 | 400 | 0 | 0 | 0 | 6402.2 | – |
| develop | 1.6088 | 127.1 | 300 | 561 | 372 | 0 | 743.2 | 198.5 |
| #809 | 0.6454 | 127.3 | 1053 | 1706 | 221 | 0 | 734.6 | 387.6 |
| #812 | 0.6386 | 127.7 | 1098 | 1777 | 175 | 0 | 733.0 | 390.3 |
| #815 | 0.6365 | 127.6 | 917 | 1527 | 170 | 0 | 733.9 | 389.1 |

## retry

### 1 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 196.94 | 651.466 | 654.376 | 676.489 | 40 | – | – | – | – | – | 0 |
| new | develop | 89.05 | 40.144 | 43.269 | 44.301 | 40 | – | – | – | – | – | 0 |
| new | #809 | 93.95 | 15.785 | 28.490 | 215.845 | 40 | 0.000 | 0.000 | 0.000 | 14.944 | 27.975 | 40 |
| new | #812 | 93.39 | 15.834 | 18.018 | 127.849 | 40 | 0.000 | 0.000 | 0.000 | 14.867 | 17.315 | 40 |
| new | #815 | 94.1 | 15.764 | 19.304 | 209.511 | 40 | 0.000 | 0.000 | 0.001 | 9.233 | 12.163 | 40 |
| dup | direct | 197.32 | 651.433 | 654.646 | 658.207 | 40 | – | – | – | – | – | 0 |
| dup | develop | 178.65 | 63.595 | 84.325 | 88.138 | 40 | – | – | – | – | – | 0 |
| dup | #809 | 240.19 | 10.284 | 15.427 | 121.185 | 40 | 0.000 | 0.000 | 0.000 | 9.518 | 12.007 | 40 |
| dup | #812 | 240.44 | 10.256 | 15.456 | 18.952 | 40 | 0.000 | 0.000 | 0.000 | 9.511 | 10.583 | 40 |
| dup | #815 | 239.51 | 10.447 | 73.028 | 318.558 | 40 | 0.000 | 0.000 | 0.000 | 9.512 | 72.217 | 40 |

new #815 vs #809, median paired throughput -0.8%, faster in 5/10, smaller maximum fsync in 6/10.

dup #815 vs #809, median paired throughput -0.8%, faster in 4/10, smaller maximum fsync in 5/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0004 | 1042.1 | 100 | 0 | 0 | 10 | 3529.4 | – |
| develop | 1.608 | 84.3 | 300 | 554 | 120 | 10 | 831.3 | 185.4 |
| #809 | 0.6111 | 116.6 | 750 | 1227 | 0 | 10 | 831.7 | 395.8 |
| #812 | 0.6111 | 116.3 | 750 | 1229 | 0 | 10 | 830.0 | 395.1 |
| #815 | 0.6111 | 116.2 | 750 | 1232 | 0 | 10 | 828.2 | 404.6 |

### 4 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 203.43 | 561.879 | 643.678 | 660.827 | 160 | – | – | – | – | – | 0 |
| new | develop | 94.1 | 122.556 | 270.751 | 296.148 | 160 | – | – | – | – | – | 0 |
| new | #809 | 130.81 | 162.252 | 404.199 | 665.530 | 160 | 0.000 | 229.423 | 229.424 | 151.448 | 188.632 | 118 |
| new | #812 | 130.3 | 206.388 | 401.430 | 431.299 | 160 | 0.000 | 234.859 | 234.859 | 166.153 | 191.384 | 95 |
| new | #815 | 154.34 | 393.089 | 584.359 | 602.673 | 160 | 575.742 | 179.309 | 575.742 | 0.001 | 16.136 | 42 |
| dup | direct | 202.98 | 569.264 | 645.356 | 649.162 | 160 | – | – | – | – | – | 0 |
| dup | develop | 187.66 | 70.134 | 135.902 | 161.692 | 160 | – | – | – | – | – | 0 |
| dup | #809 | 459.27 | 16.293 | 45.901 | 56.072 | 160 | 24.503 | 8.273 | 24.503 | 10.772 | 38.407 | 41 |
| dup | #812 | 467.45 | 22.946 | 73.969 | 142.214 | 160 | 0.000 | 4.218 | 4.218 | 11.047 | 52.241 | 40 |
| dup | #815 | 467.8 | 24.931 | 52.925 | 60.652 | 160 | 41.237 | 4.796 | 41.237 | 0.001 | 14.544 | 40 |

new #815 vs #809, median paired throughput +20.0%, faster in 10/10, smaller maximum fsync in 2/10.

dup #815 vs #809, median paired throughput -0.2%, faster in 4/10, smaller maximum fsync in 1/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0007 | 1042.1 | 400 | 0 | 0 | 10 | 4660.9 | – |
| develop | 1.6086 | 101.9 | 300 | 556 | 290 | 10 | 789.1 | 184.2 |
| #809 | 0.6371 | 154.9 | 1326 | 2122 | 164 | 10 | 795.8 | 377.4 |
| #812 | 0.6329 | 154.3 | 1189 | 1907 | 87 | 10 | 797.3 | 380.9 |
| #815 | 0.6321 | 155.9 | 881 | 1457 | 101 | 10 | 798.4 | 404.4 |

## repeat

### 1 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 395.96 | 269.229 | 312.618 | 325.233 | 40 | – | – | – | – | – | 0 |
| new | develop | 161.73 | 2.237 | 2.981 | 3.738 | 40 | – | – | – | – | – | 0 |
| new | #809 | 160.64 | 12.866 | 14.209 | 15.057 | 40 | 0.000 | 0.000 | 0.000 | 12.228 | 13.528 | 40 |
| new | #812 | 157.94 | 12.982 | 14.991 | 15.351 | 40 | 0.000 | 0.000 | 0.000 | 12.294 | 13.799 | 40 |
| new | #815 | 160.44 | 12.897 | 14.675 | 15.015 | 40 | 0.000 | 0.000 | 0.000 | 10.206 | 10.724 | 40 |
| dup | direct | 393.89 | 275.043 | 325.106 | 326.767 | 40 | – | – | – | – | – | 0 |
| dup | develop | 221.04 | 2.390 | 5.711 | 8.954 | 40 | – | – | – | – | – | 0 |
| dup | #809 | 222.42 | 11.364 | 17.134 | 20.607 | 40 | 0.000 | 0.000 | 0.000 | 10.505 | 12.843 | 40 |
| dup | #812 | 215.07 | 11.768 | 16.855 | 19.728 | 40 | 0.000 | 0.000 | 0.000 | 10.698 | 12.559 | 40 |
| dup | #815 | 220.95 | 11.440 | 16.816 | 19.574 | 40 | 0.000 | 0.000 | 0.000 | 10.583 | 12.928 | 40 |

new #815 vs #809, median paired throughput -0.4%, faster in 4/10, smaller maximum fsync in 5/10.

dup #815 vs #809, median paired throughput -0.7%, faster in 3/10, smaller maximum fsync in 5/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0004 | 1042.1 | 100 | 0 | 0 | 0 | 2219.0 | – |
| develop | 1.6079 | 83.8 | 300 | 551 | 120 | 0 | 745.2 | 201.4 |
| #809 | 0.6109 | 116.3 | 750 | 1229 | 0 | 0 | 744.0 | 402.3 |
| #812 | 0.6109 | 116.5 | 750 | 1234 | 0 | 0 | 739.5 | 408.8 |
| #815 | 0.6109 | 116.5 | 750 | 1233 | 0 | 0 | 742.8 | 401.9 |

### 4 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 395.87 | 289.225 | 335.368 | 349.505 | 160 | – | – | – | – | – | 0 |
| new | develop | 194.48 | 57.445 | 137.394 | 150.447 | 160 | – | – | – | – | – | 0 |
| new | #809 | 317.69 | 19.720 | 46.035 | 49.825 | 160 | 14.595 | 5.648 | 14.610 | 20.679 | 40.427 | 76 |
| new | #812 | 320.91 | 22.104 | 48.832 | 56.406 | 160 | 0.000 | 5.515 | 5.516 | 27.746 | 40.840 | 72 |
| new | #815 | 338.42 | 28.151 | 55.479 | 62.377 | 160 | 45.306 | 4.709 | 45.306 | 3.842 | 22.342 | 50 |
| dup | direct | 395.61 | 287.783 | 342.901 | 347.279 | 160 | – | – | – | – | – | 0 |
| dup | develop | 399.35 | 16.509 | 121.122 | 141.492 | 160 | – | – | – | – | – | 0 |
| dup | #809 | 420.99 | 16.079 | 36.970 | 54.509 | 160 | 21.589 | 7.944 | 21.589 | 11.827 | 20.464 | 40 |
| dup | #812 | 426.82 | 16.961 | 36.094 | 48.019 | 160 | 0.000 | 7.895 | 7.895 | 12.928 | 19.300 | 40 |
| dup | #815 | 422.1 | 15.999 | 36.501 | 51.085 | 160 | 19.026 | 6.122 | 19.026 | 3.937 | 17.031 | 41 |

new #815 vs #809, median paired throughput +5.4%, faster in 10/10, smaller maximum fsync in 0/10.

dup #815 vs #809, median paired throughput +0.8%, faster in 6/10, smaller maximum fsync in 4/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0007 | 1042.1 | 400 | 0 | 0 | 0 | 2219.8 | – |
| develop | 1.6086 | 127.4 | 300 | 550 | 384 | 0 | 708.9 | 200.7 |
| #809 | 0.6412 | 127.5 | 1113 | 1824 | 208 | 0 | 689.5 | 408.2 |
| #812 | 0.6384 | 127.8 | 1052 | 1708 | 188 | 0 | 699.6 | 400.4 |
| #815 | 0.6377 | 127.5 | 953 | 1570 | 169 | 0 | 693.1 | 400.6 |

## first

### 1 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 396.26 | 281.222 | 323.309 | 326.458 | 40 | – | – | – | – | – | 0 |
| new | develop | 166.17 | 2.547 | 3.586 | 7.073 | 40 | – | – | – | – | – | 0 |
| new | #809 | 163.95 | 12.740 | 14.334 | 14.823 | 40 | – | – | 0.000 | 12.133 | 13.079 | 40 |
| new | #812 | 163.77 | 12.935 | 15.107 | 15.758 | 40 | – | – | 0.000 | 12.291 | 14.317 | 40 |
| new | #815 | 164.03 | 12.795 | 14.510 | 15.603 | 40 | – | – | 0.000 | 10.083 | 10.994 | 40 |
| dup | direct | 395.07 | 269.724 | 323.147 | 326.091 | 40 | – | – | – | – | – | 0 |
| dup | develop | 227.12 | 2.676 | 5.279 | 9.009 | 40 | – | – | – | – | – | 0 |
| dup | #809 | 227.14 | 11.020 | 16.472 | 18.740 | 40 | – | – | 0.000 | 10.304 | 13.173 | 40 |
| dup | #812 | 226.39 | 11.322 | 16.646 | 18.948 | 40 | – | – | 0.000 | 10.567 | 12.660 | 40 |
| dup | #815 | 226.01 | 11.591 | 16.606 | 18.588 | 40 | – | – | 0.000 | 10.403 | 12.544 | 40 |

new #815 vs #809, median paired throughput +0.3%, faster in 7/10, smaller maximum fsync in 3/10.

dup #815 vs #809, median paired throughput -0.1%, faster in 4/10, smaller maximum fsync in 5/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0004 | 922.8 | 100 | 0 | 0 | 0 | – | – |
| develop | 1.6079 | 84.3 | 300 | 560 | 120 | 0 | – | – |
| #809 | 0.6109 | 116.4 | 750 | 1234 | 0 | 0 | – | – |
| #812 | 0.6109 | 116.1 | 750 | 1228 | 0 | 0 | – | – |
| #815 | 0.6109 | 116.2 | 750 | 1233 | 0 | 0 | – | – |

### 4 writer(s)

| Data | Arm | MiB/s | fsync p50 ms | p95 | p99 | n | head p95 ms | gate wait p95 ms | combined wait p95 ms | hold p50 ms | hold p95 ms | cuts |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| new | direct | 394.1 | 289.487 | 347.854 | 351.522 | 160 | – | – | – | – | – | 0 |
| new | develop | 193.84 | 64.745 | 159.384 | 205.289 | 160 | – | – | – | – | – | 0 |
| new | #809 | 324.97 | 18.505 | 45.963 | 57.732 | 160 | – | – | 6.623 | 25.848 | 36.240 | 77 |
| new | #812 | 326.72 | 22.001 | 46.736 | 55.615 | 160 | – | – | 6.172 | 27.126 | 38.821 | 75 |
| new | #815 | 340.92 | 25.811 | 54.406 | 62.710 | 160 | – | – | 43.913 | 4.120 | 22.585 | 51 |
| dup | direct | 395.1 | 289.656 | 345.486 | 348.188 | 160 | – | – | – | – | – | 0 |
| dup | develop | 405.51 | 25.359 | 121.188 | 128.865 | 160 | – | – | – | – | – | 0 |
| dup | #809 | 427.66 | 15.704 | 36.208 | 56.493 | 160 | – | – | 20.243 | 11.299 | 20.786 | 40 |
| dup | #812 | 431.85 | 16.413 | 35.784 | 56.316 | 160 | – | – | 7.165 | 12.852 | 17.837 | 40 |
| dup | #815 | 426.27 | 15.815 | 37.148 | 51.047 | 160 | – | – | 22.998 | 10.290 | 19.830 | 40 |

new #815 vs #809, median paired throughput +3.8%, faster in 9/10, smaller maximum fsync in 1/10.

dup #815 vs #809, median paired throughput -0.3%, faster in 4/10, smaller maximum fsync in 7/10.

| Arm | WA | peak RSS MiB | fsync files | fsync dirs | fdatasync | block flushes | read+compare MiB/s | GC ms |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| direct | 1.0007 | 922.8 | 400 | 0 | 0 | 0 | – | – |
| develop | 1.6085 | 127.4 | 300 | 546 | 354 | 0 | – | – |
| #809 | 0.6438 | 127.7 | 1113 | 1813 | 211 | 0 | – | – |
| #812 | 0.6354 | 127.4 | 1074 | 1739 | 168 | 0 | – | – |
| #815 | 0.6384 | 127.6 | 948 | 1567 | 172 | 0 | – | – |

