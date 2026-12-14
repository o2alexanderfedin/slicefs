---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 03
subsystem: storage-engine index
tags: [index, memory, page-cache, ARCH-02, "#227"]
status: complete
requires: ["47-02: Index::held_bytes/peak_bytes/reset_peak/clear_cache/run_count, index-internals feature, index-bench"]
provides:
  - "fence tree of 4 KiB pages (123 ids) in a side region of each run's scratch file"
  - "PageCache: byte-bounded LRU, one per Index, no I/O under its lock"
  - "Index::new(scratch, in_ram, cache_bytes); pub const DEFAULT_CACHE = 16 MiB"
  - "Tuning::index_cache (default DEFAULT_CACHE); conformance tuning 16 KiB"
affects: [47-05, 47-07]
tech-stack:
  added: []
  patterns: ["static implicit-child page tree written while the merge streams", "per-index LRU cache keyed by (run id, offset)"]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/index.rs
    - crates/storage-engine/src/store.rs
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/conformance/model.rs
    - benchmarks/index-bench/src/main.rs
decisions:
  - "Builder writes a fence page when it is full and pushes its first id up at once; finish writes the open pages of levels 1..=depth(count) only, so an id pushed above the root stays in RAM and is never written"
  - "A page is read whole (4096 bytes) and its hash covers ids + zero padding; the cache counts the real page length (4096) per entry"
  - "Builder makes its file at the first entry; a builder with no entry gives an empty Run::Mem"
  - "settle and merged take &Arc<PageCache>; Index::add adds the cache bytes before settle to the merge peak (a merge reads no page)"
metrics:
  duration: "about 3 h (most of it test runs under load average 35 to 77)"
  completed: 2026-12-11
actuals:
  tokens: 8550     # chars/4 of git diff origin/develop...HEAD (34,206 chars)
  tasks: 3
  commits: 20      # git rev-list --count plan_head_before..HEAD (includes the develop commits of one merge)
plan_head_before: 5ad483ca4b6538f4f98a5f4311342d749eebad4d
plan_head_after: 3834f15037f7977a131f2032239eb09865692c9b
---

# Phase 47 Plan 03: fence tree in scratch and a bounded page cache Summary

The fences of a file run are no longer a `Vec<ObjectId>` in RAM. They are a static tree of 4 KiB pages (123 ids each, child = page * 123 + i) in a side region of the run's own scratch file. A lookup reads the pages through a byte-bounded LRU `PageCache` that each `Index` owns. The budget is `Tuning::index_cache` (default 16 MiB). The Bloom filter stays in RAM (plan 47-05 pages it).

PR: #465 (head `3834f15037f7977a131f2032239eb09865692c9b`), base `develop`. Optional crash run dispatched: 48743358653 (not awaited; it ran on the earlier head 560e5b6d, which has the same tree: the merge commit was amended only to add the Co-Authored-By trailer).

`commits: 20` is the measured `git rev-list --count 5ad483ca..HEAD`: 5 plan commits and 1 merge of `origin/develop` (first-parent), plus 14 commits that came in from develop through the merge.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 RED | 40bd00c5 | test(47-03): failing tests for the fence tree and the page cache of the index |
| 1 GREEN | 68a9babc | feat(47-03): the fences of a run are a tree of pages in its scratch file, read through a bounded cache |
| 1 fix | 73064252 | fix(47-03): name the key of the page cache (clippy type_complexity) |
| 2 | 6b7af9c7 | feat(47-03): Tuning::index_cache is the page-cache budget of each index |
| 3 | 3da31599 | test(47-03): damaged fence pages give Corrupt |
| - | 3834f150 | Merge origin/develop (D-02) |

## Layout as built

- Constants: `PAGE = 4096`, `FAN = (PAGE - HASH) / ID = 123`, `BLOCK = 64`, `FULL = 3472`, `DEFAULT_CACHE = 16 << 20`.
- Data blocks at `b * FULL` (unchanged).
- `level_bases(most)`: level 1 starts at `blocks(most) * FULL`; level L+1 starts at `base(L) + units(blocks(most), L) * PAGE`; there are `depth(blocks(most))` levels. `units(b, l) = b` div_ceil `FAN`, l times. `depth(b)` = least d >= 1 with `units(b, d) <= 1`.
- The depth of a run comes from its `count`: `depth(blocks(count))`. The root is page 0 of level `depth`.
- A page: n ids (n = `min(FAN, units(b, l-1) - p * FAN)`), zeros up to `PAGE - HASH`, then `short_hash` of the first `PAGE - HASH` bytes. A bad hash gives `corrupt("index.fence")`.
- Plan 47-05 adds the filter parts: it must put them in the side region before the fence levels (change `level_bases`) or after them; `FileRun` keeps `bases: Vec<u64>` (from level 1 up) and `depth`.
- `FileRun` now: `scratch, name, id (the n of the name), count, bases, depth, bloom, cache: Arc<PageCache>`. `Drop` removes the cache pages of `id`, then the file.

