---
phase: 62-chunk-index-layout-measurement
verified: 2026-12-18T15:00:00Z
status: passed
score: 4/4 must-haves verified
covered_files:
  - ".planning/phases/62-chunk-index-layout-measurement/62-01-PLAN.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-01-SUMMARY.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-02-PLAN.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-02-SUMMARY.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-03-PLAN.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-03-SUMMARY.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-04-PLAN.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-04-SUMMARY.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-05-PLAN.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-05-SUMMARY.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-06-PLAN.md"
  - ".planning/phases/62-chunk-index-layout-measurement/62-06-SUMMARY.md"
  - "benchmarks/index-bench/layouts.sh"
  - "benchmarks/index-bench/src/layouts.rs"
  - "benchmarks/index-bench/src/mapped.rs"
  - "benchmarks/index-bench/src/sharded.rs"
  - "benchmarks/index-bench/src/store.rs"
  - "benchmarks/index-bench/table.py"
  - "benchmarks/index-bench/tests/layouts.rs"
  - "docs/design/chunk-store.md"
  - "scripts/docker-linux-test/index-bench.sh"
covered_digest: "v4:sha256:46c730aafe9c83543e3cdbf48369a6883bd7bc3ef21ac5fa3f14e75701c9c616"
behavior_unverified: 0
overrides_applied: 0
advisory:
  - finding: "The macOS rows of IDX-01 come from the feasibility runs at commit f22f3f2e, an older bench source than fa7ec613 (layouts.rs changed by 376 lines between them, as 62-02 to 62-04 added shards and the store model). The doc names the commit and the 20,000 lookups / 1 pass, but does not say that the bench source differs."
    category: other
    reason: "Counts (heap B/id, reads, runs checked) are equal to the Linux rows of the later commit; only ns values could differ. Does not change any truth."
    evidence_status: "none provided"
  - finding: "At the start of every 100M case, run.log shows changed_tracked_files=1. The doc discloses this and says the bench source, crates, vendor and Cargo.lock are the same in fa7ec613 and ee23bd50 (checked: empty git diff). The identity of the dirty file was not recorded, so it cannot be proven that it was not a bench file."
    category: other
    reason: "The committed bench source at ee23bd50 and at HEAD equals fa7ec613, and the 100M outcome and JSON files are consistent with the 10M ones (same layout counts). Risk is low."
    evidence_status: "none provided"
  - finding: "IDX-03: the S3 emulator runs exist at 10M only (S = 1 and 64). The 100M IDX-03 rows use the counting backend (dir) with modelled added latency. This matches the decision in 62-CONTEXT.md and the Method text ('the emulator runs follow, on the host, at 10M'), but a literal reading of IDX-03 / SC 4 ('an S3 emulator ... at 10M and 100M') is only partly met."
    category: other
    reason: "GET counts and bytes are exact counts and equal on dir and s3 at 10M; the time is modelled as local ms + requests x latency, as the doc says."
    evidence_status: "none provided"
---

# Phase 62: Chunk-index layout measurement Verification Report

**Phase Goal:** The owner has measured numbers to decide whether to build one of the chunk-index options of #110. Nothing is built in this phase.
**Verified:** 2026-12-18
**Status:** passed
**Re-verification:** No, initial verification

## Goal Achievement

### Observable Truths (ROADMAP success criteria)

| # | Truth | Status | Evidence |
|---|-------|--------|----------|
| 1 | One script measures the current layout and option 2 (mapped) at 10M and 100M: heap and mapped bytes per id, hit and miss times, free RAM and under memory pressure (IDX-01) | VERIFIED | `benchmarks/index-bench/layouts.sh` (`linux`/`all`) runs free and capped (cgroup) cases through `scripts/docker-linux-test/index-bench.sh`. `runs/tables.md` and the doc IDX-01 table have Linux rows for 10M and 100M, conditions free / 35 MiB / 114 MiB, layouts current / mapped / mapped-checked, with heap B/id, mapped B/id, hit ns, miss ns, storage read B and major faults. All 12 Linux outcome files show exit 0, oom_killed=false. The caps took effect: resident side share 0.159 (10M) and 0.447 (100M), below 1. |
| 2 | The same script measures option 1 (shards by id range): merge size of one shard and runs a lookup checks (IDX-02) | VERIFIED | `layouts.sh` shards cases (S = 16, 64, 256 at 10M, S = 64 at 100M, plus S = 1). IDX-02 table has runs per shard, runs checked per hit and miss, bytes written, full merge of shard 0 (bytes read / written, ms, runs checked before and after). Prose numbers in the doc match the table (checked by hand). |
| 3 | Results in one section of `docs/design/chunk-store.md`, as measured, with the method (interleaved A/B). No product code change. The section does not decide to build an option (IDX-01, IDX-02) | VERIFIED | One section `## Chunk index layouts: measured (#110)` at line 497 (heading count 1). Method has "Interleaved A/B passes" (reversed order every second pass, warm-up pass, median [min-max]). `git diff --name-only origin/develop HEAD -- crates vendor` is empty. A grep of the section for recommend / should / best / better / prefer / choose finds only "does not decide to build an option. It does not rank the options" and "The owner decides on #110". The prose compares numbers only. |
| 4 | The same script models runs and shards as store objects (S3 emulator, fixed added latency): GETs and time for one lookup batch, bytes and requests for one merge, at 10M and 100M (IDX-03) | VERIFIED (see advisory 3) | `store.rs` counting backend, `layouts.sh emulator` (versitygw container with a unique name, removed by trap). IDX-03 tables: publish (objects, bytes, put requests), lookup batch (GETs, GET bytes, local ms, model ms at 0 / 10 / 40 ms; 1,000 and 100,000 ids; hit and miss; all, shard 0 before and after merge), one merge (GETs, bytes in, put requests, bytes out, removal requests, time). Linux rows at 10M and 100M; emulator `s3` rows at 10M with counts equal to `dir`. |

