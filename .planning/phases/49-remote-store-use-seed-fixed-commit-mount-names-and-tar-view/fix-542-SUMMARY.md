---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: fix-542
subsystem: storage-engine
status: complete
tags: ["#542", reader, moved-record, concurrency]
requires: [49-03]
key-files:
  modified:
    - crates/storage-engine/src/reader.rs
    - crates/storage-engine/tests/snapshot_publish.rs
pr: 546
plan_head_before: 817024a4
plan_head_after: 81d0adc020ec97ecd85b6852d80c8109f60857a4
---

# fix-542: a reader follows the whole moved/ chain at each relocate

`Reader::relocate` gave false when the chain of `moved/` records went through a pack that the reader had followed before: the reader kept one `seen` set for its whole life, and `relocate` took only the direct targets out of it. Fix: `load` keeps the set for one call only, so each relocate reads the whole chain again (the newer place counts). The `seen` field of `Known` is removed.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/546 (head 81d0adc0, contains origin/develop d83b7999, base develop, not merged)
- crash.yml (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49048586348 (mode both, rounds 50, on f844f672, before the merge of develop)

## Root cause (evidence)

- `eprintln` in `relocate`, failed run: thread 19 `gone=[from] already_gone=false moved=[to] load=true`; then thread 17 in the same reader `gone=[from] already_gone=true moved=[to] load=false` -> `Corrupt("pack … is gone")`.
- Two triggers: (1) two threads of `get_dir` find the pack gone before one relocates, and the pack moved >= 2 times (the test: seam move + collector round); (2) one thread, when the records of two packs go through one gone pack (the collector writes `moved.entry(doomed).insert(stays)`, so many packs can name one pack).
- #539 did not change `relocate`/`load`/`read_located`; its lock-free snapshot lookups made trigger (1) probable. Not run on the code before #539.

## Commits

| Hash | Message |
|------|---------|
| 111af734 | test(542): two reads of a pack that moved three times (RED) |
| f844f672 | fix(542): a reader follows the whole moved/ chain at each relocate |
| 81d0adc0 | Merge origin/develop into fix/542-moved-pack-read (49-08 tar walk; no storage-engine change) |

## Tests run

- Base rate on develop 817024a4: `a_moved_pack_is_found_through_its_record` 7 of 20 failed.
- New tests, RED on develop 10 of 10 each, GREEN 10 of 10 each: `two_reads_of_a_pack_that_moved_three_times_find_it`, `..._with_no_snapshot` (snapshot_publish.rs; Barrier gate on the first two reads of the gone pack, chain of 3 moves), `reader::tests::a_second_pack_that_moved_through_a_followed_pack_is_found` (one thread, hand-written records P1->Q, P2->Q, Q->[C1,C2]).
- Mutant (`load` skips packs already in `known.packs`) and revert of the fix: the 3 new tests fail 5 of 5; reapply: pass 5 of 5.
- `a_moved_pack_is_found_through_its_record`: 50 of 50 pass (twice: before commit, and on the HEAD build).
- `cargo test -p storage-engine`: 278 passed, 0 failed, 2 ignored (on f844f672 and again on 81d0adc0); 50 of 50 again on 81d0adc0; inventory gate exit 0 again on 81d0adc0.
- `scripts/storage-inventory.sh --gate`: exit 0.
- `scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=1.100.0 result=ok`, `UNSAFE files=35 tokens=144 result=ok`.

## Deviations

- No plan file (issue fix). Debug session kept in the scratch folder, not in `.planning/debug` (exec rules: no `.planning` edits in the main checkout).
- Also fixed the same fault for a reader with no snapshot object (same code), with a test.
- "#539 only exposed it" rests on the diff of #539, not on a run of the code before #539.
- Cost: each relocate reads the tables of the whole chain again, once per racing thread (before: direct targets + unread packs). More pack table GETs on S3, only on the moved-pack path (relevant to the 49-03 `pack_table_get` count).

## Issues filed

None. No new flake seen.
