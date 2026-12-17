---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 05
subsystem: storage-engine index
tags: [index, memory, bloom-filter, page-cache, ARCH-02, "#227"]
status: complete
requires: ["47-03: fence tree in scratch, PageCache, Index::new(scratch, in_ram, cache_bytes)"]
provides:
  - "filter parts (4 KiB, 32,640 bits + short_hash) in the side region of each run file, read through the PageCache"
  - "Index::max_depth (doc(hidden), index-internals)"
  - "crates/storage-engine/tests/index_reads.rs: CI gate on scratch reads per lookup (D-25)"
affects: [47-07]
tech-stack:
  added: []
  patterns: ["blocked Bloom filter split by id prefix range, streamed by the merge builder"]
key-files:
  created:
    - crates/storage-engine/tests/index_reads.rs
  modified:
    - crates/storage-engine/src/index.rs
decisions:
  - "Part number from digest bytes 1..9 read big-endian (not u64_at, which is little-endian and not monotone in id sort order)"
  - "Builder reads a written part back and ORs into it when the part number goes down (ids of a second tag), so a tag change never overwrites bits"
  - "Empty parts are written one 4 KiB page per write; a run of one tag with uniform ids skips few or no parts"
metrics:
  duration: "about 45 min"
  completed: 2026-12-11
actuals:
  tokens: 5873     # chars/4 of git diff origin/develop...HEAD
  tasks: 2
  commits: 3       # git rev-list --count plan_head_before..HEAD
plan_head_before: bfae43517deda18132ad2db303a9b69c9ec601b4
plan_head_after: 72f6dd42f4b9d0830e7ff2aa1c17c6b05b048655
---

# Phase 47 Plan 05: filter parts in the scratch file and a read-count gate Summary

The Bloom filter of a file run is no longer a `Vec<u64>` in RAM. It is split into 4 KiB parts in the side region of the run's scratch file. Each part covers one range of the id prefix. A lookup reads one part for each run through the page cache of the `Index`. With plan 47-03, a run in a file holds O(1) bytes in RAM. A new CI test counts the scratch reads for each lookup.

PR: #493 (head `72f6dd42f4b9d0830e7ff2aa1c17c6b05b048655`), base `develop`. The head contains the current `origin/develop` (bfae4351), so no merge commit was needed. Optional crash run dispatched: 48820842066 (not awaited). It ran on `beab4a3c`, which has the same product code; the last commit only adds a test assert.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | cbee3ff3 | feat(47-05): the filter of a run is in parts in its scratch file, read through the cache |
| 2 | beab4a3c | test(47-05): a CI gate on the scratch reads per lookup of the index |
| 1 (follow-up) | 72f6dd42 | test(47-05): a one-tag build reads no filter part back |

## Layout of a run file (as built)

- `PAGE = 4096`, `HASH = 16`, `PART_BITS = (PAGE - HASH) * 8 = 32,640`, `BITS = 10`, `PROBES = 7`.
- Data blocks: block `b` at `b * FULL` (unchanged).
- Side base: `side_base(most) = blocks(most) * FULL`.
- Filter parts: `parts(most) = max(1, ceil(most * 10 / 32,640))`. Part `k` is at `side_base + k * PAGE`. It holds 4,080 bytes of bits, then the `short_hash` of those bytes. A bad hash gives `corrupt("index.filter")`.
- Fence levels: `level_bases(most)` starts at `side_base + parts(most) * PAGE`. After that, the 47-03 rules apply.
- The part of an id: `((u64::from_be_bytes(id[1..9]) as u128 * P) >> 64)`. Probes: `a = u64_at(id, 9)`, `b = u64_at(id, 17) | 1`, bit `(a + i*b) mod 32,640`.
- `FileRun` keeps `side` and `parts` (two u64) and no longer has `bloom`. `Builder` keeps one part buffer (4,080 bytes), `part_no` and `parts_done`.

## Measurements

`tests/index_reads.rs` setup: 50,000 adds, `in_ram` 4,096, cache 4 MiB. **R = 2, D = 2**. Mean scratch reads for each lookup:

| Case | Mean | Gate |
|------|------|------|
| warm hit | 1.00265 | <= 1.06, each >= 1 |
| warm miss | 0.008775 | <= 0.06 |
| cold hit | 4.82715 | each <= R*(D+2) = 8 |
| cold miss | 2.026325 | <= 2.18, each <= 8 |

The cold hit mean matches the model: 32,768 hits in the older run cost 5 reads each (the part of the newer run, then part + 2 fences + block). 7,232 hits in the newer run cost 4 reads each.

`held_bytes` of one 20,000-id run with cache 0: `RUN_FIXED` (192) + level offsets (2 x 8) = 208 bytes, by the model. The test asserts < 4 KiB + map.

Gate RED check: when `may_have` always returns true, the warm-miss mean becomes 2.0 and the warm-hit mean becomes 1.82, so the test fails.

