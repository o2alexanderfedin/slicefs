---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 05
subsystem: seed, import, CLI, test helpers
status: complete
tags: [seed, import, no-store, test-support, "#622", "#623"]

requires:
  - "53-04: pub(crate) store_create::probe / enum Probe; store_create::create with Request.lines"
provides:
  - "seed and import refuse a path with no store: 'no store at P; run slicefs store create P'"
  - "seed has no branch path; SeedOptions/ImportOptions take name: String and no store settings"
  - "the public wrappers run_seed, run_seed_with, run_seed_with_salt, run_seed_full are deleted"
  - "slicefs::test_flow::create_seed_clone, _with, _with_salt, _full (feature test-support, dev-dependencies of slicefs-cli only)"
affects: [53-06, 53-07, 53-08 (CLI test migration), 53-12 (in-crate call sites and examples/embed.rs)]

actuals:
  tokens: 11600
  tasks: 2
  commits: 5
plan_head_before: c90af25089c9a3101e7bb3d6f29383f158d0f5af
plan_head_after: a362bbb8f263f8284d554fe25fa275536a506ba8

tech-stack:
  added: []
  patterns:
    - "a test-only module behind a Cargo feature that only [dev-dependencies] turn on (resolver 2)"
    - "seed and import decide 'no store' with the store create probe, before any open that writes"

key-files:
  created:
    - crates/slicefs/src/test_flow.rs
  modified:
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/import.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/Cargo.toml
    - crates/slicefs-cli/Cargo.toml
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/tests/seed_repeat_tests.rs

key-decisions:
  - "prepare_store order: name, probe (no store / not a store), header check Want::Write, dedup bases; the node ID comes from the header that the probe read"
  - "test_flow: None for a setting asks for the default of a new store (as store create does), not for the setting of the store; a store made with other settings needs the same settings given again"
  - "test_flow looks for the host branch with a read-only ref_map list, so a repeat writes nothing"
  - "Seed (the fill input) keeps only the source, its metadata, the node ID and the options"

requirements-completed: [CLI-01]
requirements-partial: ["CLI-03 (seed and import refuse no store; docs and the CLI test migration are in later plans)"]

duration: 13min
completed: 2026-12-15
---

# Phase 53 Plan 05: no-store refusal, no seed branch path, test-only flow helpers Summary

`slicefs seed` and `slicefs import` now refuse a path with no store, with the advice to run `slicefs store create`, and they make nothing there. A seed has no branch path left. The library takes a required name and no store settings. The old public wrappers are gone. The test flow `store create` → `seed --name` → `root clone` is now only in `slicefs::test_flow`, which only test builds have.

## What was built

- **Task 1: no store, no branch, required name.**
  - `prepare_store` (seed and import) checks the name first, then calls `store_create::probe`. `Probe::New` gives `no store at P; run slicefs store create P`. A probe refusal passes through unchanged (`P is not a store: the directory holds other files. ...`, the FORMAT-file text, the no-header text). Then `header::check(.., Want::Write)` and the `--dedup-from` bases. The node ID comes from the header of the probe. The store-setting checks, the header write and the header line print are removed from the seed. `Prepared` has only `snaps` and `node_id`.
  - Removed: `seed_on_branch`, `has_refs`, `seed_new_root`, the `any_root` parameter of `new_root`, `Outcome::Root` and the `same_tree_root` lookup. `run_seed_opts` always calls `new_root`. The non-test code of `seed.rs` and `import.rs` does not read the host branch and does not clone a root.
  - `SeedOptions { name: String, .. }` with no `hash`, `profile`, `salt` or `lines`. `ImportOptions { name: String, .. }`. `check_name` refuses an empty name, so `SeedOptions::default()` alone fails with the name text.
  - The public wrappers `run_seed`, `run_seed_with`, `run_seed_with_salt` and `run_seed_full` are deleted. The unused imports `ChunkProfile` and `OpenMode` are removed. The `Seed` struct no longer has `app` and `store`, because only the deleted branch path read them.
  - The module text of `seed.rs` and `import.rs` describes the new model. The CLI help of the global `--branch` no longer names `seed`, and it says that a seed or an import never uses the branch. The `Seed` and `Import` help say that STORE must be made by `slicefs store create` and that a path with no store is refused.
  - `offline.rs` passes the names directly.