**Score:** 4/4 truths verified (0 behavior-unverified).

### Requested checks

| Check | Result | Evidence |
|-------|--------|----------|
| Doc tables match `runs/tables.md` | PASS | Every line starting with `|` in the doc section (152 distinct) is present in `tables.md` (170 distinct). The reverse difference is only the "Method facts" table (and its separator and header), which is in `tables.md` but not copied to the doc; its content (build s, load, MemAvailable, commits) is carried in Method prose. Prose figures (e.g. 13267.7 B/hit, 0.159, 0.447, 305-305 ... 300-309 flushes, 2907 / 3613 / 3100 / 3052 GETs, shard 0 GETs before and after) match the tables. |
| Doc has no recommendation | PASS | See truth 3. |
| Method reproducible from `layouts.sh` | PASS | The doc gives the exact command (`IB_SIZES="10000000 100000000" IB_ROUNDS="1 2" IB_LOOKUPS=50000 IB_PASSES=3 IB_BATCH=1000,100000 IB_LATENCY=0,10,40 IB_SHARDS_SMALL=16,64,256 IB_SHARDS_LARGE=64 INDEX_BENCH_TIMEOUT=5400 layouts.sh all OUT`), and it equals the knobs in `runs/HOST.txt`, the `args` in the result JSON files (lookups 50000, passes 3, batch, latency, shards) and the script defaults. The case order (free, capped, shards), the cap rule `ceil((anon + exe_bytes + side_bytes/2)/MiB)` (35m and 114m in `.cap` files and run.log) and `--shards none` for capped cases are all in `layouts.sh` code. `python3 -I scripts/docs-check.py pages docs/design/chunk-store.md` prints `pages: ok`. `cargo test -q -p index-bench`: 11 layouts tests and 2 smoke tests pass. |
| Nothing under `crates/` or `vendor/` changed vs origin/develop | PASS | `git diff --name-only origin/develop HEAD -- crates vendor` is empty (fetched). Other changes: `Cargo.lock` (+3 lines, bench dependencies), `docs/design/unsafe-review.md` (+2 lines, doc), `benchmarks/index-bench/**`, `scripts/docker-linux-test/**`, `.planning/**`, `docs/design/chunk-store.md`. |
| 62-05 deviation (capped cases `--shards none`) disclosed | PASS | In the 62-05 SUMMARY (deviation 1, with the 1M tracer OOM kill, exit 137). In the doc Method: "The capped cases have no shard stage. A trial at 1M ids had a limit of 13 MiB ... killed by the OOM killer with exit 137 ... The limit rule did not change. No limit was made larger." Repeated in Outcomes and in "Not measured" ("IDX-02 and IDX-03 with a memory limit. The capped cases have no shard stage."). The `.cap` files and run.log agree. No roadmap truth needs IDX-02/03 under pressure (SC 1 asks for pressure only for IDX-01). |

### Requirements Coverage

| Requirement | Status | Evidence |
|-------------|--------|----------|
| IDX-01 | SATISFIED | Truth 1 and the IDX-01 table in the doc. |
| IDX-02 | SATISFIED | Truth 2 and the IDX-02 table in the doc. |
| IDX-03 | SATISFIED (advisory 3) | Truth 4 and the IDX-03 tables in the doc. |

No orphaned requirements: REQUIREMENTS.md maps only IDX-01 to IDX-03 to Phase 62 and all three are declared by plans (62-06 declares all three).

### Anti-Patterns Found

A grep for TBD / FIXME / XXX in the bench sources, `layouts.sh`, `table.py`, `index-bench.sh` and the doc section finds no hit. The result tables come from real runs: 12 Linux JSON files and 2 emulator JSON files, each with an outcome line and exit 0. No file name, home path, e-mail, licence text or plan number (`62-0`) appears in the doc section.

### Behavioral Spot-Checks

| Behavior | Command | Result | Status |
|----------|---------|--------|--------|
| Bench tests | `cargo test -q -p index-bench` | 11 + 2 tests pass | PASS |
| Docs check | `python3 -I scripts/docs-check.py pages docs/design/chunk-store.md` | `pages: ok` | PASS |
| Long benchmarks | not rerun, by instruction | - | SKIPPED |

### Human Verification Required

None.

### Gaps Summary

No gaps. The phase goal is met: the owner has measured numbers at 10M and 100M for the current layout, option 2 (mapped), option 1 (shards), and the store-object model, in one doc section with method and no recommendation, and no product code changed.

Three advisory notes (non-blocking, in the frontmatter `advisory:` list): the macOS IDX-01 rows are from an older bench commit (f22f3f2e) and the doc does not say the source differs; the dirty tracked file at the start of the 100M cases was not identified in run.log (the committed bench source is identical); the S3 emulator was used at 10M only, with 100M IDX-03 on the counting `dir` backend plus modelled latency (this follows 62-CONTEXT.md and is stated in the Method).

---

_Verified: 2026-12-18_
_Verifier: Claude (gsd-verifier)_
