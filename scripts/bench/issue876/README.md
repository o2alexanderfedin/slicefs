# Issue #876: allocation-free reclamation and streaming references

## Design
- Index and snapshot page caches thread vacant slots through their existing
  next index. Run removal walks the active LRU list, saving the successor
  before detaching a page. This preserves other runs' eviction order and
  never allocates a reclamation list. Slot reuse keeps the existing high-water
  bound. This does not make arbitrary filesystem scratch removal allocation-free.
- Metadata and SFM references are fully validated before any visitor runs.
  The public Refs trait has a compatible default; SliceRefs and SfmRefs
  override it. GC and snapshot construction use the visitor. The ordinary
  owning and borrowed Prolly/commit/xattr decoders share validation, and the
  on-store bytes, kind table and hash identities are unchanged.
- Writer pinning deliberately keeps its existing validated owned-link API:
  all references are parsed before acquiring the writer slot. This change
  reduces intermediate decode allocations on that path, but does not claim
  that the link Vec or pinning itself is allocation-free.
- Prolly NodeCache uses one hash index and slot links instead of a tick-indexed
  BTreeMap. LRU hits are constant-time and allocation-free, and evicted Arc
  nodes remain valid for readers.
- The existing test-only allocator is reused; no new unsafe production code
  or new dependency is introduced.

## Run

    scripts/bench/issue876/run.sh c2ad796d926784efa74d862b118e38f1c93261f9 HEAD /absolute/output

Run with Rust 1.100.0 on one idle Linux machine. The script creates separate
detached worktrees and build targets, inserts identical benchmark-only modules,
builds both before measuring and runs A/B/B/A using the compiled test binaries
directly (no Cargo invocation or recompilation during timing). Only the baseline reference
consumer is adapted to the old owned API. It records raw logs, allocation
counts, requested allocation bytes, peak additional live heap, process
VmHWM RSS, mean throughput and p50/p95/p99 of *batch-average* ns/op
(when a batch is one operation these are operation latencies).
The thread-spawning contention case includes spawn/join. Setup and assertions
after each sample are excluded. Realloc requested bytes count the full new size,
not merely the growth; process HWM includes fixtures and prior cases. Timings
are descriptive, not a CI timing threshold. Pure single-thread reclamation,
hits and streaming-reference cases gate on zero allocator calls.

The GC case uses the same local MemShared workload with shared chunks, data
survival assertions and damage/missing/skipped checks. By default each arm
runs five untimed warm-up rounds and 100 measured fresh-store rounds (200
per version). Raw per-round timings are in the logs, and `gc-summary.csv`
contains per-arm and pooled mean, p50, p95, p99 and maximum latency. Pooled
percentiles are computed from the raw observations, not averaged percentiles.
To isolate GC without running the microbenchmarks:

    ISSUE876_GC_ONLY=1 ISSUE876_GC_SAMPLES=100 scripts/bench/issue876/run.sh BASE CANDIDATE /absolute/output

Use a fresh output directory for each run. It is not an S3 latency or HTTP
GET measurement. To claim production-scale improvements, also run the existing
S3/emulator and mounted workload on both commits with request/lock instrumentation;
these microbenchmarks alone do not establish those numbers.

The issue-specific workflow runs only for the same-repository #876 branch
on a self-hosted Linux runner; all existing CI jobs remain unchanged.
