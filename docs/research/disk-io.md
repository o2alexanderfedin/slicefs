# Local disk I/O in SliceFS

23 December 2026 · [develop 14d1acdd](https://github.com/o2alexanderfedin/slicefs/tree/14d1acddba19b865fc15a2d6f202825cf9c66880) · Unix SharedDir, format 11

## Decision

Keep positional reads through the kernel page cache. Move descriptor retirement off the cache lock, share hits, and serialize cold opens only among colliding keys. Overlap the private stage of independent full pack writes within an explicit depth and byte budget. Keep the public change of the pack namespace serialized and durable. Begin at depth one by default, compare two on SSDs. Preserve the existing journal, snapshot and value protocols.

[PR #801](https://github.com/o2alexanderfedin/slicefs/pull/801) is separate. Its engine already applies parallel first-range fetches, CPU preparation and ordinary upload overlap to both directory and S3 stores when enabled. Its S3 window cache does not serve local files. This change is based directly on develop, works without that PR, and does not introduce another set of worker threads. The storage layer is below the engine in the dependency graph. Admission here limits concurrent calls from request, GC and upload threads that already exist. Raising the limit alone cannot parallelize a single blocking caller.

## Where work is serialized

| Path at the reviewed commit | Observation | Implication |
|---|---|---|
| [shared_dir.rs L204–250](../../crates/storage/src/shared_dir.rs) | Every cache hit scans and mutates a 64-entry LRU under one mutex. A successful cold open and every 64th lookup scan link counts while holding that mutex. | A delayed metadata lookup blocks unrelated cached readers. A simultaneous miss can open the same file twice. |
| SharedDir::read | FileExt::read_at already runs outside the mutex, retries interruptions and respects short EOF. | No seek lock to remove. Extra userspace read-ahead can duplicate the page cache. Keep engine grouping and verification. |
| SharedDir::write_pack | One process-local mutex covers opening a locked temporary file, the data write, its sync, the cross-process pack lock, collision checks, directory creation, both renames and directory sync. | Independent temporary files cannot progress together, even when the storage device can overlap writes. |
| [local.rs](../../crates/storage/src/local.rs) | new_locked uses exclusive creation, file locking and an inode check. remove_dead skips live parts. | Keep locks through publication. Duplicate keys must not overwrite each other or unlink a peer's live temporary file. |
| [journal.rs](../../crates/storage/src/journal.rs) | FileJournal already shares durable progress across sync callers. | No change to fsync semantics or durability order. Measure the write log, file flush and branch commit separately. |
| SharedDir::snap_read and write_snap | Snapshots are separate objects with their own lock and a bounded streaming copy. | Snapshot reads and index lookups need separate counters. Keep snapshot data out of the pack descriptor cache. |

The [earlier R1 study](io-performance.md#L439) reported Linux read-only medians of 590 and 456 MiB/s for random contents and text, respectively. Those are historical filesystem results. The 31% pread CPU figure in §8.2a predates R1. Neither establishes today's mutex cost. [#565](https://github.com/o2alexanderfedin/slicefs/issues/565) concerns a distinct NVMe backend and remains separate.

## Measured syscall probe

Run `python3 disk_probe.py` on the target filesystem, from a disposable working directory with at least 200 MiB free. It creates its own temporary subdirectory. Five interleaved rounds on the workspace Linux 6.18.64 ext4 virtual volume, nine CPUs visible. The physical media and power-loss guarantees of the host are unknown. These are Python syscall measurements, **not SliceFS throughput**. Interpreter scheduling and shared host load affect them. No Rust daemon or FUSE mount ran in this workspace.

Read fixture: four callers, 8,192 warm 128 KiB positional reads over 64 open files. Both cases keep the same Python lock for lookup, with one 64-file fstat pass per 64 calls. The variable is whether fstat is inside that lock. Wait includes interpreter scheduling. This tests contention alone, without a Rust map, cold opens, decompression, or verification.

| Metadata pass | MiB/s, median [min–max] | Median round p99 lock wait |
|---|---:|---:|
| Inside | 6,086.9 [4,669.7–8,999.0] | 263.73 µs |
| Outside | 7,891.6 [5,274.9–9,095.5] | 2.49 µs |

Write fixture: four callers, 16 × 8 MiB per round in one existing shard, file sync, exclusive flock, two renames and a directory sync per pack. Service starts after admission. The last column excludes admission delay and is the median of five maxima.

| Concurrent stages | Median MiB/s [min–max] | Max service, median |
|---:|---:|---:|
| 1 | 811.7 [273.3–865.1] | 17.21 ms |
| 2 | 1,142.4 [646.2–1,272.7] | 21.03 ms |
| 4 | 1,218.4 [1,118.5–1,544.5] | 34.30 ms |

Two stages gained 41% on median, four only another 6.7% while increasing the service tail. The read ranges overlap. These probes motivate an experiment, not production defaults. A rotating disk, network filesystem or saturated VM can regress. No promise of power-loss safety follows from a timing result.

## Expected costs and bounds

* 1 GiB in aligned 128 KiB runs still needs 8,192 data reads, assuming one complete pread per run. For a warmed 64-file cache, 128 full sweeps still perform 8,192 metadata checks. Target zero metadata syscalls while the shared descriptor map is locked. A miss still needs a sweep to preserve cross-process unlink detection. Count every miss separately. Eviction closes the cache reference, while readers may keep the old inode until their reads finish.
* For N packs in existing shards, retain N file syncs, N directory syncs and 2N renames, plus a parent sync when a shard is created. No request savings are assumed. For private stage S and serialized publish P, a closed system with D active slots has an optimistic steady-state rate min(D/(S+P), 1/P) packs/s before bandwidth, shared-device stalls and startup. At S=12 ms and P=4 ms, depth 1/2/4 yields ceilings of 62.5/125/250 packs/s. These are projections, not timings.
* Set `SLICEFS_DISK_WRITERS` to 1–8, capped by available parallelism. `SLICEFS_DISK_MIB` sets a per-handle in-flight pack payload budget, default 64 MiB. At 64 MiB, two 32 MiB or eight 8 MiB packs fit subject to the worker cap. A valid oversized pack may proceed alone. Reserve both resources atomically and release on all exits. This bounds the admitted workload, not RSS or the operating system's dirty-page cache. Waiting callers already own their buffers. Separate processes have separate limits. Keep upload slots and dirty throttling in force.
* Use the process-shared canonical-directory handle. Prevent new misses from reinstalling a file across same-handle removal. Keep the last, .new, last open retry for a concurrent final rename. Retire unlinked descriptors by identity, never by key alone. Keep the 64-entry limit and release cache locks before filesystem calls.

## Durability and qualification

A writer owns a locked, exclusive .part until the private file has synced. Inside lock-pack, recheck handle health and both names, make the shard durable, rename to .new, sync its directory, then finish with the existing final rename. A .new remaining after a crash can be read but gives no dedup hits. Keep failure poisoning, cleanup, AlreadyExists, storage-full and quota mapping. Never clear a failed sync by retrying on a broken handle. Active independent operations may finish before the poison becomes visible. No user-space write-back, fsync elision, format changes, direct I/O or mmap.

Test bounded admission and release, duplicate keys, concurrent independent file syncs, failed sync with queued publishers, .new recovery, dead parts, same-key miss contention, concurrent deletion, LRU eviction, interrupted or short reads and a reader pinned across unlink. Run the directory conformance suite, crash/remount and pjdfstest. Keep [#170](https://github.com/o2alexanderfedin/slicefs/issues/170) and [#734](https://github.com/o2alexanderfedin/slicefs/issues/734) open for the slow-store workload.

For real A/B, run the same release build and dataset at 1, 2, 4 and 8 callers on ext4, APFS and a rotational disk. Compare develop, disk-only, #801-only and both. Alternate order, use at least five pairs, separate warm, fresh and working sets larger than RAM. Record data rate, read/write/flush/commit p50/p95/p99, disk utilization, queue wait, process RSS, open files, dirty bytes, CPU/MiB and actual pread/fstat/sync counts. Include 1 and 65+ pack working sets, same-file streams, new and duplicate builds, competing GC and the 4 × 2 GiB S7 slow-disk seed 1795492903707110156. Require identical file roots, durable recovery and no pressure-induced EIO. Investigate paired local throughput loss above 5% or p99 growth above 10% before increasing defaults.
