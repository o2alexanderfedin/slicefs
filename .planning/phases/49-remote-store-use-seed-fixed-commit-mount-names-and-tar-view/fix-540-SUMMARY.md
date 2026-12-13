---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: fix-540
subsystem: storage-engine
tags: [snapshot, collector, "#540", "#531"]
status: complete
requires: ["49-01 (#531 hold of the source packs)"]
provides:
  - "publish_from_with_snapshot never waits for a collector round; a named pack with no moved/ record is copied to new packs of the writer"
  - "snap_make::make_keeping + Keep (held predicate, copy, done)"
affects: [49-20]
tech-stack:
  added: []
  patterns: ["copy on a named pack, as a dedup miss: no wait, no Busy"]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/snap_make.rs
    - crates/storage-engine/src/error.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/tests/model.rs
    - crates/storage-engine/tests/snapshot_publish.rs
    - docs/design/store-format.md
    - docs/design/storage-many-writers.md
    - scripts/storage-inventory.sh
decisions:
  - "Owner design 2026-12-13: copy the needed objects of a condemned/doomed pack with no moved/ record into own new packs; no wait_round"
  - "Copies are read through the held Reader (one object at a time), so a pack deleted meanwhile is followed through its moved/ record; an unreadable object is the reader's error"
  - "The join counts a place only in a pack the writer can hold (lazy hold_pack per loaded pack); a second join gives the places of the copies"
  - "New packs are put in State::adopted until the tag swap"
metrics:
  completed: 2026-12-12
actuals:
  tasks: 1
  commits: 6
plan_head_before: 594f7401
plan_head_after: 25306d467c72782a36c02a768fdcd9b265ed0d2f
---

# Fix #540: a snapshot tag of a held commit does not wait for a collector round

`publish_from_with_snapshot` no longer waits up to expire + renew and no longer fails `Busy` for a pack that a round named before the hold and that has no `moved/` record. The build copies the objects that it needs from such a pack (read through the held reader) to new packs of the writer. The dictionary names only held packs and the new packs, so a snapshot reader never reads `moved/` (#531 rule kept).

PR: https://github.com/o2alexanderfedin/slicefs/pull/548 (head 25306d467c72782a36c02a768fdcd9b265ed0d2f), "Fixes #540".
Crash run (optional, not waited for): https://github.com/o2alexanderfedin/slicefs/actions/runs/49057309267

## Commits

| Hash | Message |
|------|---------|
| f781639f | fix(540): a snapshot tag of a held commit copies from a condemned pack, no wait |
| 9589f4c6 | test(540): the model run asserts that the copy path of a held tag ran |
| 267630c8 | docs(540): a snapshot tag of a held commit copies, the #531 exception is gone |
| 4183a9e0 | chore(540): storage inventory: the spool file is in snap_make::make_keeping now |
| 596b8b9c | fix(540): allow too_many_arguments on build_snapshot (clippy) |
| 25306d46 | test(540): a condemned copy of a moved/ record is copied too, with no wait |

## Tests

- `cargo test -p storage-engine`: 281 passed, 0 failed (before the last test commit); `--lib writer::tests`: 4 passed after it.
- New: `writer::tests::a_snapshot_tag_of_a_held_commit_does_not_wait_for_a_killed_collector` (case 1), `snapshot_publish::an_adopted_snapshot_tag_does_not_wait_for_a_round_that_condemned_its_pack` (case 2, grace = 2 x (expire + renew)), `writer::tests::a_snapshot_tag_copies_from_a_condemned_pack_of_a_moved_record`. Cases 1 and 2 fail on develop (ManualClock sleep cap panic in the wait; publish error in the sim). The third fails under a mutation that turns the hold check off.
- `MODEL_RUNS=200 cargo test -p storage-engine --test model`: pass, 206 held tags, 12 with copies; now asserts copies > 0 for runs >= 100. Mutation (name a condemned pack with no record): seeds 68 and 128 fail `check_dictionaries`.
- `slicefs-cli --test root_commands_tests` 21 passed; `--test root_commit_tests` 27 passed; `metadata --test snapshot_tags_tests` 7 passed.
- `scripts/storage-inventory.sh --gate` exit 0 (after the rule edit); `RUST_STABLE=stable scripts/safety/clippy.sh`: result=ok.

## Deviations from Plan

- `scripts/storage-inventory.sh`: the host-local rule for the spool file moved from `make` to `make_keeping` (the code moved; gate gave 2 unclassified hits).
- clippy `too_many_arguments` allow on `Writer::build_snapshot` (8 args now).
- The 49-01 sim test `an_adopted_snapshot_tag_waits_for_a_round_that_condemned_its_pack` was rewritten and renamed to `..._does_not_wait_...` (grace longer than expire + renew).
- Copies read one object per `get` call (rare path; bounded RAM: one object).
- Design docs: the three #531 exception ranges (noted for 49-20) are rewritten to the rule as it is now.
- Copied packs stay in `State::own` after the tag (cut = None) until the next publish/commit of that writer; the only caller (`metadata::names::adopt`) uses its own bare writer and closes it.
- STATE.md / ROADMAP.md / REQUIREMENTS.md not touched.

## Issues filed

None. No flake seen.

## Known Stubs

None.

## Self-Check: PASSED

All 6 commits are on origin/fix/540-snapshot-tag-no-wait; key files exist; SUMMARY written in the main checkout only (not committed).
