---
phase: 48-remote-store-layout-packs-and-snapshot-metadata
plan: 12
subsystem: storage-engine (collector, gc record, conformance model)
status: complete
tags: [OBJ-08, OBJ-02, D-01, D-08, D-14, D-16, O1, retention, snapshot-object, "#521"]
requires: [48-03, 48-05, 48-07, 48-08, 48-09, 48-10, 48-11]
provides:
  - "collector: frozen packs of live snapshot commits (never condemned, copied, moved or doomed)"
  - "collector: no walk of a snapshot commit whose packs were all listed in step 3"
  - "collector: snapshot object lifecycle (keep named, keep in flight, keep unreadable, condemn/doom/delete)"
  - "Gc.condemned_snaps, Gc.doomed_snaps"
  - "Collected.frozen, frozen_bytes, snaps, snap_bytes, snaps_damaged"
  - "pick knows the size classes (#521)"
  - "conformance::move_pack test seam"
affects: [48-15]
key-files:
  created:
    - crates/storage-engine/tests/collect_snapshots.rs
  modified:
    - crates/storage-engine/src/collect.rs
    - crates/storage-engine/src/record.rs
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/conformance/mod.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/tests/model.rs
    - crates/storage-engine/tests/snapshot_publish.rs
    - crates/storage-engine/tests/tiers.rs
    - crates/slicefs-cli/tests/collector_tests.rs
    - docs/design/storage-many-writers.md
key-decisions:
  - "A snapshot commit is not walked only when all its packs were listed in step 3; else it is walked as before (a moved or late pack)"
  - "Snapshot objects are listed in step 3 after the packs, before the leases; floors come from the step 3 lease read or a direct read after it"
  - "Unreadable unnamed snapshot objects count in a new Collected.snaps_damaged, not in damaged (#516 out of scope)"
  - "#521: a one-entry pack is full only when its entry is large_object_min or more; a one-object flush pack of a small object still merges"
  - "#521: the small line is min(pack_bytes / 8, small class limit / 2); default tuning keeps 4 MiB"
pr: 530
metrics:
  completed: 2026-12-12
actuals:
  tokens: 16319   # 65276 chars / 4 of git diff origin/develop HEAD -- crates docs
  tasks: 3
  commits: 19     # git rev-list --count plan_head_before..HEAD; includes the 8 commits of develop (48-13, #527) from the merge; first-parent: 10 (9 own + 1 merge)
plan_head_before: a8ef83ad950e4a7b830e047999d1477e43ab05ec
plan_head_after: e05d264f84fc78600842c3e823fcb5f4e6eed046
---

# Phase 48 Plan 12: The collector freezes the packs of live snapshots (O1) and collects snapshot objects Summary

