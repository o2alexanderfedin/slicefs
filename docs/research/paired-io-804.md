# Disk and S3 I/O follow-up for #800 and #802

**Decision.** Keep the immutable-view reopen fix. All 20 paired reopen comparisons favored it, and every patched reopen recorded zero daemon wchar bytes. Treat the shared index lock as experimental. Do not enable more disk writers or the scheduler by default from this sample. The strongest scheduler win was four-client RustFS reading, which remains far behind direct GET.

## What changed

[Develop](https://github.com/o2alexanderfedin/slicefs/commit/14d1acddba19b865fc15a2d6f202825cf9c66880) is the common ancestor. [#803](https://github.com/o2alexanderfedin/slicefs/pull/803) at `7cc488bc` is the exact disk build from the [previous study](https://github.com/o2alexanderfedin/slicefs/blob/bench/paired-local-803/docs/research/paired-disk-803.md). [#804](https://github.com/o2alexanderfedin/slicefs/pull/804) at `48b8a732` adds [these changes](https://github.com/o2alexanderfedin/slicefs/compare/7cc488bc3d907e503e79280898b421ae21c825b1...48b8a732cbbf597f0201d60ea78fb3f3bc15b3c0) to #803. [#801](https://github.com/o2alexanderfedin/slicefs/pull/801) at `58c339dc` is an independent branch from develop with its scheduler enabled at 96 MiB. No build combines the two PR lines.

### Five whys for the reopen penalty

1. Why did a second pass slow down after closing the descriptor? Reopening the same file took the request back through the mounted filesystem. Compare the same-handle and reopen rates and the daemon byte counts below. Timers start after open.
2. Why did the kernel need data again? The FUSE file open returned empty flags and did not request page retention across opens.
3. Why were flags empty? [open_flags](../../crates/slicefs/src/filesystem.rs) returned direct I/O for active polling and kept pages only for a fixed root. The no-poll branch fell through.
4. Why was the root classified differently? [Mount setup](../../crates/slicefs/src/mount.rs) creates a Following object even for a zero interval. It opens one view and never starts its follower. Only a tag or pin sets the fixed-root marker.
5. Why did that survive testing? The [mount policy test](../../crates/slicefs-cli/tests/fixed_commit_mount_tests.rs) asserted empty flags for this exact case. It encoded the type of root instead of the lifetime of file contents.

The patch keeps pages for a read-only branch when polling is disabled. It does not turn on directory caching, lengthen attribute TTLs, or allow page sharing between moving views. A writable branch keeps its old flags. The optimization depends on the no-poll view remaining immutable until unmount.

### Cold reads and writes

[Reader::place](../../crates/storage-engine/src/reader.rs) used an exclusive lock even for independent lookups. Shared guards now protect the index and its associated pack list. Loading, relocation and alternate-copy updates still take exclusive guards. The change leaves pack batching, integrity verification, bad-copy recovery and output assembly intact. A shared lock does not remove CPU cost or guarantee concurrent backend access. An on-disk index lookup can still delay a writer.

The inode-locked write path used to copy the full request to construct an owned operation, then copy it into the encoded log record. The borrowed encoder writes directly into a preallocated record, eliminating one payload allocation and copy per logged write. The regression test checks round trips for empty, binary and 128 KiB inputs at a large offset. [Metadata logging](../../crates/metadata/src/store.rs) still records payloads. The [branch log](../../crates/storage-engine/src/branch_log.rs) frames them, and the [journal](../../crates/storage/src/journal.rs) writes and synchronizes records. Deduplication can save pack bytes while leaving journal work. Direct ext4 has no SliceFS journal or content index. Removing durability barriers to match ext4 would change the comparison.

Only the cache fix has a specific bypass signature. The two other edits share a treatment arm. The data cannot apportion small changes to locking, encoding or noise.

## Disk protocol

Each runner built separate release binaries with the locked dependency graph. Files used the same ext4 scratch volume, buffered I/O, 1 MiB application requests, equal total bytes across clients and one independent file per client. Direct means normal ext4 access without a FUSE mount. All mounted disk arms use one disk writer, 64 MiB disk setting and four mount workers. Each trial uses a fresh store, disables automatic GC on the writer, unmounts, then mounts the branch read-only with polling off. The harness checks byte equality and EOF on every path.

For reads, each trial writes 256 MiB of seeded pseudorandom data and then a second copy under different names. It advises eviction of backing files and checks residency with mincore before remount. Mount and open may warm metadata. First means the first data pass, warm means rewind on the same handle, reopen means close and open again on the same mount. This is sequential access to random content. It does not model random offsets, cold hardware caches or memory pressure.

For sustained writes, two 128 MiB warmups precede eight 128 MiB batches with four fresh and four repeated payloads, alternating the phase order. Each batch includes creation, writes, fsync per file and close. Unmount is recorded separately. Reported rates are medians of per-round MiB/s, with each write rate computed from 512 MiB divided by total elapsed seconds for that class. Percentage changes are medians of paired rate ratios. Wins count faster rounds. These small samples are descriptive.

Diagnostics use Linux daemon process counters over the timed phases. CPU is summed across threads at clock-tick resolution. rchar and wchar include FUSE device traffic and other system calls. read_bytes and write_bytes track kernel storage accounting. These counters neither count physical media operations nor include all client work. Each write row covers 512 MiB, each read row 256 MiB. Sync is the median of per-round medians of the slowest client fsync per batch. Concurrent waits overlap. Dashes indicate no observation.

All three jobs reported four CPUs, Linux 7.0.0-1024-azure, ext4 and rustc 1.100.1. Each comparison used a different hosted VM. Keep rates within their table. The [CI suite](https://github.com/o2alexanderfedin/slicefs/actions/runs/51458079354) passed Linux, macOS and release checks including the changed mount-policy and log replay tests.

### A. Direct, previously measured disk build and candidate

[Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51458150901) · [Raw data](disk-803-804.jsonl) · [Harness](../../scripts/three_way.py)

Six rounds, all permutations. At most 0.00152% backing pages resident before remount. Rates in MiB/s.

|Phase|Clients|ext4|#803|#804|Paired #804 vs #803|Wins|
|---|---:|---:|---:|---:|---:|---:|
|first|1|491.5|460.3|486.3|+2.6%|4/6|
|first|4|517.4|501.8|399.3|-14.7%|2/6|
|warm|1|7640.7|5865.0|5912.6|-5.7%|2/6|
|warm|4|14853.8|12713.4|13469.2|+5.2%|4/6|
|reopen|1|7601.8|1361.6|5954.0|+332.2%|6/6|
|reopen|4|13107.5|2181.7|13741.5|+529.1%|6/6|
|new|1|203.7|64.7|65.5|+2.0%|4/6|
|new|4|204.0|88.7|84.7|-4.6%|0/6|
|dup|1|200.1|103.0|108.3|+5.6%|5/6|
|dup|4|207.5|141.3|144.3|+1.4%|4/6|

|Phase|Clients|Arm|Sync ms|CPU ms|rchar MiB|wchar MiB|read MiB|written MiB|
|---|---:|---|---:|---:|---:|---:|---:|---:|
|first|1|#803|–|320|275.8|256.0|256.7|0.0|
|first|1|#804|–|320|275.7|256.0|256.7|0.0|
|first|4|#803|–|390|312.3|256.0|256.7|0.0|
|first|4|#804|–|390|303.9|256.0|256.7|0.0|
|reopen|1|#803|–|250|267.4|256.0|0.0|0.0|
|reopen|1|#804|–|0|0.0|0.0|0.0|0.0|
|reopen|4|#803|–|300|308.7|256.0|0.0|0.0|
|reopen|4|#804|–|0|0.0|0.0|0.0|0.0|
|new|1|ext4|608.1|–|–|–|–|–|
|new|1|#803|636.3|2840|517.9|1031.0|0.0|1031.0|
|new|1|#804|636.6|2575|517.9|1031.0|0.0|1031.0|
|new|4|ext4|623.0|–|–|–|–|–|
|new|4|#803|748.6|3385|518.4|1031.0|0.0|1031.0|
|new|4|#804|791.8|3050|517.6|1031.0|0.0|1031.0|
|dup|1|ext4|629.9|–|–|–|–|–|
|dup|1|#803|640.8|2310|729.0|512.0|0.0|512.0|
|dup|1|#804|633.1|2045|729.0|512.0|0.0|512.0|
|dup|4|ext4|619.1|–|–|–|–|–|
|dup|4|#803|637.1|3060|729.0|512.1|0.0|512.0|
|dup|4|#804|639.8|2735|729.0|512.1|0.0|512.0|

The old reopen served 256 MiB through the daemon with zero median storage read bytes. That distinction matters. Backing pages were warm, but FUSE still repeated the read work. On the patched mount the kernel answered directly. The four-client rate occasionally exceeds the direct control. Treat this as variation in a short memory-resident test.

Four-client first reads lost 14.7% in paired rates. Individual #804 results ranged from 228 to 526 MiB/s against 357 to 519 for #803. Both had median 390 ms daemon CPU and 256.7 MiB storage reads. There is no evidence of a lower work count. Equal byte counts do not rule out lock stalls or different I/O latency. Fresh writes with four clients lost all six rounds despite a CPU drop from 3385 to 3050 ms. The median slowest-client sync went up 43 ms per batch. Treat that as a regression signal even though the second comparison has a different baseline.

### B. Direct, original develop, candidate and independent scheduler

[Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51458268273) · [Raw data](disk-develop-804.jsonl) · [Harness](../../scripts/compare_io.py)

Four rounds balanced for position and immediate predecessor. Zero measured resident pages before remount. Rates in MiB/s. The last two columns compare #804 with develop.

|Phase|Clients|ext4|develop|#804|#801|Paired #804 vs develop|Wins|
|---|---:|---:|---:|---:|---:|---:|---:|
|first|1|537.0|460.6|451.8|484.6|-4.0%|1/4|
|first|4|480.4|419.7|503.9|377.3|+27.9%|3/4|
|warm|1|7662.5|5985.5|5731.5|5589.5|-4.5%|0/4|
|warm|4|14862.1|13389.1|12200.9|12778.7|-4.5%|0/4|
|reopen|1|7690.3|1359.4|5766.9|1351.2|+325.4%|4/4|
|reopen|4|13795.8|2187.5|12436.7|2167.4|+486.7%|4/4|
|new|1|222.6|65.3|68.0|75.2|+4.1%|3/4|
|new|4|203.1|89.6|88.5|92.7|+1.6%|2/4|
|dup|1|208.4|104.2|108.7|104.7|+4.9%|3/4|
|dup|4|202.3|142.7|147.5|144.7|+3.0%|3/4|

|Phase|Clients|Arm|Sync ms|CPU ms|rchar MiB|wchar MiB|read MiB|written MiB|
|---|---:|---|---:|---:|---:|---:|---:|---:|
|first|1|develop|–|320|277.8|256.0|256.7|0.0|
|first|1|#804|–|335|277.0|256.0|256.7|0.0|
|first|1|#801|–|315|277.6|256.0|256.7|0.0|
|first|4|develop|–|395|302.8|256.0|256.7|0.0|
|first|4|#804|–|395|312.9|256.0|256.7|0.0|
|first|4|#801|–|385|288.9|256.0|256.7|0.0|
|reopen|1|develop|–|250|267.3|256.0|0.0|0.0|
|reopen|1|#804|–|0|0.0|0.0|0.0|0.0|
|reopen|1|#801|–|255|267.7|256.0|0.0|0.0|
|reopen|4|develop|–|300|299.8|256.0|0.0|0.0|
|reopen|4|#804|–|0|0.0|0.0|0.0|0.0|
|reopen|4|#801|–|300|285.1|256.0|0.0|0.0|
|new|1|ext4|553.9|–|–|–|–|–|
|new|1|develop|632.0|2820|517.9|1031.0|0.0|1031.0|
|new|1|#804|631.6|2550|517.9|1031.0|0.0|1031.0|
|new|1|#801|771.3|3060|517.8|1031.0|0.0|1031.0|
|new|4|ext4|611.8|–|–|–|–|–|
|new|4|develop|789.3|3350|517.6|1031.0|0.0|1031.0|
|new|4|#804|853.0|3055|518.0|1031.0|0.0|1031.0|
|new|4|#801|991.9|3635|517.2|1031.0|0.0|1031.0|
|dup|1|ext4|625.0|–|–|–|–|–|
|dup|1|develop|636.1|2280|729.0|512.0|0.0|512.0|
|dup|1|#804|633.9|2045|729.0|512.0|0.0|512.0|
|dup|1|#801|637.1|2300|729.0|512.0|0.0|512.0|
|dup|4|ext4|621.0|–|–|–|–|–|
|dup|4|develop|630.7|3015|729.0|512.1|0.0|512.0|
|dup|4|#804|637.0|2655|729.0|512.1|0.0|512.0|
|dup|4|#801|638.9|2930|729.0|512.1|0.0|512.0|

The first-read change reversed direction with four clients against a different baseline. These runs cannot establish that shared locking improves cold throughput. Same-handle warm reads also lost four of four against develop with no corresponding change to the warm data path. Use separate cache-only, encoder-only and lock-only builds under controlled storage load before attributing small changes. Measure lock wait, outstanding I/O and per-request tails. Keep #804 in draft pending that decision.

Write CPU fell on both runners. A fresh 512 MiB cost about 1,031 MiB in daemon write accounting against 512 MiB for repeats, consistent with the journal plus new packs. It explains why dedup still has a write floor. A CPU pool alone cannot remove that floor. The independent pool produced the highest fresh-write rates here, with higher fsync waits. Hold durability constant when optimizing this path.

## RustFS control

[Run](https://github.com/o2alexanderfedin/slicefs/actions/runs/51459880371) · [Raw data](rustfs-801.jsonl) · [Harness](../../scripts/paired_s3.py) · [Exact setup](https://github.com/o2alexanderfedin/slicefs/blob/5619038d4cc06f4e45a3201d388d84183d925aca/.github/workflows/paired-rustfs-801.yml)

Six balanced permutations. One disposable loopback RustFS instance per job, the same bucket and unique prefixes. Each arm wrote 64 MiB of identical seeded random input across one or four clients, then the same bytes under new names. Direct used boto3 1.45.8, a single PUT or GET per file, path addressing and a reused client. The mounts used the S3 CLI build, 1 MiB application calls and per-file fsync and close. Publish divides 128 MiB by both write times plus writer teardown through process exit. Reads include opening and closing files after a read-only remount with a fresh local directory. The second read uses the duplicate names. Readback and EOF were checked. Store setup, mounting and verification are outside the timers.

This compares the same logical work and backend. Raw S3 has no branch publication, journal, FUSE, chunk verification or dedup. A direct GET and a mounted read have different request shapes. Server caches were left warm. Do not infer AWS WAN performance, equal durability semantics or a precise number of backend requests. #804 was not in this comparison. Rates in MiB/s.

|Phase|Clients|Direct|develop|#801|Paired vs develop|Wins|
|---|---:|---:|---:|---:|---:|---:|
|new|1|146.5|58.3|74.5|+26.6%|5/6|
|new|4|189.4|74.1|90.8|+23.4%|5/6|
|dup|1|142.1|116.1|117.8|+0.9%|4/6|
|dup|4|173.9|156.7|155.4|-1.4%|1/6|
|publish|1|144.7|74.2|87.4|+17.0%|5/6|
|publish|4|182.8|93.4|109.0|+13.7%|5/6|
|read_new|1|1356.4|83.5|84.7|+1.9%|4/6|
|read_new|4|1700.1|49.3|70.6|+47.2%|6/6|
|read_dup|1|1364.5|84.4|84.6|+1.2%|4/6|
|read_dup|4|1669.0|48.7|70.9|+48.7%|6/6|

Four-client first reads improved in six of six rounds with #801 but remained below one-client rates. Raw GET scaled upward. The gap therefore deserves investigation above the raw object service. [Range windows](https://github.com/o2alexanderfedin/slicefs/blob/58c339dce6aec8f481773bb006c4b3dc7a6912b9/crates/storage-s3/src/windows.rs) are per pack, and parallelism depends on independent work. A plausible cause is contention or fragmented ranges. This run did not trace requests. Count GETs by pack, useful bytes per GET, window bypasses, queue delay, and time waiting on the same cursor before changing window defaults. The data cannot distinguish these hypotheses.

## Reproduce

Use clean independent checkouts of the commits above. Build each with `cargo build --release --locked -p slicefs-cli` and add `--features s3` for the RustFS pair. Use absolute binary paths. Run Python with assertions enabled. The disk harness field depth is an arm identifier. In A it means ext4, #803, #804 in order from zero. In B it means ext4, develop, #804, #801. The S3 arm field means direct, develop, #801. Raw times are seconds. Recompute tables from the repository root.

```sh
python3 scripts/three_way.py "$PATCHED" "$TMPDIR" "$DISK803"
python3 scripts/compare_io.py "$PATCHED" "$TMPDIR" "$DEVELOP" "$POOL801"
# For the disposable loopback emulator and dummy credentials use the linked setup.
python3 scripts/paired_s3.py "$POOL801_S3" "$TMPDIR" "$DEVELOP_S3"
python3 scripts/summarize_io.py docs/research/disk-803-804.jsonl
python3 scripts/summarize_io.py docs/research/disk-develop-804.jsonl
python3 scripts/summarize_s3.py docs/research/rustfs-801.jsonl
```
