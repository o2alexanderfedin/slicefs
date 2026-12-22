# Phase 62: Chunk-index layout measurement - Context

**Gathered:** 2026-12-18
**Status:** Ready for planning

<domain>
## Phase Boundary

Measure the chunk-index layouts of #110 (current layout, option 2 filters and fences from mapped run files, option 1 shards by ID range) at 10M and 100M objects, and model the same runs and shards kept as objects of a store (IDX-03). Results go in one section of `docs/design/chunk-store.md`. No product code changes. Owner decision 2026-12-18: this phase runs first, because its numbers pick the shard and filter layout of the store index of Phase 57 (see `57-CONTEXT.md`).

</domain>

<decisions>
## Implementation Decisions

### Decided autonomously
- [Method] Q: "Where does the measurement code go?" → Selected: "Extend `benchmarks/index-bench` (it already measures the engine index, see RESULTS.md); one generator script runs all cases and writes the table" — bench code only.
- [Method] Q: "What is 'current layout'?" → Selected: "The engine index of `develop` today (after #227: filter parts and fence pages in a scratch file behind a page cache of `Tuning::index_cache`). #110 text that predates #227 is checked against the code and the doc says what changed" — doc text only.
- [Store model] Q: "How is a store with runs as objects measured (IDX-03)?" → Selected: "A counting in-process backend gives exact GET/PUT counts and bytes; time = local time + requests x a fixed added latency (0, 10, 40 ms); one confirmation run on an S3 emulator container made and removed by the script (never the protected lab containers)" — bench code only.
- [Memory pressure] Q: "How is memory pressure made?" → Selected: "A Linux run in Docker with a cgroup memory limit (as `scripts/docker-linux-test/limits.sh`), interleaved with a free-RAM run" — bench method only.
- [Runs] Q: "How are A and B compared?" → Selected: "Interleaved A/B runs on the busy machine, with the load average written per run; byte and request counts are exact" — method only (owner rule: no quiet-machine gate).
- [Scope] Q: "Does the doc recommend an option?" → Selected: "No. The section gives measured numbers and the method only; the owner decides; Phase 57 reads the numbers" — doc text only.

### Claude's Discretion
- Shard counts to try besides 64 (for example 16 and 256) if the run time stays within bounded waits.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `benchmarks/index-bench` (BASELINE.md, RESULTS.md): builds the engine index at a given object count and measures bytes, reads and lookup ns.
- `crates/storage-engine/src/index.rs`: the engine index (sorted runs, filters, fences, page cache).
- `scripts/storage-s3/emulator.sh`: makes and removes its own versitygw/rustfs containers by name.
- `scripts/docker-linux-test/limits.sh`: memory limits in Docker.

### Established Patterns
- Results pages state the commit, the machine, the load, and which numbers are exact.
- Docs go through af:plain and `scripts/docs-check.py`.

### Integration Points
- `docs/design/chunk-store.md`: new section for the results.

</code_context>

<specifics>
## Specific Ideas

- 100M objects at about 60 B per entry is about 6 GB of run files; disk has room (about 460 GiB free).

</specifics>

<deferred>
## Deferred Ideas

- Building any option for the local index (out of this milestone).
- The store index object itself: Phase 57.

</deferred>
