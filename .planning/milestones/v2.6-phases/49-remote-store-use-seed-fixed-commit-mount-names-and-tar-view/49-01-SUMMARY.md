---
phase: 49-remote-store-use-seed-fixed-commit-mount-names-and-tar-view
plan: 01
subsystem: storage-engine, metadata, slicefs, slicefs-cli
tags: [snapshot, collector, names, d-6, "#531", "#525"]
status: complete
requires: []
provides:
  - "Writer::publish_from_with_snapshot holds its dictionary packs (#531): a snapshot tag never names a doomed pack"
  - "simulator adopter actor + check_dictionaries end check"
  - "clone_ref kind tag makes a snapshot object (#525)"
  - "RefMap::same_tree_tag(engine_name, tree) -> Result<Option<RefInfo>, RefError> (D-6)"
  - "Fresh::id is pub"
  - "Created/Committed JSON field existed (skip when false); note line on stderr"
affects: [49-07, 49-18, 49-20]
tech-stack:
  added: []
  patterns: ["hold pack as a hit (State::adopted) + Adopting drop guard", "bounded wait for a collector round (expire + renew) -> Busy"]
key-files:
  created: []
  modified:
    - crates/storage-engine/src/writer.rs
    - crates/storage-engine/src/error.rs
    - crates/storage-engine/src/conformance/model.rs
    - crates/storage-engine/tests/model.rs
    - crates/storage-engine/tests/snapshot_publish.rs
    - crates/metadata/src/names.rs
    - crates/metadata/tests/snapshot_tags_tests.rs
    - crates/metadata/tests/names_tests.rs
    - crates/slicefs/src/roots.rs
    - crates/slicefs/src/ctl.rs
    - crates/slicefs/src/scrub.rs
    - crates/slicefs-cli/tests/root_commit_tests.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
decisions:
  - "#531 option 1: hold the source packs as hits from before the build to the tag swap; a pack named before the hold follows moved/; condemned with no moved/ yet -> wait for the round, bounded by expire + renew, then Busy"
  - "same_tree_tag takes the tree id, not the commit (the new commit may be readable only through the caller's reader)"
  - "existed is detected as info.id != fresh.id(); Fresh::id made pub"
metrics:
  completed: 2026-12-12
  duration: "about 2.5 h (first commit 14:26, PR opened about 16:35 local)"
actuals:
  tokens: 17700
  tasks: 3
  commits: 33
plan_head_before: f86baf2ad6758dd3036fad97f03dd8518130f9bf
plan_head_after: 64012c328df31d090ee9ff2b18fcaa720769e943
---

# Phase 49 Plan 01: Snapshot tags keep their packs; clone tags get snapshots; D-6 names Summary