`the_newest_place_counts` alone, debug build: 0.48 to 0.50 s (5 runs). Baseline at bfae4351: 0.44 to 1.03 s. The change made no clear slowdown.

`each_step` A/B, debug build, the same test binary at bfae4351 (old) and at this branch (new), run in turn 3 times each. Load average was 9 to 21:
- Minimum wall time: old 16.87 s, new 18.10 s (1.07x). The first old run took 154.9 s, all of it wait time.
- CPU time (user + sys): old 38.8 to 39.0 s, new 40.0 to 40.5 s (about 1.04x).
- The 69.88 s in the full-suite run was load noise.

## Verification

- `cargo test -p storage-engine --lib index::` passed 12 tests: the 8 old tests plus 4 new tests.
- `cargo test -p storage-engine` (all suites, before Task 2) gave exit 0 with 0 failed. `cargo test -p storage-engine --test index_reads` passed 1 test.
- `cargo test -p index-bench` passed 2 tests.
- `scripts/storage-inventory.sh --self-test` and `--gate` exited 0.
- `cargo clippy -p storage-engine -p index-bench --all-targets`, with and without `--features index-internals`, gave 0 warnings.
- `scripts/safety/clippy.sh` gave CLIPPY result=ok and UNSAFE result=ok.
- Mutation checks:
  - With the `finish` fill removed, `a_short_run_writes_every_filter_part` fails.
  - With the read-back on a part decrease removed, `ids_of_two_tags_are_found` fails.
  - With the little-endian `u64_at` prefix, the new assert in `a_warm_hit_reads_one_block` (a one-tag build does 0 scratch reads) fails. With the read-back, the answers stay right, so only this assert pins the order.

## Deviations from Plan

1. **[Rule 1 - Bug] Part number is big-endian.** The plan gave `u64_at(&id.0, 1)`, which is little-endian. `ObjectId` sorts by bytes, so the LE value does not follow the order of the merge. A one-buffer builder would then overwrite parts that it already wrote, which gives false negatives. The code uses `u64::from_be_bytes(id.0[1..9])`.
2. **[Rule 2 - Correctness] Tag change.** The tag byte sorts before the digest. At a new tag, the part number goes back down. The builder now reads the written part back (with a hash check) and ORs the new bits into it. It writes empty parts only above the parts that are already written. New test: `ids_of_two_tags_are_found`. Each store has one hash, but the index stays correct if it gets ids of two tags.
3. **Changed and added 47-03 asserts.** `a_warm_hit_reads_one_block` now also asserts that the build does 0 scratch reads (commit 72f6dd42). In `a_warm_hit_reads_one_block`, a cold hit now reads 4 pages, not 3 (depth + 2, because the filter part is new). The plan says "asserts unchanged", but its own read model says depth + 2. The warm count (20,000) did not change.
4. **`a_short_run_writes_every_filter_part` sizing.** If the plan's test used 3,000 ids twice (P = 2), uniform ids would fill both parts, and the test could not fail. The test uses 3,300 ids twice (most = 6,600, P = 3). All its ids come from hashed ids in part 1, so part 0 (skipped) and part 2 (the tail) get no ids. It looks up 3,000 absent hashed ids that land in all 3 parts, with an empty cache before each lookup.
5. **Extra test** `a_run_in_a_file_holds_few_bytes`. It checks the `held_bytes` item of the plan's behavior list and `max_depth() == 2`.
6. **Branch check of the executor template:** the template wants an `agent-*` branch, but the plan names `feature/47-05-index-filter-parts`. Only the "not develop/main" check was applied, as in 47-03.
7. **TDD:** the tests and the code are in one feat commit, so the history never has a commit that does not compile. RED was shown with mutation checks (see Verification), not with a separate failing commit.
8. **State files:** STATE.md, ROADMAP.md and REQUIREMENTS.md were not changed (plan rule 1, owner rules). This SUMMARY is in the main checkout and is not committed.

## Issues filed

None. No flake was seen.

## Known Stubs

None.

## Threat Flags

None. T-47-10 is covered by the part hash and `a_damaged_filter_part_is_corrupt`. T-47-11 is covered by writing all P parts and `a_short_run_writes_every_filter_part`. T-47-12 is covered by the warm read gate in `index_reads.rs`. The `put_bench` re-run is in plan 47-07.

## Self-Check: PASSED

- The branch `feature/47-05-index-filter-parts` has commits cbee3ff3, beab4a3c and 72f6dd42.
- `crates/storage-engine/tests/index_reads.rs` exists.
- `grep -c 'Bloom(Vec<u64>)' index.rs` = 0. `index.filter` = 2. `pub fn max_depth` = 1. `fn a_short_run_writes_every_filter_part` = 1.
- In `index_reads.rs`, `clear_cache()` = 2 and `Instant|elapsed|SystemTime` = 0.
- `git merge-base --is-ancestor origin/develop HEAD` exits 0.
