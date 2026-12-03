# Phase 37: Baseline and pre-registration - Context

**Gathered:** 2026-12-02
**Status:** Ready for planning (owner review of the discussion log requested before the freeze)

<domain>
## Phase Boundary

Phase 37 delivers three committed documents and no product code change:
1. `BASELINE.md`: numbers for the unmodified code (`chunk-bench`, `index-bench`, the Boost mount run, `crash_load`, test wall times, workspace coverage), cold and warm cache, with an A/A noise floor and the host state.
2. `INVENTORY.md`: every storage call site outside `PackIo` (each `std::fs` use, by file) and every `MemIo` fault switch with the tests that use it.
3. `PREREG.md`: the frozen scoring rule (criteria, weights, hard gates, workloads, run counts, noise rule, tolerance rule, tie-break) and a decision for each of D3, D5, D6, D8-D11. It is committed before the first prototype measurement. A later change is a dated amendment with a reason; no earlier text is rewritten.

Requirements: BASE-01, BASE-02, BASE-03. The baseline may run before the freeze; the noise rule is a procedure that uses the A/A floor.

</domain>

<decisions>
## Implementation Decisions

### Scoring rule (D11, D7, D3)
- No-bench-loss tolerance: median within 2% and p99 within 5% of the baseline; if the A/A noise floor is larger, the limit is 2 x the A/A spread. 10 warm runs and 5 cold runs per bench. Counts (syncs, requests by kind, bytes, GC copy bytes, peak RAM) are compared before wall time. — **Reversibility:** one-way — frozen in PREREG.md before the first prototype measurement; a change is a dated amendment.
- Hard gates (pass/fail): conformance suite passes on all 3 backends, memory bound holds, GC safe, NVMe N2 and N4 hold, local bench within tolerance, workspace coverage at least 95%. The weighted score decides among the designs that pass. Weights from D7: bench 35%, crash semantics 20%, NVMe 2.0 fit 20%, backend fit 15%, code impact 10%. Tie-break: higher bench score, then smaller code impact. — **Reversibility:** one-way — frozen in PREREG.md.
- D3 head record: freeze a rule, not a shape. Keep today's shape (registry checkpoint inside `head`) unless the S3 bench shows one ref change costs more than one request; then the checkpoint becomes an object that `head` points to by content key. — **Reversibility:** one-way — the rule is frozen; the shape is decided by the measurement.

### Design rules (D5, D6, D8)
- D5: the store format changes only if the design the ADR picks needs it, in its own PR, with an `incompat` flag in FORMAT. No format change for tidiness. — **Reversibility:** costly — a format change touches the on-disk layout and the crash tests.
- D6: the host never trusts a device result alone. Sampled host re-verify of "verified" results and bit-exact host replay of a sample of ingest ("chunked") results. The device is never the only verifier of scrub. A wrong device result must be caught before any delete (N4). — **Reversibility:** one-way — it is a data-integrity contract in the trait and the scoring.
- D8: local by contract: gc-tmp, extsort, rehash-tmp, `ctl/`, the `gc.*` spool, flock locks, the punch probe. `mount.lock` becomes the writer fence and the exists-then-write race is fixed. FORMAT moves behind the trait because it is store identity. The split itself is scored. — **Reversibility:** costly — it sets what each prototype must cover.

### Decided autonomously
- [Baseline runs] Q: 'Where does each run happen?' → Selected: '`chunk-bench` and `index-bench` on the macOS host and in Docker Linux; the Boost mount run and `crash_load` only in Docker (mount only in Docker)' — it only changes run scripts.
- [Baseline runs] Q: 'How is a cold cache made?' → Selected: 'Linux: drop the page cache in a privileged Docker container before each cold run. macOS: no sudo for purge, so a cold run is the first run on a new store directory, and the document says so' — the method is written down and can be measured again.
- [Documents] Q: 'Where do the three documents go?' → Selected: 'In the Phase 37 directory as BASELINE.md, INVENTORY.md and PREREG.md' — moving a file is cheap.
- [Inventory] Q: 'How is the inventory made?' → Selected: 'A script `scripts/storage-inventory.sh` does the grep, then a human-checked review; Phase 44 (QUAL-04) runs the same script' — only a script and a document.
- [D9] Q: 'Sync or async trait?' → Selected: 'Sync traits; the S3 backend has a private multi-thread tokio runtime inside it; local FS takes no thread hop. Phase 39 confirms' — the research marks it reversible and the prototypes test it before the ADR.
- [D10] Q: 'Which S3 test server and CI lane?' → Selected: 'VersityGW 1.11.0 main, RustFS 1.0.7 second; the create-race gate test uses `aws-sdk-s3` (D4), not `object_store`; fault-mock lane on each PR; emulator lane on `main` and by hand' — the research marks it reversible.

### Claude's Discretion
None.

</decisions>

<code_context>
## Existing Code Insights

### Reusable Assets
- `benchmarks/chunk-bench`, `benchmarks/index-bench`, `benchmarks/run_benchmarks.sh`, `benchmarks/BENCHMARKS.md`.
- `crates/slicefs-cli/examples/crash_load/` (main.rs, load.rs, refs.rs) and `scripts/docker-linux-test/crash.sh`, `crash-host.sh`.
- `scripts/docker-linux-test/run.sh` (always pass a mode), `coverage.sh`, `read-bench.sh`, `pool-bench.sh`.
- `crates/chunk-store/src/pack_io.rs`: `PackIo`, `FileIo`, `MemIo` (fault switches live here).

### Established Patterns
- Benchmarks and mount runs go in Docker (OrbStack); never mount on the macOS host.
- Long runs go in the background with a log; each foreground call stays under 600 s.
- Pre-registration precedent: v2.3 Phase 25.

### Integration Points
- Direct `std::fs` users known from research: metadata `wal/`, `segment/`, `mount_lock.rs`, gc temp; chunk-store `extsort.rs`; CLI `ctl.rs`, `header.rs`, `mount.rs`.

</code_context>

<specifics>
## Specific Ideas

- The owner wants to read this discussion log before the freeze. Pause after the discussion step; do not plan or execute Phase 37 until the owner says to continue.
- The D7 instruction "decide reasonably, mind performance" is the reason the bench has the largest weight and a hard gate.

</specifics>

<deferred>
## Deferred Ideas

None — discussion stayed within phase scope.

</deferred>
