---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 04
subsystem: import, store create, seed, metadata
status: complete
tags: [import, store-create, format-line, transition, "#622", "#623"]

requires:
  - "53-03: seed::new_root hash-only pass, look_tag, the #623 texts"
provides:
  - "slicefs import: --name required (String); the #623 table proven by binary tests"
  - "slicefs store create --format-line LINE (hidden, repeatable)"
  - "store_create::Request.lines; pub(crate) fn store_create::probe / enum Probe (for 53-05)"
  - "header::create_with is pub(crate)"
  - "RefMap::look_tag: a tag whose note does not read is a Failed error that names the tag"
  - "no transition module, no v2.6.1 warnings"
affects: [53-05 library wrappers and store probe, 53-06 test migration, 53-07 store_header_tests, docs plans]

actuals:
  tokens: 6566
  tasks: 3
  commits: 7
plan_head_before: c193fe5718b2c940bc1a1c067018698362fe49d9
plan_head_after: a989c79656066fac563eccaa14b4fc5d78438fef

tech-stack:
  added: []
  patterns:
    - "a test hook (header lines) lives on the one command that makes a store; an existing store does not compare it"
    - "binary tests of a refusal compare a full store snapshot before and after"

key-files:
  created: []
  modified:
    - crates/metadata/src/names.rs
    - crates/metadata/tests/snapshot_tags_tests.rs
    - crates/slicefs/src/import.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs/src/lib.rs
    - crates/slicefs/src/store_create.rs
    - crates/slicefs/src/header.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs
    - crates/slicefs-cli/src/cmd/store.rs
    - crates/slicefs-cli/tests/tar_import_tests.rs
    - crates/slicefs-cli/tests/store_create_tests.rs
    - crates/slicefs-cli/tests/seed_repeat_tests.rs
  deleted:
    - crates/slicefs/src/transition.rs
    - crates/slicefs-cli/tests/transition_warning_tests.rs

key-decisions:
  - "look_tag: a live tag whose note does not read, or whose note names another kind, is a Failed error that names the tag ('its note does not read'), not Taken (orchestrator item; reverses the 53-03 decision 'a tag whose note does not read stays Taken')"
  - "look_tag: a pin/ name and a tombstone stay Taken; a backend error stays an error; first_of_tree still passes over a damaged tag"
  - "store create --format-line: an existing store does not compare the lines (they are a test hook, not a setting)"
  - "header::create_settings stays public (a test calls it); store_create calls create_with"

requirements-completed: [CLI-01, CLI-02, CLI-04]
requirements-partial: ["CLI-03 (part: the warnings are removed and the header test hook is on store create; the rest is in later plans)"]

duration: 17min
completed: 2026-12-15
---

# Phase 53 Plan 04: import gets the #623 rules, store create --format-line, no transition warnings Summary

`slicefs import` now needs `--name` and follows the #623 table through the hash-only pass of 53-03. `slicefs store create` has the hidden `--format-line`. The v2.6.1 transition warnings are gone. A tag whose note does not read is now an error that names the tag.

## What was built

