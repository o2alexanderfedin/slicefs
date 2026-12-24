# Bounded parallel garbage collection on object stores

Research: 2026-12-23. Issues #768 (observed problem), #798 (implementation), #230 (previous sharding investigation). Reviewed develop collect.rs blob 35e62df1752f9e91cbc2c8c4992a135a14470bb0.

## Evidence (measured, not projected)

The December 22 [investigation](../../.planning/debug/gc-cut-hang-s3-boost.md) on local RustFS used a Boost tree of 77,655 files, about 232 MB and 31–51 packs. The first GC round took about 12 minutes: 33 packs freed, 20,179,554 bytes freed and 19,040,327 bytes copied. Round 2 was still running at 1,203 s total command time. CPU and process I/O counters increased; no evidence of a deadlock. The test fix moved correctness testing to a separate small store on RustFS and VersityGW; it did not accelerate the collector itself. Per-phase timings, object counts, S3 GET counts and latency percentiles were not measured. File count is not object count.

## Code findings

- [collect.rs](../../crates/storage-engine/src/collect.rs): run preserves the single-owner GC protocol. packs/tables already load tables concurrently. mark uses external sorted levels, follow loops over up to 256 node IDs but calls Nodes::get serially. Step 8 reuses previous visited lists, and snapshot commits with valid complete pack lists can avoid traversal.
- copy chooses objects found exclusively in selected packs and sorts by pack number and hash ID, then reloads tables and performs one read_stored per object. Physical offsets are already in PLACE records, but join exposes only stored length. Copy preserves the verified stored representation with dedup=false.
- check_stays verifies surviving copies serially (issue #719). decide iterates to a fixed point, protects saved/frozen packs, and stops dooming if the bad set fills.
- Nodes::get uses initial index, then one late listing per mark invocation; misses and corrupt copies can require an alternate copy. Do not let workers each refresh the store. read_stored verifies data and Nodes::get then decodes/verifies again.
- [reader.rs](../../crates/storage-engine/src/reader.rs) already groups locations by pack and physical offset but reads extents serially. Reuse its verification and range logic where semantics match. The GC must retain its own Gone/Bad/error classification.
- [pack.rs](../../crates/storage-engine/src/pack.rs) validates table tail/hash and object locations, and provides check/check_into. [store.rs](../../crates/storage-engine/src/store.rs) already has parallel table read workers and read_gap/read_bytes tuning. S3 pack reads become contiguous ranged GETs.

## Recommended architecture

One GC coordinator owns all writes, liveness sets, late-index refresh, lease renewals, bad-copy observations and protocol transitions. Read workers only fetch and verify immutable source bytes. The coordinator plans bounded tasks (pack, offset, stored/raw length, codec, object ID; reference kind is separately carried). Sort by physical offset within a pack. Only coalesce if gap, combined range length and read-amplification limits permit it. Decode and verify each subrange, not the whole extent as one object. Retry only unresolved objects when a range is short/corrupted; distinguish Gone, Bad and backend failure. Existing retry policy applies. Copy uses verified original stored bytes; mark consumes decoded bytes; survivor check can discard data after verification.

Suggested initial parameters (benchmark hypotheses): 16 read workers, 2 MiB ordinary extent cap, 16 KiB gap cap, 1.25x useful-byte amplification, 64 MiB additional I/O budget, serial compatibility setting. Reuse existing Tuning limits where stricter. Account for stored, decoded and queued buffers, metadata, allocation classes, retries and result retention before admitting work. Use bounded waves or weighted permits. Large legacy objects need an exclusive lane or scratch-backed handling and a documented bound, never an unaccounted ordinary allocation. Keep external sorts, shared disk-backed index, and existing writer buffer limits. Larger frontier-wide external sorting is an optional follow-up to fixed batches.

### Phases

1. Mark: keep breadth-first levels and visited sorts, resolve IDs in coordinator, plan by pack/offset and execute bounded waves. Apply only verified node references. Maintain strict root vs held semantics and one late refresh per mark call. Failed held nodes must not be mistaken for successfully visited nodes if later required strictly; test explicitly.
2. Copy: externally order selected objects by (source pack, offset, ID), preserve original selection; validate the source table, copy stored representation after verifying hash/codec/raw length, reject source candidate if any required object lacks a verified copy. Flush replacement writer before condemn. Valid extra copies from rejected sources can be reclaimed later.
3. Survivor verification: plan using frozen candidate set for a pass. Verify existing survivors, update RoundBad in coordinator, repeat decide until fixed point. New verified copies of current round do not need rereading. Respect 65,536 bad entries and fail closed on exhaustion.

### Safety and recovery

No format-11 change or migration. Preserve [many-writer protocol](../design/storage-many-writers.md): single CAS owner, writer floors, saved/frozen packs, condemn only after copies flush, wait for writer ACKs, re-read leases and names and skip doom on digest change (#325), validate surviving copies (#719), move records before doom, delete only persistent doomed list. No worker can publish state, mutate liveness, or delete. On stop/takeover discard unconsumed results, drain workers before freeing ownership. The coordinator renews its lease and checks stop after each finished range; synchronous transport calls may delay this (S3 call timeout is 120 s plus retry behavior). A tighter cancellation SLA needs transport-level deadline/cancellation. A crash before doom leaves recoverable extra copies/condemned intent. A crash after doom resumes idempotent deletion. No worker journal is needed. Preserve advisory store-index behavior.

## Analytical projections (not benchmark results)

Normal payload reads before: Q = Nm + Nc + Nv, newly visited nodes plus copy objects plus survivor checks; after: coalesced range counts Rm + Rc + Rv. Other table, snapshot, value, LIST, PUT and retry operations are excluded. The first pack-table pass normally reads one or two ranges/pack (31–102 for the reported pack counts). Parallelism alone does not reduce requests.

Illustrative assumed workload:

| Phase | Objects | Assumed objects/extent | Projected GETs |
|---|---:|---:|---:|
| Mark | 50,000 | 4 | 12,500 |
| Copy | 10,000 | 20 | 500 |
| Verify | 2,000 | 4 | 500 |
| Total | 62,000 | — | 13,500 |

78.2% fewer payload GETs; actual ratio depends on placement/frontier/density. At assumed 40 ms service latency, request-latency component Q*L/C: serial 2,480 s; 16-way parallel alone 155 s; coalescing alone 540 s; combined 33.75 s (67.5 s at effective concurrency 8). This excludes bandwidth, hashing, sorting, decompression, PUTs, acknowledgement, indexing, retry and barrier times.

For the measured 720 s round, hypothetically accelerate latency component 36.8x (4.6x coalescing, effective 8-way concurrency). Amdahl's law T=720*((1-f)+f/36.8): f=50% -> 370 s; 70% -> 230 s; 80% -> 160 s; 90% -> 90 s; 95% -> 55 s. A 1–3 minute target is conditional on profiling; not a promised result.

## Regression and benchmark plan

- Serial/parallel live sets, shared subtrees, incremental step 8, frozen snapshot bypass, new branch commits, late pack refresh once, failed held then strict.
- Deterministic writer creation after list, hits before condemnation, writer ACKs/floors/saved packs, fork/adopt/name change, hold expiry, cross-mount writes, takeover. Extend each_step.rs/model.rs; simulation requires serial execution for deterministic actor scheduling, independent real-thread tests must exercise the parallel backend.
- One corrupted object among good ones, short/incorrect range, irrelevant gap corruption, transient retry, damaged alternate, missing pack/table, all copies damaged, bad-set exhaustion, compressed/uncompressed. Maintain #719 tests and no extra checks for own copies.
- Stop before and within wave, full queues, slow reads, failed uploads, crash before/after each transition, idempotent deletion, leases intact. Extend stop.rs and gc-cut.sh.
- Wide frontiers, highly compressed data, large objects, thousands of packs, millions of objects; measure admitted bytes, RSS and queue peak. No new per-object memory proportional to store size.
- Synthetic dense 10,000 adjacent 1 KiB objects: ideal 5 GETs at 2 MiB (without additional splitting or faults), versus 10,000; test exact counts for the implemented batch policy. Sparse gaps must never exceed configured amplification. Distinguish logical interface operations from HTTP retries.
- Reproduce Boost separately from gc-cut, identical initial stores; folder/RustFS/VersityGW/AWS S3, 0/5/20/40/80 ms added latency, 1/2/4/8/16/32 workers, coalescing off/on, idle/live mounts; repeat and report p50/p95/p99, request and byte counts, phase timings, peak memory, scratch, foreground latency. Record measured and projected figures separately.

Implementation sequencing: instrumentation, verified range planning, mark, copy, survivor verification, adaptive tuning. Do not declare #768 resolved until measured. No changes to format or the persistent protocol are required.

## Implementation status (PR #799)

The first implementation uses the existing Tuning.parallel setting (1 means serial reads; default 16, GC hard maximum 32). Mark/copy/survivor fetch descriptors are bounded to 256 at a time; copy and check use a disk-sorted physical order. Extents use the stricter existing read_bytes/read_gap tuning and the caps above; the wave reserves range bytes plus raw and twice stored bytes per object, and admits no more than 64 MiB modeled additional payload bytes. The valid 16 MiB format-11 singleton fits. Invalid oversized lengths fail as a bad copy without allocating. This reservation excludes codec contexts, metadata, allocator overhead, and the pre-existing sorter/index/pack-writer buffers. Results are drained before admitting another wave. The coordinator waits for worker results with no timeout (real I/O, not a clock wait) and beats after each range, as the serial path does; synchronous transport attempts cannot be preempted. Late fallback remains serial and one refresh per mark. The initial implementation uses scoped workers per wave, not a persistent pool.

The Collected mark_io/copy_io/verify_io metrics and gc I/O report line distinguish payload interface calls (including store-layer retries), requested bytes, retry calls, read-wave time, whole phase time, and peak modeled payload reservation. Table and index requests, SDK retries, lease wait and overall round time must still be measured separately. Scoped-wave tests cover coalescing, per-object retry, sparse ranges, memory admission, serial comparison, encoding, missing pack, stop, and compaction.

The original synthetic 5-GET ideal assumes a plan spanning 10,000 objects; with 256-job batches, the lower bound for contiguous data in that fixture is 40 reads (ceil(10,000/256)), before retries or gaps. Do not claim 5 for this implementation. Frontier-wide planning, longer-lived workers, complete fault/interleaving coverage of the parallel executor, transport cancellation and measured emulator/real S3 speedup remain follow-ups. CI is the compile/test gate; the Boost benchmark is unrun in the development environment.
