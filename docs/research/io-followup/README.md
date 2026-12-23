# SliceFS I/O investigation after #804

The initial merges into develop were [#803](https://github.com/o2alexanderfedin/slicefs/pull/803), [#804](https://github.com/o2alexanderfedin/slicefs/pull/804) and [#801](https://github.com/o2alexanderfedin/slicefs/pull/801). The scheduler remains opt-in with `SLICEFS_IO_MIB=96` in enabled arms. This extends the [earlier three-way measurements](https://github.com/o2alexanderfedin/slicefs/blob/c56e5dc3737f15329943676659967b25ebf1b8a7/docs/research/paired-io-804.md). Different jobs used different hosted VMs. Compare arms within each job. Rates are medians in MiB/s. Percentage changes are medians of paired ratios across rounds.

## Why the read path issued so many requests

1. Why did a warm object store serve a mounted sequential read much more slowly than direct GET? The first [range trace](https://github.com/o2alexanderfedin/slicefs/actions/runs/51463407456) counted 2,190 pack demands and 2,190 backend range calls over the whole one-client trial. These counts exclude SDK retries and include setup activity.
2. Why so many calls for two 64 MiB reads? A [second trace with a stack sample](https://github.com/o2alexanderfedin/slicefs/actions/runs/51464157622) found exactly 1,024 reads of the same 38 bytes. With four clients there were four such ranges read 256 times each. That frequency matches 128 KiB FUSE requests even though the client uses 1 MiB calls.
3. Why the same 38 bytes? The stack ran through read_reply, get_manifest, load_manifest and the manifest page walker. A singleton metadata page stores a five-byte header and a 33-byte key. Each request fetched the mapping to the content tree root before consulting the per-inode reader.
4. Why did existing caches miss? The reader retained the content path, downstream of this lookup. The scheduler's range window serves unused forward bytes. It deliberately sends repeated reads back to storage for integrity retries. The metadata page can even be in a separate pack from the data. Its repetition cannot explain every missed data window.
5. Why is reuse safe here? Within a read-only view the digest identifies the verified page. [#806](https://github.com/o2alexanderfedin/slicefs/pull/806) still resolves the digest, caches only a successfully decoded singleton by digest and clears the bounded map at 64 entries. Failed loads, empty pages and lists with multiple keys stay uncached. No lock spans I/O. Cold races can fetch twice. Mutable mounts, checked data reads and repair retries retain their original behavior.

### Controlled RustFS rerun

[Job](https://github.com/o2alexanderfedin/slicefs/actions/runs/51465430576) · [Setup](https://github.com/o2alexanderfedin/slicefs/blob/ba6d3d8cc5f5cc0141038042d003c847c3c2246f/.github/workflows/paired-manifest.yml) · [Harness](https://github.com/o2alexanderfedin/slicefs/blob/ba6d3d8cc5f5cc0141038042d003c847c3c2246f/scripts/paired_manifest.py) · [Timing](manifest.jsonl) · [Profile](profile.jsonl)

The same pinned #801 revision `97b2e3b0` was built twice with the pool enabled, once with only the #806 patch applied. Both include an identical inactive range probe. The direct arm uses boto3 over loopback to the same disposable RustFS container, one object per file. The comparison uses all six permutations with matched random data and client counts, a 64 MiB new set and the same payload under other names, remount with a fresh local directory and byte and EOF checks. Publish includes both batches and writer teardown. Reading duplicates is a separate pass over different names. Direct GET has different semantics from verified FUSE reads. This measures a warm emulator, not AWS performance.

| Phase | Clients | Direct | #801 | + #806 | Paired change | Wins |
|---|---:|---:|---:|---:|---:|---:|
| First read | 1 | 871.8 | 60.1 | 79.5 | +31.8% | 6/6 |
| First read | 4 | 1161.4 | 52.3 | 67.4 | +31.6% | 6/6 |
| Duplicate read | 1 | 893.0 | 60.5 | 79.8 | +32.6% | 6/6 |
| Duplicate read | 4 | 1187.1 | 52.6 | 68.8 | +31.8% | 6/6 |
| Publish | 1 | 206.6 | 142.3 | 142.8 | −0.1% | 2/6 |
| Publish | 4 | 422.5 | 192.9 | 193.7 | +1.5% | 4/6 |

One separate read-mount profile per arm counted calls into the pack range fetcher after window handling. The 38-byte calls fell from 1,024 to 1 with one client and 1,024 to 4 with four clients. Total calls fell from 2,169 to 1,148 and from 2,864 to 2,044 respectively. Total requested bytes rose 1.6% and 4.1%. These are requested lengths before SDK retries, not wire bytes. Data placement can vary across fresh stores. The residual gap remains large. The trace showed overlapping data ranges, for example offset 658091 for 132740 bytes followed by 776633 for 144485 bytes. A cursor requiring exact adjacency cannot coalesce those. Preserve the independent retry path when testing overlap handling.

[CI for #806](https://github.com/o2alexanderfedin/slicefs/actions/runs/51464443498) ran on its #804 base. The timing job isolated its patch over #801. These are different builds.

## Four-client write investigation

The default per-operation WAL put a serialized request into the pending queue. During drain it concatenated a branch tag and a full copy of each record while holding the common writer lock. [#805](https://github.com/o2alexanderfedin/slicefs/pull/805) moves that tag into the queue allocation. The durable operation bytes, journal synchronization and pack writes are unchanged. The CPU saving is measurable. It does not remove the journal's I/O cost. The byte-equivalence and crash suites passed [CI](https://github.com/o2alexanderfedin/slicefs/actions/runs/51463627446).

Both disk runs used fresh directories, four independent clients, 1 MiB calls, one disk writer, two warmups and eight timed batches of 128 MiB each. Each client fsyncs and closes its own file. Each rate divides 512 MiB by total wall time for that class of four batches. Unmount is separate. Every file is read back and verified. CPU times cover only the SliceFS daemon.

[Framing isolation job](https://github.com/o2alexanderfedin/slicefs/actions/runs/51463634553) · [Harness](https://github.com/o2alexanderfedin/slicefs/blob/f1ccfe53b1c615ce85a910cd755c74f8e50baee5/scripts/paired_wal.py) · [Data](wal.jsonl)

| Four clients | Direct ext4 | #804 merged | + #805 | Paired change | Wins |
|---|---:|---:|---:|---:|---:|
| Fresh | 219.0 | 89.3 | 86.3 | −3.4% | 0/6 |
| Duplicate | 215.2 | 134.2 | 137.1 | +2.2% | 6/6 |

For fresh data, median daemon CPU fell from 3,720 to 3,480 ms per 512 MiB and the median slowest-client fsync fell from 884 to 788 ms per batch. Overall completion still got worse. Individual client waits overlap. These observations rule out a simple CPU-only explanation and do not establish why wall time rose. On duplicate data CPU fell from 2,965 to 2,730 ms. The initial #804 slowdown cannot be causally attributed to this shared copy, which existed in both #803 and #804.

[Scheduler interaction job](https://github.com/o2alexanderfedin/slicefs/actions/runs/51465426959) · [Setup](https://github.com/o2alexanderfedin/slicefs/blob/df40bccc2b77e653ad97ccaa1209214d57831b38/.github/workflows/merged-scheduler.yml) · [Harness](https://github.com/o2alexanderfedin/slicefs/blob/df40bccc2b77e653ad97ccaa1209214d57831b38/scripts/mixed_wal.py) · [Data](mixed.jsonl)

The second disk job used the same merged develop revision `7dc79bd7` for the scheduler-off and scheduler-on arms, then applied only #805 for the final arm. Four rounds balanced each arm's position.

| Four clients | Direct ext4 | Pool off | Pool on | Pool on + #805 |
|---|---:|---:|---:|---:|
| Fresh | 77.1 | 23.4 | 30.2 | 28.3 |
| Duplicate | 64.9 | 44.6 | 58.5 | 83.7 |

Direct fresh writes ranged from 22.2 to 150.1 MiB/s. The duplicate control ranged from 8.8 to 128.5. This runner was too variable to establish a scheduler interaction. Both the scheduler and the incremental framing patch won only two out of four paired fresh rounds. The extra framing patch reduced median daemon CPU from 3,380 to 3,120 ms for fresh data and 2,640 to 2,445 ms for duplicates. Keep #805 out of develop given the six fresh-write losses in the more stable isolation run. Keep the pool opt-in. For further write work record time under the journal writer lock, pack queue wait, dirty-page stalls and storage latency concurrently on provisioned storage. Do not relax fsync or bypass the journal.

## Recompute

Run `python3 docs/research/io-followup/summarize.py` from this branch. The arm identifier is depth in disk files and arm on RustFS. The IDs start at zero and follow each table's column order. Timing files use seconds. CPU counters are milliseconds. Profile runs use separate prefixes and are excluded from throughput. The workflow files linked at their exact revisions show the build instructions. Temporary workflows were retired after the jobs.
