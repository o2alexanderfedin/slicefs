# Local SliceFS write amplification after #807

**Decision. Keep the new mode opt-in.** On fresh content, durable device traffic fell from about 2.01× to 1.02–1.03×. All six paired rounds improved throughput at each concurrency. The price is earlier branch publication and, with four clients, a worse p95 fsync. The result depends on retiring dirty WAL pages before kernel writeback. This is not a hard upper bound.

## New content only

Linux 7.0.0-1024-azure, ext4 root partition, four CPUs, Rust 1.100.1. Device ratios include warmups, teardown and final sync. Rates and fsync times use the four timed batches. Gross and cancelled bytes per logical byte use process counters over the same timed batches.

| Clients | Path | Device × (six-run range) | Gross × | Cancelled × | MiB/s | Fsync p50 / p95 ms |
|---:|---|---:|---:|---:|---:|---:|
| 1 | Direct | 1.0004 (1.0004–1.0004) | 1.000 | 0 | 205.9 | 632 / 642 |
| 1 | develop | 2.0130 (2.0128–2.0135) | 2.014 | 0.007 | 91.8 | 36 / 40 |
| 1 | Checkpoint | 1.0162 (1.0159–1.0166) | 2.022 | 1.007 | 105.1 | 15 / 21 |
| 4 | Direct | 1.0007 (1.0007–1.0008) | 1.000 | 0 | 214.3 | 577 / 631 |
| 4 | develop | 2.0135 (2.0133–2.0141) | 2.014 | 0.007 | 95.6 | 177 / 276 |
| 4 | Checkpoint | 1.0316 (1.0298–1.0411) | 2.023 | 1.001 | 144.7 | 158 / 398 |

Paired median speedup was 14.1% for one writer and 50.7% for four. Four-client device traffic fell 48.8%. The candidate reached 67.5% of direct throughput for four clients. Including warmup and teardown the four-client rates were 225.0, 97.0 and 146.5 MiB/s respectively. Some SliceFS work happens before application fsync, so fsync latency alone cannot compare total cost.

## Mixed content

The full stream contains 768 MiB unique and 512 MiB repeated content. Ratios below one are possible because deduplication avoids rewriting repeated payloads. Class rates exclude warmups. Full-stream measures include them and teardown.

| Clients | Path | Fresh MiB/s | Duplicate MiB/s | Full MiB/s | Full device × |
|---:|---|---:|---:|---:|---:|
| 1 | Direct | 206.7 | 207.1 | 212.0 | 1.0004 |
| 1 | develop | 96.1 | 191.6 | 120.1 | 1.6079 |
| 1 | Checkpoint | 114.3 | 287.8 | 151.8 | 0.6110 |
| 4 | Direct | 219.1 | 214.9 | 223.6 | 1.0007 |
| 4 | develop | 99.3 | 197.0 | 123.6 | 1.6084 |
| 4 | Checkpoint | 151.3 | 549.7 | 214.9 | 0.6338 |

Four-writer fresh p95 fsync rose from 271 to 408 ms. Duplicate p95 fell from 140 to 56 ms. The median of the largest post-batch journal sizes went from 1,280 MiB to about 7 MiB at four clients and to 108 bytes at one. These are samples after fences, not peak storage requirements. The exclusive gate is a plausible reason for the fresh tail. Measure gate wait and commit phases before adjusting coalescing.

