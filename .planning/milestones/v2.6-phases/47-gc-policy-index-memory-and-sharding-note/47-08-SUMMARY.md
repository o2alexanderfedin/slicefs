---
phase: 47-gc-policy-index-memory-and-sharding-note
plan: 08
subsystem: docs research
tags: [sharding, index, gc, ARCH-03, "#230"]
status: complete
requires: ["47-07: tests/index_memory.rs, benchmarks/index-bench/RESULTS.md, docs/design/limits.md"]
provides:
  - "docs/research/sharding.md: a decision and a trigger for each of the 3 items of #230"
  - "docs/research/gc-memory.md: one pointer line to the note"
affects: []
tech-stack:
  added: []
  patterns: []
key-files:
  created:
    - docs/research/sharding.md
  modified:
    - docs/research/gc-memory.md
decisions:
  - "Item 1 (index shards by id prefix): no; trigger: the cache budget cannot hold the filter parts of the largest run of a user store, and cold lookups cost too much"
  - "Item 2 (parallel GC walk): later; trigger: the time of a GC round becomes a problem for a user"
  - "Item 3 (shards across nodes): later; trigger: multi-node work starts; short sketch in the note"
  - "Warm-miss numbers cite PR #499 (open, fix of #496), 1.12 to 1.63x; the 2.46/2.80 values are not quoted as the current state"
metrics:
  duration: "about 35 min"
  completed: 2026-12-11
actuals:
  tokens: 2120     # chars/4 of git diff plan_head_before..HEAD (8,491 chars)
  tasks: 2
  commits: 3
plan_head_before: 224a8b2e3e5e66aacdaadab083aa645138485a17
plan_head_after: 60037565361785991a0a46d369b4788a26d5dfcb
---

# Phase 47 Plan 08: the sharding note of #230 Summary

`docs/research/sharding.md` gives one decision and one trigger for each item of #230, with the index numbers of BASELINE.md and RESULTS.md, the warm-miss range of PR #499, and the 73 s GC time of gc-memory.md (1 snapshot, old collector, not measured again on the engine).

PR: #500 (head `60037565361785991a0a46d369b4788a26d5dfcb`), base `develop`. The head contains `origin/develop` (224a8b2e). No crash run: docs only.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | 436c0f6c | docs(47-08): the sharding note of #230 |
| 2 | 8f107fec | docs(47-08): gc-memory points to the sharding note |
| 1 (fix) | 60037565 | docs(47-08): shorter sketch of item 3, date on PR #499 |

## Decisions in the note

| Item | Decision | Trigger |
|------|----------|---------|
| 1. Index shards by id prefix | no | The cache budget cannot hold the filter parts of the largest run of a store that a user has, and cold lookups cost too much. |
| 2. Parallel GC walk | later | The time of a GC round becomes a problem for a user. |
| 3. Shards across nodes | later | Multi-node work starts (sketch of 6 points, 8 lines, in the note). |

Facts stated in the note: the 2.151 model ratio at 1M/4M ids with the 16 MiB cache is the cache that grows to its budget (the store fits in it), not a bounded-RAM failure; with a 1 MiB cache the heap ratio is 1.002; the CI gate `index_memory.rs` gives 1.002 at 20,000/200,000 ids. The bound above 4M ids is from the model, not measured. Owner values stay: `INDEX_RAM_MARGIN` 1.25, `INDEX_LOOKUP_MARGIN` 2.0. Per-pack lists that still grow with the store are listed (reader `known.packs`/`seen`, collect round `packs`/`at`, writer `packs`).

## af:plain

| file | change | af:plain | same-facts |
|------|--------|----------|------------|
| docs/research/sharding.md | new | yes | ok |
| docs/research/gc-memory.md | link-only | yes | ok |

The PR body and the #230 comment were written directly with the af:plain (STE) rules, without a separate skill call.

## #230 comment

https://github.com/o2alexanderfedin/slicefs/issues/230#issuecomment-7629374619 (issue stays OPEN for the owner).

## Verification

- `python3 -I scripts/docs-check.py pages docs/research/gc-memory.md docs/research/sharding.md`: pages: ok
- `python3 -I scripts/docs-check.py same-facts <draft> docs/research/sharding.md`: ok
- `grep -cE '^Decision: (yes|no|later)$'`: 3; `^### Item [123]:`: 3; `^Trigger: `: 3; `index-bench/RESULTS.md`: 1; `gc-memory.md`: 1; `1 snapshot`: 3.
- `git diff --stat origin/develop -- docs/research/gc-memory.md`: 1 line added.
- `gh pr list --head feature/47-08-sharding-note --base develop`: 1 PR (#500).
- No cargo test, storage-inventory or clippy: no crate touched.

## Deviations from Plan

1. **Numbers rule (rule 3).** The warm-miss range 1.12 to 1.63x comes from PR #499 (open), not from a page in the repo; the note links #499 and says it is open. The lookup table of the note quotes RESULTS.md and is labeled "commit `875df4a8`, before PR #499"; the warm-miss row is left out of that table.
2. **Per-pack slope.** The RESEARCH estimate "100 to 200 times smaller" is [ASSUMED] and was not used; the note gives the `Tuning` defaults (32 MiB or 16,384 objects per pack) and "one entry for about 4,000 objects of 8 KiB".
3. **GSD template steps not run:** the `agent-*` branch allow-list (only the "not develop/main" check applied), and the STATE/ROADMAP/REQUIREMENTS updates and the final docs commit (exec rules: this SUMMARY is in the main checkout and is not committed).
4. **Fix commit after review:** the item 3 sketch was 13 lines (plan: at most 10); now 8. The `at` map is named as the place of each pack in the list (checked in `collect.rs`). "PR #499 (open" got the date 2026-12-11. Same edit in the scratch draft; `same-facts` and `pages` ok again.
5. **PR body fix:** the first body had "fixes #496" in a parenthesis, which GitHub reads as a closing keyword; it was changed to "the fix for #496" (closing references: 0).

## Issues filed

None. No flake seen.

## Known Stubs

None.

## Self-Check: PASSED

- `test -f docs/research/sharding.md`: FOUND; `git merge-base --is-ancestor` for 436c0f6c, 8f107fec, 60037565: FOUND; PR #500 head = local HEAD 60037565.
