---
phase: 33-offline-root-and-pin-commands
plan: 03
subsystem: metadata
tags: [registry, checkpoint, default-branch, expiry, high-water, rust]

requires:
  - phase: 33-offline-root-and-pin-commands
    provides: "33-01: RefEntry::expires_at, root list; 33-02: the offline driver"
provides:
  - "Registry checkpoint v2 (CHECKPOINT_VERSION 2, FORMAT_NUMBER 9 kept): version, high_water (8), ref count, entries"
  - "Reserved properties: default (branch only, value 1, one ref) and expires (decimal u64), checked in RefEntry::validate and in decode"
  - "Registry::apply_put keeps the default rule, so one synced RefPut moves the default and replay gives the same result; set_default moves the property in memory"
  - "Registry::high_water and note_time; DictMetadataStore::high_water, note_time, owner"
  - "finish_commit puts the commit time into the high-water time of every RootUpdate"
affects: [33-05, 33-06, 33-08, 33-09, 33-10]

actuals:
  tokens: 6800
  tasks: 2
  commits: 2

plan_head_before: 477281aa1dbd7931b66392c3954f6c7e1cbfc1f5
plan_head_after: 1edbf99a89d72daea35bbca97dea8264e7de1444

tech-stack:
  added: []
  patterns:
    - "The default branch is data on the entry (a reserved property), so a default move is one RefPut and one rule in apply_put serves put_ref, replay and decode"
    - "The high-water time only rises: apply_put (created_at), note_time, every commit; a delete does not lower it"

key-files:
  created: []
  modified:
    - crates/metadata/src/registry.rs
    - crates/metadata/src/store.rs
    - crates/metadata/tests/commit_tests.rs
    - crates/metadata/tests/segment_registry_tests.rs

key-decisions:
  - "set_default does not touch the high-water time; apply_put does"
  - "finish_inner merges the live high-water into the committed copy before it stores the copy back, so a note_time made during a commit is not lost (T-33-09)"

requirements-completed: []

status: complete
---

# Phase 33 Plan 03: Registry checkpoint v2 Summary

The registry now keeps the default branch and the expiry as reserved, validated properties, and every checkpoint carries a high-water time that never goes down (`CHECKPOINT_VERSION` 2, format 9 kept, no compatibility).

## What was built

- **`registry.rs`:** `PROP_DEFAULT` and `PROP_EXPIRES`; `RefEntry::validate` refuses `default` on a non-branch or with a value other than `1`, and an `expires` value that is not a decimal u64; `RefEntry::decode` calls `validate` at its end. `Registry` has `high_water`, `note_time`; `apply_put` raises the high water to `created_at` and keeps the default rule (the new default entry takes the property from the old one; the default entry put without it clears the default); `set_default` is the in-memory mover (a branch only); the checkpoint is `version, high_water (8), count, entries` (13 bytes empty); decode derives the default from the entries and refuses a second one ("more than one default ref"); a version-1 checkpoint is refused ("unknown checkpoint version").
- **`store.rs`:** `finish_inner` calls `note_time(commit_time or now_secs)` on the checkpoint copy (an unchanged-tree commit too) and, before it stores the copy back, merges the live high-water into it. `high_water()`, `note_time(t)` and `owner()` are public on `DictMetadataStore`.
- **Tests:** registry unit tests `checkpoint_v2_layout_and_old_version_refused`, `default_moves_with_apply_put_and_set_default`, `reserved_properties_are_validated`, `high_water_only_rises`, an updated decode-error test (two defaults, a default on a tag) and a proptest with any high-water and the default invariant. Store tests `a_default_move_is_one_durable_ref_put`, `a_ref_put_of_a_tag_with_default_is_refused`, `commits_raise_the_high_water_time_and_never_lower_it` (includes the reload, attach and commit at C - 50) and `an_unchanged_commit_raises_the_high_water_time_with_the_clock`.

## Tests

