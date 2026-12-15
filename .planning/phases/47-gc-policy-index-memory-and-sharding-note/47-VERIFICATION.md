---
phase: 47-gc-policy-index-memory-and-sharding-note
verified: 2026-12-15T02:41:35Z
status: passed
score: 4/4 must-haves verified (SC3 lookup half by owner override)
verified_code: "origin/develop 9338c6b6 (merge of PR #619), read in the worktree"
covered_files:
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-01-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-01-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-02-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-02-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-03-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-03-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-04-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-04-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-05-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-05-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-06-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-06-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-07-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-07-SUMMARY.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-08-PLAN.md
  - .planning/phases/47-gc-policy-index-memory-and-sharding-note/47-08-SUMMARY.md
  - Cargo.toml
  - benchmarks/BENCHMARKS.md
  - benchmarks/index-bench/BASELINE.md
  - benchmarks/index-bench/Cargo.toml
  - benchmarks/index-bench/RESULTS.md
  - benchmarks/index-bench/src/main.rs
  - benchmarks/index-bench/tests/smoke.rs
  - crates/slicefs-cli/tests/collector_service_tests.rs
  - crates/slicefs-cli/tests/collector_wiring_tests.rs
  - crates/slicefs/src/app.rs
  - crates/slicefs/src/collector.rs
  - crates/slicefs/src/gc.rs
  - crates/slicefs/src/lib.rs
  - crates/slicefs/src/mount.rs
  - crates/storage-engine/Cargo.toml
  - crates/storage-engine/src/collect.rs
  - crates/storage-engine/src/conformance/model.rs
  - crates/storage-engine/src/index.rs
  - crates/storage-engine/src/lib.rs
  - crates/storage-engine/src/reader.rs
  - crates/storage-engine/src/store.rs
  - crates/storage-engine/src/writer.rs
  - crates/storage-engine/tests/index_memory.rs
  - crates/storage-engine/tests/index_reads.rs
  - docs/design/composition-root.md
  - docs/design/limits.md
  - docs/design/unsafe-review.md
  - docs/research/gc-memory.md
  - docs/research/sharding.md
covered_digest: "v4:sha256:d2b41703906581c20408847c8d4d36c1b42349be122cc3b7f136d36dacbde9ed"
behavior_unverified: 0
overrides_applied: 1
overrides:
  - must_have: "The lookups of benchmarks/index-bench are not slower than an agreed margin (ARCH-02, SC3 second sentence)"
    reason: "Owner answer of 2026-12-15: accept ARCH-02. INDEX_LOOKUP_MARGIN 2.0 (owner keep-defaults on #227) applies to warm lookups of a store that the cache budget covers (D-25). The bench ran again on 2026-12-15 (develop 9f6d0dfd against the old code 14847162) with the command of RESULTS.md: the warm ratios at 1M and 4M ids are 1.034 to 1.369, below 2.0 (RESULTS.md Run 4). Cold lookups and lookups of a store larger than the budget cost more by design: the RAM budget is fixed."
    accepted_by: "owner"
    accepted_at: "2026-12-15T04:10:00Z"
re_verification:
  previous_status: human_needed
  previous_score: 3/4
  updated: "2026-12-15T04:10:00Z"
  change: "Record update. The owner accepted ARCH-02 on 2026-12-15. The bench ran again with the RESULTS.md command (about 80 s): warm ratios 1.034 to 1.369 at 1M and 4M ids; RESULTS.md has a new Run 4 and marks Runs 1 and 2 as before PR #499. sharding.md no longer calls PR #499 open. No engine code changed."
