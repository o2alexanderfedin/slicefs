---
phase: 53-seed-cli-tag-only-required-name-idempotent
plan: 03
subsystem: seed, cli, metadata, storage-engine
status: complete
tags: [seed, hash-only, idempotent, tag-name, "#623", tracer]

requires:
  - "53-01: ChunkStore::hash_only, chunk_store::Keep, RefMap::look_tag"
provides:
  - "open::hash_only_fronts(app, store, content: Keep, scratch) -> (StoreIo, Content)"
  - "seed::new_root pre-pass: a live tag of the name gets a hash-only build, which writes nothing"
  - "Store::name_held(name) -> Result<bool>"
  - "RefMap::oldest_tag_of_tree(tree) -> Result<Option<RefInfo>, RefError>"
  - "slicefs seed: --name required; --hash, --chunk-profile, --boundary-salt, --format-line removed"
  - "crates/slicefs-cli/tests/seed_repeat_tests.rs (9 binary tests)"
affects: [53-04 import, 53-05 library wrappers, 53-06 test migration]

actuals:
  tokens: 15200
  tasks: 2
  commits: 6
plan_head_before: 35b3f7630322cfa0fda8a512e95fad7eaa31d598
plan_head_after: 60c8411f7c4bb062a3bc6754cc0774af29520db3

tech-stack:
  added: []
  patterns:
    - "decide from the tag before any writer opens: look_tag, then a hash-only build or the writer build (build is FnOnce, so each path calls it once)"
    - "one check_view rule for the hash-only repeat and the publish race"

key-files:
  created:
    - crates/slicefs-cli/tests/seed_repeat_tests.rs
  modified:
    - crates/metadata/src/names.rs
    - crates/metadata/tests/snapshot_tags_tests.rs
    - crates/storage-engine/src/store.rs
    - crates/slicefs/src/open.rs
    - crates/slicefs/src/seed.rs
    - crates/slicefs-cli/src/cli.rs
    - crates/slicefs-cli/src/cmd/offline.rs

key-decisions:
  - "look_tag: a live tag whose commit object is missing, damaged or no commit is a Failed error that names the tag, not Taken (orchestrator correction; reverses 53-01 deviation 3)"
  - "look_tag: a tag whose note does not read stays Taken (not part of the correction)"
  - "look_tag: a name that only a tombstone holds is Taken; a sys/ name stays Free (it is no ref name)"
  - "--tar-view repeat rule: a tag with no view refuses; a seed on hash-only fronts builds no view and compares trees only; an import compares view roots"
  - "the seed note of the other name names the tag by its engine name, so an unnamed old tag shows its ID"

requirements-completed: [CLI-01, CLI-02, CLI-04]

duration: 55min
completed: 2026-12-15
---

# Phase 53 Plan 03: Seed to a tag only, required --name, repeat writes nothing Summary

`slicefs seed STORE SRC --name N` now needs `--name`. When tag N exists, the seed builds the tree of SRC on hash-only fronts (no writer, no lease, no store write) and decides from the tree: the same tree exits 0 and writes nothing, another tree exits 1 before any write.

## What was built

- **Correction (orchestrator): store damage is an error.** `RefMap::look_tag` gave `Taken` for a live tag whose commit object is missing, damaged or not a commit. That hid damage as "name taken". Now it gives `RefError::Failed("the tag N: ...")`. `tag`, `clone_ref` and `same_tree_tag` give the same error, as they did before 53-01. A backend I/O error stays an error. A tag whose note does not read stays `Taken`.
- **`open::hash_only_fronts`**: a copy of `store_io_lean` (hash, chunk profile and salt from the header), with `ChunkStore::hash_only`. The node front keeps every object (`Keep::All`). The content front keeps what the caller gives (`Keep::Nodes` with `--tar-view`, else `Keep::Nothing`). A store with no header is an error. No new `std::fs` call.
- **`seed::new_root`**: with a name, `look_tag` runs before any writer opens.
  - `Tag`: `repeat` runs `build` on the hash-only fronts, reads the commit from the node front and compares `Commit.tree`. Same tree: stderr `note: tag N exists with the same tree; nothing was made`, stdout `ID N`, exit 0. Another tree: `tag N is taken by another tree`, exit 1.
  - `Taken` (a tombstone in its grace time, a pin, a damaged note): `NameTaken`, before any write.
  - `Free`: the writer path. Before the publish, `oldest_tag_of_tree` finds the oldest live tag of the same tree. After the publish, stderr gets `note: the tree is the same as tag OTHER`.
  - A publish race (`AlreadyExists`) runs `look_tag` again: same tree gives the same-tree note, another tree gives the taken text, else `NameTaken`.
  - `check_view` holds the `--tar-view` rule for the repeat and the race. `fill` makes no tar view on a hash-only content front.
