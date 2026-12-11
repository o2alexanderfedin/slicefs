# Phase 47: GC policy, index memory and sharding note - Research

**Researched:** 2026-12-10
**Domain:** Rust library design (a DI service of `App`), an on-disk scratch index with a bounded RAM budget, and a written sharding decision
**Confidence:** HIGH for ARCH-01 (all call sites read), MEDIUM for ARCH-02 (design reasoned and the baseline measured; the new design is not built, so its numbers are projections), HIGH for ARCH-03 (inputs read)

<user_constraints>
## User Constraints (from CONTEXT.md)

### Locked Decisions
- **D-01:** Phase 47 depends on Phase 46, because the in-process crash suite (two `App` hosts on one store, a shared `ManualClock`, seeded rounds, host B runs GC; VT-04) and its CI job (VT-05) are the gate of GC wiring changes. The plan that changes the GC wiring of the mount and of `slicefs gc` must not merge before the Phase 46 plans for the in-process crash suite and for its CI job are on `develop`. Plans that do not touch GC wiring (the `Collector` trait and `App` service alone, the index bench, the index redesign, the note) do not wait for Phase 46.
- **D-02:** Merge gate (owner, 2026-12-10): `gh pr checks <N>` exits 0, and the PR head contains the current `develop`. Long tests such as `crash.yml` are optional before a merge. The in-process suite runs in CI, so it covers each PR automatically.
- **D-03:** If the in-process crash suite of Phase 46 calls the collector round functions (`crate::collector::run_collect`, `run_rounds`) directly, the wiring plan of Phase 47 moves those calls to the collector of `App`. The suite file is owned by Phase 46; this plan changes only the call lines.
- **D-04:** The trait lives in `crates/slicefs/src/collector.rs`. It is object safe and `Send + Sync`. `App` keeps it as `Arc<dyn Collector>`, like the other services (plain constructor injection, no DI crate, no global).
- **D-05:** The trait gets a step value, not a store. The step (name: `CollectStep`) holds the engine store, `SliceRefs` and the stop flag. Its one public method runs one engine round (`storage_engine::collect_until`) with the `CollectOptions` that the collector gives. Code outside `slicefs` cannot make a step (no public constructor). The step gives no way to delete an object or a pack. Reason: #389 "only the engine deletes".
- **D-06:** One trait method for one round: the mount thread calls it once each `--gc-interval`, and `slicefs gc` calls it in its loop of rounds (`run_rounds`). The collector decides whether to call the step and with which options. `run_rounds` keeps its stop rule (a round that does nothing ends the command).
- **D-07:** The default (name: `EngineCollector`) calls the step with the options that it gets, so the behavior is the same as today. `NoCollector` never calls the step and returns an empty `Collected`. With `NoCollector`, `slicefs gc` ends after its first idle round, and the mount thread runs but deletes nothing.
- **D-08:** Access: `App::collector()` gives the `Arc<dyn Collector>`. The mount uses generic `MountServices` bounds, so the access is one more small accessor trait in the `MountServices` bounds (the planner picks the name), so a test fake can give its own collector.
- **D-09:** The free functions `run_collect`, `round` and `run_rounds` stay as the implementation and as test helpers. Production code in `crates/slicefs/src` (mount, `gc` command) goes through `App`. A grep in the verify step shows no production caller of `crate::collector::run_collect` or `storage_engine::collect*` outside `collector.rs`.
- **D-10:** Contract tests: one shared contract function, run against `EngineCollector` and `NoCollector` (and a counting wrapper that shows the decision is the collector's). They run on a `ManualClock` through `App`/`AppBuilder`, with no real sleep. The mount test with `NoCollector` uses the in-process `mount::start` (no FUSE), a non-zero `gc_interval_secs`, garbage that the default collector would free, and a clock advance of several intervals: the mount runs and the pack count does not go down.
- **D-11:** `docs/design/composition-root.md` lists the new service and the limit "only the engine deletes" (a #389 done-when item). The doc text goes through the af:plain skill (owner rule).
- **D-12:** The index is a scratch file that is made again from the pack tables at each open. A redesign is NOT a store format change, and needs no migration and no format freeze decision.
- **D-13:** Target: the RAM of the index is bounded by a fixed budget, not by the object count. Today it is 10 bits per id (the Bloom filter) plus one id (32 bytes) for each block of 64 entries, for each file run, plus the in-RAM map (`index_in_ram`, 32 Ki entries). The design direction is option 1 of #227: the filter and the fences of a file run go into the scratch file in parts, and a lookup reads the part it needs through a bounded cache. A merge writes the filter and the fences in parts while it runs (option 3 of #227), so a merge does not hold them whole. The research step confirms the design, the cost of a cold lookup, and the cache size. Option 2 (no filter on the largest run) is the fallback if research shows option 1 is too slow.
- **D-14:** The RAM budget is a field of `Tuning` (beside `index_in_ram`), with a default. Reason: `Tuning` is how `App` already gives sizes to every store, and a test can set a small budget so that the bound shows at small sizes.
- **D-15:** The memory test is deterministic and fast: the index reports the bytes it holds (filter parts, fence parts, cache, in-RAM map), and the test keeps the peak. It runs at two store sizes (the planner picks them; for example 1x and 10x, with a small budget so the test takes seconds), and the larger peak must be within the RAM margin of the smaller one. A heap measurement with a counting allocator in the bench tool confirms it for the note.
- **D-16:** The benchmark: `benchmarks/index-bench` was deleted in Phase 41, and the engine index has no bench. A new small `benchmarks/index-bench` crate measures lookups (hit and miss, warm and cold) and peak index RAM at two sizes. It reaches the private `index` module through a feature of `storage-engine` that only the bench and the tests turn on (like the existing `conformance` feature). It runs on the code of today first, so the baseline exists before the redesign.
- **D-17:** The two margins of ARCH-02 (the RAM margin and the lookup margin) are owner values (ROADMAP research flag). They are named constants, `INDEX_RAM_MARGIN` and `INDEX_LOOKUP_MARGIN`, in one place, with a recommended default so the test and the bench pass. The plan has a `checkpoint:decision` for the owner with the recommended default and the measured numbers (baseline and new). Execution does not block on it: the defaults stay until the owner changes them.
- **D-18:** Daemon memory must stay bounded (owner rule); the index budget makes the index part of it bounded. No per-file or per-object RAM is added.
- **D-19:** The note is `docs/research/sharding.md`, written through the af:plain skill (owner rule for docs pages). It cites: the ARCH-02 numbers (index RAM before and after, lookup times), `docs/research/gc-memory.md` (the mark walk of about 73 s at 1M files with 4 snapshots, and the heap numbers), and the facts that the index is a scratch file and only item 3 could change the store layout.
- **D-20:** Expected decisions (the note confirms them with the numbers): item 1 (index shards by id prefix) is "no" or "later" if the ARCH-02 index meets the RAM target without shards, with the trigger written down; item 2 (parallel GC walk) is "later", with the trigger "GC time becomes a problem", because no user is affected now (owner rule: no work before it is needed); item 3 (shards across nodes) is "later", with a short design sketch, triggered when multi-node work starts. No prototype of the parallel walk is built in this phase.
- **D-21:** Tests use virtual time (`ManualClock`, `SliceScope`/`InScope`), no real sleep. Every test on a `ManualClock` has a real-time watchdog that fails, not hangs. DI is through `App`/`AppBuilder`; no global (a counting allocator is allowed only in the bench binary, which is a tool).
- **D-22:** Plans are small (2 or 3 tasks each), and plans of the same wave own different files.

### Claude's Discretion
- Exact type and trait names beyond `Collector`, `NoCollector`, `CollectStep`, `EngineCollector`.
- The part size of the filter and the fences, the cache policy, and the default RAM budget (from research).
- The two store sizes of the memory test, if the test stays at a few seconds.

### Deferred Ideas (OUT OF SCOPE)
- A parallel GC mark walk by key range (#230 item 2): build when GC time becomes a problem.
- Shards across nodes (#230 item 3): build when multi-node work starts.
- Index shards by id prefix (#230 item 1): only if the bounded index of ARCH-02 is not enough.
</user_constraints>

<phase_requirements>
## Phase Requirements

| ID | Description | Research Support |
|----|-------------|------------------|
| ARCH-01 | The GC policy is a service of `App`: `Collector` trait with only the safe collect step, `AppBuilder::collector(...)`, default = today, `NoCollector`; mount thread and `slicefs gc` use it; nothing calls `crate::collector` directly; contract tests per impl and a mount test with `NoCollector` (#389) | "ARCH-01 design" (exact shapes, every call site, test fixture); "Plan split" plans 47-01, 47-04, 47-06 |
| ARCH-02 | Chunk index RAM does not grow with the object count: memory test at two sizes, same peak within a margin; `benchmarks/index-bench` lookups not slower than an agreed margin (#227) | "ARCH-02 design" (layout, cache, cost model, held-bytes), baseline numbers, margins; plans 47-02, 47-03, 47-05, 47-07 |
| ARCH-03 | A note in `docs/research/` with measurements and a yes/no/later decision for each of the 3 sharding items of #230 | "ARCH-03 inputs"; plan 47-08 |
</phase_requirements>

## Summary

**ARCH-01** is a small, mechanical change. There are exactly two production call paths into the engine round: `gc.rs:166` (`run_rounds`) and `mount.rs:1122-1124` (`CollectorThread::start_beside`, whose loop calls `collect_until` at `collector.rs:196`). Everything else is tests. The trait is one object-safe method that takes a `CollectStep` and the `CollectOptions`. The step can only be built inside the `slicefs` crate, but tests in `slicefs-cli/tests` need to run a round through the `App` collector, so one public function `collect_with(&dyn Collector, &Store, &CollectOptions, &AtomicBool)` must build the step. Keep `CollectorThread::start`, `start_beside` and `run_collect` as they are and add a new `start_with` constructor. Then `collector_tests.rs` (Phase 45 plan 45-06 also edits it) needs no edit. The new accessor trait in the `MountServices` bound forces one `impl` on the `Recorder` test double in `mount.rs` tests.

**ARCH-02** needs a real design. Today every file run keeps in RAM a Bloom filter (10 bits per id, 7 probes spread over the whole array) and one 33-byte id per 64-entry block. The measured slope on today's code is about 1.77 bytes per id of peak heap (4M ids: 10.2 MB), so the RAM is O(N). The design that meets "bounded" with no table that grows with N: (a) one 4 KiB filter **part** per range of the id prefix, found by arithmetic from the id (all 7 probes of an id stay in one part, so a lookup costs one read, and a merge that writes ids in sorted order writes the parts in order); (b) the block fences become a **static B+tree** of 4 KiB pages (123 ids per page, child positions implicit) written bottom-up while the merge streams, so the per-run header is O(1) and the depth is O(log N) (1 to 4 levels for 1 to 10^10 ids); (c) both live in side regions of the same scratch file, read through a **per-`Index` byte-bounded LRU cache** (`Tuning` field). Per-run RAM is about 150 bytes, and the run count is O(log N). Warm lookups cost the same number of scratch reads as today (hit: 1, miss: 0). Cold lookups (empty `Index` cache) cost up to depth+2 reads for a hit and one read per run for a miss.

**ARCH-03** needs almost no new measurement. The ARCH-02 numbers (before and after) are the evidence for item 1. The only existing GC timing (73 s at 1M files) was measured on the pre-engine chunk store, and the doc says 1 snapshot while #230 says 4: the note must state this. Items 2 and 3 are "later" with triggers.

**Primary recommendation:** Build ARCH-01 in two plans (service first with no call-site change, wiring after Phase 46). Build ARCH-02 in three steps that each leave the tree green (bench and baseline, then paged fences plus cache, then paged filter parts), then a memory-test plan that carries the owner `checkpoint:decision`. Recommended defaults: `INDEX_RAM_MARGIN = 1.25` (structural bytes, 10x store vs 1x store) and `INDEX_LOOKUP_MARGIN = 2.0` (warm ns/op, bench by hand), plus a CI gate on scratch **read counts** (not on time).

## Project Constraints (from CLAUDE.md and owner memory)

There is no `CLAUDE.md` in the repo. The owner's global `CLAUDE.md` says "Avoid doing things with little to no value." The owner memory notes that bind this phase:

- Tests use an injected clock (`ManualClock`) or tokio pause, no real sleeps; a once-seen flake gets a fix the same day. (D-21)
- No whole file in RAM; per-file daemon memory is bounded. (D-18)
- Every docs page goes through the `af:plain` skill (STE). (D-11, D-19)
- Never write about licensing in public GitHub text; never name the owner's work-side projects in SliceFS text.
- Every commit ends with the trailer from the attribution reminder; a PR merges only when `gh pr checks N` exits 0 and its head contains current `develop`.
- Lease/hold/GC/shutdown PRs: dispatch the crash workflow (both modes, 50 rounds) on the branch before merge, until the Phase 46 suite is in CI (STATE.md "v2.6 gates").
- Huge `target/` dir (840k files) makes each test binary start take 16 s: `cargo clean` before suspecting a hang. Parallel agents use their own worktree.
- Bounded wait loops: every background `until`/`sleep` loop has a timeout.
- No store backward compatibility is needed (no deployments), and no work before it is needed.

## Architectural Responsibility Map

| Capability | Primary Tier | Secondary Tier | Rationale |
|------------|-------------|----------------|-----------|
| GC policy (when, how often, whether) | `slicefs` library (`App` service) | CLI (`slicefs gc`, mount flags) | The policy is a service injected through `AppBuilder`; the CLI only passes flags (`--gc-interval`, `--grace`). |
| Deleting packs (the safe collect step) | `storage-engine` (`collect_until`) | none | Only the engine deletes: it condemns, waits for leases, waits a grace, then deletes (`docs/design/storage-many-writers.md` Collect). The trait cannot reach the delete. |
| Collector thread schedule | `slicefs::collector::CollectorThread` | `mount::start` | The mount starts it; the clock is the store clock. |
| Chunk index (id to place) | `storage-engine::index` (scratch file of this host) | `Tuning` (budget), `Reader`/`Writer`/collect (users) | A scratch file made again at each open; not part of the store format. |
| Index RAM budget | `Tuning` field | `App` (`AppBuilder::tuning`) | `Tuning` already carries every store size. |
| Index benchmark and RAM measurement | `benchmarks/index-bench` (a tool) | `storage-engine` test feature | A counting allocator is allowed only in this binary. |
| Sharding decision | `docs/research/sharding.md` | `docs/research/gc-memory.md` | A note, not code. |

## Standard Stack

No external package is added in this phase. All code uses what the workspace already has.

### Core
| Library | Version | Purpose | Why Standard |
|---------|---------|---------|--------------|
| `storage-engine` (in repo) | 0.1.0 | `index.rs`, `collect.rs`, `Tuning` | The index and the engine round live here. [VERIFIED: crates/storage-engine/Cargo.toml] |
| `storage` (in repo) | 0.1.0 | `Scratch` trait, `TempScratch` | The index reads and writes only through `Scratch`. [VERIFIED: crates/storage/src/lib.rs:246-255] |
| `blake3` (workspace) | 1 | `short_hash` of blocks, parts and pages | Already a dependency of `storage-engine`. |
| `tempfile` (workspace) | 3 | temp dirs in tests and the bench | Already a dev-dependency. |

### Alternatives Considered
| Instead of | Could Use | Tradeoff |
|------------|-----------|----------|
| A hand-written byte-bounded LRU (about 60 lines, `HashMap` + `BTreeMap` of ticks) | the `lru` crate | A new dependency in a crate that has only 4 (`blake3`, `object-core`, `storage`, `zstd`); the package audit stays "none" with the hand-written one. Do not add a crate. |
| One side file for filter and fences | separate scratch files per region | More file creates per run. The existing test `the_newest_place_counts` creates thousands of tiny runs (see Pitfall 8); one file per run keeps it at one create. |
| Option 1 (paged filter and fences) | Option 2 (no filter on the largest run) | See "Fallback: option 2" below. |

**Installation:** none. **Package legitimacy:** no external package is recommended, so `gsd-tools query package-legitimacy` was not needed.

## Package Legitimacy Audit

| Package | Registry | Age | Downloads | Source Repo | Verdict | Disposition |
|---------|----------|-----|-----------|-------------|---------|-------------|
| none | — | — | — | — | — | No external package is added. `index-bench` uses only in-repo crates and workspace `tempfile`. |

**Packages removed due to [SLOP] verdict:** none
**Packages flagged as suspicious [SUS]:** none

## ARCH-01 design: the `Collector` service

### Current state (all read this session)

- `run_collect(store, opts)` calls `storage_engine::collect(store, &metadata::refs::SliceRefs, opts)` [VERIFIED: crates/slicefs/src/collector.rs:43-45]:
  `pub fn run_collect(store: &Store, opts: &CollectOptions) -> Result<Collected> {` / `storage_engine::collect(store, &metadata::refs::SliceRefs, opts)`.
- `round` maps `Error::CollectorBusy` to `Round::Busy` (collector.rs:57-63). `run_rounds` loops `round` and uses `store.clock` (collector.rs:89-120). `MOST_ROUNDS` is `const MOST_ROUNDS: usize = 16;` (collector.rs:35).
- The thread loop calls the engine directly: `match storage_engine::collect_until(store, &metadata::refs::SliceRefs, opts, stop.flag()) {` [VERIFIED: collector.rs:196]. It returns on `Err(Error::Stopped)` and prints a line on `CollectorBusy`.
- `collect` is `collect_until(store, refs, o, &AtomicBool::new(false))` [VERIFIED: crates/storage-engine/src/collect.rs:156].
- `Collected` derives `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]` [VERIFIED: collect.rs:55-56], so `NoCollector` can return `Collected::default()`. `CollectOptions` derives `Clone, Debug` (collect.rs:26).
- `MountServices` is `pub trait MountServices: StoreOpener + HostPlaces + Hashers + Clone + Send + Sync + 'static {}` with a blanket impl [VERIFIED: crates/slicefs/src/app.rs:60-62].
- `App { inner: Arc<Inner> }`; `Inner` holds `config, clock, tuning, backends, host_ids, hashers, known_flags` (app.rs:70-82); `App::builder` builds `AppBuilder { config, clock: None, tuning: None, ... }` (app.rs:90-92).
- `slicefs-cli` re-exports everything: `pub use slicefs::*;` [VERIFIED: crates/slicefs-cli/src/lib.rs:7], and `slicefs/src/lib.rs:54` has `pub mod collector;`. So `slicefs_cli::collector::{Collector, NoCollector, ...}` exists with no extra work. The accessor trait needs adding to the explicit `pub use app::{App, AppBuilder, Hashers, HostPlaces, MountServices, StoreOpener};` [VERIFIED: crates/slicefs/src/lib.rs:93].

### Production call sites (the only two)

| Site | Code | Change in the wiring plan |
|------|------|---------------------------|
| `crates/slicefs/src/gc.rs:166` | `let total = crate::collector::run_rounds(&store, &opts.collect_options(), opts.stay, say)...` | `run_rounds(&*app.collector(), &store, ...)`; `gc_with`, `run_gc`, `gc_report` bounds get the accessor trait (lines 121, 130, 136 all read `app: &(impl StoreOpener + HostPlaces + Hashers)`). |
| `crates/slicefs/src/mount.rs:1122-1124` | `crate::collector::CollectorThread::start_beside(store, Duration::from_secs(args.gc_interval_secs), storage_engine::CollectOptions::default(), args.lease.sink.clone(), Some(readers_of(app, store_path)))` | `CollectorThread::start_with(app.collector(), store, ...)`. `start<A: MountServices>` (mount.rs:826) already has `app`. |
| `crates/storage-cli/src/main.rs:287` | `let c = collect(store, &BuildRefs, &o)?;` | **Out of scope** (a separate tool crate with its own `Refs`; not `slicefs`). Flag in the verify grep so the executor does not "fix" it. [VERIFIED: grep] |

Inside `collector.rs` the engine is reached at two places after the change: `CollectStep::run` (via `collect_until`) and `run_collect` (kept for tests, via `collect`). The D-09 grep must allow both.

### Test call sites (no edit needed if signatures are kept)

- `run_collect`: `crates/slicefs-cli/tests/collector_tests.rs` lines 319, 385, 454, 460, 587; `crates/slicefs/src/mount.rs:2014` (in-src test `a_ro_compat_mount_keeps_its_commit_against_a_collector_of_another_host`).
- `CollectorThread::start`: collector_tests.rs lines 275, 328, 376, 474. `start_beside`: line 349. `ReaderCheck`: line 361.
- `run_rounds`, `round`: no caller outside `collector.rs` and `gc.rs`. [VERIFIED: grep over `crates`, `benchmarks`] So their signature can change freely.
- `gc_report`/`run_gc` callers (all pass `App`, so adding a bound that `App` meets breaks none): gc_clock_tests.rs:83,93; lease_tests.rs:581; store_header_tests.rs:82,141,360; engine_layout_tests.rs:197; mount_roots_tests.rs:473; gc_cli_tests.rs (83, 97, 144, 343, 367, 370, 478); rehash_tests.rs:1647; collector_tests.rs:324,617; `mount.rs` tests 2093, 2103; `slicefs-cli/src/cmd/offline.rs:26`.
- Direct `storage_engine::collect(...)` in tests (not `crate::collector`, so D-09 does not cover them): lease_tests.rs:266, follow_tests.rs:566, mount_roots_tests.rs:321, scrub_report_tests.rs:449, root_commands_tests.rs:484, rehash_tests.rs:1723, `crates/metadata/tests/names_tests.rs:344`, and the `storage-engine`/`storage-s3` tests. Leave them.
- Test double: `Recorder` in `mount.rs` tests implements the three traits at lines 2322, 2332, 2351 and is passed to `start` [VERIFIED: crates/slicefs/src/mount.rs, test `the_mount_runs_on_a_double_of_the_services`]. If the accessor trait joins `MountServices`, `Recorder` needs a 3-line delegating impl. The `Recorder` in `open.rs:513` implements only `StoreOpener`/`HostPlaces`/`Hashers` and is used with `collector_store` (bound `StoreOpener + Hashers`), so it is not affected.

### Exact shapes (recommended)

```rust
// crates/slicefs/src/collector.rs  (additions)
use std::sync::atomic::AtomicBool;

/// The one safe step of the engine: runs one round of `storage_engine::collect_until`
/// with the links of SliceFS. It has no public constructor and no way to delete.
pub struct CollectStep<'a> { store: &'a Store, stop: &'a AtomicBool }

impl CollectStep<'_> {
    /// One engine round. Only the engine deletes, by its own protocol.
    pub fn run(&self, opts: &CollectOptions) -> Result<Collected> {
        storage_engine::collect_until(self.store, &metadata::refs::SliceRefs, opts, self.stop)
    }
}

/// The policy: when, how often and whether to call the step. Object safe.
pub trait Collector: Send + Sync {
    /// Called once per round by the mount thread (each `--gc-interval`) and by
    /// `slicefs gc` (inside `run_rounds`). Errors keep their meaning:
    /// `Error::Stopped` ends the thread, `Error::CollectorBusy` is "skipped".
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> Result<Collected>;
}

pub struct EngineCollector;   // step.run(opts)
pub struct NoCollector;       // Ok(Collected::default()), never calls the step

/// The only public way to make a step: the caller names the collector.
pub fn collect_with(c: &dyn Collector, store: &Store, opts: &CollectOptions, stop: &AtomicBool) -> Result<Collected> {
    c.collect(&CollectStep { store, stop }, opts)
}
```

- `round(collector, store, opts)` and `run_rounds(collector, store, opts, stay, say)` take `&dyn Collector` as a new first argument; they call `collect_with(collector, store, opts, &AtomicBool::new(false))`. `MOST_ROUNDS` and the idle rule stay.
- `collect_loop` gets the collector and calls `collect_with(&*collector, store, opts, stop.flag())`. Its `match` on `Error::Stopped` / `CollectorBusy` stays.
- `CollectorThread::start_with(collector: Arc<dyn Collector>, store, every, opts, sink, readers)` is new. `start_beside(...)` delegates with `Arc::new(EngineCollector)`, and `start(...)` still calls `start_beside(..., None)`. Result: `collector_tests.rs` compiles unchanged.
- `run_collect(store, opts)` stays unchanged (uses `collect`, a helper for tests and for the "default equals today" test).
- `pub trait CollectorService { fn collector(&self) -> Arc<dyn Collector>; }` (the planner may rename). `impl CollectorService for App`. In `Inner`: `collector: Arc<dyn Collector>`; `AppBuilder.collector: Option<Arc<dyn Collector>>`; `AppBuilder::collector(mut self, c: Arc<dyn Collector>) -> Self`; default `Arc::new(EngineCollector)`. Add `+ CollectorService` to `MountServices` and its blanket impl **in the wiring plan, not the service plan** (so the service plan touches no mount code). Export from `lib.rs:93`.
- Lifetime fit: a step borrows `&Store`; the thread owns its `Store`, `gc_with` owns its `Store`, so the borrow is local to one call. A custom collector can wrap `step.run` (retry, schedule, skip), cannot call anything else on the engine.

### What `NoCollector` changes

- Mount thread: loop still waits `every` on the store clock; each round returns `Ok(default)`; `worked(&c)` is false so no line is printed. The mount runs and deletes nothing.
- `slicefs gc`: `run_rounds` sees an idle round, so it returns at the first round (default `stay` is zero). With `--for N` it keeps polling on the clock until `stay` passes, as today.
- **The expiry pass and `end_dead_leases` in `gc_with` (gc.rs:144-163, 189-199) still run under `NoCollector`.** They delete pins and temporary branches by name through the engine and end proven-dead leases. They are not pack deletes, and D-07 speaks only of rounds. State this in the plan and the docs so it is not a surprise. [ASSUMED: owner has not been asked whether a no-op collector should also skip expiry; recommended: do not skip.]

### Test fixture for the mount test (virtual time)

Pattern verified in `collector_tests.rs`: `manual_app(&clock)` builds `common::builder(Config::default()).tuning(short()).clock(clock)`; `with_garbage_on(&app, dir)` seeds a store and mounts it on that app to write `live.bin`, `gone.bin`, then unlinks `gone.bin` so one pack is garbage; `a_collector_thread_runs_on_the_manual_clock` advances `1900 ms` (no round) and then `clock.advance_until(100 ms, 10 s, round)`. A mount on a `ManualClock` is already used by `a_live_mount_keeps_its_lease` (lease_tests.rs:216-247, `start(&app, ...)` then `clock.advance(...)`) and `a_commit_timer_commits_on_the_manual_clock`. The pack count is read with `common::pack_state(&store)` (tests/common/mod.rs:337).

Recommended test, in a **new file** `crates/slicefs-cli/tests/collector_wiring_tests.rs` (plan 47-06; the contract tests of 47-01 are in `collector_service_tests.rs`) (Phase 45 plan 45-06 edits `collector_tests.rs`; a new file avoids the collision):

1. Positive control (same fixture, same clock steps): default app, `StartArgs { gc_interval_secs: 2, ..}`, `start`, `clock.advance(1900 ms)` then pack count unchanged, then `advance_until(...)` until the count drops. This proves the fixture would free the pack.
2. `NoCollector` through `AppBuilder::collector(Arc::new(NoCollector))` on an identical second store: same advances, plus several extra intervals; assert pack count is equal to before, that no line starting with `gc: freed` came, that the mount still serves a write and a read, and that a `Counting` wrapper (`Arc<AtomicUsize>` incremented in `collect`) saw at least one call but the inner step ran zero times (the decision is the collector's).
3. Both tests have a real-time watchdog (`watchdog(name, limit)` as in collector_tests.rs:55-64; copy it).

Contract function (D-10): `fn contract(c: &dyn Collector, expect_frees: bool)` run for `EngineCollector` and `NoCollector` on a garbage fixture through `collect_with`: result is `Ok`; every live file still reads; `Error::Stopped` or `Ok` when the stop flag is set before the call (engine: `Err(Stopped)`, verified in `collect_until` at collect.rs:168-170); engine frees at least one pack, `NoCollector` none.

### Don't hand-roll (ARCH-01)

| Problem | Don't build | Use instead |
|---------|-------------|-------------|
| A collector schedule | a new thread type | the existing `CollectorThread` + `StopSignal` on the store clock |
| A round with a stop flag | a new engine entry | `storage_engine::collect_until` (via `CollectStep::run`) |
| A DI container | a registry | `App`/`AppBuilder` fields (the pattern of `StoreOpener`, `Hashers`) |

## ARCH-02 design: a bounded-RAM chunk index

### Today (read this session)

[VERIFIED: crates/storage-engine/src/index.rs:16-24] the constants: `const ENTRY: usize = ID + 21;`, `const BLOCK: usize = 64;`, `const HASH: usize = 16;`, `const FULL: usize = BLOCK * ENTRY + HASH;`, `const WRITE: usize = 256 << 10;`, `const BITS: u64 = 10;`, `const PROBES: usize = 7;`. [VERIFIED: crates/storage-engine/src/pack.rs:16] `pub const ID: usize = 33;`. So a block is `64 * 54 + 16 = 3472` bytes in the file; ids are 33 bytes (tag byte plus 32-byte digest).

- `FileRun { scratch, name, count, first: Vec<ObjectId>, bloom: Bloom }` (index.rs:71-78). `Bloom(Vec<u64>)`, `bits()` takes `a = u64_at(&id.0, 1)`, `b = u64_at(&id.0, 9) | 1` and gives 7 bit positions `a + b*i mod n` over the **whole** array (index.rs:50-57). So a lookup touches 7 random places of one array: it cannot be paged by position, only by changing the probe layout.
- `block_of(id)`: `bloom.may_have` then `first.partition_point(|f| f <= id)` (index.rs:114-119). `FileRun::block(b)` reads `n*ENTRY + HASH` bytes at `b*FULL`, checks `short_hash`, and returns `Corrupt("index.block")` on mismatch (index.rs:88-111).
- `Builder` keeps `first` and `Bloom::new(self.most)` in RAM until `finish` (index.rs:321-327, 340-347). The only caller is `merged`, which calls `Builder::new(scratch, 0, most)` with `most = sum of counts` [VERIFIED: index.rs:411-419]. So `in_ram` of `Builder` is always 0 and `Builder.ram` holds at most the first entry; the in-RAM `Run::Mem` path of `Builder` is dead code.
- `Index { scratch, in_ram, mem: BTreeMap, runs }`; `add` flushes `mem` into `Run::Mem` at `in_ram` entries and calls `settle` (index.rs:164-198). `settle` merges while some run is a `Mem` or `runs[i-1].count < 2 * runs[i].count` (index.rs:392-408). So the sizes of the runs at least double from newest to oldest: the run count is at most `log2(N / in_ram) + 1` (about 15 at 10^9 ids with `in_ram` = 32,768).
- `Merge::new(runs, after)` and `Cursor::new(run, after)`: `after` is `None` at the only call (`merged`, index.rs:414), and `Merge`, `settle`, `merged`, `unsettled` are not used outside `index.rs` [VERIFIED: grep]. `Cursor` reads blocks in order by `next_block` and uses `first` only for the `after` search (index.rs:213-216, 243-246).
- Users: `Index::new(scratch, store.t.index_in_ram)` at collect.rs:942 and 1351, reader.rs:149, writer.rs:1552 [VERIFIED: grep and reads]. `Tuning`: `pub index_in_ram: usize,` (store.rs:203), default `index_in_ram: 32 << 10,` (store.rs:242). All `Tuning { .. }` literals in the repo end with `..Tuning::default()` or `..d`, so a new field breaks no caller [VERIFIED: grep of tests/seal.rs, big_objects.rs, takeover.rs, build.rs, gc_clock_tests.rs, store.rs:302-309, conformance/model.rs:20-33].
- Sharing: `Reader` keeps `known: Mutex<Known>` with `index: Index` (reader.rs:16, 41-43 `lock` helper, 149) and calls `lock(&self.known).index.find(id)`; `Writer` calls `self.state()` then `st.index.find(id)` (writer.rs:189, 273, 873), `State::hit` at writer.rs:268-282 is on the put path; `collect.rs` holds `&Index` in `Nodes` (collect.rs:1322) and no thread is spawned in `collect.rs`, `reader.rs` or `writer.rs` for the index (`thread::scope` appears only at writer.rs:1871 for `renew`). No `loom` model covers `index.rs` (loom is used in `chunk-store` and `slicefs` `pool.rs`/`retry.rs`). [VERIFIED: grep]
- `FileRun::drop` removes the scratch file (index.rs:80-85). `TempScratch` files are unnamed temp files; `read` past the end gives `Corrupt` (`read_exact_at` with `UnexpectedEof` mapped to `Corrupt`); `write` is `write_all_at`, so writes at any offset are allowed. [VERIFIED: crates/storage/src/scratch.rs:58-89]

### Baseline (measured: a scratch harness on a copy of `index.rs`, not the product tree)

Harness: a throwaway crate in the scratchpad with a verbatim copy of `index.rs` and a shim for `pack.rs`, built `--release`, with a counting global allocator (heap bytes live at the end and the peak, counted after the id list was made). Machine: macOS, x86_64 Xeon W-3245, **load average about 20 during the run**, so ns values are noisy; bytes are exact. Ids are `blake3` of integers; hit and miss are 200,000 lookups each, in a warm OS page cache. Lookups: all runs searched newest to oldest.

| Ids | `in_ram` | Build | Peak heap | Held at end | Hit ns/op | Miss ns/op |
|----:|---------:|------:|----------:|------------:|----------:|-----------:|
| 100,000 | 32,768 | 87 ms | 3,271,324 | 327,516 | 4,190 | 231 |
| 1,000,000 | 32,768 | 1.5 s | 4,859,596 (4.86 B/id) | 3,207,304 | 5,499 | 580 |
| 4,000,000 | 32,768 | 9.0 s | 10,158,872 (2.54 B/id) | 7,262,612 (1.82 B/id) | 5,779 | 575 |
| 20,000 | 1,024 | 0.06 s (release) / 0.16 s (debug) | 345,380 | 82,836 | 6,356 | 382 |
| 200,000 | 1,024 | 0.84 s (release) / 2.4 s (debug) | 750,800 | 383,264 | 8,066 | 604 |
| 2,000,000 | 1,024 | 12.7 s | 3,991,128 (2.00 B/id) | 3,545,192 (1.77 B/id) | 6,841 | 830 |

Reading:
- The slope of peak heap from 1M to 4M ids is (10.16 - 4.86) MB / 3M = **1.77 bytes per id**, which is `10 bits / 8 = 1.25` (filter) plus `33 / 64 = 0.52` (fences). So the issue's projection (about 1.8 GB peak at 10^9 ids, more during a merge) is confirmed for the engine index.
- A hit costs about 4 to 8 µs: it is one `pread` of a 3,472-byte block, a `blake3` check and a decode of 64 entries into a `Vec`. A miss costs 0.2 to 0.8 µs: no I/O, 7 probes in each run's filter. So paging regresses the **misses** (no I/O today), not the hits.
- With `in_ram` = 1,024: **held bytes 82,836 at 20k ids vs 383,264 at 200k ids (4.6x)**, and peak heap 345,380 vs 750,800 (2.2x). So the D-15 test (same peak within a margin at 10x ids) **fails on today's code** and is a real test of the redesign. Both sizes run in a few seconds in a debug build (200k took 2.4 s).
- The cold OS page cache was **not** measured. "Cold" below means an empty index cache only.

### The design

**Goal:** RAM of the index = `mem map (<= index_in_ram entries)` + `cache (<= budget)` + `builder/cursor transient (constant)` + `O(runs) x ~150 B`. Nothing is proportional to N except the run count, which is `O(log N)`.

**One scratch file per run, two regions.** Region 1 is today's data blocks at offset `b * FULL`, unchanged (so `block()`, `Cursor`, and the existing `a_damaged_run_is_corrupt` write at offset 5 stay valid). Region 2 ("side", starting at `side_base = ceil(most / BLOCK) * FULL`) holds the filter parts and then the fence levels. All offsets are computed from `most` (known when the `Builder` is made, an upper bound of the entry count) and from the final `count`, so `FileRun` stores only `count`, `parts`, `depth`, `side_base` and its ids. Between the real end of the data and `side_base` there can be a hole (only when `count < most`, which happens only when ids repeat across runs); a sparse file is fine on APFS, ext4, xfs and tmpfs, and the waste on a file system with no holes is `(most - count) * 54` bytes. [ASSUMED: sparse behavior of every scratch file system; low risk]

**Filter parts (option 1), one read per lookup.**
- Part size 4,096 bytes: 4,080 payload bytes (32,640 bits) plus a 16-byte `short_hash`. At 10 bits per id a part serves 3,264 ids.
- `P = max(1, ceil(most * BITS / 32,640))` parts. Part of an id: `((u64_at(&id.0, 1) as u128 * P as u128) >> 64) as usize` (a range split of the id prefix; the ids are hashes, so ranges get almost equal counts, with a spread of about 2 %).
- All 7 probes of an id stay **inside its part**, taken from **other** bytes than the part number: use `u64_at(&id.0, 9)` and `u64_at(&id.0, 17)` for the double hashing (today `a` is bytes 1..9, which are the partition bytes in the new scheme, so they must not be reused). This is a blocked Bloom filter; its false positive rate at 10 bits per id and a part of 3,264 ids is close to the plain filter (about 1 %). A skewed id range (a test with hand-made ids) only raises false positives; it never causes a false negative, so it stays correct.
- Because the merge emits ids in sorted order, the part number never decreases. The `Builder` keeps **one** 4 KiB part buffer, writes it when the part number changes, writes empty parts (zero bits plus hash) for skipped numbers, and at `finish` writes the remaining parts up to `P`. **Every one of the `P` parts must be written** (`TempScratch::read` gives `Corrupt` past the end of file, and a lookup of an id in an unwritten part would read there). This also answers "most can exceed the real count".

**Fence tree (the part that makes the header O(1)).**
- Level 0 is the data blocks. A level-L page (4,096 bytes: 123 ids of 33 bytes = 4,059 bytes, plus padding, plus a 16-byte hash) holds the first id of each of 123 consecutive level-(L-1) units. Child positions are **implicit** (`child = page_no * 123 + i`), so pages need no pointers.
- Coverage: 1 level covers up to 7,872 ids (a root page only), 2 levels up to 968,256, 3 levels up to 119 million, 4 levels up to 14.7 billion. `depth` is 1 for the tiny runs of tests and 3 or 4 at the scales of the issue.
- Level regions in the side area follow the filter parts at offsets computed from `most` (level L has `ceil(blocks_max / 123^L)` page slots). The `Builder` keeps **one open page per level** (at most `depth` x 4 KiB, about 16 KiB), appends the first id of each new block to level 1, writes a page when it fills and pushes its first id up. At `finish` it writes the partial pages and the root.
- Lookup: descend from the root: at each level binary-search the 123 ids of the page (`partition_point(|f| f <= id)`) to choose the child; the last step gives the block number `b`; then read the block as today. Depth is known from `count`.
- `Cursor::new` with `after = Some(..)` also descends the tree; since no caller passes `after`, the planner may delete that parameter instead (smaller diff, less to test).

**Cache.** A struct owned by `Index` (`Arc<PageCache>`, a clone in each `FileRun`) with a `Mutex` over `HashMap<(run_id, side_offset), (Arc<[u8]>, tick)>`, a `BTreeMap<tick, key>` for eviction order and a byte counter. A miss reads the 4 KiB page **outside** the lock, verifies the hash, then inserts; two threads that race on the same page only both read it once. `FileRun::drop` removes the pages of its run id from the cache. Run id: the `n` of `run-{n:08x}` that `new_file` already draws from the process-wide `NAMES` counter (index.rs:27-40): make `new_file` return it too. Only filter parts and fence pages are cached; data blocks are not (as today).

**Budget scope.** The budget is **per `Index`**, not per process. A process holds one `Index` per `Writer`, per `Reader`, and one or two per collect round (collect.rs:942 and 1351), so the bound is `budget x number of live indexes`. A shared cache would be a global, which D-21 forbids; say this plainly in `Tuning` docs and in the note. The default is a discretion value.

**Budget field and default.** Add `pub index_cache: usize,` (bytes) to `Tuning` beside `index_in_ram` (store.rs:203) with default `16 << 20`. Reasoning: today's engine index uses 1.77 B/id, so 16 MiB is exactly today's RAM at about 9.5 million ids (about 76 GB of 8 KiB chunks, or about 1.5 million tiny files at 6 objects each, by the `gc-memory.md` ratio) and stays flat above that. Five live indexes would hold at most 80 MiB. [ASSUMED: the default; the bench confirms it]. The in-RAM map stays `index_in_ram` entries (about 2 to 3 MB at 32 Ki entries [ASSUMED: BTreeMap overhead]). `conformance::model::tuning()` sets `index_in_ram: 9` (model.rs:25); set a small `index_cache` there (for example 16 KiB) so the conformance suites exercise eviction. `Index::new(scratch, in_ram, cache_bytes)` changes at 4 call lines (collect.rs:942, 1351; reader.rs:149; writer.rs:1552).

**Correctness does not depend on the budget.** A cache that cannot hold a page (budget 0 or below 4 KiB) must still work: read, use, do not insert. Test this (budget 0).

### Read cost per lookup (count of scratch reads, per run searched)

| Case | Today | New, warm (pages cached) | New, cold (empty cache) |
|------|-------|--------------------------|--------------------------|
| Hit in run | 1 (the block) | 1 | 1 filter part + depth fence pages + 1 block = depth + 2 (3 for a tiny run, 5 at 10^6 to 10^8 ids, 6 at 10^9) |
| Miss in run (filter says no) | 0 | 0 | 1 (the filter part) |
| Miss, filter false positive (about 1 %) | 1 | depth + 1 | depth + 2 |

A full miss searches every run, so cold it costs `runs` reads (up to about 15). Warm it costs 0 reads when the filter parts of all runs are in the cache. **At scales where the filters do not fit the budget, the large runs miss the cache on nearly every lookup** (the parts are chosen by a random hash): the write path (new chunk check, `State::hit`) then pays about one `pread` of 4 KiB per large run. This is the price of bounded RAM and it is inherent to option 1. [ASSUMED: ns of a `pread` from the OS page cache is about 1 to 3 µs; not measured here.] **Important:** `State::hit` runs under the writer state lock (writer.rs:268-282 via `self.state()`), and reads already happened under it for hits. After the change, misses also read under it, so multi-thread `put` throughput (`tests/put_bench.rs`, `--ignored`) must be re-run by hand before and after as a regression check, and the budget must keep typical stores warm.

### Fallback: option 2 (no filter on the largest run)

Option 2 alone does **not** bound RAM: the fences stay `0.52 B/id` unless they are paged too, and the filters of all smaller runs still sum to about the size of the largest. A bounded variant is: fence tree as above (paged) for every run, and a filter (RAM-resident or paged) **only for runs with at most `FILTER_MAX` ids** (for example 1M ids, 1.25 MB each; the geometric run sizes sum to under `2 x FILTER_MAX`). A run above `FILTER_MAX` has no filter, so each new-chunk check costs the fence descent plus one 3,472-byte block read plus its `blake3` check, about 5 to 8 µs instead of 0.2 to 0.8 µs for a miss in that run (the hit cost today). It is simpler (no filter parts, no part arithmetic) and has a hard bound, but it makes every put of new data pay a block read per large run, so it is worse than option 1 for write-heavy loads. Use it only if the bench shows option 1 cold misses are not acceptable at the chosen budget. Step A of the plan split (fence tree plus cache) is also the first half of this fallback, so the fallback costs nothing extra to keep open.

### Memory reporting for the deterministic test (D-15)

Define on `Index` (public with the test feature, `#[doc(hidden)]`):
- `held_bytes() -> usize`: `cache.bytes()` (exact) + `mem.len() * MEM_ENTRY` (a constant estimate, 96 B) + `runs.len() * RUN_FIXED` (a constant estimate, 192 B).
- A peak that includes the merge transient: `Builder::held_bytes()` = `buf.capacity()` + part buffer + open fence pages + `Vec` capacities; `Merge::held_bytes()` = sum of cursor block `Vec` capacities. `merged` samples `builder + merge + cache` at each block boundary and returns the maximum; `Index::add` keeps `peak = max(peak, held_bytes(), transient)`. Expose `peak_bytes()` and `reset_peak()`.
- This is a **model of structural capacities**, not a heap measurement. The bench with the counting allocator checks the model against the real heap at the same sizes, and the note reports both. A test that merely reads a counter that is capped by construction would be a tautology; the transient terms (builder buffers, cursors) and the per-run terms are what make it a test: the baseline above shows it fails on the old structure (82,836 vs 383,264 bytes).
- Test shape: `Tuning { index_in_ram: 1024, index_cache: 32 << 10, ..}` (8 pages), `ReadCounting` scratch wrapper; add `1x = 20,000` and `10x = 200,000` ids; assert `peak(10x) <= INDEX_RAM_MARGIN * peak(1x)`. Expected: the floor is the `WRITE` buffer (256 KiB, constant) plus the cache (32 KiB) plus parts, so the difference is only the extra runs (about 3 more runs x about 4 KiB per cursor block plus about 150 B each, about 15 KiB). Debug time about 3 to 4 s. Optionally a third size (1,000,000) marked `#[ignore]` for the bench.

### Corruption must fail loudly

A flipped bit in a filter part is a false negative, which the reader and the collector read as a missing object (`find` gives `None`), and a flipped fence leads to the wrong block (a miss). So every filter part and fence page ends with `short_hash` (as blocks do: index.rs:93-95 `return Err(corrupt("index.block"))`), verified when a page is loaded from scratch (the cache hit path skips it). Add tests like `a_damaged_run_is_corrupt` (index.rs:461-471, which writes `b"x"` at offset 5 and expects `ErrorKind::Corrupt`) for: a damaged filter part, a damaged fence page, a damaged root page, each reached by an id that routes through it. Tests need `FileRun` to expose `side_base` and the region sizes (`#[cfg(test)]` accessors).

### Don't hand-roll (ARCH-02)

| Problem | Don't build | Use instead | Why |
|---------|-------------|-------------|-----|
| Block integrity | a new checksum | `pack::short_hash` | Same 16 bytes, same `corrupt(op)` error. |
| Scratch IO | a `File` wrapper | `storage::Scratch::{create, write, read, remove}` | The `Writer` can run on a fake scratch in tests; `write` at any offset is allowed. |
| Uniform partition of ids | a new hash | the first bytes of the id (the id is a hash) | An id is already a uniform hash. |
| LRU | a crate | a 60-line `HashMap` + `BTreeMap<tick>` | The crate has 4 dependencies; no new package. |

### Anti-patterns

- A top-level fence array or a part directory in RAM: it is O(N) again (at 10^9 ids, a directory of 4 KiB-part offsets is 8 B x 380k parts = 3 MB, a table of first ids of fence pages is 127k x 33 B = 4 MB). The static tree and the arithmetic part number avoid both.
- Probes spread over the whole filter (today's `bits()`): a paged filter would cost up to 7 reads per run.
- Reusing the partition bytes of the id for the probes (they would correlate with the part number and concentrate bits).
- A global cache (a `static`), or a budget that applies per process by hidden sharing.

## Benchmark: `benchmarks/index-bench`

### Layout (follow `benchmarks/chunk-bench`: a small `[[bin]]`, `publish = false`)

- Add `"benchmarks/index-bench"` to `[workspace] members` in the root `Cargo.toml` (members now: `.../chunk-bench`, `.../prolly-bench`).
- `storage-engine/Cargo.toml`: `[features] index-internals = []` (the pattern of `conformance = []`, with the comment saying only the bench and the tests turn it on). In `lib.rs` (currently `mod index;` at line 15) use `#[cfg(feature = "index-internals")] pub mod index;` and `#[cfg(not(feature = "index-internals"))] mod index;`. `Index::add` takes `Loc`, which lives in the private `pack` module: add `pub use crate::pack::Loc;` inside `index.rs` so the bench can name it. `object_id` is already exported (`pub use pack::{object_id, BIG_OBJECT};`).
- The integration test of the memory gate (`crates/storage-engine/tests/index_memory.rs`) needs the feature: add `index-internals` to the self dev-dependency (`storage-engine = { path = ".", features = ["conformance", "index-internals"] }`).
- Bench deps: `storage-engine = { path = "../../crates/storage-engine", features = ["index-internals"] }`, `storage = { path = "../../crates/storage" }`, `tempfile.workspace = true`. Edition 2021 like the other benches.

### What it measures

For each `--sizes` value (for example `1000000,4000000`) with `--in-ram` and `--cache`:
1. Build the index by `add` (ids from `object_id(&i.to_le_bytes())`; the id list is made first and the allocator counter is reset after it, as in the baseline harness).
2. **Peak heap** from the counting `#[global_allocator]` (in the bench binary only) and the structural `peak_bytes()`; print both and their ratio.
3. Lookups, 200k each: **hit warm**, **miss warm** (after one warming pass), **hit cold**, **miss cold** (call `clear_cache()` before each lookup or batch; "cold" means an empty index cache, **not** a cold OS cache), in ns/op **and in scratch reads per lookup** from a counting `Scratch` wrapper (a public trait, so the bench can write it).
4. `--json FILE` writes the numbers; `--compare BASE.json` prints ratios and exits non-zero if a **warm** ns/op ratio is above `INDEX_LOOKUP_MARGIN` or the structural peak ratio above `INDEX_RAM_MARGIN`.

The first plan adds `held_bytes`, `peak_bytes`, `clear_cache` (a no-op on today's code) and a counting scratch wrapper to **today's** `Index` so the same bench runs unchanged before and after the redesign. The baseline is recorded on the pre-redesign commit in `benchmarks/index-bench/BASELINE.md` with the machine description and its load; ns are machine-specific, so the comparison is made on the same machine with a worktree at the pre-redesign commit.

### Counting allocator (bench only)

A `GlobalAlloc` that wraps `System` and keeps `CUR` and `PEAK` in `AtomicUsize` (`alloc`, `dealloc`, `realloc` update them). This is the code used for the baseline; it is allowed because the bench binary is a tool (D-21), and it must not be added to any test binary of a crate.

### Time budget of the bench

On today's code: 1M ids 1.5 s, 4M ids 9 s in release (above). A `tests/smoke.rs` in the crate (as `prolly-bench` has) runs `--sizes 2000 --cache 16384` and checks the output has the expected lines; it runs under `cargo test --workspace` (ci.yml:107-108) in under 2 s. No ns gate in CI.

## Margins (owner values) and where they live

**Where:** `pub const INDEX_RAM_MARGIN` and `pub const INDEX_LOOKUP_MARGIN` in `crates/storage-engine/src/index.rs`, with a doc comment that they are owner values and point to the note. The memory test (in `storage-engine`) and the bench import the same constants through the `index-internals` feature. One place, no copy.

**Recommended defaults (for the `checkpoint:decision`):**

| Constant | Recommended | Meaning | Reason |
|----------|-------------|---------|--------|
| `INDEX_RAM_MARGIN` | `1.25` | structural peak of the 10x store is at most 1.25 times the peak of the 1x store (test sizes 20,000 and 200,000 ids with `index_in_ram` 1,024 and a 32 KiB budget) | The expected gap is only the extra runs (about 15 KiB) on a floor of about 300 to 350 KiB (the 256 KiB `WRITE` buffer, the cache, the parts), so about 5 %. 25 % leaves room for the run count, and it fails today's code by a wide gap (ratio 2.2 on heap, 4.6 on held bytes). Express the test as `large * 100 <= small * 125` to avoid float compare, or keep an `f64`. [ASSUMED until the new code is measured] |
| `INDEX_LOOKUP_MARGIN` | `2.0` | at the bench size where the budget covers the store (warm), new ns/op is at most 2.0 times the baseline ns/op, for hit and for miss | A warm hit adds a lock, a hash lookup and a binary search in a cached page per level on top of 4 to 8 µs of block read (expected 1.0 to 1.3x). A warm miss was 0.2 to 0.8 µs; the new path adds a mutex lock and a map lookup per run searched (about 7 runs), so 1.5 to 2.5x is plausible. [ASSUMED: not measured]. The owner may relax the miss to 3.0 if the bench shows it, or the planner may add a cheaper warm path; present both numbers. |

**Gating by kind (answers "no wall clock in CI"):**
- **CI (deterministic):** read counts per lookup with a counting scratch wrapper. Warm hit: exactly 1 scratch read (as today); warm miss: 0 reads (a false positive, about 1 %, excluded by using ids known to pass or by a bound of `<= 2 %` of lookups); cold hit: at most `depth + 2` reads per run searched; cold miss: at most 1 read per run. These need no timer and fit the Phase 46 rule (no tight wall-clock check).
- **By hand (bench):** ns/op against `INDEX_LOOKUP_MARGIN` on a machine with low load, **warm gated, cold reported** (cold ns depends on the OS page cache, which was not measured). Report cold ratios in the note, not as a pass/fail.

## ARCH-03 inputs

- `docs/research/gc-memory.md` (read): concerns the **pre-engine chunk store** (the Bloom of index runs at about 2.5 bytes per object, `run.rs`). Its "After the fix (#207)" table gives GC heap 96 to 109 MB at 1M files and says "The wall time of `gc --full` at 1M files and 1 snapshot is 73 s." [VERIFIED: docs/research/gc-memory.md, section "After the fix"]. **#230 and CONTEXT D-19 say "with 4 snapshots"; the doc says 1 snapshot.** The note must quote the doc, name the snapshot count it states, and say the number is from the old collector and was not re-measured on the engine. `metadata::gc` and `partition_of` (named in #230) are no longer in the tree (`crates/metadata/src` has no `gc`), and the mark walk is now inside `storage-engine` `collect.rs`. [VERIFIED: ls and grep]
- #230 item 1 (index shards by id prefix): evidence is the ARCH-02 before and after table (peak heap per id, by size). If the bounded design meets the target, the decision is "no, while the budget holds", with the trigger "the index budget cannot hold the filters of the largest run of a store that users have, and cold lookups hurt". The note should also say what shards would add that the design does not: parallel merges and parallel lookups.
- #230 item 2 (parallel GC walk): "later". No new measurement is needed; cite the 73 s with its caveat, and the trigger "GC time becomes a problem" (no user is affected: owner rule, no work before it is needed).
- #230 item 3 (shards across nodes): "later", a short sketch only. The index is a scratch file, so index shards are not a format change; only item 3 could change the store layout.
- Remaining O(N) terms that are **not** in the index and that the note should list honestly (so "bounded" is not over-claimed): `Reader.known.packs` and `seen` (reader.rs, one entry per pack), `collect.rs` `packs`/`at` (collect.rs:913-935 builds a `Vec<Pack>` and a `HashMap` for all listed packs), the writer's `packs`. With 32 MiB packs they grow by about one entry per 4,000 objects, so the slope is about 100 to 200 times smaller than the index slope, but it is not zero. [ASSUMED: about 100 B per pack entry].
- Minimal new measurement: none beyond ARCH-02 (plan 47-07 produces it). Do not run `scripts/gc-memory/run.sh` (Docker, minutes to hours, and it measures the old chunk store paths that no longer exist).
- Docs to touch: `docs/design/limits.md` lines 128-131 say "The pack index keeps a fixed number of entries in RAM (`Tuning::index_in_ram`, 32,768) and the rest in temp files." This stays true but must add the filter, the fences and the new budget. `benchmarks/BENCHMARKS.md` lines 141-145 say "The engine has no index." and that `index-bench` is gone: replace with the new tool. All doc text goes through `af:plain`.

## Phase 46 dependency

Phase 46 plans are not written yet (ROADMAP: `Plans: TBD`; there is no `46-*` directory). Its content is known from #388 (`plan-46-scratch/issue-388.md`): two `App` hosts on one store, one shared virtual clock, a fault hook stops host A, "Let host B take over, recover, run GC, and check the data against the model of `crash_load`", seeded rounds. [CITED: issue #388 text]. How host B "runs GC" is [ASSUMED] to be `slicefs::gc::gc_report(&app_b, ...)` or `collector::run_collect`/`CollectorThread`; the plan of 46 decides.

- **Waits for Phase 46 (D-01):** only the wiring plan 47-04: `gc.rs` (`run_rounds` and the `gc_with`/`run_gc`/`gc_report` bounds), `mount.rs` (collector thread start, `MountServices` bound, `Recorder` impl), `collector.rs` (`run_rounds`/`round` signatures, `collect_loop`), `app.rs` (`MountServices` bound). This is GC, mount and store-wiring code, in the gate list.
- **Does not wait (D-01):** 47-01 (trait, types, `App` service, no call site changes), 47-02 (bench), the index plans, the note.
- **Conflict with the standing gate:** STATE.md says until the in-process suite is in CI, GC and store-wiring PRs need a `crash.yml` run on the branch. The **index redesign changes the index used by `collect.rs`, `reader.rs` and `writer.rs`**: it is GC and store code even though D-01 does not hold it for Phase 46. Recommend: dispatch `crash.yml` (both modes, 50 rounds) on the index PRs 47-03 and 47-05 (owner memory rule), or run the in-process suite if it is on `develop` by then. [Open question 2]
- **What the suite may call directly (D-03):** `crate::collector::run_collect` or `run_rounds` (change to `collect_with(&*app.collector(), ...)` at the call line), `CollectorThread::start` (unchanged signature, so no edit), `slicefs::gc::gc_report` (unchanged: it takes `&App`). A direct `storage_engine::collect` call is not covered by D-09 and needs no edit. The fault hook of 46 could also be a `Collector` that stops host A in the middle of a round through `AppBuilder::collector`; that is a reason for 47-01 to land early, and 46 may use it (not required).
- Files to avoid editing because Phase 45/46 own them: `crates/slicefs-cli/tests/collector_tests.rs` (45-06, 45-09), the suite file of 46. The plans here add new test files instead.

## Common Pitfalls

### Pitfall 1: The step becomes a back door
**What goes wrong:** a public `CollectStep::new(store, ...)` lets a custom collector call the engine with any `Refs` (for example one that says nothing is live), and that deletes live data.
**How to avoid:** no public constructor; the only public maker is `collect_with(&dyn Collector, ...)` and the step holds `SliceRefs` inside `run`. A `compile_fail` doctest or a grep in verify shows no `pub fn new` on `CollectStep`.

### Pitfall 2: `collector_tests.rs` breaks or collides
**What goes wrong:** changing `CollectorThread::start`/`start_beside` or `run_collect` edits a file that Phase 45 plans 45-06 and 45-09 also edit.
**How to avoid:** keep those signatures; add `start_with` and `collect_with`; put new tests in `collector_service_tests.rs`.

### Pitfall 3: A real sleep or an unbounded wait in the new mount test
**What goes wrong:** the collector thread and the mount renew thread wait on the `ManualClock`; a test that forgets `advance` hangs.
**How to avoid:** a real-time watchdog (abort after a limit), `advance_until(step, limit, cond)` for "something must happen", and plain `advance` plus a count of calls for "nothing must happen". For "no pack deleted", also assert the positive control on the same fixture so the negative result is not an artifact (the clock steps too small, the garbage not garbage).

### Pitfall 4: Arc sharing of `Run`, and the cache outliving a run
**What goes wrong:** `Cursor` and `Index.runs` hold `Arc<Run>`; a merged-away run is dropped when its last `Arc` goes. Its pages stay in the cache and waste budget; or a reused run id returns stale pages.
**How to avoid:** unique run ids from `NAMES` (never reused in the process); `FileRun::drop` removes its pages from the cache and the scratch file (as now, index.rs:80-85). `Drop` order: remove cache pages before `scratch.remove`.

### Pitfall 5: `Drop` removing scratch files while a lookup reads
**What goes wrong:** a `Run` is dropped (after a merge) while another `Arc` clone is mid-lookup.
**How to avoid:** the `Arc` keeps the `FileRun` (and its file) alive until the last user is done; do not hand out references to the file after the `Arc` is gone. The test `the_newest_place_counts` ends with `assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);` (index.rs:458): keep it (no scratch file may stay).

### Pitfall 6: Corrupt-block detection regresses
**What goes wrong:** the new regions have no hash, so a damaged part gives a silent false negative.
**How to avoid:** hash every filter part and fence page; verify on load; three new tests (above). `FULL`/`HASH` for blocks stay unchanged.

### Pitfall 7: Unwritten filter parts and hole reads
**What goes wrong:** `P` is computed from `most`, and a run with fewer entries leaves tail parts unwritten; a lookup for an id in such a part reads past the end and gets `Corrupt`.
**How to avoid:** write every part up to `P` at `finish` (empty parts are 4 KiB of zeros plus hash); add a test with `count < most` (ids that repeat across two runs merged by `merged`).

### Pitfall 8: Test time of the existing index test
**What goes wrong:** `the_newest_place_counts` uses `in_ram` of 1, 7, 10,000 and about 1,000 adds, which creates thousands of tiny runs, each one a scratch file create plus merges. **Measured: 7.4 s alone in a debug build on this machine (user 0.05 s, system 0.5 s: file creation), and 70 s when a compile ran in parallel on a machine with load about 20.** The new design writes 8 KiB or more of side data per tiny run (filter part + root page), so this test gets slower.
**How to avoid:** one file per run (not two); keep tiny-run writes to one `write` call for the side regions; shrink the test loop (for example `in_ram` of 7 and 10,000, fewer adds) in the plan that changes the layout, and re-time it. Do not let a unit test cost more than a few seconds (owner rule: short waits).

### Pitfall 9: The cache mutex and the writer state lock
**What goes wrong:** `find` runs under the writer's state mutex (writer.rs:189, 273) and the reader's `known` mutex; a cold read under that lock stalls every thread of the writer.
**How to avoid:** accept (reads under that lock already exist for hits), keep the cache lock short (no I/O under the cache lock), keep warm lookups free of reads, and run `tests/put_bench.rs --ignored` before and after by hand with threads.

### Pitfall 10: The memory test measures the wrong thing
**What goes wrong:** the peak includes `Known.packs`/`seen`, the id list of the test, or the `Sorter` of a collect round, and the margin fails for reasons that are not the index; or a counter capped by construction proves nothing.
**How to avoid:** test `Index` directly (as the baseline harness did), build the id list before the measurement starts, count builder and cursor capacities in the peak, and cross-check with the allocator in the bench.

### Pitfall 11: Huge `target/` makes test binaries start slowly
**What goes wrong:** with about 840k files in `target/debug/deps` each test binary start takes about 16 s and looks like a hang.
**How to avoid:** `cargo clean` first, or use a per-worktree `CARGO_TARGET_DIR`. A cold build of `storage-engine` tests took 1 m 31 s on this machine under load (that is compile time, not a test fault).

### Pitfall 12: A skewed id range
**What goes wrong:** a test that builds ids by hand (small numbers, a few prefix bytes) puts all ids in one filter part (all bits set, every lookup a false positive).
**How to avoid:** correctness is kept (false positives only). Tests use `object_id(&n.to_le_bytes())` (a hash) as the existing tests do (index.rs:435).

## Code Examples

### The collector wrapper that counts calls (contract test)

```rust
// Source: pattern for this repo's DI (docs/design/composition-root.md); a test double.
struct Counting<C> { inner: C, calls: Arc<AtomicUsize> }
impl<C: Collector> Collector for Counting<C> {
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> Result<Collected> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.inner.collect(step, opts)
    }
}
// let app = common::builder(Config::default()).clock(clock).collector(Arc::new(Counting { inner: NoCollector, calls })).build()?;
```

### Part number and probes (new filter)

```rust
// Source: this design. Bytes 1.. of the id are a hash (byte 0 is the hash tag).
fn part_of(id: &ObjectId, parts: u64) -> u64 { ((u64_at(&id.0, 1) as u128 * parts as u128) >> 64) as u64 }
fn probes(id: &ObjectId, bits_in_part: u64) -> impl Iterator<Item = u64> {
    let (a, b) = (u64_at(&id.0, 9), u64_at(&id.0, 17) | 1);   // not the bytes of the part number
    (0..PROBES as u64).map(move |i| a.wrapping_add(b.wrapping_mul(i)) % bits_in_part)
}
```

### Read-counting scratch for the CI gate

```rust
// Source: storage::Scratch is a public trait (crates/storage/src/lib.rs:246-255).
struct CountReads { inner: Arc<dyn Scratch>, reads: AtomicU64 }
impl Scratch for CountReads {
    fn create(&self, n: &str) -> Result<()> { self.inner.create(n) }
    fn write(&self, n: &str, o: u64, d: &[u8]) -> Result<()> { self.inner.write(n, o, d) }
    fn read(&self, n: &str, o: u64, b: &mut [u8]) -> Result<()> { self.reads.fetch_add(1, Ordering::Relaxed); self.inner.read(n, o, b) }
    fn remove(&self, n: &str) -> Result<()> { self.inner.remove(n) }
}
```

## State of the Art

| Old approach | Current approach | Impact |
|--------------|------------------|--------|
| Filter and fences of each run in RAM (O(N), 1.77 B/id) | Filter parts and a static fence tree on disk, read through a bounded cache | RAM = budget + O(log N) runs; warm lookups unchanged; cold lookups read more |
| Blocked Bloom filters ("cache-line blocked") | Same idea at 4 KiB: all probes of a key in one block | One read per lookup; known FP cost is small at 3,000+ keys per block |

**Deprecated:** the `Builder`'s in-RAM run path (`in_ram` > 0, `ram` map) is never used (the only caller passes 0). Delete it in the layout plan to cut code.

## Assumptions Log

| # | Claim | Section | Risk if Wrong |
|---|-------|---------|---------------|
| A1 | Sparse scratch files (a hole between data and side regions when `count < most`) are fine on every scratch file system | ARCH-02 design | A file system without holes wastes `(most - count) x 54` bytes; low impact (counts differ only for repeated ids) |
| A2 | `pread` of 4 KiB from the OS page cache costs about 1 to 3 µs | Read cost | If higher, cold misses and big-store writes are slower than estimated; the bench measures it |
| A3 | Default `index_cache` = 16 MiB (about 9.5M ids warm; at most 80 MiB for 5 live indexes) | ARCH-02 design | Too big for small hosts or too small for big stores; Tuning-settable; the owner can change it |
| A4 | `INDEX_RAM_MARGIN` 1.25 and `INDEX_LOOKUP_MARGIN` 2.0 pass with the new code | Margins | The `checkpoint:decision` shows measured numbers; a warm miss may need 3.0 |
| A5 | `BTreeMap` entry costs about 96 B in `held_bytes` (`MEM_ENTRY`), `FileRun` about 192 B (`RUN_FIXED`) | Memory reporting | A model error; the allocator check in the bench bounds it |
| A6 | A no-op collector should still run the expiry pass and `end_dead_leases` in `slicefs gc` | ARCH-01 | The owner may want `NoCollector` to skip them; one `if` |
| A7 | Host B in the Phase 46 suite runs GC through `gc_report` or `run_collect`/`CollectorThread` | Phase 46 dependency | If it calls another API, D-03 touches other lines |
| A8 | Per-pack lists (`Known.packs`, collect `packs`) cost about 100 B per pack | ARCH-03 inputs | The note's "remaining O(N)" size is off by a factor; not a decision input |
| A9 | The baseline hit/miss ns are representative; they were measured on a machine with load about 20 | Baseline | Ratios in the checkpoint must be taken on a quiet machine, the same one for old and new |

## Open Questions

1. **Does `NoCollector` also skip the expiry pass of `slicefs gc`?**
   - Known: D-07 describes rounds only; the expiry pass deletes refs by name, not packs.
   - Unclear: the owner's intent.
   - Recommendation: no, keep it; say so in the doc. One line to change later.
2. **Which gate applies to the index PRs (47-03, 47-05)?**
   - Known: D-01 does not hold them for Phase 46; STATE.md says GC and store-wiring PRs need `crash.yml` until the in-process suite is in CI; the index serves `collect.rs`.
   - Recommendation: dispatch `crash.yml` (both, 50 rounds) on those branches (owner memory rule), unless the Phase 46 CI job is on `develop`.
3. **The 73 s number: 1 snapshot or 4?**
   - Known: `gc-memory.md` says 1 snapshot; #230 and D-19 say 4; both come from the old collector.
   - Recommendation: the note quotes the doc and states the caveat; no re-measure.
4. **Should `storage-cli` (`crates/storage-cli/src/main.rs:287`) also use a collector service?**
   - It is a separate tool with its own `Refs`; recommendation: leave it.
5. **Default budget `index_cache` and the two margins** are owner or discretion values: `checkpoint:decision` in plan 47-07 with the baseline and new numbers.

## Environment Availability

| Dependency | Required By | Available | Version | Fallback |
|------------|------------|-----------|---------|----------|
| `cargo`/`rustc` | all tests, bench | yes | cargo 1.95.0-nightly (2026-01-30), rustc 1.95.0-nightly | none needed |
| `--offline` crate cache | builds in this sandbox | yes (a scratch crate built offline) | — | none |
| Docker/OrbStack | Linux crash workflow, heaptrack | yes (`/usr/local/bin/docker`, `orb`) | — | not needed for this phase except `crash.yml` dispatch (GitHub) |
| `gh` | merge gate | assumed present (owner workflow) | — | — |

Missing dependencies with no fallback: none.

## Validation Architecture

> `.planning/config.json` has `workflow.nyquist_validation: true`. Commands run in the worktree. Use `PATH="$HOME/.cargo/bin:$PATH"` and `</dev/null`. Use a per-worktree `CARGO_TARGET_DIR` (or `cargo clean`) to avoid the huge shared `target/`. Cold build of `storage-engine` tests: about 1.5 min under load; a warm test run is seconds.

### Test Framework
| Property | Value |
|----------|-------|
| Framework | Rust built-in `cargo test` (unit tests in `src`, integration tests in `tests/`), no nextest requirement |
| Config file | none (`Cargo.toml` features: `conformance`; new: `index-internals`) |
| Quick run command | `PATH="$HOME/.cargo/bin:$PATH" cargo test -p storage-engine --lib index:: </dev/null` (measured: 2 tests, 7.4 s alone) |
| Full suite command | `PATH="$HOME/.cargo/bin:$PATH" cargo test -p storage-engine -p slicefs -p slicefs-cli </dev/null` (long; the CI job is `cargo test --workspace`) |

### Phase Requirements to Test Map
| Req ID | Behavior | Test Type | Automated Command | File Exists? |
|--------|----------|-----------|-------------------|-------------|
| ARCH-01 | `Collector`, `EngineCollector`, `NoCollector` contract on a garbage fixture, `ManualClock`, through `AppBuilder::collector` | integration | `cargo test -p slicefs-cli --test collector_service_tests contract </dev/null` | no, Wave 0 (new file) |
| ARCH-01 | Default collector = today (`run_collect` and `EngineCollector` free the same) | integration | `cargo test -p slicefs-cli --test collector_service_tests default_ </dev/null` | no, Wave 0 |
| ARCH-01 | Mount with `NoCollector`: runs, no pack deleted; positive control with the default frees a pack | integration (in-process `mount::start`) | `cargo test -p slicefs-cli --test collector_wiring_tests no_collector </dev/null` | no, Wave 0 (47-06) |
| ARCH-01 | `slicefs gc` with `NoCollector` ends after one idle round; expiry pass still runs | integration | `cargo test -p slicefs-cli --test collector_wiring_tests gc_with_no_collector </dev/null` | no, Wave 0 (47-06) |
| ARCH-01 | Existing collector and gc tests stay green | integration | `cargo test -p slicefs-cli --test collector_tests --test gc_cli_tests --test gc_clock_tests </dev/null` | yes |
| ARCH-01 | `Recorder` double still starts a mount | unit | `cargo test -p slicefs --lib the_mount_runs_on_a_double_of_the_services </dev/null` | yes |
| ARCH-01 | No production caller of `run_collect`/`collect*` outside `collector.rs` | grep gate | `! grep -rnE "run_collect\|run_rounds\|storage_engine::collect" crates/slicefs/src --include=*.rs \| grep -v "src/collector.rs" \| grep -v "^crates/slicefs/src/mount.rs:2[0-9][0-9][0-9]"` (the one in-src test at mount.rs:2014 is a test) | script in plan 47-04 |
| ARCH-02 | Newest place counts, no scratch file left, with the new layout | unit | `cargo test -p storage-engine --lib index:: </dev/null` | yes (shrink loop, Pitfall 8) |
| ARCH-02 | Damaged filter part / fence page / root page give `Corrupt` | unit | `cargo test -p storage-engine --lib index::tests::a_damaged </dev/null` | partial (data block test exists) |
| ARCH-02 | A part for an id exists when `count < most`; budget 0 works | unit | `cargo test -p storage-engine --lib index:: </dev/null` | no, Wave 0 |
| ARCH-02 | Read counts per lookup (warm hit 1, warm miss 0, cold hit <= depth+2, cold miss <= 1 per run) | integration (feature) | `cargo test -p storage-engine --features index-internals --test index_reads </dev/null` | no, Wave 0 (47-05) |
| ARCH-02 | Memory test at 20,000 and 200,000 ids: `peak(10x) <= INDEX_RAM_MARGIN * peak(1x)` | integration (feature) | `cargo test -p storage-engine --features index-internals --test index_memory </dev/null` | no, Wave 0 (47-07) |
| ARCH-02 | Engine behaviour with a small `index_cache` (eviction) | conformance suites | `cargo test -p storage-engine </dev/null` (model `tuning()` sets a small budget) | yes, after edit |
| ARCH-02 | Lookup bench not slower than margin | manual | `cargo run --release -p index-bench -- --sizes 1000000,4000000 --compare base.json </dev/null` | no, Wave 0 (47-02) |
| ARCH-02 | Bench smoke (output lines) | integration | `cargo test -p index-bench </dev/null` | no, Wave 0 (47-02) |
| ARCH-02 | Put path regression with threads | manual | `cargo test -q --release -p storage-engine --test put_bench -- --ignored --nocapture </dev/null` | yes |
| ARCH-03 | The note exists, has a decision per item, cites measured numbers | doc check | `grep -c "^### Item" docs/research/sharding.md` and a check that each of the 3 items has one of `yes`, `no`, `later`; docs lint if `scripts/` has one | no, Wave 0 (47-08) |

### Sampling Rate
- **Per task commit:** the quick command of the crate touched (`cargo test -p storage-engine --lib index::` or `cargo test -p slicefs-cli --test collector_service_tests`).
- **Per wave merge:** `cargo test -p storage-engine -p slicefs -p slicefs-cli </dev/null`, plus `cargo clippy` as the repo does, plus the grep gate.
- **Phase gate:** full suite green and CI green (`gh pr checks N` exits 0); `crash.yml` on the branches of the index and wiring PRs per Open Question 2; bench `--compare` output pasted in the 47-07 summary.

### Wave 0 Gaps
- [ ] `crates/slicefs-cli/tests/collector_service_tests.rs` (47-01: contract, default-equals-today) and `collector_wiring_tests.rs` (47-06: NoCollector mount test, gc with NoCollector)
- [ ] `crates/storage-engine/tests/index_reads.rs` and `index_memory.rs` (need the `index-internals` feature on the self dev-dependency)
- [ ] `benchmarks/index-bench/` (crate, `tests/smoke.rs`) and the workspace member line
- [ ] `index-internals` feature in `crates/storage-engine/Cargo.toml` and `lib.rs`
- [ ] Framework install: none.

## Security Domain

`security_enforcement` is absent from the config, so it is treated as enabled.

### Applicable ASVS Categories

| ASVS Category | Applies | Standard Control |
|---------------|---------|-----------------|
| V2 Authentication | no | — |
| V3 Session Management | no | — |
| V4 Access Control | yes (limited) | The trait gives the step only; the step has no public constructor; no delete reachable from user code (#389 limit). |
| V5 Input Validation | yes | Scratch pages are read back and checked with `short_hash`; a wrong hash is `Corrupt`, never a silent miss. `collect_with` returns engine errors unchanged. |
| V6 Cryptography | no (integrity only) | `blake3` `short_hash` is a corruption check on local scratch, not authentication; do not hand-roll another hash. |
| V12 Files and resources | yes | Scratch files stay unnamed temp files in the host directory; the cache has a hard byte bound (no unbounded growth from lookups). |

### Known Threat Patterns

| Pattern | STRIDE | Standard Mitigation |
|---------|--------|---------------------|
| A custom collector deletes live data on a shared store | Tampering / Elevation | `Collector` gets only `CollectStep`; the engine runs the condemn, lease, grace, delete protocol (`docs/design/storage-many-writers.md`). |
| A damaged scratch page gives a false "missing" and the collector treats live data as missing | Tampering / Information integrity | `short_hash` on every filter part and fence page; `Corrupt` error. |
| Memory exhaustion from the index at large N | Denial of service | Byte-bounded cache (`Tuning::index_cache`), per `Index`; test at two sizes. |
| A skewed id set overloads one filter part | Denial of service (speed only) | Correctness is kept (false positives only); the cost is one block read. |

## Plan split (small plans, waves, file ownership)

Each plan has 2 or 3 tasks; plans of one wave own disjoint files (D-22). "(46)" marks the Phase 46 gate.

| Plan | Wave | Depends on | Tasks | Files owned |
|------|------|-----------|-------|-------------|
| **47-01** ARCH-01 service, no call-site change | 1 | none | 1. Trait, `CollectStep`, `EngineCollector`, `NoCollector`, `collect_with`, `start_with`, unit tests in `collector.rs`. 2. `App`/`AppBuilder::collector`, `CollectorService` accessor trait (not yet in `MountServices`), export in `lib.rs`; `App` tests. 3. New `collector_service_tests.rs`: contract on both impls + counting wrapper + default-equals-today. | `crates/slicefs/src/collector.rs`, `app.rs`, `lib.rs`, `crates/slicefs-cli/tests/collector_service_tests.rs` |
| **47-02** ARCH-02 bench and baseline | 1 | none | 1. `index-internals` feature, `pub use Loc`, `held_bytes`/`peak_bytes`/`clear_cache` accessors on today's `Index`. 2. `benchmarks/index-bench` crate (counting allocator, counting scratch, `--json`, `--compare`, smoke test), workspace member. 3. Run on today's code, write `BASELINE.md` and update `BENCHMARKS.md`. | `crates/storage-engine/Cargo.toml`, `src/lib.rs`, `src/index.rs` (additive only), `benchmarks/index-bench/**`, root `Cargo.toml`, `benchmarks/BENCHMARKS.md` |
| **47-03** ARCH-02 step A: fence tree and cache | 2 | 47-02 | 1. `Tuning::index_cache` (default 16 MiB), `Index::new(.., cache)`, 4 call lines, model tuning. 2. Page cache (LRU, per `Index`), side region layout, one file per run, streaming fence-tree `Builder`, tree descent in `FileRun`; filter still in RAM. 3. Tests: newest place, no file left, damaged fence page and root, budget 0, shrink the slow test loop. | `crates/storage-engine/src/index.rs`, `store.rs`, `collect.rs`, `reader.rs`, `writer.rs`, `conformance/model.rs` |
| **47-04** ARCH-01 wiring (46) | 2 | 47-01, Phase 46 plans (in-process crash suite, its CI job) | 1. `run_rounds`/`round` take the collector; `gc_with`, `run_gc`, `gc_report` bound; `gc.rs`. 2. `MountServices` bound, mount thread uses `start_with(app.collector(), ..)`, `Recorder` impl. 3. grep gate script (no production caller), move the 46 suite's call lines if any (D-03). | `crates/slicefs/src/gc.rs`, `mount.rs`, `collector.rs`, `app.rs`; a script under `scripts/` |
| **47-05** ARCH-02 step B: filter parts | 3 | 47-03 | 1. Part arithmetic, blocked filter with probes in one part, streaming part writes, all parts written. 2. Remove the RAM `Bloom` and `first`; hashes on parts; damaged-part test; `count < most` test. 3. `index_reads.rs` read-count gate (warm hit 1, warm miss 0, cold bounds). | `crates/storage-engine/src/index.rs`, `tests/index_reads.rs`, `Cargo.toml` (self dev-dependency feature) |
| **47-06** ARCH-01 mount test and docs | 3 | 47-04 | 1. Mount test: positive control and `NoCollector` on a `ManualClock`, watchdog. 2. `gc` with `NoCollector` test (idle round ends the command; expiry still runs). 3. `docs/design/composition-root.md`: new service, the "only the engine deletes" limit (af:plain). | `crates/slicefs-cli/tests/collector_wiring_tests.rs` (new file, so it never overlaps with `collector_service_tests.rs` of 47-01), `docs/design/composition-root.md` |
| **47-07** ARCH-02 memory test and margins | 4 | 47-05 | 1. `index_memory.rs`: 20k and 200k ids, `peak`, constants `INDEX_RAM_MARGIN`/`INDEX_LOOKUP_MARGIN` in `index.rs`, `held_bytes` model finished. 2. Bench run old (worktree at the pre-redesign commit) and new, `--compare`, results in `benchmarks/index-bench/RESULTS.md`; `put_bench` before/after by hand. 3. `checkpoint:decision` for the owner (the two margins and the budget default) with baseline and new numbers; defaults stay until changed; `docs/design/limits.md` update (af:plain). | `crates/storage-engine/tests/index_memory.rs`, `src/index.rs` (constants only), `benchmarks/index-bench/**`, `docs/design/limits.md` |
| **47-08** ARCH-03 note | 5 | 47-07 (numbers), 47-06 | 1. `docs/research/sharding.md` through `af:plain`: measurements table (before and after), `gc-memory.md` citations with the snapshot caveat, the remaining O(N) list. 2. A decision for each of the 3 items with its trigger and the item 3 sketch. 3. Link from `docs/research` index or `gc-memory.md`; `BENCHMARKS.md` pointer. | `docs/research/sharding.md`, `docs/research/gc-memory.md` (one pointer line) |

Waves: **1** = {47-01, 47-02}; **2** = {47-03, 47-04}; **3** = {47-05, 47-06}; **4** = {47-07}; **5** = {47-08}. Within each wave the file sets are disjoint (47-03 owns `index.rs`/engine files, 47-04 owns `slicefs` crate files; 47-05 owns `index.rs`, 47-06 owns a test file and a doc). Plan 47-04 is the only one held by Phase 46. If Phase 46 is late, plan 47-06 and 47-04 move together and the rest (47-01 to 47-03, 47-05, 47-07, 47-08) finish first; 47-08 must not wait for 47-04/47-06 except for the one sentence about the collector service, so the planner may drop that edge.

## Sources

### Primary (HIGH confidence)
- Files read this session in `/Users/alexanderfedin/projects/slicefs-plan-47`: `crates/storage-engine/src/index.rs` (whole), `crates/slicefs/src/collector.rs` (whole), `app.rs` (whole), `gc.rs` (whole), `mount.rs` (ranges 700-860, 1040-1150, 1980-2175, 2290-2420), `storage-engine/src/store.rs` (190-260, 299-310), `collect.rs` (25-75, 100-200, 900-1010, 1315-1380), `reader.rs`, `writer.rs` (ranges), `pack.rs`, `crates/storage/src/scratch.rs`, `crates/storage/src/lib.rs:244-255`, `crates/slicefs-cli/tests/collector_tests.rs`, `lease_tests.rs`, `mount_clock_tests.rs`, `follow_tests.rs`.
- `.planning/` CONTEXT, REQUIREMENTS, ROADMAP, STATE, config; issues #389, #227, #230 (scratch `issues.txt`); #388 text (`plan-46-scratch/issue-388.md`).
- `docs/research/gc-memory.md`, `docs/design/composition-root.md`, `docs/design/limits.md`, `benchmarks/BENCHMARKS.md`.
- Measurements: a scratch harness on a copy of `index.rs` (release, counting allocator), and `cargo test -p storage-engine --lib index::` (7.4 s alone, 70 s under load).

### Secondary (MEDIUM confidence)
- Blocked Bloom filter and bulk-loaded static B+tree designs are standard techniques; no web source was fetched. They are used here as reasoning, and every number about them is computed from the constants above.

### Tertiary (LOW confidence)
- Cost of a `pread` from the OS page cache and the filesystem behavior with holes are [ASSUMED] (A1, A2).

## Metadata

**Confidence breakdown:**
- Standard stack: HIGH, no external package.
- Architecture (ARCH-01): HIGH, every production call site is read and listed.
- Architecture (ARCH-02): MEDIUM, the baseline is measured, the new design is reasoned and its numbers are projections until plan 47-03/47-05 are built.
- Pitfalls: HIGH for those found in code, MEDIUM for performance ones.

**Research date:** 2026-12-10
**Valid until:** 2026-12-24 (the code on `develop` moves fast; Phase 45/46 edit `collector_tests.rs` and the clock paths).