- **Orchestrator item: a damaged note is an error.** `RefMap::look_tag` gave `Taken` for a live tag whose note does not read, or whose note names another kind. Now it gives `RefError::Failed("the tag N: its note does not read: WHY")`. `tag`, `clone_ref` and `same_tree_tag` go through `look_tag`, so they give the same error. A `pin/` name and a tombstone stay `Taken`. A backend I/O error stays an error. Tests: the metadata test now checks both cases (a note that does not read, a note of a branch), and a new binary test `seed_repeat_tests::a_tag_whose_note_does_not_read_is_an_error` checks the error text and that nothing is written.
- **Task 1: import.** The `Import` CLI has `name: String` (clap usage error, exit 2, when it is missing). The help text gives the #623 rules. `offline.rs` passes `Some(name)`. No new mechanism was necessary: `run_import` reaches `seed::new_root`, and its hash-only pass handles the import as well. With `--tar-view`, the content front keeps nodes (`Keep::Nodes`), and the view that the pass builds is compared with the view of the tag. The tests show that stdin is read once.
- **`tar_import_tests.rs` migration.** Every store is made with `slicefs store create` (helper `new_store`) before the first import. The `import` helper asserts that the store is there, so a missed `store create` fails now and not only after 53-05. This includes the two seed stores (`a_canonical_tar_is_a_fixed_point`, `dedup_from_prints_the_base_counts`) and `big_tag`. `import_name_follows_d6` is replaced by one test for each behavior:
  - `a_repeat_of_the_same_import_writes_nothing`: run 1, then 3 repeats, with and without `--tar-view`. Each repeat has the same stdout, exactly the same-tree note on stderr, and an unchanged store snapshot.
  - `a_repeat_on_stdin_reads_the_input_once`
  - `same_name_other_tree_is_refused`: the exact text `slicefs import error: tag base is taken by another tree`, and an unchanged snapshot.
  - `same_tree_other_view_is_refused`: a tag with no view, and a view with 512 more trailer bytes. Both are refused and the snapshot does not change. Without `--tar-view`, only the trees are compared.
  - `other_name_same_tree_makes_a_tag_and_a_note`: the exact note `note: the tree is the same as tag base`.
  - `import_needs_a_name`: exit 2, and the error names `--name <NAME>`.
- **Task 2: store create.** `Request` gets `pub lines: &'a [String]`. `create` calls `header::create_with` (now `pub(crate)`) with the lines. The whole header text is parsed before any write. The old private `look`/`Found` is now `pub(crate) fn probe` and `pub(crate) enum Probe { New, Store(Header) }`, with documentation for its users in 53-05. The CLI has `#[arg(long = "format-line", value_name = "LINE", hide = true)] format_line: Vec<String>`, and `test_store_create_flags` checks that the option repeats and keeps its order. A new unit test is `format_lines_go_into_a_new_header_only`.
- **`store_create_tests.rs`.** It has 4 new tests: a header line written and read back, two lines kept in order, a bad line that makes nothing at the path, and a repeat that does not compare the lines. The seed test is migrated: `seed --name v1/v2` makes tags, `seed` makes no branch, and `seed --chunk-profile` is a clap error (exit 2).
- **Task 3: transition warnings removed.** `transition.rs`, `transition_warning_tests.rs`, the `mod` line and both warning calls are deleted. `Prepared.made_store` had no reader left, so it is removed too.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| orchestrator item | 948a3071 | fix(53-04): a tag whose note does not read is an error |
| 1 RED | 9f3c1bdc | test(53-04): RED tests of the #623 table for import |
| 1 GREEN | ed4c2b45 | feat(53-04): import needs --name and follows the #623 table |
| 2 RED | 276acdbc | test(53-04): RED tests of store create --format-line |
| 2 GREEN | 44055181 | feat(53-04): store create takes the hidden --format-line |
| 3 | 6ad6de3c | feat(53-04): remove the v2.6.1 transition warnings of seed and import |
| fix | a989c796 | fix(53-04): keep header::create_settings for its test caller |

The `6ad6de3c` commit deletes two files on purpose (Task 3).

## Verification

