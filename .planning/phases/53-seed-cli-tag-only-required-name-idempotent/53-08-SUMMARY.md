---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 08
subsystem: slicefs-cli tests (mount, root commands, in-process crash hosts)
tags: [seed, test_flow, tests, mount, crash]
status: complete
requires: [53-02, 53-05]
provides: ["group C of the slicefs-cli test migration: 13 test files seed through slicefs_cli::test_flow::create_seed_clone*"]
affects: [53-13]
tech-stack:
  added: []
  patterns:
    - "a test whose tag must be the only owner of some data uses the seed tag itself as that tag (no second tag of the same tree)"
key-files:
  created: []
  modified:
    - crates/slicefs-cli/tests/fixed_commit_mount_tests.rs
    - crates/slicefs-cli/tests/mount_clock_tests.rs
    - crates/slicefs-cli/tests/e2e_filesystem_tests.rs
    - crates/slicefs-cli/tests/sigterm_mount_tests.rs
    - crates/slicefs-cli/tests/mount_lifecycle_tests.rs
    - crates/slicefs-cli/tests/mount_roots_tests.rs
    - crates/slicefs-cli/tests/mount_options_tests.rs
    - crates/slicefs-cli/tests/raw_names_mount_tests.rs
    - crates/slicefs-cli/tests/temp_branch_tests.rs
    - crates/slicefs-cli/tests/lease_tests.rs
    - crates/slicefs-cli/tests/root_commit_tests.rs
    - crates/slicefs-cli/tests/root_commands_tests.rs
    - crates/slicefs-cli/tests/crash_inproc/hosts.rs
decisions:
  - "fixed_commit_mount_tests and mount_roots_tests seed into the tag v1 and drop the `root clone --kind tag` of v1: an extra seed tag would keep big.bin, and the collector tests would pass for the wrong reason (or fail their control)"
  - "Every other file seeds into the tag base"
  - "temp_branch_tests: the parent of a temp branch is the first ref by ID whose history has the commit (find_holder); the test now expects min(id of base, id of the host branch)"
requirements: [CLI-01]
duration: 35min
completed: 2026-12-15
actuals:
  tokens: 6500
  tasks: 3
  commits: 3
plan_head_before: 1d849d257aa0c614fae35c970466a8225db1c5bb
plan_head_after: 5d8a055f
---

# Phase 53 Plan 08: mount, root-command and crash-host tests on the seed tag Summary

The 13 test files of group C seed through `slicefs_cli::test_flow::create_seed_clone*`. Each mounted branch is a `root clone` of the seed tag. No test calls the removed `run_seed*` wrappers.

## What was built

- **Task 1** (`e10b9a29`): `fixed_commit_mount_tests` seeds into the tag `v1`. Before, it seeded a branch and cloned the tag `v1` from it. Now `v1` is the seed tag, and the host branch is its clone. The ro_compat case calls `create_seed_clone_full` with the RO line on the `App` that knows `test-ro-feature`. The unused `RefKind` import is removed. `mount_clock`, `e2e_filesystem`, `sigterm_mount` and `mount_lifecycle` use `create_seed_clone(.., "base", None)`.
- **Task 2** (`3d20e928`): `mount_roots_tests::seeded()` seeds into `v1`. The six `clone_ref(.., "v1", Some("tag"))` calls are removed, and `clone_ref` now makes branches only (its `kind` parameter had no other caller). Thus `v1` is still the only ref that keeps `big.bin` after the host branch drops it (`a_reader_mount_renews_its_hold`). A tag mount is still read-only, and a branch mount still writes. `raw_names` keeps its `raw` tag clone (it tags a changed branch). `mount_options`, `lease` and `temp_branch` use the tag `base`. Also see deviation 1.
- **Task 3** (`5d8a055f`): `root_commands_tests` has the constant `SEED_TAG = "base"`. The ref listings now include the seed tag (see the table). `root_commit_tests` and `crash_inproc/hosts.rs` use `create_seed_clone`. The crash hosts make one seed per store, into `base`, and clone it to the branch `crash` (the branch of the round `App`). The rounds therefore start from the same empty tree as before.

## Rewritten assertions (T-53-17)

No test was deleted. No assertion was made weaker. Where a count changed, the new assertion names each ref.

