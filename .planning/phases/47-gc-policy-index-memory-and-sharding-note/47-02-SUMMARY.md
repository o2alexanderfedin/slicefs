---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 02
subsystem: storage-engine index, benchmarks
tags: [index, benchmark, memory, ARCH-02, "#227"]
status: complete
requires: []
provides:
  - "storage-engine feature index-internals (pub mod index, pub use Loc)"
  - "Index::held_bytes, peak_bytes, reset_peak, clear_cache, run_count"
  - "INDEX_RAM_MARGIN = 1.25, INDEX_LOOKUP_MARGIN = 2.0 (owner values, index.rs)"
  - "benchmarks/index-bench with smoke test"
  - "benchmarks/index-bench/BASELINE.md (baseline commit 14847162)"
affects: [47-03, 47-05, 47-07]
tech-stack:
  added: []
  patterns: ["test-only public module behind a feature (like conformance)", "counting GlobalAlloc in a bench binary only"]
key-files:
  created:
    - benchmarks/index-bench/Cargo.toml
    - benchmarks/index-bench/src/main.rs
    - benchmarks/index-bench/tests/smoke.rs
    - benchmarks/index-bench/BASELINE.md
  modified:
    - Cargo.toml
    - Cargo.lock
    - crates/storage-engine/Cargo.toml
    - crates/storage-engine/src/lib.rs
    - crates/storage-engine/src/index.rs
    - benchmarks/BENCHMARKS.md
    - docs/design/unsafe-review.md
decisions:
  - "settle returns the peak (usize); merged keeps its signature and wraps merged_peak"
  - "Index::peak_bytes = max(recorded peak, held_bytes()) so it never reads below held"
  - "Merge::next gets allow(clippy::should_implement_trait) because the pub module exposes it"
metrics:
  duration: "about 75 min"
  completed: 2026-12-10
actuals:
  tokens: 8668     # chars/4 of git diff origin/develop...HEAD
  tasks: 3
  commits: 32      # git rev-list --count plan_head_before..HEAD (includes merged develop commits)
plan_head_before: 63fc0fa3dcf9cf23f7a6b372f3af4d9edba2bce7
plan_head_after: c40dada2ea7aea2a4e287f1508b4880a9975e87e
---

# Phase 47 Plan 02: index bench and baseline Summary

A test-only `index-internals` feature exposes the engine index. Today's `Index` reports its held and peak bytes through additive accessors, and the new `benchmarks/index-bench` tool measures heap, model, and warm and cold lookups. The baseline on commit 14847162 records the red of the memory test: the model ratio is 2.203 at 20k/200k ids.

PR: #457 (head `c40dada2ea7aea2a4e287f1508b4880a9975e87e`), base `develop`. `gh pr checks 457` exited 0 at head `f617d7dc` (4 of 4 pass). After that, `develop` was merged again and pushed, so CI runs again on `c40dada2`.

`commits: 32` is the measured `git rev-list --count 63fc0fa3..HEAD`. The plan made 4 task commits and 2 merges of `origin/develop` (first-parent history). The other 26 commits came in from develop through these merges.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | cc7f1d25 | feat(47-02): index-bench times the lookups of the engine index |
| 2 RED | ef37d8c1 | test(47-02): failing test for the held and peak bytes of the index |
| 2 GREEN | 14847162 | feat(47-02): held and peak bytes of the index; index-bench measures heap, model, warm and cold lookups |
| 3 | 2c674037 | docs(47-02): baseline of the engine index before the redesign |
| - | f617d7dc | Merge origin/develop (D-02) |
| - | c40dada2 | Merge origin/develop (D-02), after 47-01 and 45-05 merged |

**Baseline commit (the commit that BASELINE.md names): `14847162e646bdd036e51858a07897864c0ae1c7`.** Plan 47-07 creates its old-code worktree at this commit.

## Final API (fixed for plans 47-03, 47-05 and 47-07)

`crates/storage-engine/src/index.rs` (public only with `--features index-internals`):

