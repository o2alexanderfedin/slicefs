# Four-way disk write study for #802, #805 and #807

## Decision

#807 won all 12 paired fresh trials and all 12 paired duplicate trials against both controls. With four clients, median rates were 98.3 MiB/s fresh and 194.5 MiB/s duplicate. That is 47% and 92% of the direct rates. The fresh and duplicate amplification ratios remained 2.014 and 1.000. The measured improvements are throughput and fsync latency, plus much lower journal allocation for large zero-filled requests. They do not eliminate the cost of crash recovery for arbitrary data.

The earlier [six fresh losses for #805](https://github.com/o2alexanderfedin/slicefs/blob/4cd3922137166fab0cfc07af3f914f2e25b68ed9/docs/research/io-followup/README.md) did not recur consistently. Four-client #805 and develop were almost tied on this runner. #805 won three of eight fresh rounds against develop with a median paired change of −1.75%. Do not attribute that earlier regression to smaller sync groups. In both diagnostic rounds each had 31 file syncs and 16 joined waiters. Treat #807 as a replacement for #805, not a second patch to apply after merging both.

## What was tested

| Arm | Source | Difference |
|---|---|---|
| 0 | Direct buffered ext4 | Same runner volume, no mount layer |
| 1 | [develop at 9136bf96](https://github.com/o2alexanderfedin/slicefs/commit/9136bf9609ed91bd8af5dc6f94a02d2d9794429d) | Includes #801, #803, #804 and #806 |
| 2 | [#805 at 793aca74](https://github.com/o2alexanderfedin/slicefs/commit/793aca748da826ab8610f1f4fb497056637ad3ca) | Exact original PR head based on #804 |
| 3 | [#807 at 926220ce](https://github.com/o2alexanderfedin/slicefs/commit/926220ce8a296b3a099d8060d5f0258456290688) | #805's framing on the pinned develop plus the disk changes below |

The queue diagnostic additionally uses arm 4, [the framing-only port](https://github.com/o2alexanderfedin/slicefs/commit/80408eb58235697c85e105532d728a4e0853dd4e). #805 predates the scheduler merge. Comparing the exact PR directly to develop mixes base revision and implementation changes. The extra port checks this distinction without changing the four timed arms.

### Where the bytes go

1. Why do fresh writes exceed the client payload? SliceFS supplies recovery and content storage separately. It appends the operation bytes to the local journal while writing unique chunks into immutable packs.
2. Why do repeated writes still cost I/O? Deduplication can remove pack traffic. The per-operation log still records the write including its payload so a completed request survives daemon failure.
3. Why didn't #805 halve write traffic? It moved a copy of the framed operation out of the writer lock. It changed RAM copies and allocation, leaving the recovery bytes unchanged.
4. Why does a lower CPU bill not imply faster writes? The queue serializes journal appends. Pack staging, writeback and fsync also affect completion. A single append does not imply a separate sync. The existing FileJournal already groups concurrent syncs using a moving average, a previous cohort, and a capped wait.
5. Which work can be removed safely without a new format? Submit the record header and body together, avoid sending known zero suffixes to the filesystem, and start writing back completed regions before a fence. Skipping the operation log on a pack hit would require a separate recovery design with durable reachability and GC protection.

### Implementation and limits

- Preserve #805's preframed branch records and exclusive publication order. Submit header and body in one positional vector write on 64-bit Linux. A short write is rewritten at the same offsets under the append lock. Errors still go through the existing truncate-or-break handling.
- For records of at least 32 KiB whose bytes from offset 128 onward are all zero, write the prefix and extend at the clean end of the file. Reads see the same logical record and the CRC still covers all the bytes. A nonzero byte at the very end forces the dense path. Filesystem hole support and later journal compaction can affect actual allocation.
- Request writeback of complete 8 MiB regions on 64-bit Linux. This is a best-effort scheduling hint. The code never advances a durability watermark based on the hint. Explicit syncs, reply rules, checksums and the existing adaptive gather policy are unchanged. The stride is a candidate setting, not a tuned optimum. The benchmark tests the combined change rather than assigning the gain to one component.
- Tests exercise the original serialized bytes, reopen, a nonzero final byte, journal trimming, and recovery followed by reuse of a torn sparse record's offset.

## Methods

[Timed job](https://github.com/o2alexanderfedin/slicefs/actions/runs/51470854026) · [Pinned workflow](https://github.com/o2alexanderfedin/slicefs/blob/452787a860ed5c7d1fc60c53201ed67df0363318/.github/workflows/four-way-wal.yml) · [Harness](https://github.com/o2alexanderfedin/slicefs/blob/452787a860ed5c7d1fc60c53201ed67df0363318/scripts/four_way.py) · [Instrumented job](https://github.com/o2alexanderfedin/slicefs/actions/runs/51471006267) · [Probe](https://github.com/o2alexanderfedin/slicefs/blob/07de91d8f855a1ba6babb5d5f49ad27c88c3945c/scripts/probe_copy.py)

Both job logs report four logical CPUs, Linux 7.0.0-1024-azure, ext4 and rustc 1.100.1. Each job used its own VM. Timing comparisons use only the one uninstrumented job. Queue and syscall diagnostics are supporting evidence, not rate samples.

The three separate release builds use Cargo.lock, four FUSE workers, one disk writer, 64 MiB disk setting, automatic GC off, default per-operation WAL and no opt-in task pool. Each trial gets a new directory and each SliceFS arm a fresh store. Direct access uses the same application writes, independent files, 1 MiB calls, fsync per file and close. This compares application-visible work. Direct ext4 has no SliceFS recovery log or content-addressed storage.

Each round uses identical seeded payloads in every arm. Eight four-client rounds and four one-client rounds balance arm position. Each client writes a different slice of a 128 MiB batch. Two fresh warmups precede four new and four repeated batches with the order alternated. A final 128 MiB zero batch isolates sparse behavior. The repeat uses new filenames. Every file is checked byte for byte through EOF after a fresh read-only mount or direct reopen. No cold-cache claim. Total includes the warmups, zero batch, and writer unmount but excludes initial setup, mount and verification.

Each rate is the median of per-round rates in MiB/s. Paired change uses the median ratio of candidate throughput to the named control within a round. Wins count faster rounds. This can differ from the ratio of the two medians. These small samples do not establish production throughput or tail guarantees.

Write ratio is Linux process write_bytes divided by client bytes. wchar ratio uses bytes submitted to write-like calls. Writes/MiB uses syscw. CPU uses user plus system ticks. These process counters cover the client for direct and the daemon for mounts, excluding client CPU in the latter case. They do not measure flash wear, device-side amplification or all OS metadata. Timed batch deltas can include overlapping work from other batches. fsync percentiles pool individual client calls, including concurrent waits. A p99 from fewer than 100 samples is the maximum. Zero-filled data is reported separately because it cannot represent pseudorandom workloads.

### Interpretation

- For four fresh writers, median CPU for #807 was 6.00 ms/MiB versus 5.51 for #805 and 6.04 for develop. #807 still won every round. Median individual fsync fell from 470 ms on #805 to 167 ms. For duplicates it fell from 623 to 96 ms. Splitting frame writes and delaying writeback until the fence were costs worth addressing. The results are consistent with earlier writeback overlapping work. They do not prove a component-by-component speedup.
- Across four writers, the journal sync count rose in the diagnostic run even though the timed fsync latencies fell. There is no support here for adding a second group-commit wait. Linux writeback calls themselves can stall. Some of the cost moved into the write phase. The all-batch rate including unmount still gained 21.1% paired over develop with four clients and 44.5% with one.
- Single-client write syscall counts dropped from 4.775 to 3.781 per MiB on fresh data. In four-client runs the whole-daemon count rose from 5.066 to 5.700 versus #805, despite the one-call journal frame. These counters include FUSE traffic and unrelated I/O. Do not confuse them with journal-only calls.
- In 9 of 12 candidate zero batches, 128 MiB of logical writes cost 0.52–0.54 MiB of daemon storage accounting. The other three cost 131.19 MiB each and had over 131,000 write calls instead of about 400. Each mounted arm had three highly fragmented zero trials. The candidate reported around 5.2 MiB more read traffic in these cases, consistent with tens of thousands of extra FUSE headers. The original 1 MiB client calls were identical. All outliers are retained.

### Why the zero batches split into two populations

Every fragmented zero phase was the first arm in its round. The same Python zero buffer was reused across arms. Random bytes were populated before the trials, but the zero buffer could be backed by untouched pages. The balanced order exposed each arm equally often to the first position. This makes within-round zero comparisons sensitive to position.

A separate [48-batch probe](https://github.com/o2alexanderfedin/slicefs/actions/runs/51473514362) on #807 alternated fresh untouched Python bytes allocations and explicitly page-touched bytearrays. The [probe](https://github.com/o2alexanderfedin/slicefs/blob/400c34085c950b23286ce9d6f415ff92d5346d51/scripts/zero_probe.py) used identical logical bytes, 1 MiB calls, 128 MiB per batch, one and four clients and full remount verification. All 24 untouched trials had over 131,000 daemon write calls and 131.19–134.79 MiB storage accounting. All 24 touched trials had 393–423 calls and 0.516–0.535 MiB. See [raw observations](zero.jsonl). This isolates buffer preparation as a reliable trigger in this environment. It does not identify the exact kernel mechanism. Small requests can fall below the sparse threshold. Do not project the median zero rate to all zero-filling workloads.

Position-stratified zero rates from the original timed job, in MiB/s. These are descriptive and use small, different subsets of rounds for each arm.

| Clients | Position | ext4 | develop | #805 | #807 |
|---|---|---:|---:|---:|---:|
| 1 | First | 249.6 | 32.5 | 30.7 | 43.0 |
| 1 | Later | 197.7 | 116.9 | 122.5 | 269.4 |
| 4 | First | 202.4 | 82.4 | 82.2 | 146.7 |
| 4 | Later | 207.5 | 154.9 | 162.0 | 620.8 |

### Rates and paired changes

|Workload|Clients|ext4|develop|#805|#807|vs develop|Wins|vs #805|Wins|
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
|new|1|218.7|67.0|69.3|90.8|+37.3%|4/4|+31.1%|4/4|
|new|4|209.5|88.8|88.7|98.3|+10.4%|8/8|+11.9%|8/8|
|dup|1|217.0|111.1|116.7|180.4|+63.2%|4/4|+57.2%|4/4|
|dup|4|211.1|146.3|150.1|194.5|+32.9%|8/8|+30.5%|8/8|
|zero|1|198.0|116.3|122.0|266.9|+130.8%|3/4|+122.2%|3/4|
|zero|4|205.6|153.7|160.5|594.5|+293.7%|6/8|+288.5%|7/8|
|total|1|218.6|80.5|86.1|117.6|+44.5%|4/4|+41.6%|4/4|
|total|4|214.8|106.5|107.6|129.0|+21.1%|8/8|+22.9%|8/8|

### I/O and latency with 4 client(s)

|Workload|Build|MiB/s range|Write ratio|wchar ratio|Writes/MiB|CPU ms/MiB|fsync p50 ms|p95 ms|p99 ms|
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
|new|ext4|201.4–267.8|1.000|1.000|1.000|0.391|577.9|626.8|687.8|
|new|develop|87.4–91.9|2.014|2.014|5.068|6.035|451.6|837.6|897.5|
|new|#805|85.1–95.5|2.014|2.014|5.066|5.508|469.8|846.2|915.7|
|new|#807|94.8–115.7|2.014|2.014|5.700|5.996|166.7|279.2|303.1|
|dup|ext4|198.3–267.9|1.000|1.000|1.000|0.391|597.7|627.4|671.4|
|dup|develop|140.3–149.5|1.000|1.000|4.372|5.273|624.9|751.4|768.9|
|dup|#805|140.3–152.1|1.000|1.000|4.375|4.844|623.4|684.9|889.2|
|dup|#807|186.8–255.9|1.000|1.000|5.219|4.834|96.3|145.8|184.3|
|zero|ext4|201.2–268.5|1.000|1.000|1.000|0.312|603.9|627.5|628.0|
|zero|develop|82.4–160.6|1.000|1.000|4.391|4.414|633.1|734.7|737.0|
|zero|#805|82.1–164.2|1.000|1.000|4.383|3.906|625.4|726.3|726.8|
|zero|#807|145.8–644.1|0.004|0.000|3.297|4.375|14.1|71.5|76.0|

### I/O and latency with 1 client(s)

|Workload|Build|MiB/s range|Write ratio|wchar ratio|Writes/MiB|CPU ms/MiB|fsync p50 ms|p95 ms|p99 ms|
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
|new|ext4|199.9–224.6|1.000|1.000|1.000|0.254|614.8|632.3|632.3|
|new|develop|65.3–68.5|2.014|2.014|4.774|4.941|627.9|642.7|642.7|
|new|#805|68.4–71.7|2.014|2.014|4.775|4.561|624.2|766.3|766.3|
|new|#807|90.5–93.8|2.014|2.014|3.781|4.590|36.0|171.7|171.7|
|dup|ext4|190.5–223.2|1.000|1.000|1.000|0.234|618.6|684.3|684.3|
|dup|develop|108.1–111.4|1.000|1.000|4.094|3.955|622.9|758.3|758.3|
|dup|#805|111.3–119.3|1.000|1.000|4.091|3.535|629.6|734.3|734.3|
|dup|#807|173.3–186.6|1.000|1.000|3.202|3.623|46.8|168.1|168.1|
|zero|ext4|196.3–249.6|1.000|1.000|1.000|0.234|624.1|629.6|629.6|
|zero|develop|32.5–117.8|1.000|1.000|4.094|3.594|627.6|708.5|708.5|
|zero|#805|30.7–123.5|1.000|1.000|4.109|3.125|636.9|678.9|678.9|
|zero|#807|43.0–277.1|0.004|0.000|3.070|3.555|0.8|141.5|141.5|

### Four-client instrumentation

|Build|Round|Writer calls|Mean wait µs|Mean drain µs per batch*|Records/batch|Grouped batches|Max queue|Peak KiB|WAL syncs|Disk syncs|Joined|Gathers|
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
|develop|0|66939|16.9|40.0|1.224|10995|4|3072.1|46|31|16|10|
|develop|1|1540|297.7|1222.1|1.065|88|3|3072.1|46|31|16|10|
|#805|0|1540|66.1|528.7|1.055|76|3|3072.1|46|31|16|11|
|#805|1|1540|54.8|526.9|1.038|53|3|3072.1|46|31|16|13|
|#807|0|1540|272.5|926.0|1.033|47|3|2048.1|46|40|7|12|
|#807|1|66939|17.1|29.4|1.192|9914|4|3072.1|46|38|9|8|
|#805 port|0|1540|67.5|571.1|1.041|58|3|2048.1|46|32|15|10|
|#805 port|1|1540|58.7|528.9|1.043|59|3|3072.1|46|31|16|12|

### Parsed syscalls

|Build|Kind|Calls|Returned MiB|Cumulative ms|
|---|---:|---:|---:|---:|
|develop|journal_fdatasync|13|0.0|326.2|
|develop|journal_pwrite64|133866|1403.3|3744.8|
|develop|other_fsync|48|0.0|939.6|
|develop|other_pwrite64|99|6.8|3.9|
|develop|stage_fsync|5|0.0|239.2|
|develop|stage_pwrite64|6|101.9|19.7|
|#805|journal_fdatasync|15|0.0|785.2|
|#805|journal_pwrite64|3074|1404.1|510.0|
|#805|other_fsync|49|0.0|685.7|
|#805|other_pwrite64|100|7.0|3.8|
|#805|stage_fsync|6|0.0|343.7|
|#805|stage_pwrite64|7|133.8|25.3|
|#807|journal_fdatasync|23|0.0|224.8|
|#807|journal_pwritev|1510|1251.1|418.6|
|#807|journal_sync_file_range|173|0.0|2413.5|
|#807|other_fsync|38|0.0|72.5|
|#807|other_pwrite64|99|7.0|3.8|
|#807|stage_fsync|3|0.0|14.3|
|#807|stage_pwrite64|11|261.8|54.4|


### How to read the diagnostics

- Each diagnostic arm ran twice in reverse order between rounds. Counters cover the whole write mount, including the zero workload. Writer wait is elapsed time acquiring the write-out lock. Mean drain time is the sum of timed write-out drain durations divided by all nonempty batches, including work triggered by other callers, so it is an approximation. Grouped batches hold multiple records. Joined counts other waiters covered by disk syncs. Gathers counts actual waits for a cohort. WAL sync calls are measured above the branch log. Disk syncs also include branch housekeeping.
- The two rows with 66,939 requests include a fragmented zero phase. Directly comparing their per-call averages to the 1,540-call rows would be misleading. The maximum observed pending queue was four records or about 3 MiB. The isolated framing port looked similar to #805 on writer waits. Only two runs were instrumented here.
- The [syscall pass](syscalls.jsonl) traces another set of stores after the timers. The parser counts only successful, complete single-line calls. Interleaved unfinished and resumed strace lines are omitted, so counts and byte totals are lower bounds. Use the timing job's process counters for amplification. Stage means a .part file. Returned MiB has meaning only on data writes. Cumulative times can overlap. The probe confirms the selected pwritev and writeback paths actually ran.
- [CI](https://github.com/o2alexanderfedin/slicefs/actions/runs/51470730526) and [FUSE-T smoke](https://github.com/o2alexanderfedin/slicefs/actions/runs/51470730555) passed, including reopen, sparse-tail recovery and the branch-frame equivalence test. The first check before broader deployment should be throwaway crash and I/O fault qualification on the target filesystem under sustained writeback pressure. Test cold and contended storage separately. No evidence here establishes a universal stride or performance on other platforms.

## Reproduce

Use the pinned workflow for exact release checkouts, dependencies and arguments. On a Linux FUSE host use an empty scratch directory on the same volume for every arm. The tracing pass needs strace and permission to attach to the benchmark's own daemon. It runs after all timed measurements. Recompute the tables with `python3 summarize_wal.py` beside the archived JSON lines.

[Timed rows](timed.jsonl) · [Diagnostics](diagnostic.jsonl) · [Summary script](summarize_wal.py)
