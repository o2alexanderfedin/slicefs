---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 13
subsystem: storage-engine
status: complete
tags: [D-10, "#515", "#281", "#569", pack-list, collector, OBJ-04, OBJ-05]
requires: ["49-06", "49-10"]
provides:
  - "collect.rs: named packs of a round in an external sort (42-byte records: name + snapshot flag), one merge walk with the stored packs in name order; Pack.named / Pack.frozen flags"
  - "CollectOptions::sort_bytes (default SORT_CHUNK_BYTES)"
  - "object_core::extsort::Sorter::buffered"
  - "conformance::collect_peak (test seam)"
  - "model: pack-list pages of a few packs; list-write crash fault; Log::list_crashes"
affects: [49-20]
tech-stack:
  added: []
  patterns: ["a set of names in RAM becomes a sort on disk plus one merge walk with a sorted index of the listing"]
key-files:
  created:
    - crates/storage-engine/tests/collect_lists.rs
  modified:
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/conformance/mod.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/tests/model.rs
    - crates/object-core/src/extsort.rs
decisions:
  - "One sort for step 4 (name + flag 1 for a pack of a live snapshot commit); the flags of a name are ORed in the walk. Step 8 sorts only the flagged packs."
  - "The listed packs are not a HashSet any more: a Vec<usize> of pack indexes in name order (by_name) serves the `listed` test (binary search) and the merge walk"
  - "Late packs (named, not listed) are read in parts of 64 during the walk"
  - "The high-water counter is a test seam (conformance::collect_peak), not a field of Collected: Collected equality is used in other tests"
  - "#515 closes with this PR (Q-49-3); the remaining O(packs) holders are #569; the snapshot build stays in #557"
metrics:
  completed: 2026-12-13
actuals:
  tokens: 11838   # 47,350 chars / 4 of git diff 6700ae32..b8043c13 -- crates
  tasks: 3
  commits: 15     # git rev-list --count 6700ae32..HEAD; 5 first-parent (4 own + 1 merge of develop), 10 come from the merge (49-14)
plan_head_before: 6700ae32
plan_head_after: 3b3739a6c118473d78ce48eb3c7fa87cd906766a
---

# Phase 49 Plan 13: the collector keeps named packs on disk; list objects in the model Summary

The collector puts the packs that live commits name into an external sort and joins it with the stored packs by one merge walk, so no hash set of named, frozen or listed packs stays in RAM (D-10); the model and the simulator now cover shared list pages and a writer that dies between its list write and its swap.