- `cargo test -p metadata --lib registry`: 30 passed. `cargo test -p metadata` (every target): all ok (243 lib, `commit_tests` 13, `segment_registry_tests` 30).
- `cargo test -p slicefs-cli --test registry_gc_tests --test rehash_tests --test store_header_tests --test commit_object_tests --test root_commands_tests`: all ok, no change needed in those files. The seeded `main` is still the default (`root_commands_tests` pass).
- `scripts/safety/clippy.sh` (pinned toolchain, `-D warnings`): clean, unsafe gate ok. It first failed on three `collapsible_if` hits in `registry.rs`; fixed (let-chains) in the Task 2 commit.
- `cargo test --workspace` (host): 2005 passed, 0 failed, 16 ignored.
- `scripts/docker-linux-test/run.sh test`: exit 0, 2114 passed, 0 failed, 16 ignored.
- Task 1 grep gates: `CHECKPOINT_VERSION: u8 = 2` 1; "bad default flag" 0; "default names no ref" 0; old expiry sentence 0; `high_water` in code 19; test name 1. Task 2: accessors 3, `note_time` in code 3, both test names 1.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - Bug] A concurrent `note_time` could be lost at the commit store-back**
- **Found during:** Task 2 review. `finish_inner` copies the registry, then stores the copy back; `note_time` takes only the `refs` lock, so a call between the two would be overwritten and the in-memory high water would go down (T-33-09).
- **Fix:** `registry.note_time(r.registry.high_water())` just before the store-back, with a comment. No test: the expiry pass is offline and a race test would need a hook the plan does not give.
- **Files modified:** crates/metadata/src/store.rs
- **Commit:** 1edbf99

**2. [Rule 1 - plan text] Existing whole-registry asserts needed the clock, not a partial compare**
- The plan says to call `note_time(<that clock>)` on the expected registry. Two tests were fixed the stronger way instead: the reloaded store gets `test_set_clock(CLOCK)` (`the_registry_survives_a_commit_and_a_reload` in `commit_tests.rs`, `a_store_loaded_from_a_root_commits_only_once_attached` in `segment_registry_tests.rs`). Without it the commit used the real time and the high water was the real now, so the equality failed for a reason that is not part of the test. The whole-registry equality is kept in both.
- Four tests in `segment_registry_tests.rs` (`put_ref_is_on_disk_when_it_returns`, `del_ref_says_whether_the_ref_was_there`, `a_ref_change_waits_for_a_running_commit`, `a_commit_under_no_wal_is_found_by_a_scan`) now compare with the new helper `live_registry_seen(meta, ns, t)` (a `live_registry` that has also seen time `t`): after a delete the high water of the put stays (1), after a commit it is `CLOCK`. Every assert is still a whole-registry equality; none was weakened.

**3. [Rule 1 - lint] `scripts/safety/clippy.sh` collapsible_if**
- Three nested ifs in `registry.rs` collapsed with let-chains. Same file as Task 1, so the fix is in the Task 2 commit.

### Plan interpretation

- Test files changed: `crates/metadata/tests/commit_tests.rs` and `crates/metadata/tests/segment_registry_tests.rs`. The four slicefs-cli test files named in `<files>` needed no change; no file outside `<files>` was changed.
- The proptest generator drops the reserved keys `default` and `expires` from random properties, because their rules have their own tests.
- Task 1 was committed after its own tests and `cargo check`; the metadata store tests were red until Task 2, as the plan splits the work. The three gates ran once before the last code commit.
- Requirements are not marked complete (the plan has no instruction to): ROOT-03 and PIN-02 are not delivered yet, this plan is their base.

## Notes for later plans

- 33-05: `root list` text of the seeded store now shows `default` in FLAGS and also `default=1` in the PROPS column (33-01 prints every non-`name` property). The commands that read the default should filter the reserved `default` property out of PROPS, or accept the duplicate. `roots.rs` was outside this plan's files, so it is unchanged.
- `set_default(Some(id))` does not check `MAX_PROPS`; a branch with 64 properties gets a 65th in memory. The durable path (`put_ref`) validates, so this only matters to `seed`.
- A caller that sets a test clock on a store loaded with `load_from_root` must do it before the first commit, or the high-water time becomes the real time.

## Known Stubs

None.

## Threat Flags

None. T-33-07 to T-33-10 are mitigated and tested as planned (default rule in `apply_put`, two defaults refused at decode, version-1 checkpoint refused, high-water only rises including at the commit store-back, bad `expires` refused by validate).

## Commits

- feb5136 feat(33-03): registry checkpoint v2 - default and expires as reserved properties, high-water time (Task 1)
- 1edbf99 feat(33-03): commits raise the high-water time; store accessors high_water, note_time, owner; the default moves with one durable RefPut (Task 2)

## Self-Check: PASSED

- FOUND: crates/metadata/src/registry.rs (`pub const CHECKPOINT_VERSION: u8 = 2;`)
- FOUND: crates/metadata/src/store.rs (`pub fn note_time`)
- FOUND commits: feb5136, 1edbf99