A snapshot tag of a held commit now holds its dictionary packs as hits until the tag swap (#531, simulator-checked). A clone of kind tag gets a snapshot object (#525). A second publish of a name with the same tree is a success that returns the existing tag (D-6).

PR: https://github.com/o2alexanderfedin/slicefs/pull/544 (head 64012c328df31d090ee9ff2b18fcaa720769e943). Fixes #531, Fixes #525, Part of #281.
Crash run (optional, not a merge gate, rounds=10): https://github.com/o2alexanderfedin/slicefs/actions/runs/49046360434 (not waited for)

## Commits (feature/49-01-snapshot-tags, first parent)

| Hash | Message |
|------|---------|
| 5e7ce001 | test(49-01): adopted snapshot tag keeps its packs (RED) |
| 96ae2ecf | fix(49-01): publish_from_with_snapshot holds its dictionary packs (#531) |
| bee706aa | feat(49-01): a clone tag gets a snapshot object (#525) |
| 9c2743fc | feat(49-01): a second publish of a name with the same tree is a success (D-6) |
| f580282a | test(49-01): a scrub test of a bad commit uses a pin; online repeat of a snapshot name |
| 59198842 | fix(49-01): box the same-tree tag in Taken (clippy large_enum_variant) |
| aa12b43b | Merge remote-tracking branch 'origin/develop' (49-02, 49-05) |
| 64012c32 | Merge remote-tracking branch 'origin/develop' (49-03, #539) |

`commits: 33` = `git rev-list --count f86baf2a..HEAD` (the contract instrument; it also counts the develop commits brought in by the two merges). Of these, 6 are own commits and 2 are develop merges (`--first-parent` count: 8).

## Task results

1. **#531.** `State::adopted` (packs held as hits, counted by `saved()`), `hold_pack`, `hold_packs`, `wait_round`, and an `Adopting` drop guard. The A7 order: lease, then `gc/state`, then the packs. Simulator: new `adopter` actor (stalls before `snap_write` half the time) and `check_dictionaries` at each end check. Without the fix seed 24 of 200 fails; with the fix 200 of 200 pass. Two new tests in `snapshot_publish.rs`, both RED without the fix.
2. **#525.** `clone_ref` kind tag goes through `adopt(..., snapshot=true)`; branch and pin stay plain. Test: a clone tag reads 0 pack tables and at least 1 snapshot object. Item 3 (rehash `RefCopy`) was already done by merged PR #532.
3. **D-6.** `same_tree_tag`, `taken_tag`, `same_or_new` (look first, build, look again on `NameTaken`). Same tree: existing tag, note line "note: the tag N exists with the same tree; nothing was made", JSON `"existed": true` (offline and on a mount). Another tree, or a deleted name in its `tombstone_grace`: `NameTaken`. CLI tests for a name at create and a name at commit.

## #531 exception text in the design docs (for plan 49-20)

At the PR head, after the develop merge:

- `docs/design/store-format.md` lines 211-220 (bullet "Thus the location table of a kept snapshot is always correct ... must follow `moved/` records for this case.").
- `docs/design/storage-many-writers.md` lines 406-407 ("This also covers the exception of #531 ...").
- `docs/design/storage-many-writers.md` lines 603-613 (paragraph "The rule "a reader of a snapshot never reads a `moved/` record" ... has one exception now (#531) ... for this case.").

## Notes for later plans

- 49-07 / 49-18: `RefMap::same_tree_tag(engine_name, tree: &ObjectKey)` takes the **tree id**, not the commit. `Fresh::id()` is public; a caller detects "existed" by `info.id != fresh.id()`.
- Two branches written with the same files got **different tree ids** in a test (the tree objects differ, for example by inode numbers or times). `seed --name` must not expect equal trees from equal file sets; the D-6 tests build a second commit of the same tree object instead.
- A tag of a held commit can now wait for a collector round (up to `expire + renew`, then `Busy`). The mount collector thread takes no head lock, so an online `root commit --snapshot` that waits under `hold_head` does not block the round.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] Condemned pack with no `moved/` record yet**
- **Found during:** Task 1
- **Issue:** The plan assumed a `moved/` record for each condemned pack. The collector writes it only before the doom.
- **Fix:** Bounded wait for the round (`wait_round`, limit `expire + renew`, renews own and source lease), then `Error::Busy`. `Busy` text in `error.rs` now also names a round of the collector. Long-wait cases filed as #540.
- **Commit:** 96ae2ecf

**2. [Rule 1 - Bug] Model check did not catch the bug**
- **Found during:** Task 1
- **Issue:** 200 seeds passed without the fix.
- **Fix:** The plan closure stalls the adopter's `snap_write` for `rng.below(40)` s half the time. Seed 24 then fails without the fix.
- **Commit:** 96ae2ecf

**3. [Rule 1 - Bug] Old tests expected NameTaken for a same-tree clone tag**
- `metadata/tests/names_tests.rs` `clone_reads_back_whole` and `slicefs-cli/tests/root_commands_tests.rs` `root_clone_reads_back_whole` now expect the existing tag (D-6); the refusal cases use another tree or a branch name.
- **Commits:** 9c2743fc

**4. [Rule 1 - Bug] scrub test relied on a clone tag reading its commit from a pack**
- `slicefs/src/scrub.rs` `a_ref_whose_commit_does_not_read_adds_no_root`: a clone tag now reads its commit from its snapshot object (#525), so a damaged pack copy no longer hides the root. The test now uses a pin (new helper `pin_head`).
- **Commit:** f580282a

**5. [Rule 3 - Blocking] clippy `large_enum_variant`** on `Taken::Same(RefInfo)`; boxed. **Commit:** 59198842

### Other deviations

- `same_tree_tag` takes the tree id, not the commit.
- Files outside `files_modified`: `storage-engine/src/error.rs`, `storage-engine/tests/model.rs`, `slicefs/src/ctl.rs`, `slicefs/src/scrub.rs`, `metadata/tests/names_tests.rs`, `slicefs-cli/tests/root_commands_tests.rs`.
- Tasks 2 and 3: one commit each (tests and change together), no separate RED commit.
- Crash run dispatched with `rounds=10` (plan value; exec rules allow 50).
- STATE.md / ROADMAP.md / REQUIREMENTS.md not touched (plan rule).

## Issues filed

- #540: A tag of a held commit can wait up to expire + renew for a stale or long collector round (enhancement).
- #542 (bug): Flaky `a_moved_pack_is_found_through_its_record` (storage-engine `snapshot_publish`), about 1 run in 2 after #539 (49-03). Fails 7/20 with develop's `writer.rs` too, 0/20 with the #539 storage-engine/storage src changes reversed: not caused by 49-01. It can make CI of PR #544 red.

## Tests

- `cargo test -p storage-engine --test snapshot_publish`: 9 passed (2 new, both RED without the fix); after the #539 merge `a_moved_pack_is_found_through_its_record` is flaky (#542).
- `MODEL_RUNS=200 cargo test -p storage-engine --test model`: passed (adopted > 0).
- `cargo test -p metadata --test snapshot_tags_tests` (7 passed) and `--test names_tests`: passed.
- `cargo test -p slicefs --lib scrub::`: 21 passed.
- `cargo test -p slicefs-cli --test root_commit_tests` (27 passed) and `--test root_commands_tests` (21 passed).
- `cargo test --workspace --no-fail-fast` before the #539 merge: 2524 passed, 1 failed (the scrub test, fixed in f580282a). After the 49-02/49-05 merge: 2044 passed, 0 failed, then the 1800 s limit cut the run in `write_log_replay_tests`. The rest after the #539 merge: `-p storage-engine -p storage-s3 -p storage -p slicefs-traits` 357 passed, 1 failed (#542); `slicefs-cli` `write_log_replay_tests` 34 passed, `write_path_tests` 23 passed; metadata + slicefs-cli root tests 65 passed. At the PR head (64012c32): `-p metadata -p slicefs` 854 passed, 0 failed; `-p slicefs-cli` 1103 passed, 0 failed; `-p storage-cli` 4 passed. Other crates (chunk-store, prolly, object-core, ...) passed in the run before the #539 merge.
- `MODEL_RUNS=200 cargo test -p storage-engine --test model` after the #539 merge: passed (386 s).
- `RUST_STABLE=stable scripts/safety/clippy.sh`: `CLIPPY os=Darwin toolchain=stable result=ok`.
- `scripts/storage-inventory.sh --self-test` and `--gate`: exit 0.

## Known Stubs

None.

## Self-Check: PASSED

All 8 commits are ancestors of HEAD; the key files exist; SUMMARY written in the main checkout only (not committed).