Both timing steps printed VERIFIED 36. The mixed workflow is red because its separate initial recovery step treated ENOTCONN at close after intentionally killing the daemon as a failure. The corrected [debug](https://github.com/o2alexanderfedin/slicefs/actions/runs/51477590888) and [release](https://github.com/o2alexanderfedin/slicefs/actions/runs/51478523595) runs passed all six probes.

[Raw observations and analysis script](https://github.com/o2alexanderfedin/slicefs/tree/3de15e16daf011b320030b1189ae78f437f927a8/docs/research/checkpoint-809/) — run `python3 summarize.py mixed.jsonl unique.jsonl`. Depth 0 is direct, 1 is develop and 2 is the opt-in candidate.

## Why there are two writes

1. Why does new, incompressible content cost roughly twice its length? The daemon writes both a per-operation journal and packed objects.
2. Why does the journal contain payload? A process can disappear after an acknowledged write while the dirty extent still has no durable object reference.
3. Why does payload reach the device even when objects are ready? Ordinary fsync fences the replay log. The Linux writeback hint from #807 can also submit pages early.
4. Why can't we just truncate at flush? Packs alone cannot reconstruct the namespace, file layout or intervening operations. A cut may also have re-logged extents after it.
5. What makes the first copy redundant? A durable branch head that covers exactly the old generation, names durable objects, and preserves an unambiguous recovery position. This condition is stronger than observing that a pack was written.

## Implementation and recovery contract

Use `SLICEFS_CHECKPOINT_FSYNC=1` on an experimental local directory mount with the per-op WAL. It changes visibility. Large file fsync can publish the entire branch, adding history and exposing other files' changes to followers. Mutations wait through publication. Leave it off for ordinary semantics. No change requested to the remote protocol.

The daemon still appends payload to the regular file on the write path. It suppresses the proactive writeback hint below 256 MiB in this mode. These pages are reclaimable through normal kernel writeback. There is no reservation of 256 MiB or promise that the kernel will wait. At 8 MiB of journal file length with unsynced records, file fsync can request a commit after file flush. It acquires head serialization then the exclusive gate, rechecks eligibility, commits and fences the remaining WAL. Small journals and directory fences retain normal syncing. Other commits can also retire an eligible generation.

| Interruption or hazard | Required behavior |
|---|---|
| Daemon dies before publication | Old head plus ordinary WAL replay. As before, power loss may discard un-fsynced writes. |
| Suffix at the cut, including relogged dirty data, or failure state | Require the existing journal sync before advancing the head. No skipping an uncovered byte. |
| Exact cut | Drain queued records. Require the exact next LSN, enabled mode, no active sync and healthy journal. Use the existing object and head durability sequence. |
| Head durable, old journal still present | Replay from the matching journal ID's exclusive covered position. If the surviving valid prefix ends earlier, raise the floor before issuing user LSNs, even with the option off. Otherwise a second crash could skip a new write as already covered. |
| Concurrent append during publication | Recheck under journal lock. Preserve a suffix via the normal note, sync and prefix removal path. |
| Replacement | Install a synced temporary generation with the floor and owner note, rename it and sync the directory. Failed installation leaves a broken journal and requires reopen. An error can occur after the head is already committed. |

**Rollback restriction.** After an interrupted checkpoint, recover with the new binary before downgrading. Older binaries do not implement the short-journal floor repair. This is an experimental mode, unsuitable for unattended mixed-version deployment.

## Alternatives

Dropping payload from per-op records or using a volatile log alone loses the process-restart guarantee. An extra fsync of the original WAL preserves safety but forces the second write. A stronger long-stream solution would make replay and permanent storage share immutable extents. Persist the referenced pack ranges before the replay manifest, pin those ranges across GC and recovery, then atomically hand ownership to the published head. That requires its own recovery protocol for partial writes, overwrites, abandoned packs and older readers. A CPU or memory bounded worker pool alone cannot remove the redundant bytes.

## Reproduction and scope

[Issue #808](https://github.com/o2alexanderfedin/slicefs/issues/808) · [PR #809](https://github.com/o2alexanderfedin/slicefs/pull/809) · [previous baseline](https://github.com/o2alexanderfedin/slicefs/blob/fe356b4c8888398d1dad8bdc45830d186db3ea69/docs/research/wal-807/README.md)

* Baseline `76db4e6f6b66affb665877899e1adf69b84964e5`, implementation `25d562da47c1faa86f4c34e459ba10f6bef5ce77`. The mixed workflow's seven changed Rust files were checked against the PR by blob SHA. The unique run branched directly from the implementation.
* [Unique workflow](https://github.com/o2alexanderfedin/slicefs/blob/63f356d49425d3bbbb73001bdd5b9e8b3501da90/.github/workflows/unique-wal.yml) and [run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51477668734). [Mixed workflow](https://github.com/o2alexanderfedin/slicefs/blob/616a127f9cdafe4daab88e37231c6ea02c6d12b3/.github/workflows/covered-wal.yml) and [run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51477164022). Use the scripts in those revisions. For mixed timings invoke the measure step alone. Use the corrected recovery probes below for fault testing.
* Each workflow builds both locked release binaries and uses the same runner and filesystem for all three arms. Compare within each workflow. Direct means normal buffered file creation on the backing filesystem, without FUSE, using the same Python client. No O_DIRECT. SliceFS uses four workers, one disk writer, IO pool off, GC and periodic commit disabled. Each trial starts on a fresh store or empty directory.
* Six permutations, reversed at four clients. Same deterministic random bytes in each paired round. A batch writes 128 MiB split equally across clients, in 1 MiB requests with one fsync then close per file. Two distinct batches warm the mount. Unique adds four fresh batches. Mixed adds four fresh and four identical-content batches at new paths in alternating ABBA/BAAB order. Each output is checked byte for byte including EOF after read-only remount or direct reopen.
* Throughput is the median of six round rates. Per-class rates divide 512 MiB by summed wall times including open, writes, fsync and close. Total rates include warmup and writer teardown. Verification and global sync are outside timers. Paired ratios divide candidate by develop within each round before taking the median. Fsync percentiles pool individual timed calls with nearest rank for p95.
* Device amplification divides the backing partition's sector delta × 512 through teardown and final global sync by logical bytes including warmups. This includes filesystem metadata and unrelated runner traffic. It does not measure SSD internal writes. Per-batch disk deltas can shift across fences. Gross and cancelled counters come from /proc/PID/io during the batch (daemon for mounts, client for direct). They cannot establish physical writes on their own.

## Recovery evidence

[Throwaway fault instrumentation](https://github.com/o2alexanderfedin/slicefs/blob/87b5a819aeea99249ba65cf2ce38e3fe80e12fef/.github/workflows/cut-faults.yml) · [test script](https://github.com/o2alexanderfedin/slicefs/blob/87b5a819aeea99249ba65cf2ce38e3fe80e12fef/scripts/cut_faults.py) · [passing run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51477590888)

All six debug-build probes passed on disposable stores. They cover SIGKILL before fsync, after a successful fence, after an overwrite and fence, injected exits immediately before and after the head commit call, and replacement with the shorter valid startup journal after a successful fence. Each checks recovered bytes, appends another file with checkpoints off, kills the daemon again and verifies both files on the second reopen. The harness permits descriptor-close disconnects only after confirming the expected exit. No exit hooks ship in the PR.

These tests do not establish power-cut safety on physical hardware. Test torn writes, actual device flush failures, full disks, concurrent GC, lease changes, memory pressure and long streams before rollout. A checkpoint can grow history, raise GC work and leave extra objects on a failed commit. Keep free space for both copies plus metadata and journal replacement. There is no guaranteed one-copy bound.
