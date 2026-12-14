# Phase 47: GC policy, index memory and sharding note - Context

**Gathered:** 2026-12-10
**Status:** Ready for planning
**Source:** discuss-phase `--auto` (owner not present). Each gray area is answered from #389, #227, #230 (with the status comments of 2026-12-10), ROADMAP.md, REQUIREMENTS.md and the code on `develop` (44610e24). Reversible choices are decided here, with the reason. The one owner value (the two ARCH-02 margins) is NOT decided: it is a `checkpoint:decision`.

<domain>
## Phase Boundary

ARCH-01, ARCH-02, ARCH-03:

1. **ARCH-01 (#389):** The GC policy is a service of `App`. A `Collector` trait gets only the safe collect step of the engine. `AppBuilder::collector(...)` sets it. The default has today's behavior. A `NoCollector` comes with the crate. The collector thread of the mount and `slicefs gc` use the collector of `App`. No production code calls `crate::collector` round functions directly. Contract tests for each implementation, and a mount test with `NoCollector`.
2. **ARCH-02 (#227):** The RAM of the chunk index (`crates/storage-engine/src/index.rs`) does not grow with the object count. A memory test at two store sizes shows the same peak within a fixed margin. Index lookups in a benchmark are not slower than an agreed margin.
3. **ARCH-03 (#230):** A note in `docs/research/` gives the measurements and a yes, no or later decision for each of the 3 sharding items (index shards, parallel GC walk, shards across nodes).

Not in scope: sharding the packs (out of scope in #230), a parallel GC walk build, a multi-node design beyond a sketch, any change of the store format.
</domain>

<decisions>
## Implementation Decisions

### Phase order and the Phase 46 gate
- **D-01:** Phase 47 depends on Phase 46, because the in-process crash suite (two `App` hosts on one store, a shared `ManualClock`, seeded rounds, host B runs GC; VT-04) and its CI job (VT-05) are the gate of GC wiring changes. The plan that changes the GC wiring of the mount and of `slicefs gc` must not merge before the Phase 46 plans for the in-process crash suite and for its CI job are on `develop`. Plans that do not touch GC wiring (the `Collector` trait and `App` service alone, the index bench, the index redesign, the note) do not wait for Phase 46.
- **D-02:** Merge gate (owner, 2026-12-10): `gh pr checks <N>` exits 0, and the PR head contains the current `develop`. Long tests such as `crash.yml` are optional before a merge. The in-process suite runs in CI, so it covers each PR automatically.
- **D-03:** If the in-process crash suite of Phase 46 calls the collector round functions (`crate::collector::run_collect`, `run_rounds`) directly, the wiring plan of Phase 47 moves those calls to the collector of `App`. The suite file is owned by Phase 46; this plan changes only the call lines.

### ARCH-01: the `Collector` service
- **D-04:** The trait lives in `crates/slicefs/src/collector.rs` (the module that already owns the engine round). It is object safe and `Send + Sync`. `App` keeps it as `Arc<dyn Collector>`, like the other services (plain constructor injection, no DI crate, no global).
- **D-05:** The trait gets a step value, not a store. The step (name: `CollectStep`) holds the engine store, `SliceRefs` and the stop flag. Its one public method runs one engine round (`storage_engine::collect_until`) with the `CollectOptions` that the collector gives. Code outside `slicefs` cannot make a step (no public constructor). The step gives no way to delete an object or a pack. Reason: #389 "only the engine deletes".
- **D-06:** One trait method for one round: the mount thread calls it once each `--gc-interval`, and `slicefs gc` calls it in its loop of rounds (`run_rounds`). The collector decides whether to call the step and with which options. `run_rounds` keeps its stop rule (a round that does nothing ends the command). Reason: one method keeps both callers and all implementations simple; a custom schedule can skip a call.
- **D-07:** The default (name: `EngineCollector`) calls the step with the options that it gets, so the behavior is the same as today. `NoCollector` never calls the step and returns an empty `Collected`. With `NoCollector`, `slicefs gc` ends after its first idle round, and the mount thread runs but deletes nothing.
- **D-08:** Access: `App::collector()` gives the `Arc<dyn Collector>`. The mount uses generic `MountServices` bounds, so the access is one more small accessor trait in the `MountServices` bounds (the planner picks the name), so a test fake can give its own collector.
- **D-09:** The free functions `run_collect`, `round` and `run_rounds` stay as the implementation and as test helpers. Production code in `crates/slicefs/src` (mount, `gc` command) goes through `App`. A grep in the verify step shows no production caller of `crate::collector::run_collect` or `storage_engine::collect*` outside `collector.rs`.
- **D-10:** Contract tests: one shared contract function, run against `EngineCollector` and `NoCollector` (and a counting wrapper that shows the decision is the collector's). They run on a `ManualClock` through `App`/`AppBuilder`, with no real sleep. The mount test with `NoCollector` uses the in-process `mount::start` (no FUSE), a non-zero `gc_interval_secs`, garbage that the default collector would free, and a clock advance of several intervals: the mount runs and the pack count does not go down.
- **D-11:** `docs/design/composition-root.md` lists the new service and the limit "only the engine deletes" (a #389 done-when item). The doc text goes through the af:plain skill (owner rule).

### ARCH-02: index memory
- **D-12:** The index is a scratch file that is made again from the pack tables at each open. A redesign is NOT a store format change, and needs no migration and no format freeze decision.
- **D-13:** Target: the RAM of the index is bounded by a fixed budget, not by the object count. Today it is 10 bits per id (the Bloom filter) plus one id (32 bytes) for each block of 64 entries, for each file run, plus the in-RAM map (`index_in_ram`, 32 Ki entries). The design direction is option 1 of #227: the filter and the fences of a file run go into the scratch file in parts, and a lookup reads the part it needs through a bounded cache. A merge writes the filter and the fences in parts while it runs (option 3 of #227), so a merge does not hold them whole. The research step confirms the design, the cost of a cold lookup, and the cache size. Option 2 (no filter on the largest run) is the fallback if research shows option 1 is too slow.
- **D-14:** The RAM budget is a field of `Tuning` (beside `index_in_ram`), with a default. Reason: `Tuning` is how `App` already gives sizes to every store, and a test can set a small budget so that the bound shows at small sizes.
- **D-15:** The memory test is deterministic and fast: the index reports the bytes it holds (filter parts, fence parts, cache, in-RAM map), and the test keeps the peak. It runs at two store sizes (the planner picks them; for example 1x and 10x, with a small budget so the test takes seconds), and the larger peak must be within the RAM margin of the smaller one. A heap measurement with a counting allocator in the bench tool confirms it for the note.
- **D-16:** The benchmark: `benchmarks/index-bench` was deleted in Phase 41, and the engine index has no bench. A new small `benchmarks/index-bench` crate measures lookups (hit and miss, warm and cold) and peak index RAM at two sizes. It reaches the private `index` module through a feature of `storage-engine` that only the bench and the tests turn on (like the existing `conformance` feature). It runs on the code of today first, so the baseline exists before the redesign.
- **D-17:** The two margins of ARCH-02 (the RAM margin and the lookup margin) are owner values (ROADMAP research flag). They are named constants, `INDEX_RAM_MARGIN` and `INDEX_LOOKUP_MARGIN`, in one place, with a recommended default so the test and the bench pass. The plan has a `checkpoint:decision` for the owner with the recommended default and the measured numbers (baseline and new). Execution does not block on it: the defaults stay until the owner changes them.
- **D-18:** Daemon memory must stay bounded (owner rule); the index budget makes the index part of it bounded. No per-file or per-object RAM is added.

### ARCH-03: the sharding note
- **D-19:** The note is `docs/research/sharding.md`, written through the af:plain skill (owner rule for docs pages). It cites: the ARCH-02 numbers (index RAM before and after, lookup times), `docs/research/gc-memory.md` (the mark walk of about 73 s at 1M files with 4 snapshots, and the heap numbers), and the facts that the index is a scratch file and only item 3 could change the store layout.
- **D-20:** Expected decisions (the note confirms them with the numbers): item 1 (index shards by id prefix) is "no" or "later" if the ARCH-02 index meets the RAM target without shards, with the trigger written down; item 2 (parallel GC walk) is "later", with the trigger "GC time becomes a problem", because no user is affected now (owner rule: no work before it is needed); item 3 (shards across nodes) is "later", with a short design sketch, triggered when multi-node work starts. No prototype of the parallel walk is built in this phase.

### Tests and code rules (carried forward)
- **D-21:** Tests use virtual time (`ManualClock`, `SliceScope`/`InScope`), no real sleep. Every test on a `ManualClock` has a real-time watchdog that fails, not hangs. DI is through `App`/`AppBuilder`; no global (a counting allocator is allowed only in the bench binary, which is a tool).
- **D-22:** Plans are small (2 or 3 tasks each), and plans of the same wave own different files.

- **D-23 (after research):** With `NoCollector`, `slicefs gc` still runs the expiry pass (PIN-02) and `end_dead_leases`. Reason: these change refs and leases, not packs; the `Collector` decides only the engine rounds (#389 scope). Reversible: a later owner wish can move them behind the collector.
- **D-24 (after research, owner rule of 2026-12-10 wins over older STATE.md text):** `crash.yml` is optional before a merge for every Phase 47 PR. The gate is `gh pr checks` exit 0 and a PR head that contains `develop`. The in-process crash suite of Phase 46, once in CI, covers GC and index changes on each PR.
- **D-25 (after research):** The CI test of lookup cost counts scratch reads (deterministic), not time. The ns comparison of `benchmarks/index-bench` is run by hand and recorded; the margin check of ns applies to warm lookups, and cold numbers are reported.

### Claude's Discretion
- Exact type and trait names beyond `Collector`, `NoCollector`, `CollectStep`, `EngineCollector`.
- The part size of the filter and the fences, the cache policy, and the default RAM budget (from research).
- The two store sizes of the memory test, if the test stays at a few seconds.
</decisions>

<canonical_refs>
## Canonical References

**Downstream agents MUST read these before planning or implementing.**

### Requirements and issues
- `.planning/ROADMAP.md` — Phase 47 section, the research flag, and the gate rules
- `.planning/REQUIREMENTS.md` — ARCH-01, ARCH-02, ARCH-03; VT-04, VT-05 (Phase 46)
- GitHub #389 (GC policy as an App service), #227 (index RAM, with the 2026-12-10 status comment), #230 (sharding, with the 2026-12-10 status comment)

### Design
- `docs/design/composition-root.md` — the services of `App`, constructor injection, the list that gets the new service
- `docs/design/storage-many-writers.md` §Collect, §Why this is safe — why only the engine deletes
- `docs/design/clocks.md` — the injected clock, `ManualClock`
- `docs/research/gc-memory.md` — GC and index memory measurements, the method of `scripts/gc-memory/run.sh`
- `benchmarks/BENCHMARKS.md` — the note that the old `index-bench` is gone (Phase 41)

### Code
- `crates/slicefs/src/collector.rs` — `run_collect`, `round`, `run_rounds`, `CollectorThread`
- `crates/slicefs/src/app.rs` — `App`, `AppBuilder`, `MountServices`
- `crates/slicefs/src/mount.rs` — `start` (in-process mount), the collector thread start (line ~1121)
- `crates/slicefs/src/gc.rs` — `gc_with` calls `run_rounds`
- `crates/storage-engine/src/index.rs` — the index (`Bloom`, `FileRun`, `Builder`, `settle`, `merged`)
- `crates/storage-engine/src/store.rs` — `Tuning::index_in_ram`
- `crates/storage-engine/src/collect.rs`, `reader.rs`, `writer.rs` — the users of `Index`
</canonical_refs>

<code_context>
## Existing Code Insights

### Reusable Assets
- `storage_engine::collect_until(store, refs, opts, stop)`: the safe engine round; the step wraps it.
- `crate::stop::StopSignal`: the stop flag and the clock-driven wait of the collector thread.
- `mount::start(&app, &store, &args, ..)`: an in-process mount, used by mount tests (for example the `ro_compat` collector test near mount.rs:1985).
- `storage::TempScratch` and the in-src tests of `index.rs`: a quick way to build runs in tests.
- The `conformance` feature of `storage-engine`: the pattern for a test-only public module.

### Established Patterns
- Services of `App` are traits with a default, set by `AppBuilder` methods, kept in `Inner` (see `StoreOpener`, `HostPlaces`, `Hashers`, `Clock`).
- `Tuning` carries sizes of every store, given by `AppBuilder::tuning`.

### Integration Points
- `Index::new(scratch, store.t.index_in_ram)` in `collect.rs` (2 places), `reader.rs`, `writer.rs`: each gets the RAM budget from `Tuning` too.
- `CollectorThread::start_beside` in `mount.rs` and `run_rounds` in `gc.rs`: each gets the collector of `App`.
</code_context>

<specifics>
## Specific Ideas

- Phase 46 dependency by topic: "the in-process crash suite" plan and "its CI job and gate rule" plan.
- The owner decision is only the two margins; everything else is reversible and decided above.
</specifics>

<deferred>
## Deferred Ideas

- A parallel GC mark walk by key range (#230 item 2): build when GC time becomes a problem.
- Shards across nodes (#230 item 3): build when multi-node work starts.
- Index shards by id prefix (#230 item 1): only if the bounded index of ARCH-02 is not enough.
</deferred>

---

*Phase: 47-gc-policy-index-memory-and-sharding-note*
*Context gathered: 2026-12-10*