| Test | Change |
|------|--------|
| `root_commands_tests::list_shows_the_seeded_branch` | 2 refs instead of 1. The branch row is found by ID. The `parent` of the branch is now the ID of the seed tag (it was null). New checks of the tag row: name and engine name `base`, no parent, and the same target as the branch. |
| `root_commands_tests::list_runs_while_a_mount_holds_the_store` | The check after the stop finds the branch row by ID. It used `refs[0]`, which can now be the tag. |
| `root_commands_tests::list_filters_by_kind_and_shows_unique_prefixes` | 5 refs instead of 4. The `--kind tag` list is now exactly `{(base, its ID), (v1, its ID)}`, sorted. |
| `root_commands_tests::delete_rules` | After the `--force` delete of the last branch, the list is exactly `[("tag", "base")]`. Before, the check was `is_empty()`. |
| `root_commands_tests::a_ref_listing_keeps_no_pack_list` | `list_all` has 4 refs instead of 3 (the seed tag, the branch, `t1`, `t2`). The loop over all refs now also checks the seed tag. |
| `temp_branch_tests::a_temp_mount_writes_its_own_branch` | The expected parent of the temp branch is `min(id of base, id of the host branch)`. Before, it was the host branch. See deviation 1. |
| `fixed_commit_mount_tests` (3 tests) and `mount_roots_tests` (6 tests) | `v1` is the seed tag, not a tag cloned from the host branch. The control assertion of `a_fixed_mount_takes_no_store_lock` (the collector frees the pack after the stop) still runs and passes. |

## Verification

- `cargo test -p slicefs-cli --test fixed_commit_mount_tests --test mount_clock_tests --test e2e_filesystem_tests --test mount_lifecycle_tests`: 3 + 3 + 74 + 37 passed.
- `cargo test -p slicefs-cli --features s3 --test fixed_commit_mount_tests`: 4 passed.
- `timeout 2400 env SLICEFS_TARGET_VOL=slicefs-target-53b scripts/docker-linux-test/run.sh cli-test sigterm_mount_tests`: exit 0, `running 1 test`, `test result: ok. 1 passed`. The host `--no-run` build also passed.
- `cargo test -p slicefs-cli --test mount_roots_tests --test mount_options_tests --test raw_names_mount_tests --test temp_branch_tests --test lease_tests`: 11 + 5 + 4 + 17 (1 ignored, the child of a test) + 17 (1 ignored, the same) passed, after the `temp_branch` fix.
- `cargo test -p slicefs-cli --test root_commit_tests --test root_commands_tests`: 27 + 21 passed.
- `SLICEFS_CRASH_SEEDS=18 cargo test -p slicefs-cli --test crash_inproc -- --exact crash_rounds the_fixed_seeds_hit_every_kind_of_stop`: 2 passed. These are the two names of the CI command; the plan text says "1 test". The whole `crash_inproc` target: 52 passed.
- `cargo clippy -p slicefs-cli` with `-D warnings` on the 13 test targets: no warning outside the vendored fuser.
- Grep gate: 0 `run_seed(` / `run_seed_full(` in the 13 files. `create_seed_clone` is in `mount_lifecycle_tests.rs` and `crash_inproc/hosts.rs`.
- `cargo test -p slicefs-cli --no-run` was not run. Plans 53-06 and 53-07 are not merged, so it cannot pass here (see the plan).

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 1 - test expectation] The parent of a temp branch is the seed tag or the host branch**
- **Found during:** Task 2
- **Issue:** `a_temp_mount_writes_its_own_branch` expected the host branch to be the parent of the temp branch of commit H. `mount_target::find_holder` takes the first branch, tag or pin, in ID order, whose history has the commit. The seed tag `base` now also has H, and it usually has the lower ID, because it is made first. This is the defined rule, not a bug in plans 53-01..05.
- **Fix:** The test expects `min(id of base, id of the host branch)`, which is the rule. It does not hard-code the tag: the two IDs can be made in the same millisecond, and then their order is random. The doc text of the test and of `seeded()` names the two holders.
- **Files modified:** crates/slicefs-cli/tests/temp_branch_tests.rs
- **Commit:** 3d20e928

### Process notes

- The commits are on `feature/53-seed-tag-only`, as the launch message says. This is not an `agent-*` branch (the same as 53-05 and 53-12). The protected-branch check passed.
- No ROADMAP, STATE or REQUIREMENTS update, as the launch message says.
- The plan text says `slicefs_cli::test_flow`. The module is `slicefs::test_flow`, and `slicefs_cli` re-exports it (`pub use slicefs::*`), so both paths work. The tests use `slicefs_cli::test_flow`, as `seed_repeat_tests` does.

## Known Stubs

None.

## Threat Flags

None. The change is in test files only.

## Self-Check: PASSED

- FOUND: the 13 modified files. Each contains `create_seed_clone` or `test_flow::create_seed_clone`.
- FOUND: commits e10b9a29, 3d20e928, 5d8a055f are ancestors of HEAD.
