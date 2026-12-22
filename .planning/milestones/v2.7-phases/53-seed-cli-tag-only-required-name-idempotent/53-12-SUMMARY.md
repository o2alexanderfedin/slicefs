---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 12
subsystem: slicefs library tests and the embed example
tags: [seed, test_flow, embed, tests]
status: complete
requires: [53-05]
provides: ["a green `cargo test -p slicefs --lib` on the final seed", "an embed example on the public three-step flow"]
affects: [53-11, 53-13]
tech-stack:
  added: []
  patterns: ["unit tests seed through crate::test_flow::create_seed_clone*", "a fixture with an unknown ro_compat flag seeds with an App that knows the flag"]
key-files:
  created: []
  modified:
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/mount.rs
    - crates/slicefs/src/stats.rs
    - crates/slicefs/src/expiry.rs
    - crates/slicefs/examples/embed.rs
decisions:
  - "Fixtures whose header has an unknown ro_compat flag seed with an App that knows the flag (`knowing()` in mount.rs, `known_flag(\"test-ro-feature\")` in stats.rs): the seed now checks write access against the header that store create wrote."
  - "The mount test of a seed beside a mount calls the public run_seed_opts (tag `beside`), not the helper: the seed itself is under test, not the clone."
requirements: [CLI-01, CLI-03]
duration: 25min
completed: 2026-12-15
actuals:
  tokens: 4300
  tasks: 1
  commits: 1
plan_head_before: 373a4676aaa006377be8c7825e4ffca09ac0b02c
plan_head_after: b1b77a1b84ac5572daf2b109c325c6a1ddb45ccf
---

# Phase 53 Plan 12: slicefs unit tests and the embed example on the new seed flow Summary

The unit tests of the `slicefs` crate seed through `crate::test_flow::create_seed_clone*` with the tag `base`. The `embed` example shows the public steps: `store_create::create`, `seed::run_seed_opts` with the tag `first`, and `roots::clone` to the branch `embed`.

## What was built

- `seed.rs` tests: six content tests use `create_seed_clone(.., "base", None)`. The `seeded` helper reads the branch of this host, which the clone of the helper makes.
- `mount.rs`: `ro_fixture` uses `create_seed_clone_full` with the RO flag line, and it runs on `knowing()`. `the_mount_runs_on_a_double_of_the_services` uses `create_seed_clone`. The test of a seed beside a writable mount calls `run_seed_opts` with the tag `beside`. It counts the tags before and after the seed and checks that `beside` is the new tag.
- `stats.rs`: `seeded_with` uses `create_seed_clone_full` on an `App` that knows `test-ro-feature`. `stats_shows_the_chunk_profile` uses `create_seed_clone_with(.., Some(p))`.
- `expiry.rs`: `seeded` uses `create_seed_clone`.
- `examples/embed.rs`: the module text lists six steps (store create, seed, clone, open, write and commit, read back). The example uses only public calls and builds without `test-support`.

## Removed and rewritten tests (T-53-28)

| Test | Change | Covered now by |
|------|--------|----------------|
| `seed::tests::test_has_refs_of_a_store_with_the_header_only` | removed: plan 53-05 deleted `has_refs` | `store_create::tests::a_new_store_is_made_once` (a new store has the header only, no branch and no tag); `seed_repeat_tests::a_seed_into_a_new_store_makes_a_tag_and_no_branch` |
| `seed::tests::test_seed_makes_a_store_whose_parent_is_missing` | rewritten: the helper flow on `a/b/store`; it asserts one tag and one branch through the ref map in place of `has_refs` | itself; also `store_create::tests::a_new_store_is_made_once` (path `a/b/store`) |
| `seed::tests::test_seed_with_a_bad_source_makes_no_store_directory` | rewritten: `run_seed_opts` with the name `base`; the same assertions | itself |
| `seed::tests::test_dedup_bases_keep_the_order_of_the_refs` | rewritten: `store_create::create` first, then `name: n.into()` | itself |
| `seed::tests::test_seed_commits_a_commit_object_with_the_properties_of_the_branch` | doc text only: the branch is the clone of the seed tag; the assertions are the same | itself |
| `seed::tests::test_seed_empty_directory` | doc text only; the same assertions | itself |
| `mount::tests::a_writable_mount_is_fenced_by_its_lease_and_holds_its_mounted_lock_until_stop` | the fixed tag count `1` became a before/after count plus a check for the name `beside` | itself |

No assertion was weakened.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 | b1b77a1b | test(53-12): move the slicefs unit tests and the embed example to the new seed flow |

## Verification

- `cargo test -p slicefs --lib --example embed`: 555 passed for the lib and 1 for the example.
- `cargo run -q -p slicefs --example embed`: exit 0. The output is the ID and name of the tag `first`, the ID of the branch clone, and then `hello from a program that embeds SliceFS`.
- `cargo clippy -p slicefs --lib --tests --examples -- -D warnings -D clippy::allow_attributes_without_reason`: exit 0.
- Grep gate: no `run_seed(`, `run_seed_with(`, `run_seed_with_salt(` or `run_seed_full(` call is left in `crates/slicefs/` (all files, not only the five). `grep -c store_create crates/slicefs/examples/embed.rs` = 3.
- The commit was made on `feature/53-seed-tag-only`, the branch that the orchestrator gave. It is not an `agent-*` branch.

## Deviations from Plan

### Auto-fixed Issues

**1. [Rule 3 - Blocking] RO-flag fixtures seed with an App that knows the flag**
- **Found during:** Task 1
- **Issue:** `ro_fixture` (mount.rs) and `seeded_with` (stats.rs) write a header with `ro_compat test-ro-feature`. The old seed wrote the header itself. Now `store create` writes it, and the seed checks `Want::Write` against it. The default `App` does not know the flag, so the seed refused: "uses the feature test-ro-feature, which needs SliceFS r-test or later to write". This is correct behavior, not a bug in plans 53-01..05.
- **Fix:** The fixtures run the helper on `knowing()` (mount.rs) and on `App::builder(..).known_flag("test-ro-feature")` (stats.rs). The tests read the store with the default `App`, as before, so the read-only assertions did not change.
- **Files modified:** crates/slicefs/src/mount.rs, crates/slicefs/src/stats.rs
- **Commit:** b1b77a1b

## For later plans

- A test that passes ro_compat flag lines to `create_seed_clone_full` must give an `App` that knows the flag. Without it, the seed step refuses the write. This also applies to the `slicefs-cli` test migrations (53-06..08) and to 53-13.
- `docs/design/composition-root.md:205` still names `seed::run_seed`. Plan 53-11 owns that page.

## Known Stubs

None.

## Self-Check: PASSED

- FOUND: crates/slicefs/examples/embed.rs, crates/slicefs/src/{seed,mount,stats,expiry}.rs
- FOUND: b1b77a1b (ancestor of HEAD)