- **`Store::name_held`**: true for a live tag record or a tombstone. It reads one record.
- **`RefMap::oldest_tag_of_tree`**: shares a private loop (`first_of_tree`) with `same_tree_root`.
- **CLI**: `Seed { store, source_dir, name: String, dedup_from, jobs, tar_view }`. The parser tests of the hash, salt and profile values moved to `store create`. A new parser test checks `MissingRequiredArgument` with no `--name`, and `UnknownArgument` for the four removed flags. The `--config` help no longer names `--hash`, `--chunk-profile` and `--boundary-salt`. Before this change, `seed --help` showed them in the help of the global `--config` option.
- **`seed_repeat_tests.rs`** (9 tests): the CLI-04 repeat (16,500 empty files in one directory plus nested dirs, an empty file, a 200 KB file and a symlink; 3 repeats; a full snapshot of the store; byte-equal output), `seed_needs_a_name`, and one test for each #623 row: same name with another tree, other name with the same tree (with a `root clone` tag C, the note names A), other name with another tree, a deleted name, the `--tar-view` rule, each store setting with `--jobs 1` then `--jobs 8` (with and without `--tar-view`), and a tag whose commit object is no commit.

## Commits

| Task | Commit | Message |
|------|--------|---------|
| correction | 76e39af1 | fix(53-03): a tag whose commit object does not read is an error |
| 1 (tracer) | fb6d1c6d | feat(53-03): a repeat of seed --name N writes nothing |
| 2 RED | 264d1c26 | test(53-03): RED tests of the #623 table for seed |
| 2 GREEN | 63f36364 | feat(53-03): the #623 table for seed, held names and the view rule |
| docs | 285a144d | docs(53-03): summary of the seed repeat plan |
| follow-up | 60c8411f | test(53-03): make the salt row of the store-setting test count |

The `commits: 6` count includes the first summary commit and the follow-up test commit. It does not include the commit that updates this summary.

## Verification

- `cargo test -p slicefs-cli --test seed_repeat_tests`: 9 passed. **Test time: 20.2 s** at HEAD (machine load average about 10). One run under a higher load took 66-77 s, with 2,000 extra names in the store-setting test. That number was then cut to 500. The CLI-04 test alone took 8.8 s in the tracer run.
- Mutation check of the store-setting test: with the salt removed from `hash_only_fronts`, the test first stayed green, because the small source had one tree node. The follow-up commit adds 500 names, and with that change the mutation fails the test (`tag N is taken by another tree` on the salt row). The code was then restored.
- The content front with `Keep::Nothing` is safe for big files: `put_reader` and `FileWriter::finish` never read back. Only the read and walk paths call `load_node` (`FileReader::open`, `for_each_*`, `splice`).
- No store file changed during a repeat. The CLI-04 test passed on its first run, so nothing needed a fix.
- `cargo test -p slicefs-cli --lib cli::`: 48 passed.
- `cargo test -p metadata`: 321 passed, 0 failed (24 test binaries). `snapshot_tags_tests` has 13 tests. The new ones are the commit-error test, the `oldest_tag_of_tree` test, and `look_tag` checks in the grace-time test.
- `cargo test -p storage-engine --lib store::`: 3 passed (new: `name_held_by_a_live_tag_and_by_a_tombstone`). The whole storage-engine lib: 74 passed.
- `cargo test -p slicefs --lib`: 558 passed.
- `seed --help | grep -cE -- '--(hash|chunk-profile|boundary-salt|format-line)'`: 0.
- `bash scripts/storage-inventory.sh --gate`: exit 0.
- `cargo check --workspace --all-targets` at HEAD: clean. Only the old warnings are left (vendored fuser, `multi_handle_posix.rs`).
- `cargo clippy -p storage-engine -p metadata -p slicefs --all-targets` and `-p slicefs-cli --lib --bins --test seed_repeat_tests`, with `-D warnings -D clippy::allow_attributes_without_reason`: clean. `--all-targets` on slicefs-cli fails on the old `irrefutable_let_patterns` error in `tests/multi_handle_posix.rs:58`. This change did not cause it.
- Coverage (floor 95.00) was not measured. These arms have no test: the no-header error of `hash_only_fronts`, the "has another tar view" arm on the hash-only path (import only), and the arms of the publish race.

