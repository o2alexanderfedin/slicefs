---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 06
subsystem: slicefs-cli tests (seed, tar view, CLI, layout)
status: complete
tags: [seed, tests, "#622", "#623", test-support]

requires:
  - "53-05: slicefs::test_flow::create_seed_clone* (feature test-support); seed/import refuse no store; SeedOptions.name: String"
  - "53-02: scripts/docker-linux-test/run.sh cli-test <file>"
provides:
  - "15 slicefs-cli test files on the new seed: store create first, a named seed, the tree read through the tag or a root clone"
  - "seed_existing_tests asserts the #623 notes (same name: 'note: tag N exists ...'; other name, same tree: 'note: the tree is the same as tag ...')"
affects: [53-13 (full cargo test -p slicefs-cli --no-run)]

actuals:
  tokens: 24000
  tasks: 3
  commits: 5
plan_head_before: 373a4676aaa006377be8c7825e4ffca09ac0b02c
plan_head_after: 23526d7773e072c8881bd268226adb1f2741c136

tech-stack:
  added: []
  patterns:
    - "a test that needs SeedStats, hooks or other SeedOptions: store_create::create, then run_seed_opts with a name; read the tree through the tag"
    - "a test that needs the branch of this host (mounts, head_root, open_on_host): test_flow::create_seed_clone* with the tag base"

key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/seed_existing_tests.rs
    - crates/slicefs-cli/tests/seed_snapshot_tests.rs
    - crates/slicefs-cli/tests/seed_dedup_tests.rs
    - crates/slicefs-cli/tests/seed_facts_tests.rs
    - crates/slicefs-cli/tests/seed_parallel_tests.rs
    - crates/slicefs-cli/tests/tar_view_tests.rs
    - crates/slicefs-cli/tests/tar_view_mount_tests.rs
    - crates/slicefs-cli/tests/fuse_mount_tests.rs
    - crates/slicefs-cli/tests/cli_error_tests.rs
    - crates/slicefs-cli/tests/config_file_tests.rs
    - crates/slicefs-cli/tests/store_spec_tests.rs
    - crates/slicefs-cli/tests/engine_layout_tests.rs
    - crates/slicefs-cli/tests/integration_tests.rs
    - crates/slicefs-cli/tests/commit_object_tests.rs
    - crates/slicefs-cli/tests/hash_change_tests.rs

key-decisions:
  - "Tests that read the seeded tree read the tag that the seed made, not a branch: a seed makes no branch, and a cloned branch has no snapshot object of its own"
  - "The seed entry of engine_layout open_commands keeps the FORMAT-file text (the probe passes it through, like every other command); the no-store refusal got its own test in that file"

requirements-completed: []
requirements-partial: ["CLI-01..CLI-04 (test proof for group A; 53-07, 53-08 and 53-13 finish the suite)"]

duration: 70min
completed: 2026-12-15
---

# Phase 53 Plan 06: group A of the slicefs-cli test migration Summary

The seed, tar-view, CLI and layout test files of `crates/slicefs-cli/tests` now use the final seed: `store create` first, a required `--name`, a tag and no branch, and the #623 texts. All 15 files pass. The Linux-only `fuse_mount_tests` passes in Docker.

## What changed

- **Task 1 (seed files):**
  - `seed_existing_tests.rs`: the transition-warning filter is gone (`grep -c 'warning:'` = 0). Every seed has a name, into a store from `store create` or from the test flow.
    - Another name of the same tree now expects `note: the tree is the same as tag v1` exactly (`grep -c 'the tree is the same as tag'` = 2).
    - The same name again expects `note: tag v1 exists with the same tree; nothing was made`.
    - The same name with another tree expects `tag v1 is taken by another tree`.
    - The data check of `--dedup-from` applies to a new name of the same tree (the data is stored again: there is no implicit dedup base). A new assertion: a repeat of the same name stores no pack bytes.
    - The long-seed tests read the tag `long`. With a new store, there is no branch after the seed.
  - `seed_snapshot_tests.rs`: the snapshot object is checked on the tag `t` (`es.tag`, `Reader::open_tag`).
  - `seed_dedup_tests.rs`: the profile goes to `store create` (`Request { profile }`). The `--dedup-from` base is the tag `t1`.
  - `seed_facts_tests.rs`, `seed_parallel_tests.rs`: `store create`, a seed into the tag `t`, and `stored()` reads the tag. The binary call runs `store create` and then `seed --name t`. `a_file_error_stops_the_seed` makes its new store first, so the walk still runs and the thread count is still checked. `seed_facts_tests` had no `#[ignore]` test. The device test still prints a skip line when it is not root.