human_verification: []
resolved_human_verification:
  - test: "Owner decision on SC3 / ARCH-02, second sentence: 'The lookups of benchmarks/index-bench are not slower than an agreed margin.' The only page in the repo with lookup numbers, benchmarks/index-bench/RESULTS.md (last change 06aed53b, before the fix), records warm-miss ratios 2.463 and 2.802 at 1M and 4M ids, above INDEX_LOOKUP_MARGIN (2.0), and '--compare' exit 2. The fix 71f4b768 (PR #499, fixes #496) is on develop. The numbers after the fix (warm hit 0.659 to 1.062, warm miss 1.115 to 1.634) are only in the PR #499 body, from 3 runs of the author on a loaded machine. No CI gate checks ns (D-25: by hand). Cold lookups are 5.1 to 47.4 times slower, and 'warm' lookups of a store that is larger than the cache budget are 3.2 to 24 times slower (200,000 ids, 32 KiB); D-25 puts these out of the margin. The #227 comment of 2026-12-11T17:15:38Z says 'keep-defaults'; the 47-07 SUMMARY says the answer is open, and the 47-07 Task 3 checkpoint has auto_select keep-defaults."
    expected: "The owner does one of these: (a) runs 'cargo run --release -p index-bench -- --sizes 1000000,4000000 --in-ram 32768 --cache 16777216 --compare <old.json>' on develop against the old code 14847162, and records in RESULTS.md that each warm ratio is at most 2.0; or (b) accepts the PR #499 numbers and the D-25 scope (warm lookups of a store that the budget covers) with the override below."
    why_human: "The agreed margin and its scope are owner values (D-17). The verifier cannot measure again (no second worktree for the old code; a bench run is not a read-only check), and the in-repo evidence still shows the ratio above the margin. Suggested override: must_have: 'The lookups of benchmarks/index-bench are not slower than an agreed margin'; reason: 'INDEX_LOOKUP_MARGIN 2.0 (owner keep-defaults on #227) applies to warm lookups of a store that the cache budget covers (D-25). After 71f4b768 (PR #499) the warm ratios at 1M and 4M ids are 0.66 to 1.63. Cold lookups and lookups of a store larger than the budget cost more by design: the RAM budget is fixed.'"
---

# Phase 47: GC policy, index memory and sharding note Verification Report

**Phase Goal:** The GC policy is a service of `App`, and only the engine deletes. The chunk index RAM does not grow with the object count. Sharding has a written decision.
**Verified:** 2026-12-15T02:41:35Z
**Status:** passed (SC3 lookup half by owner override)
**Re-verification:** Record update on 2026-12-15T04:10:00Z. The owner accepted ARCH-02 on 2026-12-15. `RESULTS.md` has new lookup numbers (Run 4, warm ratios 1.034 to 1.369 at 1M and 4M ids), and `sharding.md` line 57 no longer calls PR #499 open. No engine code changed.