- `cargo test -p slicefs-cli --test tar_import_tests`: 22 passed (18 s; a first run under load average 13 took 88 s).
- `cargo test -p slicefs-cli --test store_create_tests`: 8 passed.
- `cargo test -p slicefs-cli --test seed_repeat_tests`: 10 passed.
- `cargo test -p slicefs-cli --lib cli::`: 49 passed.
- `cargo test -p slicefs --lib store_create`: 13 passed. `cargo test -p slicefs --lib`: 556 passed.
- `cargo test -p metadata`: all passed (snapshot_tags_tests: 13).
- `tar_view_tests` (8), `root_commands_tests` (21), `raw_objects_tests` (6): passed.
- `seed_existing_tests`: the same 3 failures that 53-03 listed (plan 53-06 migrates them). There are no new failures.
- `cargo check --workspace --all-targets`: clean, except the old warnings (vendored fuser, `multi_handle_posix.rs`).
- `cargo clippy -p metadata -p slicefs --all-targets` and `-p slicefs-cli --lib --bins --test seed_repeat_tests --test tar_import_tests --test store_create_tests`, with `-D warnings -D clippy::allow_attributes_without_reason`: clean.
- `bash scripts/storage-inventory.sh --gate`: exit 0.
- Regression run after all changes: `cargo test -p slicefs-cli --lib` (76 passed), and `collector_tests` (11), `ctl_spool_tests` (11), `gc_cli_tests` (9), `lease_tests` (17), `pin_expiry_tests` (14), `rehash_tests` (48), `root_commit_tests` (27), `seed_dedup_tests` (1), `seed_parallel_tests` (3), `seed_snapshot_tests` (1), `temp_branch_tests` (17): all passed. This includes `pin_expiry_tests::a_damaged_note_never_stops_the_store`.
- A grep for `made a new store`, `is deprecated` and `a later release` in `scripts`, `crates/slicefs-cli/tests` and `docs/user` finds two files. One is `seed_existing_tests.rs` (plan 53-06). The other is `docs/user/README.md`: the "Deprecated forms of seed and import" table (lines 118-129) and line 108 (plan 53-11). No script reads the removed lines.
- The acceptance greps of the plan all give the expected counts. The transition files: 0. `a later release will` in `crates/slicefs/src`: 0.
- Coverage (floor 95.00) was not measured. The binary tests now cover the `--tar-view` "has another tar view" arm of the hash-only pass, which 53-03 listed as untested.

### RED evidence

- Task 1 RED: only `import_needs_a_name` failed, because `--name` was not required yet. The other #623 tests passed at once, because the hash-only pass of 53-03 already handles import. No test was made to fail on purpose.
- Task 2 RED: the four `--format-line` tests failed (clap `UnknownArgument`, exit 2).

## Deviations from Plan

1. **[Orchestrator item] A damaged note is an error.** This reverses the 53-03 key decision "a tag whose note does not read stays Taken". The kind-mismatch note ("its note says branch, its name says tag") counts as damage too, because `info()` reports both cases in `damaged`.
2. **[Rule 1] `header::create_settings` restored.** The Task 2 commit removed it, because it looked unused. Because of this, `raw_objects_tests` does not build at commits 44055181 and 6ad6de3c. `raw_objects_tests.rs:353` calls it, and `cargo check --workspace --all-targets` found this. It is back as a thin wrapper over `create_with` (commit a989c796).
3. **[Plan detail] The line class in the repeat test.** The plan's repeat bullet ("a repeat with no `--format-line` prints `exists`") cannot use a `ro_compat` line. `existing()` calls `header::decide(.., Want::Write)`, and that refuses a store with an unknown `ro_compat` flag. The repeat test therefore uses a `compat` line. `existing` is not changed. The test text says why.
4. **[Process] Branch.** The commits are on `feature/53-seed-tag-only`, as the launch message says. The protected-branch check passed. The agent-branch allow-list of the executor does not match this name (the same as 53-03).
5. **[Scope note] Comment left for 53-06.** The `texts` helper comment in `seed_existing_tests.rs:197` still names `transition_warning_tests.rs`, and its `warning:` filter is still there. Plan 53-06 owns that file.

## Known Stubs

None. `ImportOptions.name` is still `Option<String>`. Plan 53-05 makes it a required `String`, and the CLI passes `Some(name)` until then.

## Threat Flags

None. T-53-07 (the stdin test), T-53-08 (the trailer-bytes test with a snapshot) and T-53-09 (the bad-line test: nothing at the path) are covered.

## Self-Check: PASSED

- FOUND: `crates/slicefs-cli/tests/tar_import_tests.rs` (`taken by another tree`), `crates/slicefs/src/store_create.rs` (`pub lines`, `pub(crate) fn probe`), `crates/slicefs-cli/src/cli.rs` (`format-line` in `StoreCmd`).
- MISSING (deleted on purpose): `crates/slicefs/src/transition.rs`, `crates/slicefs-cli/tests/transition_warning_tests.rs`.
- FOUND: commits 948a3071, 9f3c1bdc, ed4c2b45, 276acdbc, 44055181, 6ad6de3c, a989c796 are ancestors of HEAD.
