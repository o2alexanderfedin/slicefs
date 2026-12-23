# Direct ext4 versus mounted SliceFS

Measured December 23, 2026. Release build of [PR #803 at 7cc488bc](https://github.com/o2alexanderfedin/slicefs/commit/7cc488bc3d907e503e79280898b421ae21c825b1), without #801. Both tests used four visible CPUs, Rust 1.100.1, four daemon workers, and the directory store on the same ext4 filesystem as the baseline within each run. Direct means normal buffered file operations without FUSE, not O_DIRECT. No emulated numbers.

**Findings.** Keep one write stage as the default. In the short four-client random-data comparison two stages lost 0.7% on the median paired new-write rate and won only two of six pairs. Stage occupancy was not measured. The largest read opportunity is preserving cached data safely across close and reopen. For one client reading random contents, reopening reduced SliceFS from 5,461 to 1,357 MiB/s while ext4 stayed near 7,000. This is consistent with lost cache reuse and does not establish which layer caused it. On the sustained test, duplicates improved SliceFS throughput by about 58% relative to new data at either client count. The new and duplicate files together used about half the direct file allocation for random contents in the short test.

## How to read these results

Each cell is the median of six trials [minimum–maximum]. Ratios are medians of the six within-round ratios, so they can differ from the quotient of the displayed medians. Four clients operate on four separate files and the rates are aggregate logical MiB/s. Every timed write includes opening a unique file, writing, one file fsync and close. File fsync is the application boundary. SliceFS syncs its log and finishes a branch commit separately. Setup, mounting, unmounting, directory sync by the application and verification are outside throughput. Neither test simulates loss of power. Treat virtual storage results as specific to each runner. Do not combine timings from the two machines or infer a physical NVMe rating.

## Sustained writes · recommended for write comparisons

[Run 51453812709](https://github.com/o2alexanderfedin/slicefs/actions/runs/51453812709) · Linux 7.0.0-1024-azure · /dev/root ext4 · [raw timings](paired-stream-803.csv) · [script](../../scripts/paired_local.py)

Each side starts fresh. After two 128 MiB warm-up batches, each trial writes 1 GiB of pseudorandom contents in eight 128 MiB batches with 1 MiB application calls. For four clients each file is 32 MiB. Four batches contain new data and four duplicate previous bytes under new names. Round order alternates the type that goes first and balances which filesystem runs first. The direct side has no explicit deduplication. For each trial, divide logical bytes by total measured time for the chosen batches. Mix includes all eight measured batches. Every file was compared to its source after a fresh read-only mount on SliceFS. All 24 trials passed.

| Clients | Workload | Direct MiB/s | SliceFS MiB/s | Paired rate |
|---:|---|---:|---:|---:|
| 1 | new | 193.2 [175.0–221.8] | 63.6 [58.8–65.4] | 31.5% |
| 1 | dup | 205.0 [189.9–217.9] | 100.6 [96.7–102.1] | 48.4% |
| 1 | mix | 195.9 [183.1–219.9] | 78.0 [73.6–78.4] | 38.5% |
| 4 | new | 200.4 [187.3–212.1] | 85.5 [83.7–90.1] | 43.8% |
| 4 | dup | 204.0 [196.5–217.0] | 135.2 [128.6–138.9] | 67.2% |
| 4 | mix | 199.5 [197.5–214.5] | 105.3 [101.4–108.8] | 52.8% |

For one client, the median fsync call on new writes took 639 ms on ext4 and 647 ms on SliceFS per 128 MiB. Median per-batch fsync share was 96% and 32% respectively. Much of the additional time arises before or outside that call. This observation does not separate WAL, chunking, compression, pack upload or other CPU and I/O costs. Median SliceFS shutdown after all ten batches was 279 ms for one client and 325 ms for four, including daemon exit.

## Short writes and sequential reads

[Run 51452467260](https://github.com/o2alexanderfedin/slicefs/actions/runs/51452467260) · Linux 7.0.0-1021-aws · /dev/mapper/cow-root ext4 · [raw timings](paired-local-803.csv) · [script](../../scripts/paired_short.py)

Each trial writes 256 MiB of new contents and then a second copy under new names. All six orders of direct, depth 1 and depth 2 occur once per workload. Same corpus and request sizes in each trio. Random means pseudorandom, sequentially accessed file contents. Hex is a synthetic compressible stream of hexadecimal digits. SliceFS 1 and 2 refer to SLICEFS_DISK_WRITERS with a 64 MiB per-handle staging budget, not client counts.

The direct first and second writes behaved very differently even without application-level deduplication. Use the sustained experiment above for interpreting write overhead. The short run cannot isolate burst behavior from write order.

After the writer unmounted, POSIX_FADV_DONTNEED targeted only the direct files or the underlying files of the store. Linux mincore showed 0 of 5,936,548 checked pages resident across all 72 trials before opening the read side. This says nothing about host or controller caches. SliceFS then mounted read-only with following disabled. The first timed sequential read starts after open. Warm seeks back on the same handle. Reopen closes and opens the file again without eviction. Each pass checks every byte outside timing. Both copies and EOF were verified in all 72 trials. Allocations use st_blocks × 512 of regular files below the store or direct directory before remount, excluding external state such as any separate local journal, temporary peak usage and directory blocks.

### Random data · 1 client · 1024 KiB requests

| Phase | Direct MiB/s | SliceFS (depth 1), MiB/s | SliceFS (depth 2), MiB/s | 1 vs direct | 2 vs direct | 2 vs 1 |
|---|---:|---:|---:|---:|---:|---:|
| New write | 996.5 [987.8–1,960.4] | 156.5 [154.9–157.7] | 156.3 [147.3–158.0] | 15.6% | 15.4% | -0.3% |
| Duplicate write | 215.2 [215.1–270.0] | 213.6 [212.9–213.6] | 213.6 [213.5–213.6] | 99.2% | 99.2% | 0.0% |
| First read | 1,516.6 [1,379.8–1,546.7] | 1,022.1 [971.6–1,056.2] | 1,022.9 [1,009.1–1,054.2] | 69.2% | 68.4% | +1.3% |
| Same handle reread | 6,964.6 [6,876.4–7,303.9] | 5,460.8 [4,832.2–5,628.3] | 5,434.6 [4,771.5–5,767.4] | 77.5% | 78.1% | -0.2% |
| Reopened read | 6,975.9 [6,930.1–7,144.5] | 1,357.0 [1,322.3–1,371.3] | 1,361.0 [1,305.5–1,379.5] | 19.4% | 19.3% | -0.3% |

Median allocated MiB for both copies across all clients, in column order — 512.0, 258.0, 258.0.

### Random data · 4 clients · 1024 KiB requests

| Phase | Direct MiB/s | SliceFS (depth 1), MiB/s | SliceFS (depth 2), MiB/s | 1 vs direct | 2 vs direct | 2 vs 1 |
|---|---:|---:|---:|---:|---:|---:|
| New write | 1,149.8 [1,142.0–1,908.0] | 183.7 [139.0–190.9] | 187.4 [143.4–190.6] | 14.3% | 15.9% | -0.7% |
| Duplicate write | 214.8 [209.6–214.9] | 213.6 [213.6–213.8] | 213.6 [213.3–213.7] | 99.5% | 99.5% | 0.0% |
| First read | 4,823.2 [3,571.6–4,966.2] | 1,288.2 [1,173.8–1,329.0] | 1,266.9 [1,138.6–1,287.7] | 26.9% | 26.2% | -1.8% |
| Same handle reread | 15,818.0 [14,552.4–16,589.4] | 13,684.0 [12,729.2–13,755.8] | 13,660.8 [13,286.9–13,905.3] | 86.2% | 86.0% | -0.2% |
| Reopened read | 15,771.0 [13,173.1–16,310.7] | 2,187.7 [2,142.9–2,220.6] | 2,191.8 [2,105.9–2,234.2] | 13.9% | 13.8% | +0.1% |

Median allocated MiB for both copies across all clients, in column order — 512.0, 258.0, 258.0.

### Hex data · 1 client · 1024 KiB requests

| Phase | Direct MiB/s | SliceFS (depth 1), MiB/s | SliceFS (depth 2), MiB/s | 1 vs direct | 2 vs direct | 2 vs 1 |
|---|---:|---:|---:|---:|---:|---:|
| New write | 1,085.0 [986.9–1,731.7] | 111.6 [109.1–112.8] | 111.9 [110.7–114.3] | 10.1% | 10.3% | +1.3% |
| Duplicate write | 214.9 [210.9–215.3] | 239.7 [213.5–247.1] | 243.1 [213.5–249.5] | 112.6% | 113.1% | +1.6% |
| First read | 1,464.0 [1,258.8–1,575.7] | 740.7 [712.6–759.7] | 744.9 [711.1–766.6] | 49.5% | 50.4% | +0.2% |
| Same handle reread | 7,004.8 [6,884.0–7,049.0] | 5,097.4 [4,994.0–5,229.5] | 5,110.6 [5,003.1–5,298.8] | 73.3% | 73.7% | +0.4% |
| Reopened read | 6,989.5 [6,902.4–7,064.0] | 817.5 [812.5–839.6] | 825.9 [810.8–845.9] | 11.8% | 11.7% | +0.3% |

Median allocated MiB for both copies across all clients, in column order — 512.0, 134.6, 134.6.

### Random data · 1 client · 128 KiB requests

| Phase | Direct MiB/s | SliceFS (depth 1), MiB/s | SliceFS (depth 2), MiB/s | 1 vs direct | 2 vs direct | 2 vs 1 |
|---|---:|---:|---:|---:|---:|---:|
| New write | 1,117.9 [991.2–1,891.9] | 140.3 [137.5–146.4] | 137.9 [123.5–149.2] | 12.7% | 12.3% | -5.8% |
| Duplicate write | 215.2 [215.2–215.3] | 200.4 [185.4–204.1] | 201.1 [196.5–208.8] | 93.1% | 93.4% | +0.3% |
| First read | 1,388.8 [1,348.4–1,440.6] | 1,005.2 [949.4–1,036.1] | 998.4 [950.5–1,040.9] | 72.8% | 71.5% | -0.3% |
| Same handle reread | 6,861.9 [6,452.2–6,893.8] | 5,188.5 [5,055.5–5,225.8] | 5,186.1 [5,015.0–5,371.7] | 75.6% | 75.6% | +0.6% |
| Reopened read | 6,837.4 [6,463.7–6,867.1] | 1,343.0 [1,334.8–1,370.0] | 1,347.5 [1,319.6–1,367.8] | 19.7% | 19.7% | +0.0% |

Median allocated MiB for both copies across all clients, in column order — 512.0, 258.0, 258.0.

## Reproduction

On Linux with FUSE available, use a scratch directory on the filesystem under test. The scripts create fresh temporary stores, clean them after each trial and emit JSON lines. Keep the runner idle. The saved CSV files use depth 0 for direct access. Short-run phase times and sustained per-batch times are in seconds. The latter includes warm-up rows, with teardown only on the final row per trial.

```sh
cargo build --release --locked -p slicefs-cli
python3 -u scripts/paired_short.py target/release/slicefs "$TMPDIR"
python3 -u scripts/paired_local.py target/release/slicefs "$TMPDIR"
```