- **Task 2 (tar view, FUSE, CLI, config):**
  - `tar_view_tests.rs`, `tar_view_mount_tests.rs`: `seed_into` takes a tag name and makes the store first. `head_of` reads a tag.
    - New in `root_tar_writes_the_stored_view`: a repeat of `seed --tar-view --name v` exits 0 with the same-tree note and the same stdout.
    - `an_unnamed_tag_gets_its_id_and_a_branch_is_refused` now clones the tag `rel` to an unnamed tag and to the branch of this host.
    - The two S3 tests (feature `s3`) pass too.
  - `fuse_mount_tests.rs`: `setup()` uses `create_seed_clone(.., "base", None)`. The tar mount test runs `store create` and then the named `--tar-view` seed.
  - `cli_error_tests.rs`: the seed runtime-error test gives `--name t`, so the result stays exit 1 and is not a clap usage error.
  - `config_file_tests.rs`: the branch `b1` now comes from `store create`, `seed --name t` and `root clone STORE t --name b1`. The `--branch` > variable > file precedence assertions stay in `stats_reads_the_branch_of_the_file`, which is not changed.
- **Task 3 (store spec, layout, integration, commit object, hash change):**
  - The wrapper calls become `create_seed_clone`/`create_seed_clone_with` with the tag `base`.
  - `engine_layout_tests.rs`: the seed entry of `open_commands` gives a name. A new test, `a_seed_at_a_path_with_no_store_makes_nothing`, checks the no-store text and that nothing is made at the path.
  - `commit_object_tests.rs`: `assert_one_branch` checks that the refs are exactly the tag `base` and the branch of this host (the old check was "one ref"), and the branch facts as before (new helper `the_branch`). Another salt or profile is refused with `msg_settings_differ` and the exact diff text.
  - `hash_change_tests.rs`: the hash goes through `store create`. An unknown hash gives the `store create` text (`unknown hash "md5"; known: ...`).
  - `store_spec_tests.rs`: the S3 seed command gives `--name x`.

## Deleted or rewritten tests (T-53-14)

| Test (before) | Now | Cover |
|---|---|---|
| `seed_existing_tests::a_store_with_a_header_and_no_ref_gets_the_branch_of_this_host` | deleted | `seed_repeat_tests::a_seed_into_a_new_store_makes_a_tag_and_no_branch` (a store with a header and no ref takes a seed: a tag, no branch) |
| `seed_existing_tests::a_repeat_of_an_unnamed_seed_makes_nothing` | deleted | `seed_repeat_tests::seed_needs_a_name` (no name is a usage error), `a_repeat_of_the_same_seed_writes_nothing_and_prints_the_same_text`, `other_name_same_tree_notes_the_oldest_tag`, `other_name_other_tree_prints_no_note`; and `seed_existing_tests::a_named_seed_of_the_same_tree_adds_its_name` |
| `seed_existing_tests::an_unnamed_seed_counts_only_a_root_that_keeps_the_tree` | rewritten as `the_same_tree_note_names_only_a_live_tag` | a deleted tag, a pin, a temporary branch and a branch clone of the tree give no note (the check that a branch clone has no snapshot object stays); the next new name notes the live tag. The writer-held-branch part is dropped (a seed never looks at branches). The `--tar-view` part is covered by `seed_repeat_tests::a_tar_view_repeat_and_a_tag_with_no_view` and `tar_view_tests::a_named_view_seed_refuses_a_tag_with_no_view` |
| `seed_existing_tests::a_store_with_only_tags_is_a_store_with_data` | rewritten as `a_seed_into_a_store_with_only_tags_makes_no_branch` | a seed makes no branch, into a new store and into a store with tags |
| `seed_existing_tests::a_named_seed_of_the_same_tree_adds_its_name`, step (2) "no name" | step removed | `seed_repeat_tests::seed_needs_a_name` |
| `seed_existing_tests::dedup_from_finds_the_small_objects_of_a_base`, the "no store, --dedup-from" block | now a store from `store create` with no ref: the base is refused, and no ref or pack byte is written | `seed_repeat_tests::dedup_from_with_no_store_gets_the_no_store_text` (the path with no store) |
| `tar_view_tests::the_stored_view_equals_a_fresh_stream`, the branch-of-this-host case | removed (a seed has one path now: the tag) | the tag case of the same test |