### Failures by design (later plans migrate them)

These tests fail now because the plan changed the CLI or the texts. The plan says not to edit them here:
- `seed_existing_tests`: `a_repeat_of_an_unnamed_seed_makes_nothing` (binary seed with no `--name`), `a_named_seed_of_the_same_tree_adds_its_name` (expects empty stderr; now gets the `the tree is the same as tag v1` note), `seed_with_a_name_follows_the_name_rule` (expects the `NameTaken` text; now gets `tag rel is taken by another tree`). Plan 53-06 migrates them.
- `tar_import_tests::import_name_follows_d6`: the same text change for `import`. Plan 53-04 migrates it.
- Other slicefs-cli test files that call the binary `seed` with no `--name` or with a removed flag (53-04, 53-06, 53-07, 53-08).
- `store_create_tests::seed_into_a_created_store_then_create_again` (`seed --chunk-profile` was removed) and `transition_warning_tests` (5 tests: seed with no `--name`, and the note text `tag v1` that replaces `the tag v1`). Plan 53-04 migrates them.
- These test files were run once and pass: `tar_view_tests`, `root_commands_tests`, `seed_snapshot_tests`, `seed_dedup_tests`, `seed_parallel_tests`, `collector_tests`, `ctl_spool_tests`, `gc_cli_tests`, `lease_tests`, `pin_expiry_tests`, `rehash_tests`, `root_commit_tests`, `temp_branch_tests`, `s3_front_tests` (0 tests in this build). The mount test files were not run on the host (FUSE tests run in Docker only).

## Deviations from Plan

1. **[Orchestrator correction] Store damage is an error, not a taken name.** This reverses 53-01 deviation 3. See "What was built". The test uses a tag whose root is a non-commit object. A tag of a missing root cannot be made in a test: `Writer::publish` refuses a root that the store does not have (`Missing`). So the missing case shares the code arm but has no test of its own.
2. **[Rule 3] The `--config` help text.** The plan's help gate expected 0 matches. The global `--config` doc named `--hash`, `--chunk-profile` and `--boundary-salt`, and global options show in `seed --help`. The doc now says "the store settings (hash, chunk profile, boundary salt; see `slicefs store create`)".
3. **[Rule 1] `publish_root` no longer looks before it publishes.** With a name, `look_tag` already ran in `new_root`. Without a name, the engine name is a new ID. So the look before the publish did nothing. The race arm now uses `look_tag` and gives the commit, so `tag_view` (a second read of the tag) was removed.
4. **[Decision] `sys/` names stay `Free` in `look_tag`.** `name_held` is asked only for a ref name, so `sys/format` does not become `Taken`. `check_user_name` refuses `sys/` names before this point anyway.
5. **[Process] Branch.** The commits are on `feature/53-seed-tag-only`, as the launch message says. The agent-branch allow-list of the executor does not match this name. The protected-branch check passed.

## Tracer feedback gate

Task 1 is the tracer. Its `<verify>` passed before the commit. The two tracer tests passed again in the first run of Task 2 (the RED run). The help grep and the inventory gate ran again after Task 2.

## Known Stubs

None.

## Threat Flags

None. The pre-pass writes only host scratch (`slicefs-seed/slicefs-hash-only-*` in the temp dir or `--scratch`), and the front removes it on drop. T-53-01, T-53-02 and T-53-05 are covered by the snapshot tests and the test of each store setting.

## Self-Check: PASSED

- FOUND: crates/slicefs-cli/tests/seed_repeat_tests.rs, crates/slicefs/src/open.rs (`pub fn hash_only_fronts`), crates/storage-engine/src/store.rs (`pub fn name_held`), crates/metadata/src/names.rs (`pub fn oldest_tag_of_tree`).
- FOUND: commits 76e39af1, fb6d1c6d, 264d1c26, 63f36364, 285a144d, 60c8411f are ancestors of HEAD.