```rust
pub const INDEX_RAM_MARGIN: f64 = 1.25;
pub const INDEX_LOOKUP_MARGIN: f64 = 2.0;
const MEM_ENTRY: usize = 96;   // model: bytes of one in-RAM map entry
const RUN_FIXED: usize = 192;  // model: bytes of one run besides its buffers
impl Index {                   // #[doc(hidden)]
    pub fn held_bytes(&self) -> usize;   // mem.len()*MEM_ENTRY + per run (RUN_FIXED + Mem entries*MEM_ENTRY | bloom words*8 + first.capacity()*size_of::<ObjectId>()); cache 0
    pub fn peak_bytes(&self) -> usize;   // max(peak, held_bytes()); peak includes merge transient (builder buf + bloom + first + ram, cursor block Vec bytes), sampled each BLOCK entries and at the end of merged_peak
    pub fn reset_peak(&mut self);        // peak = held_bytes()
    pub fn clear_cache(&self);           // no-op today
    pub fn run_count(&self) -> usize;
}
pub fn settle(scratch: &Arc<dyn Scratch>, runs: &mut Runs) -> Result<usize>; // was Result<()>; gives the peak
pub fn merged(scratch: &Arc<dyn Scratch>, runs: &[Arc<Run>]) -> Result<Run>; // unchanged; wraps private merged_peak
```

`crates/storage-engine/src/lib.rs`: `#[cfg(feature = "index-internals")] pub mod index;` / `#[cfg(not(...))] mod index;` and `#[cfg(feature = "index-internals")] #[doc(hidden)] pub use pack::Loc;`. The self dev-dependency has `features = ["conformance", "index-internals"]`.

## Bench flags and line formats

`index-bench [--sizes N,N (1000000,4000000)] [--in-ram N (32768)] [--cache BYTES (16777216)] [--lookups N (200000)] [--json FILE] [--compare BASE.json]`

```text
size ids=<n> in_ram=<n> cache=<n> build_ms=<n> heap_peak=<n> model_peak=<n> held=<n>
lookup ids=<n> kind=<hit_warm|miss_warm|hit_cold|miss_cold> ns_per_op=<x.1> reads_per_op=<y.3>
ratio heap=<x.3> model=<y.3>                     (largest size over smallest)
compare ids=<n> kind=<k> ns_ratio=<x.3> reads_ratio=<y.3>
```

- The `size` line prints after the lookups of that size, because `heap_peak` covers the build and the lookups.
- Exit codes: 1 for a wrong answer or a bad argument; 2 from `--compare` when the warm `ns_ratio` is above `INDEX_LOOKUP_MARGIN` or the model ratio of this run is above `INDEX_RAM_MARGIN` (the reason goes to stderr).
- JSON: `commit`, `machine {os, arch, cores}`, `args {sizes, in_ram, cache, lookups}`, `sizes [{ids, build_ms, heap_peak, model_peak, held, lookups {kind: {ns, reads}}}]`, `ratio {heap, model}`.
- `--cache` is only recorded today. Plan 47-03 passes it to the index.

## Baseline in short (Xeon W-3245, 32 cores, macOS 26.2, load 37 to 51)

| Ids | in_ram | Heap peak | Model peak | Held | hit_warm ns (reads) | miss_warm ns (reads) |
|----:|------:|----------:|-----------:|-----:|------:|------:|
| 1,000,000 | 32,768 | 4,859,799 | 5,152,704 | 3,364,608 | 9,407.6 (1.001) | 1,114.8 (0.034) |
| 4,000,000 | 32,768 | 10,159,075 | 10,475,648 | 7,280,576 | 9,603.5 (1.026) | 1,172.9 (0.041) |
| 20,000 | 1,024 | 345,583 | 336,768 | 87,152 | 6,113.0 (0.985) | 554.4 (0.024) |
| 200,000 | 1,024 | 751,003 | 741,952 | 384,048 | 17,603.1 (1.020) | 721.0 (0.033) |