- PR: https://github.com/o2alexanderfedin/slicefs/pull/570 (head 3b3739a6c118473d78ce48eb3c7fa87cd906766a, base develop, contains origin/develop 881899c4 with 49-14; not merged). Body: "Fixes #515", "Part of #281".
- New issue: #569 "Collector pack listing and reader slot table are O(packs) in RAM" (links #515, #557, #281; comment names PR #570).
- Crash run (optional, mode both, rounds 50, on 649e6cb5, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49081549835
- storage-s3 run (dispatch, on 649e6cb5): https://github.com/o2alexanderfedin/slicefs/actions/runs/49081552280 (completed success: all 4 jobs green)

## Commits (first parent)

| Hash | Message |
|------|---------|
| 0bde07ff | test(49-13): a round over long lists keeps a bounded named set (RED) |
| b6ecacfe | feat(49-13): the collector keeps named packs in sorted runs (D-10) |
| b8043c13 | test(49-13): list objects in the model and simulator (D-10) |
| 649e6cb5 | Merge remote-tracking branch 'origin/develop' into feature/49-13-collector-lists (49-14) |
| 3b3739a6 | fix(49-13): the crash test runs one thread for each sim actor |

## Tracer numbers

`a_round_over_long_lists_keeps_its_named_set_on_disk`: 20,003 named packs (two branches of 8,001, a snapshot tag of 4,001), 501 dead packs. RED (old sets): 24,004 names in RAM. GREEN: at most 99 names in RAM with a budget of 100 records (4,200 bytes), 20,003 with the default 4 MiB budget (fits one buffer). Collected: packs 501, frozen 4,001, missing 0, snaps = the list objects of the dead tag; all counts but snaps/snap_bytes equal at both budgets (the list pages differ between two stores because pack keys hold the writer).

## RAM numbers (structural: entry size x count, not RSS)

| Holder | 20,000 packs | 1.9 million packs |
|--------|--------------|-------------------|
| Collector, peak at step 3 (`listed` 64 B, `at` map ~86 B, `names` 48 B, `packs` 56 B) | 5.1 MB | 483 MB |
| Collector, after step 3 (`packs`, name order, byte vectors, flags, `Nodes.packs`; ~130 B) | 2.6 MB | 247 MB |
| Reader `Known.packs` slot table (48 B) | 0.96 MB | 91 MB |

The collector `Index` and the reader object index are bounded (`index_in_ram` entries in RAM, runs on scratch). Removed by this plan: `named`, `Kept.packs`, `known`, `have` (each a `HashSet<PackName>`, ~73 B per pack). `Pack` stays 56 B with the two new flags.

## Model

- `MODEL_RUNS=200` (pre-merge, with the new model): pass, 136.6 s, 47 list-write crashes; seeds 200..499 (`MODEL_FIRST=200 MODEL_RUNS=300`): pass, 189.5 s, 75 list-write crashes. So seeds 0..499 pass (plan asked 500).
- Post-merge `MODEL_RUNS=200` (on 649e6cb5): pass, 118.7 s.
- No seed failed; no fix commit was needed.

## Tests run

- `cargo test -p storage-engine --test collect_lists --test collect_snapshots --test dead_leases --test pack_list --lib`: pass.
- `cargo test -p storage-engine --no-fail-fast`: 296 passed before the merge; 297 passed, 2 ignored after the merge of develop.
- `cargo test -p storage-engine --test collect_lists` on the final head: 3 passed; the crash test 20 of 20 under a model run load.
- `cargo test -p storage-s3`: 34 passed, 6 ignored (the emulator tests use `model::tuning`; the storage-s3 dispatch runs them).
- `cargo test -p object-core`: pass. `cargo test -p slicefs-cli --features s3 --test store_spec_tests --test s3_front_tests --test fixed_commit_mount_tests`: 9 passed, 5 ignored.
- `RUST_STABLE=stable scripts/safety/clippy.sh`: CLIPPY result=ok, UNSAFE result=ok. `cargo clippy -p storage-engine -p object-core --all-targets --features storage-engine/conformance`: clean.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.
- Mutations: frozen flags forced false -> the tracer and 3 `collect_snapshots` tests fail; floor rule of `unnamed_snaps` off -> the crash test fails.
- `cargo test --workspace` (plan Task 3) was not run; the coordinator list (storage-engine, model, macOS CI set, touched crates, clippy, inventory) was run instead.

## Deviations from Plan

1. **Crash test design, and a flake of my own test (fixed in 3b3739a6).** A round waits in step 2 for a silent writer lease and then ends it, so the round must see the lease before it ends. The first version stalled the writer at its third list write and renewed it from a second sim actor through the writer's host. Two threads on one sim actor made the order of calls depend on host load: the test failed 5 of 6 runs while two model runs loaded the host (the stalled writer wrote list objects late, after its lease ended). Moving the last rounds after `sim.run` hid one symptom only. Cure: one thread per actor. The round stalls 30 s at its first `each` (step 3, after step 2 found no writer lease); in the stall the writer opens, writes its list objects, and gets `Fate::Kill` at the `branch/b` swap; the round then reads the live lease and keeps the objects (`snaps == 0`); rounds after `sim.run` end the lease and free them. 20 of 20 runs pass under a model run; with the floor rule off it fails. Not a product flake, so no issue.
2. **Model end check.** It reads the whole pack list of each live commit. It does not require each listed pack of a plain commit to exist: such a pack can be gone legally (it held nothing that the commit reaches, or its objects moved). Snapshot commits keep the old check (each listed pack there).
3. **List-write crash fault** only in the seeds with kills (seed % 4 == 3), 1 in 16 snap_writes of branch writers, `Fate::KillAfter`.
4. `known` and `have` were replaced too (plan said keep them for the issue): the name order needed for the merge walk serves the `listed` test, so the HashSets had no use.
5. `Sorter::buffered` in object-core (not in `files_modified`).
5a. The plan and Q-49-3 name the collector's place index (`Index`) as an O(packs) holder. It is bounded (`index_in_ram` entries in RAM, runs on scratch), so #569 lists it as not a holder, with the reason.
6. Peak counting in the join adds the last buffer of the sort even when it spilled (conservative); late names can add up to 64.
7. Crash run with 50 rounds (exec rules), plan said 10. Branch name as planned.
8. STATE.md, ROADMAP.md, REQUIREMENTS.md not touched; this SUMMARY is not committed.

## Threat model

- T-49-29: equal counts at two budgets; model end check; seeds 0..499; frozen-flag mutation fails 4 tests.
- T-49-30: `a_shared_page_lives_while_one_commit_names_it`; model pages of a few packs.
- T-49-31: named set in a sort; high-water test; #569 for the holders outside #515.

## Issues filed

- #569: collector pack listing and reader slot table are O(packs) in RAM.
- No product flake seen; the one flake was in the first version of this plan's own crash test (deviation 1).

## Known Stubs

None.

## Self-Check: PASSED

- crates/storage-engine/tests/collect_lists.rs exists with the three test functions; commits 0bde07ff, b6ecacfe, b8043c13, 649e6cb5 are on origin/feature/49-13-collector-lists.

## Addendum

- storage-s3 dispatch 49081552280 (on 649e6cb5), at the time of this report: in_progress ; S3 backend (rustfs): completed success; Two machines (rustfs, Boost tree): in_progress ; Two machines (versitygw, Boost tree): completed success; S3 backend (versitygw): completed success. The emulator jobs (S3 backend rustfs and versitygw) passed. The coordinator said to stop the wait; the last two-machine job was not awaited.
- Crash run 49081549835 at the time of this report: in_progress  (optional, not awaited).
- PR checks at the time of this report: macOS pass, release scripts pass, Linux pending.
- Update: storage-s3 run 49081552280 completed with success (all 4 jobs green), on 649e6cb5.