- **Task 2: test-only flow helpers.**
  - `slicefs` gets the feature `test-support = []` (no dependency, not in `default`). `slicefs-cli` turns it on only in `[dev-dependencies]` (`slicefs = { path = "../slicefs", features = ["test-support"] }`).
  - `crates/slicefs/src/test_flow.rs`, declared as `#[cfg(any(test, feature = "test-support"))] #[doc(hidden)] pub mod test_flow;`. It has `create_seed_clone`, `create_seed_clone_with`, `create_seed_clone_with_salt` and `create_seed_clone_full`. Each one calls the next one. `create_seed_clone_full` calls `store_create::create` when the probe gives `New` or when a setting is `Some` (`Created` and `Exists` go on). Then it runs the seed with the tag `name`. Then it calls `roots::clone` of the tag to `app.branch()` when the read-only ref list has no such branch. All the services come from `app`; the module has no state.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| 1 RED | b52987f1 | test(53-05): RED tests of the no-store refusal of seed and import |
| 1 GREEN | de19395d | feat(53-05): seed and import refuse a path with no store; seed makes no branch |
| 2 RED | cb39aeb2 | test(53-05): RED tests of the test flow helpers |
| 2 GREEN | 8a3e352b | feat(53-05): test flow helpers create_seed_clone* behind test-support |
| refactor | a362bbb8 | refactor(53-05): drop the no-header arm of dedup_bases |

## Verification

- `cargo test -p slicefs-cli --test seed_repeat_tests`: 21 passed (10 old, 7 for Task 1, 4 `test_flow` for Task 2).
- `cargo test -p slicefs-cli --test seed_repeat_tests test_flow`: 4 passed.
- `cargo test -p slicefs-cli --lib cli::`: 49 passed. `cargo test -p slicefs-cli --lib`: 76 passed.
- `cargo build -p slicefs-cli`, `cargo check -p slicefs` and `cargo check -p slicefs --features test-support`: no warning outside the vendored fuser.
- `cargo clippy -p slicefs --lib` (with and without `--features test-support`, run again after the last commit) and `-p slicefs-cli --lib --bins --test seed_repeat_tests`, with `-D warnings -D clippy::allow_attributes_without_reason`: clean.
- `seed_repeat_tests` ran again after the refactor commit: 21 passed.
- `cargo tree -p slicefs-cli -e features`: `slicefs feature "test-support"` 1 time. `cargo tree -p slicefs-cli -e normal,features`: `test-support` 0 times.
- `bash scripts/storage-inventory.sh --gate`: exit 0 after each task.
- All the acceptance greps of the plan give the expected counts: the branch gate 0, `no store at` 1, `fn seed_on_branch` 0, `fn has_refs` 0, `check_write_full` 0, `same_tree_root` 0, the wrappers 0, the store-setting fields 0, `pub name: String` 1 in each struct, `` `seed` `` in the `--branch` doc 0, 4 `pub fn create_seed_clone`, the cfg and `doc(hidden)` lines 1 each, `^test-support` 1, `"test-support"` 1 (in `[dev-dependencies]`).
- Coverage (floor 95.00) was not measured: `cargo test -p slicefs --lib` does not compile until plan 53-12, as the plan says.

### RED evidence

The evidence is the quoted `cargo test` output below, as in 53-04. The classifier `gsd_run check tdd-red-evidence` reads only TAP, JUnit XML, `go test`, swift-testing and `unittest` reports, not the libtest text of `cargo test`, so it was not run.

- Task 1 RED (`b52987f1`): 5 of the 7 new tests failed on their assertions. The missing path, the empty directory and the directory of other files all gave exit 0 (the old seed made a store there). The import gave exit 0 with no text. `--dedup-from` with no store gave `the store P has no refs` and not the no-store text. Two tests passed at once: `a_seed_into_a_new_store_makes_a_tag_and_no_branch` and `the_global_branch_option_makes_no_branch_on_seed`. A named seed already went through `new_root`, so they guard the removal and are not RED. No test was made to fail on purpose.
- Task 2 RED (`cb39aeb2`): the RED commit has the four signatures with a body that gives `not built yet`, so the tests compile. All 4 tests failed on their first call, not on a build error.