**Code under check:** `origin/develop` at `9338c6b6` (merge of PR #619), read in the worktree. `git diff --quiet 9338c6b6 -- . ':(exclude).planning'` exits 0, so the code is the same as `develop`. CI evidence: run 49442488992 (CI, `push`, head `9338c6b6`), all 3 jobs `success`.

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | A `Collector` trait gets only the safe collect step of the engine. `AppBuilder::collector(...)` sets it. The default has today's behavior, and a `NoCollector` is also available. Contract tests cover each implementation. | VERIFIED | `crates/slicefs/src/collector.rs`: `pub trait Collector: Send + Sync` with one method `collect(&self, step: &CollectStep, opts)`. `CollectStep` has private fields and one method `run`, which calls `storage_engine::collect_until` with `metadata::refs::SliceRefs` and the stop flag. A `compile_fail` doctest shows that code outside the crate cannot make a step (`ok` in run 49442488992). `EngineCollector` calls `step.run(opts)`; `NoCollector` returns `Collected::default()`. `app.rs:267` `AppBuilder::collector`; `app.rs:318` default `Arc::new(EngineCollector)`; `impl CollectorService for App` (`app.rs:202`). Tests in `collector_service_tests.rs`: `every_collector_keeps_the_contract` runs one `contract` function on `EngineCollector` (frees) and `NoCollector` (empty result, same pack count), each in a counting wrapper on a `ManualClock`; `the_default_frees_what_run_collect_frees` (same freed pack count as the round of today; bytes not compared, see 47-01 deviation 1). All `ok` in run 49442488992. |
| 2 | The collector thread of the mount and `slicefs gc` both use the collector of `App`. Nothing calls `crate::collector` directly. A mount test with `NoCollector` shows that the mount runs and that no pack is deleted. | VERIFIED | `gc.rs:168` `crate::collector::run_rounds(&*app.collector(), ...)`; `mount.rs:1193` `CollectorThread::start_with(app.collector(), ...)`. `MountServices` includes `CollectorService` (`app.rs:75`). Reading of "nothing calls `crate::collector` directly": both production paths call functions of the module, but each round goes through the collector of `App` (the D-09 meaning of 47-04). The D-09 grep (production part of `crates/slicefs/src` and `crates/slicefs-cli/src`, without `collector.rs`) prints `0`. A wider grep of all `crates/*/src` for `run_collect`, `collect_until(`, `storage_engine::collect(` and `CollectorThread::start` without the cut at `#[cfg(test)]` finds, besides the engine itself (`storage-engine/src/collect.rs:270,282`) and comment lines in `chunk-store`, only `collector.rs` and `mount.rs:2135` (inside `mod tests`, line 1580). `storage-cli/src/main.rs` imports `storage_engine::collect` with its own `BuildRefs`: a separate engine tool, out of scope by the 47-04 plan, and it does not call `crate::collector`. Tests in `collector_wiring_tests.rs`: `gc_uses_the_collector_of_the_app`, `the_mount_thread_uses_the_collector_of_the_app`, `a_mount_with_no_collector_deletes_nothing` (3 thread rounds on a `ManualClock`, a 2 MiB write reads back, every pack name from before is still there), positive control `a_mount_with_the_default_collector_frees_packs`, and `gc_with_no_collector_ends_after_one_idle_round_and_still_ends_a_pin`. All `ok` in run 49442488992. "Only the engine deletes": no production file of `slicefs`, `slicefs-cli`, `chunk-store` or `metadata` removes a pack (grep for `remove_file`, `remove_dir_all`, `delete_pack`, `remove_pack`; the hits are a partial tar output file in `roots.rs:699` and rehash temp folders). See Tech Debt for the public test entry points. |
| 3 | A memory test at two store sizes shows the same peak index RAM within a fixed margin. The lookups of `benchmarks/index-bench` are not slower than an agreed margin. | PASSED (override) | **RAM half: VERIFIED.** `crates/storage-engine/tests/index_memory.rs` builds the index at 20,000 and 200,000 ids (`index_in_ram` 1,024, `index_cache` 32 KiB), does 2,000 hits and 2,000 misses, and asserts `peak(200k) <= INDEX_RAM_MARGIN (1.25) x peak(20k)`. `the_index_ram_does_not_grow_with_the_ids ... ok` in run 49442488992. The 47-07 SUMMARY gives 295,504 and 296,128 bytes (ratio 1.002); the old code gave 2.203 (`BASELINE.md`). The design behind it is on develop: fence tree and filter parts in the scratch file, a byte-bounded `PageCache` (`index.rs:167`), `Tuning::index_cache`. Limits: the test uses a small budget, so the store is larger than the cache. At the default 16 MiB cache and 1M/4M ids, the model ratio is 2.151 because the cache fills to its budget; the bound above 4M ids is from the model, not measured. **Lookup half: not proven in the repo.** `INDEX_LOOKUP_MARGIN` is 2.0 (`index.rs:61`). `RESULTS.md` (last change 06aed53b, before the fix) records warm miss 2.463 and 2.802 at 1M/4M ids and `--compare` exit 2. Fix 71f4b768 (`perf(496)`, slab LRU) is on develop and #496 is CLOSED; the numbers after the fix (warm 0.659 to 1.634) are only in the PR #499 body. No CI gate on ns exists (D-25; CI gates scratch reads with `index_reads.rs`, `ok`). Cold lookups (5.1 to 47.4 times) and lookups of a store larger than the budget (3.2 to 24 times at 200,000 ids) are out of the margin by D-25, a phase decision. The owner answer: the #227 comment of 2026-12-11T17:15:38Z says "keep-defaults"; the 47-07 SUMMARY says "open"; the Task 3 checkpoint has `auto_select="keep-defaults"`. Under D-17 the value is 2.0 in both cases. **Update 2026-12-15:** the bench ran again with the command of `RESULTS.md` (develop `9f6d0dfd` against `14847162`): warm ratios 1.034, 1.153, 1.075 and 1.369, all below 2.0 (`RESULTS.md` Run 4). The owner accepted ARCH-02 by override. |
| 4 | A note in `docs/research/` gives the measurements and a yes, no or later decision for each of the 3 sharding items of #230 (index shards, parallel GC walk, shards across nodes). | VERIFIED | `docs/research/sharding.md`: `### Item 1: index shards by id prefix` Decision: no; `### Item 2: parallel GC walk` Decision: later; `### Item 3: shards across nodes` Decision: later, each with a `Trigger:` line. It quotes the heap tables of `BASELINE.md` and `RESULTS.md`, the CI ratio 1.002, the cold costs, the 73 s GC time of `gc-memory.md` (1 snapshot, old collector, not measured again), the scratch-file fact, and the per-pack lists that still grow. `gc-memory.md:181` links to the note. PR #500 MERGED 2026-12-11. One stale sentence: "PR #499 (open on 2026-12-11 ...)"; #499 merged at 18:02 that day (Info). |

**Score:** 4/4 truths verified (SC3 lookup half by owner override, with new bench numbers in `RESULTS.md` Run 4)

### Plan must-haves (merged in; none reduce the roadmap scope)

| Plan | Truth (short) | Status | Evidence |
|------|---------------|--------|----------|
| 47-01 | `AppBuilder::collector`, `CollectorService`, default `EngineCollector`; `CollectStep` only; `NoCollector` runs no step; one contract on both | VERIFIED | Row 1. gsd artifacts 4/4, key links 2/2. Truth 5 ("no call-site change in this plan") was a plan-time limit; 47-04 then changed the call sites. |
| 47-02 | `index-bench` with heap and model peak, ns and reads; `BASELINE.md`; the two margins in `index.rs`; `index-internals` feature; smoke test in CI | VERIFIED | `lib.rs:16-19` (`pub mod index` only with the feature); `index.rs:55` and `:61`; `BASELINE.md` exists; `the_bench_prints_every_line` and `compare_prints_a_line_for_each_size_and_kind` `ok` in run 49442488992. gsd 4/4, 2/2. |
| 47-03 | Fence tree in the scratch file; byte-bounded LRU page cache from `Tuning::index_cache`; budget 0 still right; no read under the cache lock; damaged page gives `Corrupt` | VERIFIED | `index.rs` `PageCache` (`:167`); `PageCache::with` (`:317-340`) drops the lock before `load()` reads the page from scratch, and only cached bytes are read under the lock (also after 71f4b768); `store.rs` `index_cache`, call sites in `reader.rs`, `writer.rs`, `collect.rs` (gsd key links 2/2). Tests `a_zero_budget_still_finds`, `a_damaged_fence_page_is_corrupt`, `a_damaged_root_is_corrupt`, `a_damaged_run_is_corrupt` `ok` in run 49442488992. |
| 47-04 | `slicefs gc` and the mount thread use the collector of `App`; `MountServices` has `CollectorService`; D-09 grep 0; `run_collect`, `round`, `run_rounds` stay; merge after the Phase 46 suite | VERIFIED | Row 2. Phase 46 suite PRs #461 and #487 (CI job) merged at 08:27 and 15:51 on 2026-12-11; #495 merged at 17:15 the same day. gsd 5/5, 2/2. |
| 47-05 | Filter parts in the scratch file; nothing in a file run grows with its ids; every part written; damaged part gives `Corrupt`; CI gate on reads per lookup | VERIFIED | `a_damaged_filter_part_is_corrupt` and `the_reads_per_lookup_stay_bounded` `ok` in run 49442488992. gsd 2/2, 1/1. |
| 47-06 | `NoCollector` mount and `slicefs gc` tests with positive controls; `composition-root.md` lists the service and "only the engine deletes"; #389 evidence comment | VERIFIED | Row 2. `composition-root.md` lines 56, 62-87, 98-101. #389 comment of 2026-12-11T17:27:45Z lists each "done when" item. gsd 2/2, 1/1. |
| 47-07 | CI memory test at 20,000 and 200,000 ids; bench old vs new; warm ns checked by hand; owner sees the margins; `limits.md` says what the index holds and passes docs-check | VERIFIED as written | The plan truths ask for a hand check and a question to the owner, not for a pass. Both happened (`RESULTS.md`, #227 comment of 2026-12-11T17:11:54Z). `limits.md` "Pack index memory" (lines 139-150). `python3 -I scripts/docs-check.py pages` on `limits.md`, `sharding.md`, `gc-memory.md` and `composition-root.md`: `pages: ok`, exit 0. "Went through af:plain" is SUMMARY evidence only. The result of the hand check is row 3. gsd 3/3, 2/2. |
| 47-08 | Note with one decision and trigger per item; cites the numbers and the GC time with its snapshot count; scratch-file fact; per-pack terms; no prototype; passes docs-check | VERIFIED | Row 4. docs-check `pages: ok` (see 47-07 row). af:plain is SUMMARY evidence only. gsd 2/2, 2/2. |

No plan has `prohibitions:` and no plan has a `<human-check>` block.

### Required Artifacts

| Artifact | Expected | Status | Details |
|----------|----------|--------|---------|
| `crates/slicefs/src/collector.rs` | `Collector`, `CollectStep`, `EngineCollector`, `NoCollector`, `collect_with`, `start_with` | VERIFIED | Wired from `app.rs`, `gc.rs`, `mount.rs`. |
| `crates/slicefs/src/app.rs` | `AppBuilder::collector`, `CollectorService`, `MountServices` with 4 traits | VERIFIED | Default `EngineCollector`. |
| `crates/slicefs-cli/tests/collector_service_tests.rs` | Contract and default tests | VERIFIED | `ok` in CI. |
| `crates/slicefs-cli/tests/collector_wiring_tests.rs` | Wiring tracers and `NoCollector` tests with controls | VERIFIED | `ok` in CI. |
| `crates/storage-engine/src/index.rs` | Fence tree, filter parts, `PageCache`, margins, accessors | VERIFIED | Slab LRU of 71f4b768 present. |
| `crates/storage-engine/tests/index_memory.rs` | Two-size RAM test | VERIFIED | `ok` in CI. |
| `crates/storage-engine/tests/index_reads.rs` | Reads-per-lookup gate | VERIFIED | `ok` in CI. |
| `benchmarks/index-bench/` (`src/main.rs`, `tests/smoke.rs`, `BASELINE.md`, `RESULTS.md`) | Bench, baseline, results | VERIFIED | `RESULTS.md` Run 4 (2026-12-15) has the numbers after 71f4b768; Runs 1 and 2 are marked as before PR #499. |
| `docs/design/composition-root.md`, `docs/design/limits.md` | Service and index RAM limit | VERIFIED | See plan rows. |
| `docs/research/sharding.md` | Decision note of #230 | VERIFIED | The stale "open" sentence about PR #499 was fixed on 2026-12-15. |

gsd `verify.artifacts`: 25/25 over the 8 plans. gsd `verify.key-links`: 14/14.

### Key Link Verification

| From | To | Via | Status | Details |
|------|----|-----|--------|---------|
| `app.rs` | `collector.rs` | `Inner.collector`, default `EngineCollector` | WIRED | `app.rs:318`. |
| `collector.rs` | `storage-engine/src/collect.rs` | `CollectStep::run` -> `collect_until` with `SliceRefs` | WIRED | `collector.rs:83`. |
| `gc.rs` | `app.rs` | `run_rounds(&*app.collector(), ...)` | WIRED | `gc.rs:168`. |
| `mount.rs` | `collector.rs` | `CollectorThread::start_with(app.collector(), ...)` | WIRED | `mount.rs:1193`, production part. |
| `reader.rs`, `writer.rs`, `collect.rs` | `index.rs` | `Index::new(scratch, index_in_ram, index_cache)` | WIRED | gsd key links. |
| `index_memory.rs`, `index_reads.rs`, `index-bench` | `index.rs` | `index-internals` feature | WIRED | `storage-engine/Cargo.toml:22,25`; `index-bench/Cargo.toml:10`. |
| `sharding.md` <-> `RESULTS.md`, `gc-memory.md` | - | relative links | WIRED | gsd key links. |

### Data-Flow Trace (Level 4)

Not applicable: library code, tests and docs, no rendered data.

### Behavioral Spot-Checks

No local test runs were needed. CI evidence on the same code (run 49442488992, macOS job, `cargo test --workspace`; 0 `test result: FAILED` lines in the log):

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Contract on both collectors | `gh run view 49442488992 --log \| grep every_collector_keeps_the_contract` | `ok` | PASS |
| `NoCollector` mount deletes nothing; control frees | same, `a_mount_with_no_collector_deletes_nothing`, `a_mount_with_the_default_collector_frees_packs` | `ok`, `ok` | PASS |
| `slicefs gc` with `NoCollector` | same, `gc_with_no_collector_ends_after_one_idle_round_and_still_ends_a_pin` | `ok` | PASS |
| `CollectStep` cannot be made outside the crate | same, `collector::CollectStep (line 65) - compile fail` | `ok` | PASS |
| Index RAM flat at two sizes | same, `the_index_ram_does_not_grow_with_the_ids` | `ok` | PASS |
| Reads per lookup bounded | same, `the_reads_per_lookup_stay_bounded` | `ok` | PASS |
| Damaged index pages give `Corrupt`; budget 0 works | same, `index::tests::a_damaged_*`, `a_zero_budget_still_finds` | 4 x `ok`, `ok` | PASS |
| Bench smoke | same, `the_bench_prints_every_line`, `compare_prints_a_line_for_each_size_and_kind` | `ok`, `ok` | PASS |
| D-09 grep | `find crates/slicefs/src crates/slicefs-cli/src -name '*.rs' ! -path '*/collector.rs' -exec awk '/^#\[cfg\((all\()?test/{exit} {print FILENAME":"FNR": "$0}' {} \; \| grep -Ev '^[^:]+:[0-9]+: *//' \| grep -cE 'run_collect\(\|collector::round\(\|storage_engine::collect(_until)?\(\|collect_until\(\|CollectorThread::start(_beside)?\('` | `0` | PASS |
| Warm lookups within 2.0 after 71f4b768 | `index-bench --compare` | not run (see Human Verification) | SKIP |

### Probe Execution

Step 7c: SKIPPED. No `scripts/*/tests/probe-*.sh` exists, and no plan or SUMMARY names a probe.

### Requirements Coverage

| Requirement | Source Plan | Description | Status | Evidence |
|-------------|-------------|-------------|--------|----------|
| ARCH-01 | 47-01, 47-04, 47-06 | GC policy is a service of `App`: `Collector` trait with only the safe step, `AppBuilder::collector`, default with today's behavior, `NoCollector`; mount thread and `slicefs gc` use it; nothing calls `crate::collector` directly; contract tests and a mount test with `NoCollector` (#389) | SATISFIED | Rows 1 and 2. #389 CLOSED 2026-12-14. |
| ARCH-02 | 47-02, 47-03, 47-05, 47-07 | Chunk index RAM does not grow with the object count: memory test at two sizes within a fixed margin; `index-bench` lookups not slower than an agreed margin (#227) | SATISFIED (override) | Row 3. RAM half proven in CI. Lookup half: owner override of 2026-12-15; `RESULTS.md` Run 4 has warm ratios 1.034 to 1.369 after PR #499. #227 CLOSED 2026-12-14; #496 CLOSED 2026-12-11. |
| ARCH-03 | 47-08 | Note in `docs/research/` with measurements and a yes/no/later decision for each of the 3 sharding items of #230 | SATISFIED | Row 4. #230 CLOSED 2026-12-14. |

No orphaned requirements: `grep -n "Phase 47" .planning/REQUIREMENTS.md` gives only ARCH-01, ARCH-02 and ARCH-03.

**Record gap (does not change the status):** none of the 8 SUMMARY files of Phase 47 has a requirements key (`requirements:` or `requirements-completed:`). The 8 PLAN files each have `requirements:`. Tools that read the SUMMARY key see no requirement for this phase.

### Anti-Patterns Found

| File | Line | Pattern | Severity | Impact |
|------|------|---------|----------|--------|
| `crates/slicefs/src/collector.rs` | 228-240, 51 | `CollectorThread::start` and `start_beside` hard-code `Arc::new(EngineCollector)`; `run_collect` calls the engine round directly | Warning | Public entry points around the collector of `App`. Only tests call them (`collector_tests.rs`, `collector_service_tests.rs`); no production path uses them. A program that embeds SliceFS could call them. No issue tracks this. |
| `benchmarks/index-bench/RESULTS.md` | 146-160 | Numbers before 71f4b768 | Fixed 2026-12-15 | Run 4 added with the numbers after the fix; Runs 1 and 2 are marked as before PR #499. |
| `docs/research/sharding.md` | 57 | "PR #499 (open on 2026-12-11 ...)" | Fixed 2026-12-15 | Now says merged and links `RESULTS.md` Run 4. |
| `crates/storage-cli/src/main.rs` | 16, 287 | Calls `storage_engine::collect` with its own `BuildRefs` | Info | Separate engine tool, out of scope by the 47-04 plan. It is the engine that deletes. |

No `TBD`, `FIXME`, `XXX`, `TODO` or `HACK` marker is in the 29 files of this phase.

### Tech Debt

| Item | State | What |
|------|-------|------|
| `CollectorThread::start` / `start_beside` / `run_collect` | no issue | Test-only entry points that do not use the collector of `App` (milestone audit item). |
| #569 | OPEN | Collector pack listing and reader slot table are O(packs) in RAM. Named in `sharding.md` and in the closing comment of #227. Per pack, not per object, so not an ARCH-02 failure. |
| `RESULTS.md` and `sharding.md` text | fixed 2026-12-15 | Run 4 added; the PR #499 state corrected. |

### Human Verification Required

### 1. Owner decision on the lookup margin (SC3 / ARCH-02, second sentence): accepted

The owner accepted the override on 2026-12-15. The bench ran again the same day (`RESULTS.md` Run 4). The text below is the record of the item.

**Test:** Read `benchmarks/index-bench/RESULTS.md` run 2 (warm miss 2.463 and 2.802, `--compare` exit 2) and the PR #499 body (warm miss 1.115 to 1.634 after fix 71f4b768). Then either run `cargo run --release -p index-bench -- --sizes 1000000,4000000 --in-ram 32768 --cache 16777216 --compare <old.json>` on `develop` against the old code `14847162` and record the result in `RESULTS.md`, or accept the PR #499 numbers.
**Expected:** Each warm ratio at 1M and 4M ids is at most `INDEX_LOOKUP_MARGIN` (2.0), and the owner confirms the D-25 scope (the margin is for warm lookups of a store that the cache budget covers; cold lookups are reported only).
**Why human:** The margin and its scope are owner values (D-17). The in-repo record shows the margin missed; the fix numbers are author text in a PR body. The verifier cannot measure again in a read-only check. To accept without a new run, add to the frontmatter:

```yaml
overrides:
  - must_have: "The lookups of benchmarks/index-bench are not slower than an agreed margin"
    reason: "INDEX_LOOKUP_MARGIN 2.0 (owner keep-defaults on #227) applies to warm lookups of a store that the cache budget covers (D-25). After 71f4b768 (PR #499) the warm ratios at 1M and 4M ids are 0.66 to 1.63. Cold lookups and lookups of a store larger than the budget cost more by design: the RAM budget is fixed."
    accepted_by: "owner"
    accepted_at: "<ISO timestamp>"
```

### Gaps Summary

There is no blocking gap. The GC policy is a service of `App`: a `Collector` gets only a `CollectStep` that it cannot make, `EngineCollector` is the default, and `NoCollector` exists. `slicefs gc` and the mount thread run each round through the collector of `App`, and no production path calls the engine round directly. CI tests prove the contract, the wiring, and that a mount with `NoCollector` deletes no pack. The index keeps its fences and filters in the scratch file with a fixed cache budget, and a CI test shows the same peak at 20,000 and 200,000 ids. The sharding note gives a decision and a trigger for each item of #230. Issues #389, #227 and #230 are CLOSED.

The lookup half of ARCH-02 needed the owner. On 2026-12-15 the owner accepted it by override, and `RESULTS.md` Run 4 now records warm ratios of 1.034 to 1.369 after PR #499 (below the 2.0 margin). The D-25 scope (warm only, store within the budget) is part of the override. Also, the public test entry points `CollectorThread::start`, `start_beside` and `run_collect` go around the collector of `App`; this is tech debt, not a failure of ARCH-01, because no production code uses them.

---

_Verified: 2026-12-15T02:41:35Z_
_Verifier: Claude (gsd-verifier)_