- Ratios at 1M/4M: heap 2.090, model 2.033. At 20k/200k: heap 2.173, **model 2.203** (the recorded red; the margin is 1.25).
- The model is within 7 % of the heap at all sizes.
- Cold equals warm, because there is no cache.
- The bytes match the RESEARCH harness: 4,859,596 vs 4,859,799 at 1M.

## TDD (Task 2)

- RED: `cargo test -p storage-engine --lib index::tests::the_peak_holds_what_the_index_holds` failed on `assertion failed: ix.held_bytes() > 0`, with stub accessors that return 0. This is the target test, on the planned assertion. The GSD classifier was not run: it has no adapter for the cargo test text format.
- GREEN: the real accessors. `index::` gives 3 passed.
- REFACTOR: none.

## Deviations from Plan

1. **[Rule 3 - Blocking] `docs/design/unsafe-review.md`**: the counting allocator has 9 `unsafe` tokens, and `scripts/safety/unsafe-count.sh` (part of `clippy.sh`) fails without a review entry and a count line. I added both.
2. **[Rule 3 - Blocking] `#[allow(clippy::should_implement_trait, reason = ...)]` on `Merge::next`**: with the module public, clippy flags this unchanged method.
3. **[Rule 3] `merged` has `cfg_attr(not(feature), allow(dead_code))`**: `settle` now calls `merged_peak`, so without the feature only the test uses `merged`. Its signature stays the same.
4. **`settle` return type** changed from `Result<()>` to `Result<usize>` (the peak). `settle` has no caller outside `index.rs`.
5. **BENCHMARKS.md**: `index-bench/RESULTS.md` is written as a code span, not a link, because the file does not exist until plan 47-07.
6. **Baseline load**: the plan asked for low load "if you can". Other agents kept the load average at 37 to 51, and BASELINE.md says so. Bytes and reads are exact; ns are noisy (for example, 200k `hit_warm` 17.6 µs vs `hit_cold` 8.8 µs).
7. The owner rules override the GSD executor text. Branch `feature/47-02-index-bench` (not `agent-*`). No STATE.md, ROADMAP.md or REQUIREMENTS.md update. This SUMMARY is not committed.

## Tests run

- `cargo test -p index-bench`: 2 passed (6 s), before and after the merge of develop.
- `cargo test -p storage-engine --lib index::`: 3 passed.
- `cargo test -p storage-engine`: all pass.
  - The first full run (pre-merge code, `timeout 1800`) hit its limit in `each_step a_collector`. A `sample` showed the process in `TempScratch::create` (`open`/`unlink`) under `Index::add -> settle -> merged_peak -> Builder::add -> new_file`. This is file-system latency at load average 35 to 57, on the same call path as before.
  - `each_step a_collector` alone: ok in 905 s (pre-merge code; the merges did not change `each_step.rs` or `src/`). The other 5 `each_step` tests passed in the first run.
  - At head `f617d7dc`, each binary was run alone: lib 44 passed, and attacks, big_objects, branch_log_faults, build (524 s), dead_leases, fork, hashes (323 s), manual_clock, mem_shared, model (461 s), put_bench, review, same_seed, seal, stop, takeover, tombstones and writer_get all exit 0. The second merge changed no file of storage-engine.
  - No flake was seen, so no issue was filed.
- `scripts/safety/clippy.sh` (RUST_STABLE=stable): CLIPPY ok, UNSAFE ok.
- `cargo clippy -p storage-engine --lib`, `--all-targets`, `--all-targets --features index-internals`, `-p index-bench --all-targets`: no warnings.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.

## Known Stubs

- `Index::clear_cache` is a no-op on purpose: today there is no cache. Plan 47-03 implements it.

## Self-Check: PASSED

The created files exist in the worktree. Commits cc7f1d25, ef37d8c1, 14847162, 2c674037, f617d7dc and c40dada2 are on `feature/47-02-index-bench`, which is pushed. PR #457 is open. The head contains the current `origin/develop` at 23:20 PST.