No assertion was weakened. Error texts are compared exactly where they were compared exactly before.

## Verification

- `cargo test -p slicefs-cli --test seed_existing_tests --test seed_snapshot_tests --test seed_dedup_tests --test seed_facts_tests --test seed_parallel_tests`: 9 + 1 + 1 + 6 + 3 passed.
- `cargo test -p slicefs-cli --test tar_view_tests --test tar_view_mount_tests --test cli_error_tests --test config_file_tests`: 8 + 8 + 5 + 5 passed.
- `cargo test -p slicefs-cli --features s3 --test tar_view_tests --test tar_view_mount_tests s3`: 1 + 1 passed.
- `timeout 2400 env SLICEFS_TARGET_VOL=slicefs-target-53 scripts/docker-linux-test/run.sh cli-test fuse_mount_tests`: exit 0, `running 4 tests`, `test result: ok. 4 passed` in 85.59 s. Each test ran for more than 60 s, so none took the skip path (a skip returns at once). The run had no `--nocapture`. The file did not change after this run.
- `cargo test -p slicefs-cli --test store_spec_tests --test engine_layout_tests --test integration_tests --test commit_object_tests --test hash_change_tests`: 4 + 17 + 53 + 7 + 5 passed.
- `cargo clippy -p slicefs-cli` on the 14 host test targets with `-D warnings -D clippy::allow_attributes_without_reason`: clean. The only warnings come from the vendored fuser. Clippy did not cover `fuse_mount_tests` (Linux only).
- After the fix commit 23526d77: `commit_object_tests` 7 passed, `seed_existing_tests` 9 passed, clippy on both targets clean.
- Not run on the host: the body of `seed_facts_tests::devices_are_stored_by_the_rdev_rule` (the `mknod` probe needs root, so the test returns early with its skip line; it runs in the Linux Docker runs as root).
- Acceptance greps: `warning:` in `seed_existing_tests.rs` = 0. `the tree is the same as tag` = 2. The `"seed"` call in `config_file_tests.rs` has `--name`.
- The full `cargo test -p slicefs-cli --no-run` was not run. The plan says it does not pass until 53-07 and 53-08 are merged, and 53-13 runs it.

## Deviations from Plan

1. **[Plan detail] engine_layout seed entry.** The plan says that the seed entry of the command list expects the no-store refusal. But that list runs on a directory with an old FORMAT file. There, the seed gives the FORMAT-file text, as every other command does: the probe of 53-05 passes that text through. That is the correct behaviour, so the entry keeps the FORMAT assertion and the "nothing made" assertion. The no-store refusal is asserted in a new test in the same file, `a_seed_at_a_path_with_no_store_makes_nothing`, which checks the exact text and that the path is not made.
2. **[Rule 2] Extra assertions.** Each one is cheap and checks the #623 behaviour:
   - a repeat of the same name stores no pack bytes (`seed_existing_tests`);
   - a third name of the tree notes the oldest tag (`a_named_seed_of_the_same_tree_adds_its_name`);
   - a repeat of `seed --tar-view --name v` through the binary (`tar_view_tests`).
3. **[Process] Branch.** The commits are on `feature/53-06`, the branch that the orchestrator gave. The detached-HEAD and protected-branch checks passed. The agent-branch allow-list of the executor does not match this name (the same as 53-02 and 53-05).
4. **[Orchestrator] No ROADMAP, STATE or REQUIREMENTS update**, as the launch message says.
5. **[Orchestrator note from 53-12] ro_compat lines.** A grep of the 15 files for `create_seed_clone_full`, `format-line`, `format_line` and `ro_compat` finds only `engine_layout_tests.rs:272`. That line writes a header directly with `common::make_header` and a flag that this build knows; no seed runs on it. So the new write check of unknown ro_compat flags does not change these files.
6. **[Rule 1] A weakened check, fixed (23526d77).** The first migration of `assert_one_branch` in `commit_object_tests.rs` checked only the branch count, so a stray ref would have passed. It now checks the whole ref list. The check that a branch clone has no snapshot object was also restored in `seed_existing_tests.rs`.

## Known Stubs

None.

## Threat Flags

None. T-53-14: the table above names each deleted or rewritten test and its cover.

## Self-Check: PASSED

- FOUND: the 15 test files. `seed_existing_tests.rs` has `the tree is the same as tag` and `create_seed_clone`.
- FOUND: the commits 05bd7c80, b0503151, ac753746 and 23526d77 are ancestors of HEAD (bce73f0b is the first commit of this SUMMARY).