## In-crate call sites for plan 53-12

One pass of `cargo check -p slicefs --tests --examples` fails at these places. More errors can show after the first fixes, because the compiler stops some checks after the first errors:
- `seed.rs` tests: lines 1231, 1250, 1252, 1262, 1274, 1285 (`name: Some(..)`), 1307, 1330, 1364, 1393, 1416.
- `mount.rs` 1971, 2255, 2539; `stats.rs` 676, 723; `expiry.rs` 136; `examples/embed.rs` 38.
- The tests of `import.rs` do not call `run_import` and need no change.

In `crates/slicefs-cli/tests`, 39 files still use the old API (132 wrapper calls). Plans 53-06, 53-07 and 53-08 migrate them to `slicefs_cli::test_flow::create_seed_clone*`.

Note for these plans: the old wrappers read `None` as "the setting of the store". The helpers read `None` as "the default of a new store", as `store create` does. A test that seeds again into a store with another hash, profile or salt must give the same setting again. Otherwise `store create` refuses it with "the store exists with other settings". This happens only when a setting is `Some`. With all settings `None`, an existing store is not checked.

## Deferred Items

These are outside the files of this plan, so they were not changed:
- Public items that now have no caller: `content::check_seed_options`, `open::store_io_on_branch_unchecked` and `metadata::names::RefMap::same_tree_root`.
- The doc of `roots::existed_note` still describes the root of the same tree that an unnamed seed found (#621).
- Scripts that run `slicefs seed` with no `store create` before it and no `--name`: `scripts/pack-measure/seed-measure.sh`, `scripts/release/image.sh`, `scripts/macos-mount-test/large-copy.sh`, `scripts/docker-linux-test/two-machine.sh`, `scripts/docker-linux-test/limits.sh`. `scripts/docker-linux-test/tar-view.sh` has `--name` but no `store create`. Plans 53-09 and 53-10 name these scripts. (`scripts/prolly-bench/bench.sh` runs the `seed` of the `prolly-bench` binary, not of `slicefs`.)

## Deviations from Plan

1. **[Plan detail] `finish` stays.** The plan's code pointers list `finish` with the branch path. `new_root` still uses it, so only `seed_on_branch` and `has_refs` are removed.
2. **[Rule 1] `Seed` lost `app` and `store`.** After the branch path was removed, the build warned that these fields are never read. The struct is no longer generic, and `fill` takes `&Seed<'_>`.
3. **[Rule 1] Dead arm of `dedup_bases` removed.** Its "the store has no refs" arm for a path with no header could not run after the no-store refusal of `prepare_store` (commit a362bbb8).
4. **[Process] Task 2 RED stub.** A test of a missing module is a build failure, which the TDD rules do not accept as RED. The RED commit therefore has the signatures with a `not built yet` body.
5. **[Process] Branch.** The commits are on `feature/53-seed-tag-only`, as the launch message says. The protected-branch check passed. The agent-branch allow-list of the executor does not match this name (the same as 53-03 and 53-04).
6. **[Orchestrator] No ROADMAP, STATE or REQUIREMENTS update**, as the launch message says.

## Known Stubs

None. The Task 2 RED stub was replaced by the real body in `8a3e352b`.

## Threat Flags

None. T-53-11: the missing-path, empty-directory and foreign-directory tests check that the path does not exist or that the listing is the same. T-53-12: the `--branch b1` test and the branch gate. T-53-13: the `cargo tree` check of the normal build.

## Self-Check: PASSED

- FOUND: `crates/slicefs/src/test_flow.rs` (4 `pub fn create_seed_clone`), `crates/slicefs/src/seed.rs` (`no store at`), `crates/slicefs/src/lib.rs` (`pub mod test_flow`).
- FOUND: commits b52987f1, de19395d, cb39aeb2, 8a3e352b, a362bbb8 are ancestors of HEAD.
