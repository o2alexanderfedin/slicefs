---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 01
subsystem: gc
tags: [collector, app, di, arch-01]
status: complete
requires: []
provides:
  - "Collector trait, CollectStep, EngineCollector, NoCollector, collect_with (crates/slicefs/src/collector.rs)"
  - "CollectorService accessor, AppBuilder::collector, Inner.collector (crates/slicefs/src/app.rs)"
affects: [47-04, 47-06]
tech-stack:
  added: []
  patterns: ["service of App: trait + AppBuilder setter + default in Inner (constructor injection)"]
key-files:
  created:
    - crates/slicefs-cli/tests/collector_service_tests.rs
  modified:
    - crates/slicefs/src/collector.rs
    - crates/slicefs/src/app.rs
    - crates/slicefs/src/lib.rs
decisions:
  - "the_default_frees_what_run_collect_frees compares packs only: two stores made the same way differ by 1-2 bytes before any round (probable cause: wall-clock file times in the records; random ids per store also exist)"
metrics:
  duration: "about 1 h"
  completed: 2026-12-10
actuals:
  tokens: 4950     # chars/4 over the crates diff (19,789 chars)
  tasks: 2
  commits: 11      # git rev-list --count plan_head_before..HEAD; includes 8 planning-only commits of develop merged in. First-parent count: 3 (2 task commits + 1 merge)
plan_head_before: 63fc0fa3dcf9cf23f7a6b372f3af4d9edba2bce7
plan_head_after: 1cfb6be69a76a89a3a07671362c5d8e6f8fff665
---

# Phase 47 Plan 01: Collector service of App Summary

The GC policy is a service of `App`: a `Collector` trait gets only a `CollectStep` (one `collect_until` round with `SliceRefs`, no public constructor), `EngineCollector` is the default (today's round), `NoCollector` never runs the step, and `AppBuilder::collector` / `CollectorService::collector` set and give it. No call site changed.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 7ec07bd1 | feat(47-01): the GC policy is a service of App |
| 2 | eb795ce3 | test(47-01): one contract for each collector of App |
| - | 1cfb6be6 | Merge origin/develop into feature/47-01-collector-service (planning files only) |

PR: #454 (feature/47-01-collector-service into develop), head 1cfb6be6. Not merged (orchestrator gate).

## Final signatures (for plans 47-04 and 47-06)

```rust
// crates/slicefs/src/collector.rs
pub struct CollectStep<'a> { store: &'a Store, stop: &'a AtomicBool }   // private fields
impl CollectStep<'_> {
    pub fn run(&self, opts: &CollectOptions) -> Result<Collected>;      // collect_until(store, &SliceRefs, opts, stop)
}
pub trait Collector: Send + Sync {
    fn collect(&self, step: &CollectStep<'_>, opts: &CollectOptions) -> Result<Collected>;
}
#[derive(Debug, Default, Clone, Copy)] pub struct EngineCollector;      // step.run(opts)
#[derive(Debug, Default, Clone, Copy)] pub struct NoCollector;          // Ok(Collected::default())
pub fn collect_with(collector: &dyn Collector, store: &Store, opts: &CollectOptions, stop: &AtomicBool) -> Result<Collected>;

// crates/slicefs/src/app.rs (CollectorService re-exported from the crate root)
pub trait CollectorService { fn collector(&self) -> Arc<dyn Collector>; }
impl CollectorService for App { .. }                                    // Arc::clone(&inner.collector)
impl AppBuilder { pub fn collector(mut self, c: Arc<dyn Collector>) -> Self; }  // default Arc::new(EngineCollector)
```

`MountServices` is unchanged (plan 47-04 adds `CollectorService` to its bounds). `run_collect`, `round`, `run_rounds`, `CollectorThread`, `collect_loop` are unchanged; `run_collect` got doc text only.

## Fixtures copied into collector_service_tests.rs

From `collector_tests.rs` (only those used): `RENEW`, `POLL`, `EXPIRE`, `short()`, `watchdog(name, limit)`, `LIMIT`, `MIB`, `data`, `write_big`, `unlink`, `read_big`, `unmount`, `mounted_on`, `seeded_on`, `with_garbage_on`. Changed: `manual_app(&clock)` became `manual_builder(&clock) -> AppBuilder` so a test can add `.collector(..)`. New helpers: `STEP`, `packs(store)`, `round_of(app, clock, store, stop)`, `Counting`, `contract`. Not copied: `wait_until` (real-time poll), `Lines`, `short_app`, `mounted`, `seeded`, `with_garbage`, `pack_bytes*`, `name_of` (not used).

## Test output

- `cargo test -p slicefs-cli --test collector_service_tests`: `test result: ok. 3 passed` (the_default_collector_of_app_is_the_engine_round, every_collector_keeps_the_contract, the_default_frees_what_run_collect_frees).
- `cargo test -p slicefs --lib app::`: `test result: ok. 5 passed`.
- `cargo test -p slicefs --doc collector`: two summary lines: the first is `ok. 0 passed; 1 filtered out` (the lib-doc filter pass), the second `ok. 1 passed` (`collector::CollectStep (line 61) - compile fail ... ok`). Cause checked: with the fence plain, the only error is `E0451: fields store and stop of struct CollectStep are private`.
- `cargo test -p slicefs --lib collector`: `ok. 1 passed`.
- Regression: `cargo test -p slicefs-cli --test collector_tests`: `ok. 11 passed`.
- `scripts/safety/clippy.sh`: `CLIPPY ... result=ok`, `UNSAFE ... result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- Acceptance greps: all as expected (trait 1, collect_with 1, `pub fn` in `impl CollectStep` 1, lib.rs CollectorService 1, `pub fn collector(mut self` 1, MountServices bound unchanged 1, no diff in mount.rs/gc.rs/collector_tests.rs/common/mod.rs; compile_fail 1, `fn contract` 1, `thread::sleep` 0, `watchdog(` 4).

## Deviations from Plan

1. **[Plan fallback] the_default_frees_what_run_collect_frees compares packs only.** Run: `packs` equal (2 and 2), `bytes` 4227292 vs 4227290. Cause found in the store: before any round the two stores already differ by 1-2 bytes (small packs 966 vs 968, 219-221 bytes; data pack 4226282 vs 4226284), and the gap changes between runs. Probable cause (not proven): file times come from the wall clock (`SystemTime::now`, filesystem.rs near line 2399) and are kept in the records; the stores also have random ids. In one of two diagnostic runs the freed bytes matched, so a bytes assertion would fail only sometimes. The plan allows this fallback; the test doc says why.
2. **Task split:** the `compile_fail` doctest and the `run_collect` doc text (Task 2 items) went into the Task 1 commit.
3. **GSD executor steps not run (owner rules win):** no STATE.md / ROADMAP.md / REQUIREMENTS.md updates and no `.planning` commit; this SUMMARY is written in the main checkout and not committed. The executor's `agent-*` branch check does not apply: the owner rules name `feature/47-01-collector-service`; the branch is not main or develop.
4. **Merge commit trailer:** the merge of `origin/develop` was amended to carry the Co-Authored-By trailer.
5. Doc text of `Collector` names "plan 47-04" as the start of the wiring, as the plan asked.

## Crash test

Not dispatched: this PR changes no call site of GC, lease, or mount wiring, so a run gives no new evidence (optional per D-24).

## Known Stubs

None.

## Issues filed

None. No flake seen.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/collector_service_tests.rs (in worktree and on PR head)
- FOUND: 7ec07bd1, eb795ce3, 1cfb6be6 (ancestors of HEAD, pushed)
- FOUND: PR #454 (gh pr list count 1)