## PageCache API (index.rs, private methods)

```rust
pub struct PageCache { budget: usize, pages: Mutex<Pages> }
type Key = (u64, u64);                      // (run id, offset)
impl PageCache {
    pub fn new(budget: usize) -> Self;
    fn get(&self, key: Key, load: impl FnOnce() -> Result<Arc<[u8]>>) -> Result<Arc<[u8]>>; // load runs with no lock
    fn remove_run(&self, run: u64);
    fn clear(&self);
    fn bytes(&self) -> usize;
}
```

`Pages` = `BTreeMap<Key, (Arc<[u8]>, tick)>` + `BTreeMap<tick, Key>` + tick + bytes. A page larger than the budget is used and not kept.

Other signature changes (all inside index.rs): `new_file` returns `(String, u64)`; `Builder::new(scratch, cache, most)`; `Merge::new(runs)`; `settle(scratch, cache, runs)`; `merged(scratch, cache, runs)`. The 47-02 accessors keep their signatures; `held_bytes` now adds `cache.bytes()` and drops the `first` term.

## Read counts (`a_warm_hit_reads_one_block`, 20,000 ids, depth 2)

- Warm (second pass over all ids): exactly 20,000 reads for 20,000 hits = 1 read per hit.
- Cold (after `clear_cache`): 3 reads for one hit = depth + 1.

## `the_newest_place_counts` alone, debug build

Same machine, binaries run in turn (old, new) 7 times each; load average 35 to 40 at the time:
- `origin/develop` (5ad483ca): min 0.51 s (user 0.04 s, sys 0.41 s).
- This branch: min 0.63 s (user 0.05 s, sys 0.53 s).
- Ratio 1.24, under 1.5: the `in_ram` list `[1, 7, 10_000]` did not change.

`each_step` in the final local run: 23.6 s (develop CI run 48737337916: 15.5 s; an earlier local run at load average 70+ took 720 s, all wait time).

Model test A/B (old and new binary, same load): CPU user 1.02 s / sys 7.76 s old, 0.98 s / 7.39 s new; wall time is noise from the load (57 s old, 5.6 s new in that run).

## Verification

- `cargo test -p storage-engine --lib index::`: 6 passed after Task 1, 8 passed after Task 3.
- `cargo test -p storage-engine --test model --test writer_get`: ok (1 + 12).
- `cargo test -p storage-engine` (after the merge of develop): 220 passed, 0 failed.
- `cargo test -p index-bench`: ok (2 passed).
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- `cargo clippy -p storage-engine -p index-bench --all-targets` and `--features index-internals`: 0 warnings.
- `scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok.

## Deviations from Plan

1. **[Rule 1 - lint] clippy `type_complexity`** on the cache map type: added `type Key = (u64, u64)`. Separate commit 73064252.
2. **Branch check of the executor template:** the generic check wants an `agent-*` branch; the plan and the owner rules name `feature/47-03-index-fence-tree`. Only the "not develop/main" check was applied.
3. **Task 3 TDD:** the damaged-page tests passed at once, because Task 1 already checks the page hash on load (as the plan orders). They are regression tests, not a RED step.
4. **State files:** STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (plan rule 1, owner rules). This SUMMARY is written in the main checkout and not committed.
5. `a_two_level_fence_tree_finds_every_id` also checks depth 1 at 7,872 ids and depth 2 at 7,873 ids (the edge of a level), with `merged` directly.

## Known Stubs

None.

## Threat Flags

None. The scratch-to-index boundary (T-47-05) is covered by the page hash and two tests; T-47-06 by the byte budget and the zero-budget test; T-47-07 by `FileRun::drop` order and unique run ids.

## Self-Check: PASSED

- Commits 40bd00c5, 68a9babc, 73064252, 6b7af9c7, 3da31599, 3834f150 are on `feature/47-03-index-fence-tree`.
- `grep -c 'first: Vec<ObjectId>' index.rs` = 0; `struct PageCache` = 1; `pub const DEFAULT_CACHE` = 1; `index.fence` >= 1.