The collector keeps every pack that a live snapshot commit names whole and does not walk such a commit, gives unnamed snapshot objects the condemn, doom and delete steps of packs (in-flight and unreadable ones stay), and its `pick` no longer merges one-entry or full small packs for their size (#521).

- PR: https://github.com/o2alexanderfedin/slicefs/pull/530 (head e05d264f, base develop, open, not merged; head contains origin/develop 43cdee7f; body has "Part of #281" and "Fixes #521")
- crash.yml (optional, not waited for): run 48964604649 on e05d264f
- Precondition: `decision retention = O1` on origin/develop store-format.md: 1 line.

## Commits (first parent)

| Hash | Message |
|------|---------|
| 859f982d | test(48-12): failing tracer tests of the frozen snapshot packs (RED) |
| 960996ee | feat(48-12): the collector freezes the packs of a live snapshot (O1) |
| 08e2125e | feat(48-12): the collector deletes snapshot objects that nothing names |
| 4a827a4c | fix(48-12): gc does not merge one-entry or full small packs for size (#521) |
| 2b9ca283 | fix(48-12): a snapshot build after a lost lease is LeaseLost, not Missing |
| 5d16a8e1 | test(48-12): the simulator publishes snapshot tags |
| b4275c00 | docs(48-12): the collector and snapshot commits, objects and small packs |
| f95bf7b5 | test(48-12): the round check reads the tag after the object reads |
| da8dca1a | test(48-12): gc on 16 MiB chunks frees the dead file only (#521) |
| e05d264f | Merge remote-tracking branch 'origin/develop' (48-13 #528, #527) |

## Rules as coded (collect.rs)

- `Kept { packs: HashSet<PackName>, snaps: HashSet<SnapName> }`: one entry per pack / object, rebuilt by each `roots` pass (step 4 and step 8). `roots` gets `listed: &dyn Fn(&PackName) -> bool` and `kept`.
- In `roots`, a commit with `snap: Some` (tag, branch head, lease `committing`, hold) adds its packs to `kept.packs` and its object to `kept.snaps`; its packs still go to `on_pack` (late, named, clean_moved). It is seeded into the walk only when one of its packs is not in `listed` (step 4: the step 3 list; step 8: the packs vector of the round).
- `pick(packs, live, frozen)`: a frozen pack is skipped before the `Look` match and is not in the merge count. `decide(.., saved, frozen, ..)`: a frozen pack of step 8 stays, like a saved one.
- Step 3 (`packs()`): `snap_each` right after the pack list and before `leases()`; the floors map is kept in `Collector.floors`.
- After step 4, `unnamed_snaps`: for each listed object not in `kept.snaps`, `snap_origin` opens the tail (`SnapshotReader::open`, at most 64 KiB read); NotFound = gone; Corrupt = keep and count `snaps_damaged`; a writer with floor ≤ num = in flight, keep; others are condemned with the packs (step 6, `Gc.condemned_snaps`). The round no longer returns early when only snapshot objects are condemned.
- Step 9/10: doomed snaps = condemned snaps that step 8's `kept.snaps` does not name; the #325 skip branch dooms none. Step 11 / `delete_doomed`: `snap_remove` in parts of 256 (Ambiguous retried). `acquire` carries `doomed_snaps`; `free` copies `now.doomed_snaps`.
- #521: `Pack.full` = `pack_objects` entries or one entry with raw ≥ `large_object_min` (`full_class`); small = `!full && len < min(pack_bytes / 8, min(small_pack_bytes, pack_bytes, max_pack) / 2)`. Only the merge rule changes; `live == 0` and `many` apply to all packs.

## Collected fields

`frozen`, `frozen_bytes` (packs named by live snapshot commits in step 4, and their bytes); `snaps`, `snap_bytes` (deleted snapshot objects); `snaps_damaged` (unnamed objects whose tail does not read, each round).

## Gc record

`Gc { owner, seq, round, condemned, doomed, condemned_snaps, doomed_snaps, tombs }`; the two new lists are coded as pack lists (key + short length) after `doomed`. Round-trip and tight tests extended (`record::` 9 passed).

## Simulator run times (storage-engine --features conformance)

| binary | base a8ef83ad | after (merged e05d264f) |
|---|---|---|
| model.rs (12 seeds) | 3.32 s | 4.52 s |
| same_seed.rs | 0.37 s | 0.60 s |
| hashes.rs | 2.07 s | 1.95 s |
| each_step.rs | 25.35 s | 25.32 s |
| lib unit tests | 1.42 s | 1.81 s |
| whole command (with build) | 2:05.95 | 2:02.73 |

`MODEL_RUNS=300`: `seeds 0..300: 6641 published (906 with a snapshot object), 2686 taken, 3747 reads, 1085 rounds, 10291 packs removed`, ok in 97.37 s.

## Tests run (output lines)

- RED 859f982d: `collect_snapshots` 0 passed, 2 failed (a pack of the tag deleted after a round that copied 456450 bytes; 126 object reads of the tag).
- `cargo test -p storage-engine --test collect_snapshots`: `ok. 5 passed`
- `cargo test -p storage-engine --test snapshot_publish`: `ok. 7 passed`
- `cargo test -p storage-engine --test tiers`: `ok. 5 passed`
- `cargo test -p storage-engine --lib record::`: `ok. 9 passed`
- `cargo test -p storage-engine --features conformance --no-fail-fast` after the merge: exit 0, 31 result lines, 271 passed, 0 failed
- `cargo test --workspace --no-fail-fast` (before the merge, on 5d16a8e1 + docs): 166 result lines, 2503 passed, 1 failed (`slicefs-cli collector_tests gc_keeps_every_ref_on_a_sha256_store_with_16mib_chunks`, caused by #521; fixed in da8dca1a, then `ok. 11 passed`), 29 ignored
- `EACH_STEP_SEEDS=3` each_step: `a_writer_of_tags` 2556 runs ok, `somebody_who_deletes_tags` 144 runs ok, `a_writer_of_a_branch` 3798 runs ok; `a_collector` and `a_second_collector` first found a false report of the new round check (fixed in f95bf7b5), then 19179 and 8352 runs ok
- Mutation checks (reverted): no walk fallback → the moved test fails; no in-flight rule → `an_object_of_a_live_writer_is_kept` fails; old small rule → both tiers tests fail; no freeze → the model reports deleted snapshot packs on seeds 0 and 1
- `cargo clippy -p storage-engine --all-targets --features conformance`: no warning
- `RUST_STABLE=stable scripts/safety/clippy.sh` after the merge: `CLIPPY os=Darwin toolchain=stable result=ok`, `UNSAFE files=35 tokens=144 result=ok` (before the merge it failed only on #526, fixed by #527)
- `scripts/storage-inventory.sh --self-test`: 0; `--gate`: 0
- Acceptance greps: `frozen` in collect.rs ≥ 1; `snap_remove` in collect.rs ≥ 1; the five test fns in collect_snapshots.rs 1 each; `git merge-base --is-ancestor origin/develop HEAD` exit 0; PR count 1

## Deviations from Plan

1. **[Rule 1] Walk fallback for a snapshot commit whose dictionary is not whole.** The plan says such a commit is never walked. If a pack of the dictionary was moved earlier (or came after the list), the objects of the copy are not in a frozen pack, and with no walk they would be dead. Such a commit is walked as before. The changed `a_moved_pack_is_found_through_its_record` covers it (it fails without the fallback).
2. **[Rule 1] writer.rs `build_snapshot`: Missing after a lost lease is LeaseLost (2b9ca283).** Found by `each_step a_writer_of_tags` (seed 1, call 25, Stall 200 s) after the simulator got snapshot tags. writer.rs is a 48-13 file; the change is in `build_snapshot` only and merged clean with #528. Also one `Gc` test literal in writer.rs got `..Gc::default()`.
3. **[Rule 1] #521 one-entry rule:** a one-entry pack is full only with a large object (raw ≥ `large_object_min`), not any one-entry pack: a one-object flush pack of a small object still merges. Said in the PR.
4. **[Rule 1] `slicefs-cli` `collector_tests.rs` expectation (da8dca1a):** freed ≥ 40 MiB counted merged one-entry packs that #521 keeps; now freed ≥ the drop of the store size. This is an expectation of the old behaviour, not a time bound.
5. **Simulator step in `model.rs`, not `sim.rs`:** the actor steps (tag_writer, collector, check_end) live in `model.rs`; `sim.rs` is the fault store. Acceptance grep `publish_with_snapshot` in `sim.rs` is 0; in `model.rs` 1. "No frozen pack was condemned" is checked as "no pack or object of a snapshot tag that is live over the round is deleted" (condemn alone is not visible after a round), plus the end checks.
6. **Round check race (f95bf7b5):** a stalled read could see a tag deleted during the stall; the report now needs the same mark after the reads.
7. **Files outside `files_modified`:** writer.rs (item 2), conformance/mod.rs (`move_pack` seam), tests/model.rs (snapshot count), tests/tiers.rs and slicefs-cli collector_tests.rs (#521), docs/design/storage-many-writers.md (through af:plain).
8. **Tests on ManualClock with `drive`:** rounds run inside `ManualClock::drive`; the live-writer test renews from a second thread on the clock and stops it with `advance_until`.
9. GSD state steps (STATE, ROADMAP, REQUIREMENTS, WINDOWS) skipped per the owner exec rules; this SUMMARY is not committed.

## Open

- `EACH_STEP_SEEDS=3` rerun with f95bf7b5: `a_collector` 19179 runs ok, `a_second_collector` 8352 runs ok (1507 s). `cargo test -p slicefs-cli --test collector_tests` on e05d264f: `ok. 11 passed`. `gh pr checks 530` on e05d264f: Linux, macOS, Release scripts pass, exit 0.
- **For Phase 49 (not fixed here):** `publish_from_with_snapshot` builds the dictionary from the packs of the held source commit. That commit is plain, so the collector walks it and does not freeze its packs, and the writer does not save them (it saves only packs with its own hits or its own packs). A round that condemned such a pack before the tag is there can doom it, and then the new snapshot tag names a deleted pack. The data still reads (the reader follows `moved/`, and the collector walks a snapshot commit whose packs are not all listed), but the store-format.md line "a reader of this snapshot never reads a `moved/` record" has this exception.
- **For 48-15:** the coding of `Gc` changed (two snapshot lists after `doomed`), so a `gc/state` from an older build does not parse. It belongs in the format bump.

## af:plain

| text | af:plain |
|---|---|
| docs/design/storage-many-writers.md (3 paragraphs) | yes |
| PR #530 body | yes (the collector_tests line was added after, in the same style) |

## Known Stubs

None.

## Threat Flags

None new. T-48-19 mitigated (freeze in pick and decide, second roots pass, floor rule for objects; tests and simulator checks). T-48-20 accepted; `Collected.frozen` / `frozen_bytes` show the cost.

## Issues filed

None. No flake seen: the each_step reports were a product bug (item 2) and a check race (item 6), both fixed.

## TDD Gate Compliance

RED 859f982d (2 tracer tests fail on asserts) → GREEN 960996ee. Task 2, #521 and Task 3 tests were written with the code, each checked by a mutation that makes it fail.

## Self-Check: PASSED

- collect_snapshots.rs present; commits 859f982d, 960996ee, 08e2125e, 4a827a4c, 2b9ca283, 5d16a8e1, b4275c00, f95bf7b5, da8dca1a, e05d264f are ancestors of HEAD; PR #530 open into develop.
